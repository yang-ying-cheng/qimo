//! Cross-source search. Only the knowledge library owns document text. Folder
//! entries have a disposable, separate index and are always verified on disk.
mod catalog;
mod media;
mod query;

use crate::{
    folders::{self, Folder, Folders},
    note::NoteRef,
    store::{self, Database, DbResult},
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};
use tauri::{async_runtime::spawn_blocking, AppHandle, Manager, State};

pub(crate) fn walk(
    root: &Path,
    mut visit: impl FnMut(&str, &Path) -> Result<(), String>,
) -> Result<(), String> {
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        folders::directory::verify(&dir)?;
        for child in folders::entries(&dir)? {
            let path = dir.join(child.name);
            if child.directory {
                pending.push(path);
            } else if let Some(name) = path.strip_prefix(root).ok().and_then(Path::to_str) {
                visit(name, &path)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Preferences {
    folders: bool,
    ocr: bool,
    paused: bool,
    history: bool,
    scope: String,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            folders: true,
            ocr: false,
            paused: false,
            history: true,
            scope: "all".into(),
        }
    }
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    running: bool,
    done: usize,
    indexed: usize,
    recognized: usize,
    pending: usize,
    failed: usize,
    bytes: u64,
    error: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Change {
    folder_id: Option<String>,
    paths: Vec<String>,
    id: Option<i64>,
    roots: bool,
    watch: Option<String>,
    rebuild: bool,
    clear: bool,
}

#[derive(Default)]
struct Worker {
    status: Status,
    preferences: Preferences,
    changes: VecDeque<Change>,
}

pub(crate) struct Discovery {
    path: PathBuf,
    worker: Mutex<Worker>,
    request: AtomicUsize,
    watchers: Mutex<std::collections::HashMap<String, notify::RecommendedWatcher>>,
    active: Mutex<String>,
}

impl Discovery {
    pub(crate) fn new(directory: &Path) -> Self {
        let path = directory.join("discovery.sqlite");
        let preferences = fs::read(path.with_extension("json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            worker: Mutex::new(Worker {
                preferences,
                ..Worker::default()
            }),
            request: AtomicUsize::new(0),
            watchers: Mutex::default(),
            active: Mutex::default(),
        }
    }

    fn preferences(&self) -> Preferences {
        self.worker.lock().unwrap().preferences.clone()
    }
}

#[tauri::command]
pub(crate) fn search_preferences(state: State<'_, Discovery>) -> Preferences {
    state.preferences()
}

#[tauri::command]
pub(crate) fn search_status(state: State<'_, Discovery>) -> Status {
    state.worker.lock().unwrap().status.clone()
}

#[tauri::command]
pub(crate) fn search_index_control(
    app: AppHandle,
    state: State<'_, Discovery>,
    preferences: Preferences,
    action: String,
) -> Result<(), String> {
    let file = state.path.with_extension("json");
    let mut tmp =
        tempfile::NamedTempFile::new_in(file.parent().unwrap()).map_err(|e| e.to_string())?;
    serde_json::to_writer(&mut tmp, &preferences).map_err(|e| e.to_string())?;
    tmp.persist(file).map_err(|e| e.to_string())?;
    let old = std::mem::replace(
        &mut state.worker.lock().unwrap().preferences,
        preferences.clone(),
    );
    if old.ocr != preferences.ocr
        || old.paused != preferences.paused
        || old.folders != preferences.folders
        || !action.is_empty()
    {
        search_changed(
            app,
            Change {
                roots: true,
                clear: action == "clear",
                rebuild: action == "rebuild",
                ..Change::default()
            },
        )?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn search_changed(app: AppHandle, change: Change) -> Result<(), String> {
    let state = app.state::<Discovery>();
    let mut worker = state.worker.lock().unwrap();
    if change.folder_id.is_some() && !worker.preferences.folders {
        return Ok(());
    }
    if change.watch.is_some() {
        worker.changes.retain(|c| c.watch.is_none());
    }
    if change.roots {
        worker.changes.retain(|c| !c.roots || c.clear || c.rebuild);
    }
    if change.id.is_some() {
        worker.changes.retain(|c| c.id != change.id);
    }
    worker.changes.push_back(change);
    if !worker.status.running {
        worker.status.running = true;
        worker.status.done = 0;
        worker.status.error = None;
        drop(worker);
        let handle = app.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("qimo-search".into())
            .spawn(move || catalog::run(&handle))
        {
            state.worker.lock().unwrap().status.running = false;
            return Err(error.to_string());
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn search_notes(
    app: AppHandle,
    query: String,
    offset: usize,
    filter: query::Filter,
) -> Result<query::Results, String> {
    let request = (filter.purpose != "links").then(|| {
        app.state::<Discovery>()
            .request
            .fetch_add(1, Ordering::Relaxed)
            + 1
    });
    spawn_blocking(move || {
        let state = app.state::<Discovery>();
        let roots = folders::list_folders(app.state())?;
        let cancelled = || request.is_some_and(|id| state.request.load(Ordering::Relaxed) != id);
        let db = app.state::<Database>();
        query::search(&db, &state, &roots, &query, offset, &filter, &cancelled)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn book_text(conn: &Connection, id: i64, draft: bool) -> DbResult<Option<String>> {
    let table = if draft {
        "document_draft"
    } else {
        "document_body"
    };
    Ok(conn.prepare_cached(&format!("SELECT b.plain_text FROM {table} b JOIN document d ON d.id=b.document_id WHERE d.id=? AND d.deleted_at IS NULL"))?
        .query_row([id],|row|row.get(0)).optional()?)
}

fn read_file(path: &Path) -> Result<String, String> {
    folders::markdown::read(path, None)?
        .text
        .ok_or_else(|| "文件不存在".into())
}

#[tauri::command]
pub(crate) async fn search_preview(
    app: AppHandle,
    note: NoteRef,
    term: String,
    draft: bool,
) -> Result<String, String> {
    spawn_blocking(move || {
        let text = match note {
            NoteRef::Document { id } => app
                .state::<Database>()
                .read_blocking(|conn| book_text(conn, id, draft))
                .map_err(|e| e.to_string())?
                .unwrap_or_default(),
            NoteRef::File { folder_id, path } => {
                read_file(&app.state::<Folders>().resolve(&folder_id, &path)?)?
            }
        };
        let at = store::search::find_folded(&text, &term.to_ascii_lowercase(), &mut String::new())
            .unwrap_or(0);
        let begin = text[..at]
            .char_indices()
            .rev()
            .nth(179)
            .map_or(0, |(i, _)| i);
        Ok(text[begin..].chars().take(900).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}
