use super::*;
use rusqlite::params;
use std::{collections::HashMap, time::UNIX_EPOCH};
use tauri::Emitter;

const SCHEMA: &str = "
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;
PRAGMA cache_size=-2048;
PRAGMA temp_store=FILE;
CREATE TABLE IF NOT EXISTS catalog (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    path TEXT NOT NULL,
    title TEXT NOT NULL,
    initials TEXT NOT NULL,
    stamp INTEGER NOT NULL,
    bytes INTEGER NOT NULL,
    files TEXT NOT NULL,
    signature BLOB NOT NULL,
    ocr INTEGER NOT NULL,
    UNIQUE(source,path)
);
CREATE INDEX IF NOT EXISTS modification ON catalog(source,stamp DESC,id DESC);
CREATE INDEX IF NOT EXISTS attachments ON catalog(files,path,initials) WHERE source='' AND files<>'';
CREATE INDEX IF NOT EXISTS letters ON catalog(initials,path,files) WHERE source='' AND initials<>'';
CREATE TABLE IF NOT EXISTS picture (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source TEXT NOT NULL,
    path TEXT NOT NULL,
    asset TEXT NOT NULL,
    digest TEXT,
    UNIQUE(source,path,asset),
    FOREIGN KEY(source,path) REFERENCES catalog(source,path) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS by_asset ON picture(source,asset);
CREATE INDEX IF NOT EXISTS queue ON picture(id) WHERE digest IS NULL;
CREATE INDEX IF NOT EXISTS by_digest ON picture(digest);
CREATE TABLE IF NOT EXISTS recognized (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    digest TEXT NOT NULL UNIQUE,
    content TEXT NOT NULL
);";

pub(super) fn open(path: &Path) -> DbResult<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA cache_size=-2048")?;
    if !conn.table_exists(None, "catalog")? {
        conn.execute_batch(SCHEMA)?;
    }
    Ok(conn)
}

#[cfg(target_os = "macos")]
fn first_letter(ch: char) -> Option<char> {
    use objc2_core_foundation::{kCFStringTransformMandarinLatin, CFMutableString, CFString};
    use unicode_normalization::UnicodeNormalization;
    let input = CFString::from_str(&ch.to_string());
    let output = CFMutableString::new_copy(None, 0, Some(&input))?;
    // SAFETY: a null range selects the entire unique mutable CF string.
    unsafe {
        CFMutableString::transform(
            Some(&output),
            std::ptr::null_mut(),
            kCFStringTransformMandarinLatin,
            false,
        )
    };
    output
        .to_string()
        .nfd()
        .next()
        .filter(char::is_ascii_alphabetic)
}
#[cfg(not(target_os = "macos"))]
fn first_letter(_: char) -> Option<char> {
    None
}

#[derive(Default)]
pub(super) struct Initials(HashMap<char, Option<char>>);
impl Initials {
    pub(super) fn get(&mut self, title: &str) -> String {
        let mut text = String::new();
        let mut chinese = false;
        for ch in title.chars() {
            if ch.is_ascii_alphanumeric() {
                text.push(ch.to_ascii_lowercase())
            } else if ('\u{3400}'..='\u{9fff}').contains(&ch) {
                if let Some(letter) = self.0.entry(ch).or_insert_with(|| first_letter(ch)) {
                    chinese = true;
                    text.push(letter.to_ascii_lowercase());
                }
            }
        }
        if chinese {
            text
        } else {
            String::new()
        }
    }
}

struct CatalogItem<'a> {
    source: &'a str,
    path: &'a str,
    title: &'a str,
    stamp: i64,
    bytes: i64,
}

struct Writer<'a> {
    db: &'a Connection,
    books: &'a Connection,
    state: &'a Discovery,
    letters: Initials,
    pending: usize,
    preferences: Preferences,
}

impl Writer<'_> {
    fn check(&mut self, item: &CatalogItem<'_>) -> DbResult<bool> {
        let CatalogItem {
            source,
            path,
            title,
            stamp,
            bytes,
        } = *item;
        self.pending += 1;
        if self.pending >= 128 {
            self.flush()?;
            let worker = self.state.worker.lock().unwrap();
            if worker.preferences.folders != self.preferences.folders
                || worker.preferences.ocr != self.preferences.ocr
                || worker.changes.iter().any(|c| c.rebuild || c.clear)
            {
                return Err("索引配置已更新".into());
            }
        }
        if self.db.is_autocommit() {
            self.db.execute_batch("BEGIN")?;
        }
        self.db
            .prepare_cached("INSERT OR IGNORE INTO seen(path) VALUES(?)")?
            .execute([path])?;
        let same = self.db
            .prepare_cached("SELECT 1 FROM catalog WHERE source=? AND path=? AND stamp=? AND bytes=? AND title=? AND ocr>=?")?
            .exists(params![source, path, stamp, bytes, title, self.preferences.ocr])?;
        Ok(!same)
    }

    fn flush(&mut self) -> DbResult<()> {
        if !self.db.is_autocommit() {
            self.db.execute_batch("COMMIT")?;
        }
        self.state.worker.lock().unwrap().status.done += self.pending;
        self.pending = 0;
        Ok(())
    }

    fn save(
        &mut self,
        item: CatalogItem<'_>,
        media: media::Media,
        signature: &[u8],
    ) -> DbResult<()> {
        let CatalogItem {
            source,
            path,
            title,
            stamp,
            bytes,
        } = item;
        let initials = self.letters.get(title);
        self.db
            .prepare_cached("INSERT OR REPLACE INTO catalog(source,path,title,initials,stamp,bytes,files,signature,ocr) VALUES(?,?,?,?,?,?,?,?,?)")?
            .execute(params![source, path, title, initials, stamp, bytes, media.files, signature, self.preferences.ocr])?;
        media.save(self.db, source, path, self.preferences.ocr)?;
        Ok(())
    }

    fn file(&mut self, source: &str, path: &str, full: &Path) -> DbResult<()> {
        let title = full
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let Ok(file) = folders::open_file(full) else {
            self.db.execute(
                "DELETE FROM catalog WHERE source=? AND path=?",
                [source, path],
            )?;
            return Ok(());
        };
        let metadata = file.metadata()?;
        let stamp = metadata
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as i64;
        let bytes = metadata.len() as i64;
        let item = CatalogItem {
            source,
            path,
            title,
            stamp,
            bytes,
        };
        if self.check(&item)? {
            let Ok(text) = read_file(full) else {
                self.db.execute(
                    "DELETE FROM catalog WHERE source=? AND path=?",
                    [source, path],
                )?;
                self.state.worker.lock().unwrap().status.failed += 1;
                return Ok(());
            };
            self.save(
                item,
                media::markdown(path, &text),
                &store::search::signature(&text),
            )?;
        }
        Ok(())
    }

    fn finish(&mut self, source: &str) -> DbResult<()> {
        self.flush()?;
        self.db.execute(
            "DELETE FROM catalog WHERE source=? AND path NOT IN (SELECT path FROM seen)",
            [source],
        )?;
        self.db.execute("DELETE FROM seen", [])?;
        Ok(())
    }

    fn folder(&mut self, app: &AppHandle, root: &Folder, paths: &[String]) -> DbResult<()> {
        let mut full = paths.is_empty();
        for path in paths {
            let file = app.state::<Folders>().resolve(&root.id, path)?;
            if folders::is_markdown(&file) {
                self.file(&root.id, path, &file)?;
            } else {
                self.db.execute(
                    "UPDATE picture SET digest=NULL WHERE source=? AND asset=?",
                    [&root.id, path],
                )?;
                if file.is_dir() || !file.exists() {
                    full = true
                }
            }
        }
        if full {
            walk(&root.path, |path, file| {
                self.file(&root.id, path, file).map_err(|e| e.to_string())
            })?;
            self.finish(&root.id)?;
        }
        Ok(())
    }

    fn documents(&mut self, id: Option<i64>) -> DbResult<()> {
        let attachments = self.books.table_exists(None, "attachment")?;
        let mut query = self.books.prepare(if id.is_some() {
            "SELECT id,title,updated_at FROM document WHERE deleted_at IS NULL AND id=?"
        } else {
            "SELECT id,title,updated_at FROM document WHERE deleted_at IS NULL ORDER BY id"
        })?;
        let mut rows = query.query(rusqlite::params_from_iter(id))?;
        while let Some(row) = rows.next()? {
            let key = row.get::<_, i64>(0)?.to_string();
            let title = row.get_ref(1)?.as_str()?;
            let stamp = row.get(2)?;
            let item = CatalogItem {
                source: "",
                path: &key,
                title,
                stamp,
                bytes: 0,
            };
            if !self.check(&item)? && id.is_none() {
                continue;
            }
            let media = if self.preferences.ocr || attachments {
                let mut stmt = self
                    .books
                    .prepare_cached("SELECT content_lake FROM document_body WHERE document_id=?")?;
                let mut body = stmt.query([&key])?;
                match body.next()? {
                    Some(row) => media::lake(self.books, row.get_ref(0)?.as_str()?)?,
                    None => media::Media::default(),
                }
            } else {
                media::Media::default()
            };
            self.save(item, media, &[])?;
        }
        if let Some(id) = id {
            self.db.execute(
                "DELETE FROM catalog WHERE source='' AND path=? AND NOT EXISTS(SELECT 1 FROM seen)",
                [id.to_string()],
            )?;
        } else {
            self.finish("")?
        }
        Ok(())
    }

    fn apply(&mut self, app: &AppHandle, change: Change) -> DbResult<()> {
        if change.clear || change.rebuild {
            self.db
                .execute_batch("DELETE FROM catalog; DELETE FROM recognized; VACUUM")?;
            if change.clear {
                return Ok(());
            }
        }
        let roots = folders::list_folders(app.state())?;
        if change.roots {
            let ids: Vec<_> = roots.iter().map(|r| &r.id).collect();
            self.db.execute("DELETE FROM catalog WHERE source<>'' AND (NOT ? OR source NOT IN (SELECT value FROM json_each(?)))",
                params![self.preferences.folders,serde_json::to_string(&ids)?])?;
            if !self.preferences.ocr {
                self.db.execute_batch("DELETE FROM picture; DELETE FROM recognized; UPDATE catalog SET ocr=0 WHERE ocr<>0")?;
            }
        }
        if self.preferences.folders && (change.roots || change.folder_id.is_some()) {
            for root in roots {
                if change.roots || Some(&root.id) == change.folder_id.as_ref() {
                    self.db.execute("DELETE FROM seen", [])?;
                    if let Err(error) = self.folder(app, &root, &change.paths) {
                        self.flush()?;
                        self.state.worker.lock().unwrap().status.error = Some(error.to_string());
                    }
                }
            }
        }
        if change.folder_id.is_none() {
            self.db.execute("DELETE FROM seen", [])?;
            self.documents(change.id)?;
        }
        self.flush()?;
        if change.roots {
            self.db.execute("DELETE FROM recognized WHERE NOT EXISTS(SELECT 1 FROM picture WHERE picture.digest=recognized.digest) AND NOT EXISTS(SELECT 1 FROM picture WHERE digest IS NULL)",[])?;
        }
        Ok(())
    }
}

fn count(db: &Connection, state: &Discovery) -> DbResult<()> {
    let indexed = db.query_row("SELECT count(*) FROM catalog WHERE source<>''", [], |r| {
        r.get(0)
    })?;
    let recognized = db.query_row("SELECT count(*) FROM recognized", [], |r| r.get(0))?;
    let pending = db.query_row(
        "SELECT count(*) FROM picture WHERE digest IS NULL",
        [],
        |r| r.get(0),
    )?;
    let mut worker = state.worker.lock().unwrap();
    let status = &mut worker.status;
    status.indexed = indexed;
    status.recognized = recognized;
    status.pending = pending;
    status.bytes = fs::metadata(&state.path).map_or(0, |m| m.len());
    Ok(())
}

fn subscribe(app: &AppHandle, state: &Discovery) -> DbResult<()> {
    let active = state.active.lock().unwrap().clone();
    let enabled = state.preferences().folders;
    let roots = folders::list_folders(app.state())?;
    let mut watchers = state.watchers.lock().unwrap();
    watchers.retain(|id, _| enabled && id != &active && roots.iter().any(|r| &r.id == id));
    if enabled {
        for root in roots {
            if root.id == active || watchers.contains_key(&root.id) {
                continue;
            }
            if folders::directory::verify(&root.path).is_err() {
                continue;
            }
            let handle = app.clone();
            let id = root.id.clone();
            let result = folders::watch::subscribe(&root.path, move |paths| {
                let _ = handle.emit(
                    "qimo-index-change",
                    serde_json::json!({"folderId":id,"paths":paths}),
                );
                let _ = search_changed(
                    handle.clone(),
                    Change {
                        folder_id: Some(id.clone()),
                        paths,
                        ..Change::default()
                    },
                );
            });
            match result {
                Ok(watcher) => {
                    watchers.insert(root.id, watcher);
                }
                Err(error) => state.worker.lock().unwrap().status.error = Some(error),
            }
        }
    }
    Ok(())
}

fn update(app: &AppHandle, state: &Discovery, change: Change) -> DbResult<()> {
    if let Some(active) = &change.watch {
        *state.active.lock().unwrap() = active.clone();
        subscribe(app, state)?;
        if !change.roots {
            if state.preferences().ocr && state.path.exists() {
                let db = open(&state.path)?;
                media::drain(app, state, &db)?;
                count(&db, state)?;
            }
            return Ok(());
        }
    } else if change.roots {
        subscribe(app, state)?
    }
    let books = store::open_reader(app.state::<Database>().path())?;
    let db = open(&state.path)?;
    db.execute_batch(
        "CREATE TEMP TABLE seen(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT NOT NULL UNIQUE)",
    )?;
    let mut writer = Writer {
        db: &db,
        books: &books,
        state,
        letters: Initials::default(),
        pending: 0,
        preferences: state.preferences(),
    };
    let books_only = change.id.is_some();
    writer.apply(app, change)?;
    if !books_only || writer.preferences.ocr {
        count(&db, state)?;
    }
    if writer.preferences.ocr && !writer.preferences.paused {
        media::drain(app, state, &db)?;
        if !db
            .prepare_cached("SELECT 1 FROM picture WHERE digest IS NULL")?
            .exists([])?
        {
            db.execute("DELETE FROM recognized WHERE NOT EXISTS(SELECT 1 FROM picture WHERE picture.digest=recognized.digest)",[])?;
        }
        count(&db, state)?;
    }
    Ok(())
}

pub(super) fn run(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    // SAFETY: only the current short-lived worker's QoS is changed.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
    }
    let state = app.state::<Discovery>();
    loop {
        let change = {
            let mut worker = state.worker.lock().unwrap();
            let Some(change) = worker.changes.pop_front() else {
                worker.status.running = false;
                return;
            };
            change
        };
        if let Err(e) = update(app, &state, change) {
            state.worker.lock().unwrap().status.error = Some(e.to_string())
        }
    }
}

#[cfg(test)]
mod tests;
