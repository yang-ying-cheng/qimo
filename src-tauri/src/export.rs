//! Book and document export. A short-lived worker owns the SQLite snapshot, ZIP
//! directory and print view. Neither content nor original bytes cross Tauri IPC.
pub(crate) mod batch;
pub(crate) mod catalog;
mod document;
pub(crate) mod output;
mod pdf;
pub(crate) mod render;
mod resources;
#[cfg(test)]
mod tests;
mod worker;

use crate::store::{Database, DbResult};
use catalog::Catalog;
pub use document::DocumentFormat;
use output::Output;
use resources::{Cache, Resources};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{ipc::Channel, AppHandle, State};
use tauri_plugin_dialog::DialogExt;
pub(crate) use worker::run_if_requested;

#[tauri::command]
pub fn cancel_export(task_id: u32) -> Result<(), String> {
    worker::cancel(task_id)
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Folder,
    Zip,
    Pdf,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    Shared,
    Directory,
    Document,
}

#[derive(Default, Clone, Deserialize, Serialize)]
pub struct Progress {
    done: usize,
    total: usize,
    title: String,
    images: usize,
    attachments: usize,
    #[serde(flatten)]
    document: Option<DocumentStage>,
}

#[derive(Clone, Deserialize, Serialize)]
struct DocumentStage {
    stage: String,
    step: u8,
    steps: u8,
}

impl Progress {
    pub(crate) fn batch(done: usize, total: usize, title: &str) -> Self {
        Self {
            done,
            total,
            title: title.into(),
            ..Self::default()
        }
    }

    fn set_stage(&mut self, step: u8, stage: &str) {
        self.document = Some(DocumentStage {
            stage: stage.into(),
            step,
            steps: 3,
        });
    }
}

#[derive(Serialize)]
pub struct Exported {
    path: PathBuf,
    done: usize,
    images: usize,
    attachments: usize,
}

#[derive(Serialize, Deserialize)]
struct Job {
    id: i64,
    #[serde(default)]
    single: bool,
    #[serde(default)]
    selection: Option<batch::Selection>,
    format: Format,
    layout: Layout,
    database: PathBuf,
    stage: PathBuf,
    name: String,
}

impl Job {
    fn target(&self) -> PathBuf {
        self.stage.join("result")
    }

    fn write(
        &self,
        db: &Connection,
        report: impl Fn(&Progress) -> DbResult<()>,
    ) -> DbResult<Progress> {
        if let Some(batch::Selection::Files { root, paths }) = &self.selection {
            return batch::write_files(self, root, paths, report);
        }
        // Do not hold separate snapshots for the catalog, inline links and originals.
        let tx = db.unchecked_transaction()?;
        let pdf = self.format == Format::Pdf;
        let layout = if pdf { Layout::Shared } else { self.layout };
        let mut output = Output::new(&self.target(), &self.name, self.format)?;
        let catalog = if let Some(batch::Selection::Documents(ids)) = &self.selection {
            Catalog::selected(&tx, ids, self.format, layout, output.outline())?
        } else if self.single {
            Catalog::document(&tx, self.id, &self.name, self.format)?
        } else {
            Catalog::read(&tx, self.id, self.format, layout, output.outline())?
        };
        let mut progress = Progress {
            total: catalog.notes.len(),
            ..Progress::default()
        };
        let mut printer = if pdf && progress.total > 0 {
            Some(pdf::Printer::new()?)
        } else {
            None
        };
        let mut last = Instant::now();
        let mut update = |progress: &Progress, force: bool| -> DbResult<()> {
            if force || last.elapsed() >= Duration::from_millis(80) {
                report(progress)?;
                last = Instant::now();
            }
            Ok(())
        };
        let mut cache = Cache::default();
        let mut previous = None;
        let mut body = tx.prepare(
            "SELECT coalesce((SELECT content_lake FROM document_body WHERE document_id=?), '')",
        )?;
        for note in &catalog.notes {
            progress.title.clone_from(&note.title);
            if self.single {
                progress.set_stage(1, "正在处理正文和资源");
            }
            update(&progress, progress.done == 0)?;
            cache.begin(layout, note.parent != previous, pdf);
            previous = note.parent;
            let mut export = || -> DbResult<()> {
                let assets = pdf.then(|| tempfile::tempdir_in(&self.stage)).transpose()?;
                let mut resolver = Resources {
                    db: &tx,
                    catalog: &catalog,
                    note,
                    layout,
                    cache: &mut cache,
                    output: &mut output,
                    progress: &mut progress,
                    pdf_assets: assets.as_ref().map(|dir| dir.path()),
                };
                let content = {
                    let mut draft;
                    let statement = if note.draft {
                        draft = tx.prepare_cached(
                            "SELECT content_lake FROM document_draft WHERE document_id=?",
                        )?;
                        &mut *draft
                    } else {
                        &mut body
                    };
                    let mut rows = statement.query([note.id])?;
                    let row = rows.next()?.ok_or("文档不存在")?;
                    render::render(row.get_ref(0)?.as_str()?, pdf, |url, label| {
                        // A standalone printout keeps attachment labels, but has
                        // no companion directory. Never spool attachment bytes.
                        if self.single
                            && pdf
                            && url.starts_with("https://qimo.invalid/attachments/")
                        {
                            return Ok(None);
                        }
                        let link = resolver.resolve(url, label)?;
                        // Report live resource counts without pre-scanning the body or blobs.
                        update(resolver.progress, false)?;
                        Ok(link)
                    })?
                };
                if self.single {
                    let stage = if pdf {
                        "正在生成 PDF"
                    } else {
                        "正在写入 Markdown"
                    };
                    progress.set_stage(2, stage);
                    report(&progress)?;
                }
                if let (Some(printer), Some(dir)) = (printer.as_mut(), assets) {
                    printer.print(
                        &note.title,
                        &content,
                        dir.path(),
                        &self.target().join(&note.path),
                    )?;
                    dir.close()?;
                } else {
                    let heading = self.single.then(|| render::heading(&note.title));
                    output.markdown(&note.path, heading.as_deref(), &content)?;
                }
                Ok(())
            };
            export().map_err(|e| format!("《{}》导出失败：{e}", note.title))?;
            progress.done += 1;
        }
        drop(body);
        tx.commit()?;
        output.finish()?;
        if self.single {
            progress.set_stage(3, "正在保存文件");
        }
        report(&progress)?;
        Ok(progress)
    }
}

static EXPORT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static LAST: Mutex<Option<PathBuf>> = Mutex::new(None);

#[tauri::command]
pub async fn export_document(
    app: AppHandle,
    db: State<'_, Database>,
    id: i64,
    format: DocumentFormat,
    task_id: u32,
    on_progress: Channel<Progress>,
) -> Result<bool, String> {
    let _permit = EXPORT.try_lock().map_err(|_| "已有导出任务正在进行")?;
    document::export(&app, &db, id, format, task_id, on_progress).await
}

#[tauri::command]
pub async fn export_book(
    app: AppHandle,
    db: State<'_, Database>,
    id: i64,
    format: Format,
    layout: Layout,
    task_id: u32,
    on_progress: Channel<Progress>,
) -> Result<Option<Exported>, String> {
    let _permit = EXPORT.try_lock().map_err(|_| "已有导出任务正在进行")?;
    let Some(folder) = app
        .dialog()
        .file()
        .set_title("选择导出位置")
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let parent = folder.into_path().map_err(|e| e.to_string())?;
    let database = db.path().to_owned();
    // Use the same access guard as a regular read to exclude a concurrent restore.
    db.read(move |db| {
        let parent = fs::canonicalize(parent)?;
        let name = db.query_row("SELECT name FROM knowledge_base WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })?;
        let stage = tempfile::Builder::new()
            .prefix(".qimo-export-")
            .tempdir_in(&parent)?;
        let job = Job {
            id,
            single: false,
            selection: None,
            format,
            layout,
            database,
            stage: stage.path().to_owned(),
            name: catalog::clean(&name, "知识库"),
        };
        let Some(progress) = worker::run(&job, task_id, on_progress)? else {
            return Ok(None);
        };
        let path = output::publish(&job.target(), &parent, &job.name, format)?;
        *LAST.lock().unwrap() = Some(path.clone());
        Ok(Some(Exported {
            path,
            done: progress.done,
            images: progress.images,
            attachments: progress.attachments,
        }))
    })
    .await
}

#[tauri::command]
pub async fn reveal_export() -> Result<(), String> {
    let path = LAST.lock().unwrap().clone().ok_or("没有已完成的导出")?;
    tauri::async_runtime::spawn_blocking(move || {
        let status = std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("无法在访达中显示导出结果".into());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}
