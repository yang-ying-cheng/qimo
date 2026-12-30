use super::search;
use rusqlite::{Connection, OpenFlags};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, RwLock,
    },
    time::Duration,
};

pub type DbResult<T> = Result<T, Box<dyn std::error::Error>>;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const WITH_ATTACHMENTS: i64 = 3;
const WITH_BOOK_ICONS: i64 = 4;
const WITH_DRAFTS: i64 = 5;
const APP_ID: i64 = 0x51494d4f;
const SCHEMA: &str = include_str!("../schema.sql");
const V1_SCHEMA: &str = include_str!("v1.sql");

#[derive(Clone)]
pub struct Database(Arc<Pool>);

struct Pool {
    path: PathBuf,
    // Restore and bulk import also invalidate the in-memory search filter.
    access: RwLock<()>,
    writer: Mutex<Connection>,
    readers: [Mutex<Connection>; 2],
    next_reader: AtomicUsize,
    search_request: AtomicUsize,
    search_cache: search::Cache,
}

enum Access {
    Read,
    Write,
    Exclusive,
}

impl Database {
    pub fn open(path: &Path) -> DbResult<Self> {
        let mut writer = Connection::open(path)?;
        initialize(&mut writer)?;
        writer.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;

        Ok(Self(Arc::new(Pool {
            path: path.to_owned(),
            access: RwLock::new(()),
            readers: [
                Mutex::new(open_reader(path)?),
                Mutex::new(open_reader(path)?),
            ],
            writer: Mutex::new(writer),
            next_reader: AtomicUsize::new(0),
            search_request: AtomicUsize::new(0),
            search_cache: search::Cache::default(),
        })))
    }

    /// The updater needs an idle writer, never a connection or a copy of the library.
    pub(crate) fn while_writes_paused(
        &self,
        install: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let _guard = self
            .0
            .writer
            .try_lock()
            .map_err(|_| "资料库正在写入，请稍后重试")?;
        install()
    }

    async fn execute<T: Send + 'static>(
        &self,
        access: Access,
        work: impl FnOnce(&mut Connection) -> DbResult<T> + Send + 'static,
    ) -> Result<T, String> {
        let db = self.clone();
        tauri::async_runtime::spawn_blocking(move || {
            db.execute_blocking(access, work).map_err(|e| e.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    fn execute_blocking<T>(
        &self,
        access: Access,
        work: impl FnOnce(&mut Connection) -> DbResult<T>,
    ) -> DbResult<T> {
        let pool = &self.0;
        let error = |_| "无法访问本地数据库";
        if let Access::Exclusive = access {
            pool.search_request.fetch_add(1, Ordering::Relaxed);
            let _guard = pool.access.write().map_err(|_| "数据库正在恢复")?;
            let mut db = pool.writer.lock().map_err(error)?;
            pool.search_cache.clear();
            return work(&mut db);
        }
        let _guard = pool.access.read().map_err(|_| "数据库正在恢复")?;
        let mut conn = if let Access::Read = access {
            let i = pool.next_reader.fetch_add(1, Ordering::Relaxed) % pool.readers.len();
            pool.readers[i]
                .try_lock()
                .or_else(|_| pool.readers[1 - i].try_lock())
                .or_else(|_| pool.readers[i].lock())
                .map_err(error)?
        } else {
            pool.writer.lock().map_err(error)?
        };
        work(&mut conn)
    }

    /// For image decoders that already run in a blocking worker.
    pub fn read_blocking<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T>,
    ) -> DbResult<T> {
        self.execute_blocking(Access::Read, work)
    }

    /// For a blocking upload borrowing bytes from the current IPC request.
    pub fn write_blocking<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T>,
    ) -> DbResult<T> {
        self.execute_blocking(Access::Write, work)
    }

    pub(super) fn begin_search(&self) -> impl Fn() -> bool + Send + 'static {
        let pool = self.0.clone();
        let current = pool
            .search_request
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        move || pool.search_request.load(Ordering::Relaxed) != current
    }

    pub(super) async fn search(
        &self,
        query: String,
        offset: usize,
    ) -> Result<Vec<super::Entry>, String> {
        let cancelled = self.begin_search();
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        let pool = self.0.clone();
        let hits = self
            .read(move |conn| {
                search::cached_page(conn, &query, offset, cancelled, &pool.search_cache)
            })
            .await?;
        self.schedule_search_cache();
        Ok(hits)
    }

    pub(crate) fn search_ids(&self, conn: &Connection, term: &str) -> DbResult<search::Candidates> {
        self.0
            .search_cache
            .candidates(conn, &search::query_tokens(term))
    }

    pub(crate) fn schedule_search_cache(&self) {
        if self.0.search_cache.needs_build() {
            // Do not delay the first response. Until ready (or if the budget
            // is exceeded), queries use the persistent SQLite signatures.
            let db = self.clone();
            tauri::async_runtime::spawn_blocking(move || {
                db.warm_search().map_err(|e| e.to_string())
            });
        }
    }

    // Do not pin a reader needed by the editor or an image request during a scan.
    pub(crate) fn warm_search(&self) -> DbResult<()> {
        let _guard = self.0.access.read().map_err(|_| "数据库正在恢复")?;
        let conn = open_reader(&self.0.path)?;
        self.0.search_cache.warm(&conn)
    }

    pub(super) async fn edit_document<T: Copy + Send + Into<Option<i64>> + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T> + Send + 'static,
    ) -> Result<T, String> {
        let pool = self.0.clone();
        self.run(move |conn| pool.search_cache.edit(|| work(conn)))
            .await
    }

    pub async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T> + Send + 'static,
    ) -> Result<T, String> {
        self.execute(Access::Write, work).await
    }

    pub async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T> + Send + 'static,
    ) -> Result<T, String> {
        self.execute(Access::Read, work).await
    }

    pub async fn restore<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T> + Send + 'static,
    ) -> Result<T, String> {
        self.execute(Access::Exclusive, work).await
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }

    pub(crate) fn import_connection(path: &Path) -> DbResult<Connection> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        configure(&conn)?;
        if version(&conn)? < 2 {
            return Err("请先使用栖墨打开目标资料库".into());
        }
        conn.execute_batch("PRAGMA synchronous = FULL;")?;
        Ok(conn)
    }

    pub(crate) fn import_blocking<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> DbResult<T>,
    ) -> DbResult<T> {
        self.execute_blocking(Access::Exclusive, |conn| {
            let result = work(conn);
            // Reclaim the bulk transaction's WAL, including after rollback.
            // A reader in another process must never delay a successful import.
            if conn.busy_timeout(Duration::ZERO).is_ok() {
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
                let _ = conn.busy_timeout(BUSY_TIMEOUT);
            }
            let _ = conn.release_memory();
            result
        })
    }
}

pub(crate) fn open_reader(path: &Path) -> DbResult<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    configure(&conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> DbResult<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = ON;")?;
    Ok(())
}

fn definitions(conn: &Connection) -> DbResult<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'
         ORDER BY type, name",
    )?;
    let objects = stmt.query_map([], |row| row.get(0))?;
    Ok(objects.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn version(conn: &Connection) -> DbResult<i64> {
    let app_id: i64 = conn.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let schema = definitions(conn)?;
    if app_id == 0 && version == 0 && schema.is_empty() {
        return Ok(0);
    }
    if app_id != APP_ID {
        return Err("此文件不是栖墨资料库".into());
    }
    let expected = match version {
        1 => V1_SCHEMA,
        2 | WITH_ATTACHMENTS | WITH_BOOK_ICONS | WITH_DRAFTS => SCHEMA,
        _ => return Err("资料库版本不受支持，请使用兼容版本打开".into()),
    };
    let reference = Connection::open_in_memory()?;
    reference.execute_batch(expected)?;
    if version >= WITH_ATTACHMENTS {
        reference.execute_batch(crate::attachments::SCHEMA)?;
    }
    if version >= WITH_BOOK_ICONS {
        reference.execute_batch(super::book_icon::SCHEMA)?;
    }
    if version >= WITH_DRAFTS {
        reference.execute_batch(super::publication::SCHEMA)?;
    }
    if schema != definitions(&reference)? {
        return Err("资料库表结构与版本不匹配".into());
    }
    Ok(version)
}

// Move only the small tables. The existing image BLOB table is not copied during upgrade.
fn migrate_v1(conn: &mut Connection) -> DbResult<()> {
    let tx = conn.transaction()?;
    tx.execute_batch(
        "DROP INDEX document_tree;
         DROP INDEX document_trash;
         ALTER TABLE knowledge_base RENAME TO old_book;
         ALTER TABLE document RENAME TO old_document;",
    )?;
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(
        "INSERT INTO knowledge_base (id, name, sort_order)
             SELECT id, name, id FROM old_book;
         INSERT INTO document (id, base_id, parent_id, title, sort_order, updated_at,
             last_opened_at, deleted_at, trash_root_id, trash_parent_id)
             SELECT id, base_id, parent_id, title, sort_order*1024, updated_at,
                 last_opened_at, deleted_at, trash_root_id,
                 CASE WHEN id=trash_root_id THEN parent_id END
             FROM old_document;
         INSERT INTO document_body (document_id, content_lake, plain_text)
             SELECT id, content_lake, plain_text FROM old_document;
         UPDATE sqlite_sequence SET seq = MAX(seq, (
             SELECT seq FROM sqlite_sequence WHERE name='old_document'))
             WHERE name='document' AND EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='old_document');
         UPDATE sqlite_sequence SET seq = MAX(seq, (
             SELECT seq FROM sqlite_sequence WHERE name='old_book'))
             WHERE name='knowledge_base' AND EXISTS (SELECT 1 FROM sqlite_sequence WHERE name='old_book');
         DROP TABLE old_document;
         DROP TABLE old_book;",
    )?;
    super::tree::validate_tree(&tx)?;
    if tx.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err("旧版文档存在无效关联，已取消升级".into());
    }
    search::rebuild(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn initialize(conn: &mut Connection) -> DbResult<()> {
    configure(conn)?;
    match version(conn)? {
        0 => {
            let tx = conn.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.commit()?;
        }
        1 => {
            // Avoid firing the legacy self-referencing ON DELETE action while rebuilding the tree.
            conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
            let result = migrate_v1(conn);
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            result.map_err(|err| format!("无法升级旧版资料库，已取消更改（{err}）"))?;
        }
        _ => {}
    }
    Ok(())
}
