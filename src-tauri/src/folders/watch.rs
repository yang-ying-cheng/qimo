use super::Result;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{mpsc::sync_channel, Arc, Mutex},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter};

pub(super) struct Active {
    pub(super) id: String,
    _watcher: RecommendedWatcher,
}

#[derive(Clone, Serialize)]
struct Change<'a> {
    id: &'a str,
    paths: Vec<String>,
}

impl Active {
    pub(super) fn start(app: AppHandle, id: String, path: PathBuf) -> Result<Self> {
        let current = id.clone();
        let watcher = subscribe(&path, move |paths| {
            let _ = app.emit(
                "folder-changed",
                Change {
                    id: &current,
                    paths,
                },
            );
        })?;
        Ok(Self {
            id,
            _watcher: watcher,
        })
    }
}

#[derive(Default)]
struct Changes {
    all: bool,
    paths: BTreeSet<String>,
}

impl Changes {
    fn collect(&mut self, root: &Path, event: notify::Result<notify::Event>) -> bool {
        if self.all {
            return true;
        }
        match event {
            Ok(event) if matches!(event.kind, EventKind::Access(_)) => return false,
            Ok(event) if !event.need_rescan() && !event.paths.is_empty() => {
                for file in event.paths {
                    let Some(relative) = file.strip_prefix(root).ok().and_then(Path::to_str) else {
                        self.all = true;
                        break;
                    };
                    if relative.split('/').any(|name| name.starts_with('.')) {
                        continue;
                    }
                    if relative.is_empty() || self.paths.len() >= 512 {
                        self.all = true;
                        break;
                    }
                    self.paths.insert(relative.to_owned());
                }
            }
            _ => self.all = true,
        }
        self.all || !self.paths.is_empty()
    }
}

#[cfg(test)]
#[test]
fn events_are_relative_deduplicated_and_bounded() {
    let root = Path::new("/test");
    let changed = |path: &str| Ok(notify::Event::new(EventKind::Any).add_path(root.join(path)));
    let mut batch = Changes::default();
    assert!(!batch.collect(root, changed("dir/.tmp")));
    for _ in 0..2 {
        assert!(batch.collect(root, changed("dir/note.md")));
    }
    assert_eq!(batch.paths.len(), 1);
    assert!(batch.paths.contains("dir/note.md"));
    for i in 0..10_000 {
        batch.collect(root, changed(&format!("dir/{i}.md")));
    }
    assert!(batch.all);
    assert_eq!(batch.paths.len(), 512);
}

// macOS FSEvents subscribes to a whole tree without visiting each directory.
// One signal and a bounded set of relative paths cover a burst of changes.
pub(crate) fn subscribe(
    path: &Path,
    emit: impl Fn(Vec<String>) + Send + 'static,
) -> Result<RecommendedWatcher> {
    let pending = Arc::new(Mutex::new(Changes::default()));
    let (signal, receive) = sync_channel(1);
    let changes = pending.clone();
    let root = path.to_owned();
    let mut watcher = notify::recommended_watcher(move |event| {
        if changes.lock().unwrap().collect(&root, event) {
            let _ = signal.try_send(());
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(path, RecursiveMode::Recursive)
        .map_err(|e| format!("无法监视文件夹。{e}"))?;
    thread::Builder::new()
        .name("qimo-folder-changes".into())
        .spawn(move || {
            while receive.recv().is_ok() {
                thread::sleep(Duration::from_millis(90));
                let updates = std::mem::take(&mut *pending.lock().unwrap());
                if updates.all {
                    emit(Vec::new());
                } else if !updates.paths.is_empty() {
                    emit(updates.paths.into_iter().collect());
                }
            }
        })
        .map_err(super::io_error)?;
    Ok(watcher)
}
