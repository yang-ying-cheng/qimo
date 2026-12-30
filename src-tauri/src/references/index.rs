use super::*;
use rusqlite::params;
use std::{io::Read, sync::Mutex, time::Duration};

#[derive(Default)]
struct Worker {
    active: bool,
    dirty: bool,
    pending: std::collections::HashSet<NoteRef>,
    ready: bool,
    error: Option<String>,
}

fn connect(app: &AppHandle) -> DbResult<Connection> {
    let db = app.state::<Database>();
    let conn = Connection::open(db.path().with_file_name("references.sqlite"))?;
    initialize(conn)
}

fn initialize(conn: Connection) -> DbResult<Connection> {
    conn.busy_timeout(Duration::from_secs(8))?;
    conn.execute_batch(
        "PRAGMA cache_size=-1024; PRAGMA temp_store=FILE;
        PRAGMA temp.cache_size=-512; PRAGMA trusted_schema=OFF",
    )?;
    if conn.table_exists(None, "redirect")? {
        conn.execute_batch("PRAGMA synchronous=NORMAL")?;
        return Ok(conn);
    }
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;

        CREATE TABLE IF NOT EXISTS node(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            key TEXT UNIQUE NOT NULL, title TEXT NOT NULL, stamp TEXT NOT NULL, draft INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS node_title ON node(title,key);
        CREATE TABLE IF NOT EXISTS edge(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            source TEXT NOT NULL, target TEXT NOT NULL, href TEXT NOT NULL, label TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS from_node ON edge(source);
        CREATE INDEX IF NOT EXISTS to_node ON edge(target);
        CREATE TABLE IF NOT EXISTS redirect(
            id INTEGER PRIMARY KEY AUTOINCREMENT, old TEXT UNIQUE NOT NULL, next TEXT NOT NULL
        );")?;
    Ok(conn)
}

// Stable aliases keep links from other roots working without silently editing
// unrelated documents. New files at the old path take precedence on disk.
fn redirect(conn: &Connection, target: &NoteRef) -> DbResult<NoteRef> {
    let mut current = target.clone();
    let mut stmt = conn.prepare_cached("SELECT next FROM redirect WHERE old=?")?;
    for _ in 0..32 {
        let NoteRef::File { folder_id, path } = &current else {
            break;
        };
        let mut found = None;
        for prefix in Path::new(path).ancestors() {
            let Some(part) = prefix.to_str() else { break };
            let old = format!("f:{folder_id}/{part}");
            let next: Option<String> = stmt.query_row([old], |r| r.get(0)).optional()?;
            if let Some(next) = next {
                found = note(&format!("{next}{}", &path[part.len()..]));
                break;
            }
        }
        let Some(next) = found else { break };
        if next == current || &next == target {
            break;
        }
        current = next;
    }
    Ok(current)
}

pub(crate) fn track_moves(
    app: &AppHandle,
    folder_id: &str,
    moves: &HashMap<String, String>,
) -> Result<(), String> {
    fn run(app: &AppHandle, folder_id: &str, moves: &HashMap<String, String>) -> DbResult<()> {
        let mut conn = connect(app)?;
        let tx = conn.transaction()?;
        for (old, next) in moves {
            let old = format!("f:{folder_id}/{old}");
            let next = format!("f:{folder_id}/{next}");
            tx.execute("DELETE FROM redirect WHERE old=?", [&next])?;
            tx.execute("INSERT INTO redirect(old,next) VALUES(?,?) ON CONFLICT(old) DO UPDATE SET next=excluded.next",params![old,next])?;
        }
        tx.commit()?;
        changed(app, None)
    }
    run(app, folder_id, moves).map_err(|e| e.to_string())
}

fn exists(conn: &Connection, k: &str) -> DbResult<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM node WHERE key=?")?
        .exists([k])?)
}

fn resolve(conn: &Connection, source: &NoteRef, href: &str) -> DbResult<Option<NoteRef>> {
    let Some(dest) = target(source, href, false) else {
        return Ok(None);
    };
    let NoteRef::File { folder_id, path } = &dest else {
        return Ok(Some(dest));
    };
    if exists(conn, &key(&dest))? {
        return Ok(Some(dest));
    }
    let next = redirect(conn, &dest)?;
    if next != dest {
        return Ok(Some(next));
    }
    if let Some(raw) = href.strip_prefix(WIKI) {
        if !raw.split('#').next().unwrap_or_default().contains('/') {
            let low = format!("f:{folder_id}/");
            let high = format!("f:{folder_id}0");
            let mut stmt = conn
                .prepare_cached("SELECT key FROM node WHERE title=? AND key>? AND key<? LIMIT 2")?;
            let keys = stmt
                .query_map(params![title(path), low, high], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            if keys.len() == 1 {
                return Ok(note(&keys[0]));
            }
        }
    }
    Ok(Some(dest))
}

fn update(
    conn: &Connection,
    source: &NoteRef,
    title: &str,
    stamp: &str,
    draft: bool,
    text: &str,
) -> DbResult<()> {
    let src = key(source);
    conn.prepare_cached("INSERT INTO node(key,title,stamp,draft) VALUES(?,?,?,?)
        ON CONFLICT(key) DO UPDATE SET title=excluded.title,stamp=excluded.stamp,draft=excluded.draft")?
        .execute(params![src,title,stamp,draft])?;
    conn.prepare_cached("DELETE FROM edge WHERE source=?")?
        .execute([&src])?;
    let md = matches!(source, NoteRef::File { .. });
    if !text.contains(if md { "[" } else { "<a " }) && !text.contains("href=") {
        return Ok(());
    }
    let mut stmt =
        conn.prepare_cached("INSERT INTO edge(source,target,href,label) VALUES(?,?,?,?)")?;
    for link in parse(text, md).0 {
        if link.image || link.href.len() > 8192 {
            continue;
        }
        let Some(dest) = resolve(conn, source, &link.href)? else {
            continue;
        };
        let label = link.label.chars().take(160).collect::<String>();
        stmt.execute(params![src, key(&dest), link.href, label])?;
    }
    Ok(())
}

fn document_headers(db: &Connection) -> DbResult<&'static str> {
    if publication::installed(db)? {
        Ok(
            "SELECT d.id,d.title,d.updated_at,t.id IS NOT NULL FROM document d
            LEFT JOIN document_draft t ON t.document_id=d.id",
        )
    } else {
        Ok("SELECT d.id,d.title,d.updated_at,0 FROM document d")
    }
}

fn refresh_document(
    conn: &Connection,
    db: &Connection,
    row: &rusqlite::Row<'_>,
    force: bool,
) -> DbResult<()> {
    let id = row.get(0)?;
    let source = NoteRef::Document { id };
    let src = key(&source);
    let title = row.get_ref(1)?.as_str()?;
    let time: i64 = row.get(2)?;
    let draft: bool = row.get(3)?;
    let stamp = time.to_string();
    if !force
        && !draft
        && conn
            .prepare_cached("SELECT 1 FROM node WHERE key=? AND stamp=? AND draft=0 AND title=?")?
            .exists(params![src, stamp, title])?
    {
        return Ok(());
    }
    let sql = if draft {
        "SELECT title,content_lake FROM document_draft WHERE document_id=?"
    } else {
        "SELECT '',content_lake FROM document_body WHERE document_id=?"
    };
    let mut stmt = db.prepare_cached(sql)?;
    let mut rows = stmt.query([id])?;
    if let Some(row) = rows.next()? {
        update(
            conn,
            &source,
            if draft {
                row.get_ref(0)?.as_str()?
            } else {
                title
            },
            &stamp,
            draft,
            row.get_ref(1)?.as_str()?,
        )?
    }
    Ok(())
}

fn remove(conn: &Connection, src: &str) -> DbResult<()> {
    conn.prepare_cached("DELETE FROM edge WHERE source=?")?
        .execute([src])?;
    conn.prepare_cached("DELETE FROM node WHERE key=?")?
        .execute([src])?;
    Ok(())
}

fn refresh_file(
    conn: &Connection,
    folder_id: &str,
    path: &str,
    file: &Path,
    force: bool,
) -> DbResult<()> {
    let source = NoteRef::File {
        folder_id: folder_id.into(),
        path: path.into(),
    };
    let src = key(&source);
    if !folders::is_markdown(file) {
        return Ok(());
    }
    let Ok(meta) = file.symlink_metadata() else {
        return remove(conn, &src);
    };
    if !meta.is_file() {
        return remove(conn, &src);
    }
    let stamp = format!("{}:{:?}", meta.len(), meta.modified()?);
    if !force
        && conn
            .prepare_cached("SELECT 1 FROM node WHERE key=? AND stamp=?")?
            .exists(params![src, stamp])?
    {
        return Ok(());
    }
    let mut text = String::new();
    if folders::open_file(file)
        .and_then(|mut f| f.read_to_string(&mut text))
        .is_err()
    {
        return remove(conn, &src);
    }
    update(conn, &source, &title(path), &stamp, false, &text)
}

fn scan(app: &AppHandle) -> DbResult<()> {
    let conn = connect(app)?;
    let db = app.state::<Database>();
    let roots = folders::list_folders(app.state::<Folders>())?;
    scan_sources(&conn, &db, roots)
}

fn scan_sources(conn: &Connection, db: &Database, roots: Vec<folders::Folder>) -> DbResult<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS seen(id INTEGER PRIMARY KEY AUTOINCREMENT, key TEXT UNIQUE);
        DELETE FROM seen;
        BEGIN IMMEDIATE",
    )?;
    let mut count = 0;
    let mut seen = |src: String| -> DbResult<()> {
        conn.prepare_cached("INSERT OR IGNORE INTO seen(key) VALUES(?)")?
            .execute([src])?;
        count += 1;
        if count % 256 == 0 {
            conn.execute_batch("COMMIT; BEGIN IMMEDIATE")?
        }
        Ok(())
    };
    let mut last = 0;
    loop {
        let end = db.read_blocking(|reader| {
            let sql = format!(
                "{} WHERE d.id>? AND d.deleted_at IS NULL ORDER BY d.id LIMIT 256",
                document_headers(reader)?
            );
            let mut stmt = reader.prepare_cached(&sql)?;
            let mut rows = stmt.query([last])?;
            let mut end = last;
            while let Some(row) = rows.next()? {
                end = row.get(0)?;
                refresh_document(conn, reader, row, false)?;
                seen(format!("d:{end}"))?;
            }
            Ok(end)
        })?;
        if end == last {
            break;
        }
        last = end;
    }
    for folder in roots {
        if !folder.path.is_dir() {
            continue;
        }
        crate::discovery::walk(&folder.path, |path, file| {
            refresh_file(conn, &folder.id, path, file, false)
                .and_then(|_| seen(format!("f:{}/{path}", folder.id)))
                .map_err(|e| e.to_string())
        })?;
    }
    conn.execute_batch(
        "DELETE FROM edge WHERE source NOT IN (SELECT key FROM seen);
        DELETE FROM node WHERE key NOT IN (SELECT key FROM seen); COMMIT",
    )?;
    // Resolve bare wiki titles after the last directory has been enumerated.
    let mut pending = conn.prepare(
        "SELECT id,source,href FROM edge WHERE href LIKE 'qimo://wiki/%' OR
        (target LIKE 'f:%' AND EXISTS(SELECT 1 FROM redirect))",
    )?;
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let mut rows = pending.query([])?;
    while let Some(row) = rows.next()? {
        let Some(source) = note(row.get_ref(1)?.as_str()?) else {
            continue;
        };
        if let Some(to) = resolve(conn, &source, row.get_ref(2)?.as_str()?)? {
            conn.prepare_cached("UPDATE edge SET target=?1 WHERE id=?2 AND target!=?1")?
                .execute(params![key(&to), row.get::<_, i64>(0)?])?;
        }
    }
    conn.execute_batch("COMMIT")?;
    Ok(())
}

fn start(app: &AppHandle, refresh: bool) {
    if app.try_state::<Mutex<Worker>>().is_none() {
        app.manage(Mutex::new(Worker::default()));
    }
    let state = app.state::<Mutex<Worker>>();
    let mut worker = state.lock().unwrap();
    if worker.active {
        worker.dirty |= refresh;
        return;
    }
    if worker.ready && !refresh {
        return;
    }
    worker.active = true;
    worker.error = None;
    let app = app.clone();
    spawn_blocking(move || {
        let state = app.state::<Mutex<Worker>>();
        let mut pending = std::collections::HashSet::new();
        loop {
            let result = if pending.is_empty() {
                scan(&app)
            } else {
                pending
                    .drain()
                    .try_for_each(|source| refresh_one(&app, source))
            };
            let mut worker = state.lock().unwrap();
            worker.ready = true;
            if let Err(reason) = result {
                worker.error = Some(reason.to_string())
            }
            if std::mem::take(&mut worker.dirty) {
                worker.pending.clear();
                continue;
            }
            if worker.pending.is_empty() {
                worker.active = false;
                break;
            }
            pending = std::mem::take(&mut worker.pending);
        }
    });
}

pub(super) fn changed(app: &AppHandle, source: Option<NoteRef>) -> DbResult<()> {
    let Some(state) = app.try_state::<Mutex<Worker>>() else {
        return Ok(());
    };
    let Some(source) = source else {
        start(app, true);
        return Ok(());
    };
    let mut worker = state.lock().unwrap();
    if worker.active {
        if worker.pending.len() < 256 {
            worker.pending.insert(source);
        } else {
            worker.dirty = true;
        }
        return Ok(());
    }
    drop(worker);
    refresh_one(app, source)
}

fn refresh_one(app: &AppHandle, source: NoteRef) -> DbResult<()> {
    let mut conn = connect(app)?;
    let tx = conn.transaction()?;
    match &source {
        NoteRef::Document { id } => app.state::<Database>().read_blocking(|db| {
            let sql = format!(
                "{} WHERE d.id=? AND d.deleted_at IS NULL",
                document_headers(db)?
            );
            let mut stmt = db.prepare_cached(&sql)?;
            let mut rows = stmt.query([id])?;
            if let Some(row) = rows.next()? {
                refresh_document(&tx, db, row, true)?
            } else {
                remove(&tx, &key(&source))?
            }
            Ok(())
        })?,
        NoteRef::File { folder_id, path } => {
            if let Ok(file) = app.state::<Folders>().resolve(folder_id, path) {
                refresh_file(&tx, folder_id, path, &file, true)?
            } else {
                remove(&tx, &key(&source))?
            }
        }
    }
    tx.commit()?;
    Ok(())
}

const PAGE_SIZE: usize = 8;

pub(super) fn list(
    app: &AppHandle,
    source: &NoteRef,
    incoming_page: usize,
    outgoing_page: usize,
) -> DbResult<Results> {
    start(app, false);
    let state = app.state::<Mutex<Worker>>();
    let (scanning, error) = {
        let w = state.lock().unwrap();
        (w.active, w.error.clone())
    };
    // Read metadata without loading note bodies, including large Markdown files.
    let (origin, updated_at) = match source {
        NoteRef::Document { id } => app.state::<Database>().read_blocking(|db| {
            Ok(db
                .query_row(
                    "SELECT b.name, d.updated_at FROM document d
                 JOIN knowledge_base b ON b.id=d.base_id
                 WHERE d.id=? AND d.deleted_at IS NULL",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .unwrap_or_default())
        })?,
        NoteRef::File { folder_id, path } => {
            let folders = app.state::<Folders>();
            let root = folders.root(folder_id)?;
            let origin = root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let modified = folders
                .resolve(folder_id, path)
                .ok()
                .and_then(|p| folders::open_file(&p).ok())
                .and_then(|file| file.metadata().ok())
                .and_then(|m| m.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|time| time.as_millis() as i64);
            (origin, modified)
        }
    };
    // Both directions and their counters must refer to one snapshot even if
    // another chunk of the background index commits while the modal is open.
    let mut conn = connect(app)?;
    let tx = conn.transaction()?;
    let incoming = entries(&tx, source, true, incoming_page)?;
    let outgoing = entries(&tx, source, false, outgoing_page)?;
    tx.commit()?;
    Ok(Results {
        incoming,
        outgoing,
        origin,
        updated_at,
        scanning,
        error,
    })
}

fn entries(
    conn: &Connection,
    source: &NoteRef,
    incoming: bool,
    requested_page: usize,
) -> DbResult<Page> {
    // Resolve titles only after paging the indexed edges. Even the last page
    // of a heavily cited note should join only PAGE_SIZE rows to the node table.
    let (count, sql) = if incoming {
        (
            "SELECT count(*) FROM edge WHERE target=?",
            "SELECT n.key,n.title,e.label,e.href,n.draft
             FROM (SELECT id,source,label,href FROM edge WHERE target=? ORDER BY id LIMIT ? OFFSET ?) e
             JOIN node n ON n.key=e.source ORDER BY e.id",
        )
    } else {
        (
            "SELECT count(*) FROM edge WHERE source=?",
            "SELECT n.key,n.title,e.label,e.href,n.draft
             FROM (SELECT id,target,label,href FROM edge WHERE source=? ORDER BY id LIMIT ? OFFSET ?) e
             LEFT JOIN node n ON n.key=e.target ORDER BY e.id",
        )
    };
    let id = key(source);
    let total: usize = conn.query_row(count, [&id], |row| row.get(0))?;
    let pages = total.div_ceil(PAGE_SIZE);
    let page = requested_page.min(pages.saturating_sub(1));
    let mut stmt = conn.prepare(sql)?;
    let entries = stmt
        .query_map(params![id, PAGE_SIZE, page * PAGE_SIZE], |r| {
            Ok(Reference {
                target: r.get::<_, Option<String>>(0)?.as_deref().and_then(note),
                title: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                label: r.get(2)?,
                href: r.get(3)?,
                draft: r.get::<_, Option<bool>>(4)?.unwrap_or_default(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Page {
        entries,
        total,
        page,
        pages,
    })
}

pub(super) fn lookup(app: &AppHandle, source: &NoteRef, href: String) -> DbResult<Reference> {
    let mut dest = target(source, &href, false).ok_or("无法识别本地链接")?;
    let mut result = Reference {
        target: None,
        title: String::new(),
        href,
        label: String::new(),
        draft: false,
    };
    match &dest {
        NoteRef::Document { id } => {
            let title = app.state::<Database>().read_blocking(|db| {
                let mut title = db
                    .query_row(
                        "SELECT title FROM document WHERE id=? AND deleted_at IS NULL",
                        [id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?;
                if title.is_some() && publication::installed(db)? {
                    if let Some(t) = db
                        .query_row(
                            "SELECT title FROM document_draft WHERE document_id=?",
                            [id],
                            |r| r.get(0),
                        )
                        .optional()?
                    {
                        title = Some(t);
                        result.draft = true;
                    }
                }
                Ok(title)
            })?;
            let Some(title) = title else {
                return Ok(result);
            };
            result.title = title;
        }
        NoteRef::File { folder_id, path } => {
            let folders = app.state::<Folders>();
            let valid = |id: &str, path: &str| {
                folders
                    .resolve(id, path)
                    .is_ok_and(|p| folders::open_file(&p).is_ok())
            };
            if !valid(folder_id, path) {
                let conn = connect(app)?;
                let Some(next) = resolve(&conn, source, &result.href)? else {
                    return Ok(result);
                };
                let NoteRef::File { folder_id, path } = &next else {
                    return Ok(result);
                };
                if valid(folder_id, path) {
                    dest = next;
                } else if let Some(raw) = result.href.strip_prefix(WIKI) {
                    // A title-only WikiLink can be visited before the backlink
                    // index exists. Resolve at most one unambiguous file by name,
                    // without opening the contents of other Markdown files.
                    if raw.split('#').next().unwrap_or_default().contains('/') {
                        return Ok(result);
                    }
                    let basename = Path::new(path).file_name();
                    let mut found = None;
                    let root = folders.root(folder_id)?;
                    let scan = crate::discovery::walk(&root, |name, file| {
                        if file.file_name() == basename {
                            if found.is_some() {
                                return Err("同名文档".into());
                            }
                            found = Some(name.to_owned())
                        }
                        Ok(())
                    });
                    let Some(path) = found else { return Ok(result) };
                    if scan.is_err() || !valid(folder_id, &path) {
                        return Ok(result);
                    }
                    dest = NoteRef::File {
                        folder_id: folder_id.clone(),
                        path,
                    };
                } else {
                    let moved = redirect(&conn, &next)?;
                    let NoteRef::File { folder_id, path } = &moved else {
                        return Ok(result);
                    };
                    if !valid(folder_id, path) {
                        return Ok(result);
                    }
                    dest = moved;
                }
            }
            if let NoteRef::File { path, .. } = &dest {
                result.title = title(path)
            }
        }
    }
    result.target = Some(dest);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Scratch;
    use std::{fs, time::Instant};

    fn library(root: &Path, count: i64) -> DbResult<Database> {
        let db = Database::open(&root.join("library.sqlite"))?;
        db.write_blocking(|conn| {
            let tx=conn.transaction()?;
            tx.execute("INSERT INTO knowledge_base(name) VALUES('书')",[])?;
            tx.execute("WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?)
                INSERT INTO document(base_id,title) SELECT 1,'文档'||i FROM ids",[count])?;
            tx.execute(r#"INSERT INTO document_body(document_id,content_lake,plain_text)
                SELECT id,'<p><a href="https://qimo.invalid/files/dir/b.md">文件</a> <a href="https://qimo.invalid/documents/2">文档</a></p>','文件 文档' FROM document"#,[])?;
            tx.commit()?;
            Ok(())
        })?;
        Ok(db)
    }

    #[test]
    fn cross_source_index_refresh_and_removal() -> DbResult<()> {
        let scratch = Scratch::new("references")?;
        let root = scratch.0.canonicalize()?;
        let db = library(&root, 2)?;
        let conn = initialize(Connection::open_in_memory()?)?;
        let folder = folders::Folder {
            id: "dir".into(),
            name: "本地".into(),
            path: root.clone(),
        };
        fs::write(root.join("a.md"), "[[b|本地]] [文档](qimo://documents/2)")?;
        fs::write(root.join("b.md"), "内容")?;
        scan_sources(&conn, &db, vec![folder.clone()])?;
        let file = |name: &str| NoteRef::File {
            folder_id: "dir".into(),
            path: name.into(),
        };
        let incoming = |n: &NoteRef| entries(&conn, n, true, 0).map(|r| r.entries);
        assert_eq!(incoming(&file("b.md"))?.len(), 3);
        assert_eq!(incoming(&NoteRef::Document { id: 2 })?.len(), 3);
        fs::rename(root.join("b.md"), root.join("renamed.md"))?;
        conn.execute(
            "INSERT INTO redirect(old,next) VALUES('f:dir/b.md','f:dir/renamed.md')",
            [],
        )?;
        scan_sources(&conn, &db, vec![folder.clone()])?;
        assert_eq!(incoming(&file("renamed.md"))?.len(), 3);
        fs::remove_file(root.join("a.md"))?;
        db.write_blocking(|c| {
            publication::save_draft(c, 1, "草稿", "<p>解除引用</p>", "解除引用")?;
            Ok(())
        })?;
        scan_sources(&conn, &db, vec![folder])?;
        assert_eq!(incoming(&file("renamed.md"))?.len(), 1);
        assert_eq!(incoming(&NoteRef::Document { id: 2 })?.len(), 1);
        Ok(())
    }

    #[test]
    fn network_pages_count_links_in_both_directions_and_clamp_after_deletion() -> DbResult<()> {
        let conn = initialize(Connection::open_in_memory()?)?;
        let root = NoteRef::Document { id: 1 };
        for id in 1..=18 {
            update(
                &conn,
                &NoteRef::Document { id },
                "文档",
                "1",
                false,
                r#"<a href="https://qimo.invalid/documents/1">引用</a>"#,
            )?;
        }
        let page = entries(&conn, &root, true, 2)?;
        assert_eq!(
            (page.total, page.pages, page.page, page.entries.len()),
            (18, 3, 2, 2)
        );
        let outgoing = entries(&conn, &root, false, 0)?;
        assert_eq!((outgoing.total, outgoing.entries.len()), (1, 1));
        remove(&conn, "d:17")?;
        remove(&conn, "d:18")?;
        let last = entries(&conn, &root, true, usize::MAX)?;
        assert_eq!(
            (last.total, last.page, last.entries.len()),
            (16, 1, PAGE_SIZE)
        );
        Ok(())
    }

    #[test]
    #[ignore = "isolated 100k document benchmark"]
    fn measure_reference_index() -> DbResult<()> {
        let scratch = Scratch::new("reference-benchmark")?;
        let db = library(&scratch.0, 100_000)?;
        let conn = initialize(Connection::open(scratch.0.join("references.sqlite"))?)?;
        for phase in ["cold", "warm"] {
            let start = Instant::now();
            scan_sources(&conn, &db, vec![])?;
            let elapsed = start.elapsed();
            let last = entries(&conn, &NoteRef::Document { id: 2 }, true, usize::MAX)?;
            assert_eq!(last.page, 100_000 / PAGE_SIZE - 1);
            assert_eq!(last.entries.len(), PAGE_SIZE);
            let start = Instant::now();
            for _ in 0..100 {
                let result = entries(&conn, &NoteRef::Document { id: 2 }, true, 0)?;
                assert_eq!(result.total, 100_000);
                assert_eq!(result.entries.len(), PAGE_SIZE);
            }
            eprintln!(
                "{phase}: scan {elapsed:?}, page avg {:?}",
                start.elapsed() / 100
            );
        }
        Ok(())
    }
}
