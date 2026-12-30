//! Bulk operations use a compact selection and never send note bodies to the webview.
mod books;
mod files;
#[cfg(test)]
mod tests;
mod text;

use crate::{
    export::{self, Progress},
    folders::Folders,
    note::NoteRef,
    store::{Database, DbResult},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use tauri::{ipc::Channel, AppHandle, Manager, State};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Move,
    Copy,
    Rename,
    Delete,
    Replace,
    Check,
    Export,
    NewFile,
    NewFolder,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Options {
    base: Option<i64>,
    parent: Option<i64>,
    directory: String,
    name: String,
    prefix: String,
    suffix: String,
    number: usize,
    start: usize,
    find: String,
    replacement: String,
    regex: bool,
    sensitive: bool,
    code: bool,
    titles: bool,
    subtree: bool,
    incoming: bool,
    format: Option<export::Format>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    action: Action,
    base_id: Option<i64>,
    folder_id: Option<String>,
    all: bool,
    // In "all" mode only excluded records are sent.
    notes: Vec<NoteRef>,
    options: Options,
}

#[derive(Serialize)]
struct Change {
    from: Option<NoteRef>,
    to: Option<NoteRef>,
    title: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    action: String,
    changed: usize,
    total: usize,
    changes: Vec<Change>,
    #[serde(skip)]
    exports: Vec<NoteRef>,
    examples: Vec<String>,
    token: String,
    warning: Option<String>,
    exported: Option<String>,
}

struct Work {
    req: Request,
    output: Report,
    apply: bool,
    digest: Sha256,
    on_progress: Channel<Progress>,
    last: Instant,
}

static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CANCEL: AtomicBool = AtomicBool::new(false);

fn check_cancel() -> DbResult<()> {
    if CANCEL.load(Ordering::Relaxed) {
        return Err("任务已取消".into());
    }
    Ok(())
}

impl Work {
    fn progress(&mut self, index: usize, title: &str) -> DbResult<()> {
        check_cancel()?;
        if index == 0 || self.last.elapsed().as_millis() >= 80 {
            self.on_progress
                .send(Progress::batch(index, self.output.total, title))?;
            self.last = Instant::now();
        }
        Ok(())
    }

    fn record(&mut self, example: impl FnOnce() -> String) {
        self.output.changed += 1;
        if self.output.examples.len() < 80 {
            self.output.examples.push(example());
        }
    }

    fn verify(&mut self, token: Option<&str>) -> DbResult<()> {
        check_cancel()?;
        self.output.token = format!("{:x}", self.digest.clone().finalize());
        if let Some(previous) = token {
            if self.output.token != previous {
                return Err("选择或正文已变化，请重新预览".into());
            }
        }
        Ok(())
    }
}

#[tauri::command]
pub(crate) fn batch_cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub(crate) async fn batch_run(
    app: AppHandle,
    db: State<'_, Database>,
    request: Request,
    token: Option<String>,
    on_progress: Channel<Progress>,
    task_id: u32,
) -> Result<Report, String> {
    let _permit = RUNNING.try_lock().map_err(|_| "请等待当前批量任务完成")?;
    CANCEL.store(false, Ordering::Relaxed);
    let apply = token.is_some() || matches!(request.action, Action::NewFile | Action::NewFolder);
    let mut work = Work {
        digest: Sha256::new()
            .chain_update(serde_json::to_vec(&request).map_err(|e| e.to_string())?),
        output: Report {
            action: serde_json::to_value(request.action)
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
            ..Default::default()
        },
        req: request,
        apply,
        on_progress,
        last: Instant::now(),
    };
    let action = work.req.action;
    if work.req.folder_id.is_some() {
        let handle = app.clone();
        work = tauri::async_runtime::spawn_blocking(move || {
            files::process(&handle, &mut work, token.as_deref()).map_err(|e| e.to_string())?;
            Ok::<_, String>(work)
        })
        .await
        .map_err(|e| e.to_string())??;
    } else {
        let run = move |conn: &mut rusqlite::Connection| {
            let tx = conn.transaction()?;
            books::process(&tx, &mut work)?;
            work.verify(token.as_deref())?;
            if apply {
                tx.commit()?;
            }
            Ok(work)
        };
        work = if apply && !matches!(action, Action::Check | Action::Export) {
            db.restore(run).await?
        } else {
            db.read(run).await?
        };
    }
    if action == Action::Export && apply {
        let selected = std::mem::take(&mut work.output.exports);
        let root = work
            .req
            .folder_id
            .as_ref()
            .map(|id| app.state::<Folders>().root(id))
            .transpose()?;
        let format = work.req.options.format.ok_or("请选择导出格式")?;
        let path =
            export::batch::export(&app, &db, selected, root, format, task_id, work.on_progress)
                .await?;
        work.output.exported = Some(path.ok_or("已取消导出")?.display().to_string());
    }
    Ok(work.output)
}

#[tauri::command]
pub(crate) async fn batch_reveal(
    app: AppHandle,
    folder_id: String,
    path: String,
    copy: bool,
) -> Result<(), String> {
    let target = app.state::<Folders>().resolve(&folder_id, &path)?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::folders::directory::verify(&target)?;
        let status = if copy {
            let mut child = Command::new("/usr/bin/pbcopy")
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?;
            child
                .stdin
                .take()
                .ok_or("无法复制路径")?
                .write_all(target.as_os_str().as_encoded_bytes())
                .map_err(|e| e.to_string())?;
            child.wait()
        } else {
            Command::new("/usr/bin/open").arg("-R").arg(target).status()
        }
        .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("无法完成操作".into())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub(crate) struct Target {
    id: Option<i64>,
    title: String,
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TargetPage {
    folder_id: Option<String>,
    base: Option<i64>,
    parent: Option<i64>,
    directory: Option<String>,
    offset: usize,
    limit: usize,
    range: bool,
}

// Browse one destination branch at a time. No document bodies or complete trees in JS.
#[tauri::command]
pub(crate) async fn batch_targets(
    app: AppHandle,
    db: State<'_, Database>,
    page: TargetPage,
) -> Result<Vec<Target>, String> {
    let TargetPage {
        folder_id,
        base,
        parent,
        directory,
        offset,
        limit,
        range,
    } = page;
    let limit = limit.min(if range { 100_000 } else { 100 });
    if let Some(id) = folder_id {
        let dir = directory.unwrap_or_default();
        let root = app.state::<Folders>().resolve(&id, &dir)?;
        return tauri::async_runtime::spawn_blocking(move || {
            crate::folders::directory::verify(&root)?;
            let entries = crate::folders::entries(&root)?;
            Ok(entries
                .into_iter()
                .filter(|e| range || e.directory)
                .skip(offset)
                .take(limit)
                .filter(|e| !range || !e.directory)
                .map(|e| Target {
                    id: None,
                    path: Some(if dir.is_empty() {
                        e.name.clone()
                    } else {
                        format!("{dir}/{}", e.name)
                    }),
                    title: e.name,
                })
                .collect())
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    db.read(move |db| {
        let sql = if base.is_some() {
            "SELECT id,title FROM document WHERE base_id=?1 AND parent_id IS ?2 AND deleted_at IS NULL ORDER BY sort_order,id LIMIT ?3 OFFSET ?4"
        } else {
            "SELECT id,name FROM knowledge_base ORDER BY sort_order,id LIMIT ?3 OFFSET ?4"
        };
        let mut statement = db.prepare(sql)?;
        let rows = statement
            .query_map(rusqlite::params![base, parent, limit, offset], |r| {
                Ok(Target { id: r.get(0)?, title: r.get(1)?, path: None })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }).await
}
