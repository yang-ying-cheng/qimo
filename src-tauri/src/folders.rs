//! Folder mode keeps only user-picked root paths in a separate JSON file.
//! Webview requests use a root ID and relative names, never an absolute path.
pub(crate) mod attachments;
pub(crate) mod directory;
pub(crate) mod markdown;
pub(crate) mod pictures;
#[cfg(test)]
mod tests;
pub(crate) mod watch;

pub(crate) use directory::entries;
use directory::DirectoryCache;
use percent_encoding::percent_decode_str;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::Mutex,
};
use tauri::{
    async_runtime::spawn_blocking,
    http::{Request, Response, StatusCode},
    AppHandle, Emitter, Manager, State, Url,
};
use tauri_plugin_dialog::DialogExt;
use tempfile::NamedTempFile;
use tokio::sync::Semaphore;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Serialize)]
pub struct Folder {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) path: PathBuf,
}

impl Folder {
    fn new(path: PathBuf) -> Self {
        let id = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Self { id, name, path }
    }
}

struct Catalog {
    file: PathBuf,
    items: Vec<Folder>,
    pending: Option<Folder>,
    listening: bool,
}

impl Catalog {
    fn load(file: PathBuf) -> Result<Self> {
        let paths: Vec<PathBuf> = match fs::read(&file) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| format!("无法读取文件夹列表。{e}"))?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self {
            file,
            // Disconnected volumes must not block startup. Resolve them on demand.
            items: paths
                .into_iter()
                .filter(|p| p.is_absolute())
                .map(Folder::new)
                .collect(),
            pending: None,
            listening: false,
        })
    }

    fn replace(&mut self, items: Vec<Folder>) -> Result<()> {
        let mut tmp = NamedTempFile::new_in(self.file.parent().unwrap()).map_err(io_error)?;
        let paths: Vec<_> = items.iter().map(|f| &f.path).collect();
        serde_json::to_writer(&mut tmp, &paths).map_err(|e| e.to_string())?;
        tmp.persist(&self.file).map_err(|e| e.to_string())?;
        self.items = items;
        Ok(())
    }

    fn add(&mut self, path: PathBuf) -> Result<Folder> {
        let path = path.canonicalize().map_err(io_error)?;
        if !path.is_dir() || path.to_str().is_none() {
            return Err("请选择有效的本地文件夹".into());
        }
        if let Some(old) = self.items.iter().find(|item| item.path == path) {
            return Ok(old.clone());
        }
        let folder = Folder::new(path);
        let mut items = self.items.clone();
        items.push(folder.clone());
        self.replace(items)?;
        Ok(folder)
    }

    fn remove(&mut self, id: &str) -> Result<()> {
        let mut items = self.items.clone();
        items.retain(|item| item.id != id);
        self.replace(items)?;
        if self.pending.as_ref().is_some_and(|f| f.id == id) {
            self.pending = None;
        }
        Ok(())
    }
}

pub struct Folders {
    catalog: Mutex<Result<Catalog>>,
    directory: Mutex<DirectoryCache>,
    watcher: Mutex<Option<watch::Active>>,
    pub(crate) writer: Mutex<()>,
    images: Semaphore,
}

impl Folders {
    pub fn new(directory: &Path) -> Self {
        Self {
            catalog: Mutex::new(Catalog::load(directory.join("folders.json"))),
            directory: Mutex::default(),
            watcher: Mutex::default(),
            writer: Mutex::default(),
            images: Semaphore::new(2),
        }
    }

    fn catalog<T>(&self, action: impl FnOnce(&mut Catalog) -> Result<T>) -> Result<T> {
        let mut catalog = self.catalog.lock().unwrap();
        action(catalog.as_mut().map_err(|err| err.clone())?)
    }

    pub(crate) fn root(&self, id: &str) -> Result<PathBuf> {
        self.catalog(|c| {
            c.items
                .iter()
                .find(|f| f.id == id)
                .map(|f| f.path.clone())
                .ok_or_else(|| "文件夹已移除".into())
        })
    }

    pub(crate) fn resolve(&self, id: &str, relative: &str) -> Result<PathBuf> {
        let path = Path::new(relative);
        if path.components().any(|c| {
            !matches!(c, Component::Normal(name)
            if !name.as_encoded_bytes().starts_with(b"."))
        }) {
            return Err("请在已打开的文件夹内选择文件".into());
        }
        let mut pathbuf = self.root(id)?;
        if !relative.is_empty() {
            pathbuf.push(path);
        }
        Ok(pathbuf)
    }
}

fn io_error(error: io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        format!("MISSING: 文件或文件夹已被移走或删除。{error}")
    } else {
        format!("无法访问本地文件。{error}")
    }
}

pub(crate) fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("md"))
}

fn regular_file(path: &Path, write: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Reject symbolic links in every path component, including links swapped
        // in after listing. O_NONBLOCK prevents a FIFO from stalling a worker.
        options.custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK);
    }
    #[cfg(not(target_os = "macos"))]
    if path.canonicalize()? != path {
        return Err(io::Error::other("文件路径包含符号链接"));
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("不是普通文件"));
    }
    Ok(file)
}

pub(crate) fn open_file(path: &Path) -> io::Result<File> {
    regular_file(path, false)
}

pub fn root(app: &AppHandle, id: &str) -> Result<PathBuf> {
    let path = app.state::<Folders>().root(id)?;
    directory::verify(&path)?;
    Ok(path)
}

async fn background<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Folders) -> Result<T> + Send + 'static,
) -> Result<T> {
    spawn_blocking(move || work(&app.state::<Folders>()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn list_folders(state: State<'_, Folders>) -> Result<Vec<Folder>> {
    state.catalog(|catalog| Ok(catalog.items.clone()))
}

#[tauri::command]
pub fn take_opened_folder(state: State<'_, Folders>) -> Result<Option<Folder>> {
    state.catalog(|catalog| {
        catalog.listening = true;
        Ok(catalog.pending.take())
    })
}

pub fn opened(app: &AppHandle, urls: Vec<Url>) {
    let app = app.clone();
    spawn_blocking(move || {
        let folders = app.state::<Folders>();
        let mut latest = None;
        for path in urls.into_iter().filter_map(|url| url.to_file_path().ok()) {
            match folders.catalog(|catalog| catalog.add(path)) {
                Ok(folder) => latest = Some(folder),
                Err(e) => {
                    let _ = app.emit("folder-open-error", e);
                }
            }
        }
        if let Some(folder) = latest {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
            // The first Finder open can predate installation of the JS listener.
            let _ = folders.catalog(|catalog| {
                if catalog.listening {
                    let _ = app.emit("folder-opened", folder);
                } else {
                    catalog.pending = Some(folder);
                }
                Ok(())
            });
        }
    });
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> Result<Option<Folder>> {
    let Some(dir) = app
        .dialog()
        .file()
        .set_title("打开本地文件夹")
        .blocking_pick_folder()
    else {
        return Ok(None);
    };
    let path = dir.into_path().map_err(|e| e.to_string())?;
    background(app, move |state| state.catalog(|c| c.add(path)).map(Some)).await
}

#[tauri::command]
pub async fn remove_folder(app: AppHandle, id: String) -> Result<()> {
    background(app, move |state| {
        let mut active = state.watcher.lock().unwrap();
        state.catalog(|c| c.remove(&id))?;
        if active.as_ref().is_some_and(|watch| watch.id == id) {
            *active = None;
        }
        state.directory.lock().unwrap().clear();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn watch_folder(app: AppHandle, id: Option<String>) -> Result<()> {
    let handle = app.clone();
    background(app, move |state| {
        let mut active = state.watcher.lock().unwrap();
        if active.as_ref().map(|watch| &watch.id) == id.as_ref() {
            return Ok(());
        }
        *active = None;
        state.directory.lock().unwrap().clear();
        if let Some(id) = id {
            let path = root(&handle, &id)?;
            *active = Some(watch::Active::start(handle, id, path)?);
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn list_folder(
    app: AppHandle,
    id: String,
    path: String,
    offset: usize,
    locate: Option<Vec<String>>,
) -> Result<directory::Page> {
    background(app, move |state| {
        let directory = state.resolve(&id, &path)?;
        state
            .directory
            .lock()
            .unwrap()
            .page(&directory, offset, locate)
    })
    .await
}

#[tauri::command]
pub async fn read_markdown(
    app: AppHandle,
    id: String,
    path: String,
    known_revision: Option<String>,
) -> Result<markdown::Document> {
    background(app, move |state| {
        markdown::read(&state.resolve(&id, &path)?, known_revision.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn save_markdown(
    app: AppHandle,
    id: String,
    path: String,
    text: String,
    revision: String,
) -> Result<String> {
    background(app, move |state| {
        let _guard = state.writer.lock().unwrap();
        markdown::save(&state.resolve(&id, &path)?, &text, &revision)
    })
    .await
}

#[tauri::command]
pub async fn save_markdown_copy(app: AppHandle, text: String, name: String) -> Result<bool> {
    let stem = Path::new(&name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("文档");
    let selected = app
        .dialog()
        .file()
        .set_title("另存 Markdown 草稿")
        .set_file_name(format!("{stem} - 副本.md"))
        .add_filter("Markdown", &["md"])
        .blocking_save_file();
    let Some(file) = selected else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    background(app, move |_| {
        markdown::save_copy(&path, &text).map(|_| true)
    })
    .await
}

fn image(state: &Folders, uri_path: &str) -> Option<Response<Vec<u8>>> {
    let (id, path) = uri_path.strip_prefix('/')?.split_once('/')?;
    let relative = percent_decode_str(path).decode_utf8().ok()?;
    let mut file = open_file(&state.resolve(id, &relative).ok()?).ok()?;
    let length = file.metadata().ok()?.len();
    if length == 0 || length > crate::images::MAX_SOURCE as u64 {
        return None;
    }
    let mut header = [0; 512];
    let size = file.read(&mut header).ok()?;
    let kind = infer::get(&header[..size])?;
    if kind.matcher_type() != infer::MatcherType::Image {
        return None;
    }
    let mut bytes = Vec::with_capacity(length as usize);
    bytes.extend_from_slice(&header[..size]);
    file.take(length.checked_sub(size as u64)?)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != length {
        return None;
    }
    Response::builder()
        .header("Content-Type", kind.mime_type())
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .body(bytes)
        .ok()
}

pub async fn serve(app: &AppHandle, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let folders = app.state::<Folders>();
    let _permit = folders.images.acquire().await.expect("local image service");
    let app = app.clone();
    spawn_blocking(move || image(&app.state::<Folders>(), request.uri().path()))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Vec::new())
                .unwrap()
        })
}
