//! Rebuildable image variants. Cache misses (including I/O errors) always fall
//! back to generating a display image from the primary SQLite library.
use super::{codec::Dimensions, Details, Image, Rendition};
use crate::disk::available_bytes;
use hashlink::LinkedHashMap;
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
const DISK_LIMIT: i64 = 10 * 1024 * 1024 * 1024;

// A restored library may reuse an image ID. Only identical source bytes may
// reuse the same cached result.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub digest: [u8; 32],
    pub rendition: Rendition,
}

#[derive(Default)]
struct Memory {
    items: LinkedHashMap<Key, Arc<Image>>,
    size: usize,
    metadata: LinkedHashMap<[u8; 32], Details>,
}

impl Memory {
    fn get(&mut self, key: Key) -> Option<Arc<Image>> {
        if let Some(image) = self.items.to_back(&key) {
            return Some(image.clone());
        }

        // Small, natively displayable images can serve several profiles byte
        // for byte. A narrower profile or a tile still needs its own render.
        if !matches!(key.rendition, Rendition::Inline(_) | Rendition::Preview) {
            return None;
        }
        let details = self.metadata.to_back(&key.digest)?;
        let size = Dimensions {
            width: details.width,
            height: details.height,
        };
        if !size.fits(key.rendition) {
            return None;
        }
        self.items
            .to_back(&Key {
                rendition: Rendition::Original,
                ..key
            })
            .cloned()
    }

    fn insert(&mut self, key: Key, image: Arc<Image>, limit: usize) {
        let size = image.data.len();
        if size > limit {
            return;
        }
        if let Some(previous) = self.items.insert(key, image) {
            self.size -= previous.data.len();
        }
        self.size += size;
        while self.size > limit || self.items.len() > 4096 {
            if let Some((_, removed)) = self.items.pop_front() {
                self.size -= removed.data.len();
            }
        }
    }
}

struct Disk {
    conn: Connection,
    max_pages: i64,
    page_size: i64,
}

impl Disk {
    fn purge(&mut self, removed: &HashSet<[u8; 32]>) -> rusqlite::Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut delete = tx.prepare("DELETE FROM preview WHERE digest=?")?;
            for digest in removed {
                delete.execute([digest])?;
            }
        }
        tx.commit()
    }

    fn open(path: &Path) -> Option<Self> {
        let available = available_bytes(path.parent()?)?;
        // Reserve headroom for real edits. Expensive generated previews are
        // optional and should not prevent a library from opening.
        let limit = (available / 5).min(DISK_LIMIT);
        if limit < 128 * 1024 * 1024 {
            return None;
        }
        Self::new(Connection::open(path).ok()?, limit).ok()
    }

    fn new(conn: Connection, limit: i64) -> rusqlite::Result<Self> {
        conn.busy_timeout(Duration::from_millis(200))?;
        conn.execute_batch(
            "PRAGMA trusted_schema = OFF;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS preview (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 digest BLOB NOT NULL,
                 variant INTEGER NOT NULL,
                 mime TEXT NOT NULL,
                 width INTEGER NOT NULL,
                 height INTEGER NOT NULL,
                 tile_height INTEGER,
                 touched INTEGER NOT NULL DEFAULT (unixepoch())
             );
             CREATE UNIQUE INDEX IF NOT EXISTS preview_variant ON preview(digest, variant);
             CREATE INDEX IF NOT EXISTS preview_age ON preview(touched, id);
             -- Refreshing recency must not rewrite multi-megabyte payloads.
             CREATE TABLE IF NOT EXISTS preview_body (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 preview_id INTEGER NOT NULL UNIQUE REFERENCES preview(id) ON DELETE CASCADE,
                 data BLOB NOT NULL
             );",
        )?;
        let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
        let max_pages = limit / page_size;
        conn.pragma_update_and_check(None, "max_page_count", max_pages, |_| Ok(()))?;
        Ok(Self {
            conn,
            max_pages,
            page_size,
        })
    }

    fn get(&self, key: Key) -> rusqlite::Result<Option<Image>> {
        let item = self
            .conn
            .query_row(
                "SELECT p.id, p.mime, b.data, p.touched < unixepoch()-600
                   FROM preview p JOIN preview_body b ON b.preview_id = p.id
                  WHERE p.digest = ? AND p.variant = ?
                    AND p.mime IN ('image/png','image/jpeg') AND length(b.data) BETWEEN 1 AND ?",
                params![&key.digest, key.rendition.variant(), MEMORY_LIMIT],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        Image {
                            mime: row.get(1)?,
                            data: row.get::<_, Vec<u8>>(2)?,
                        },
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, image, stale)) = item {
            // Corrupt cache entries can be replaced on demand from the original.
            if infer::get(&image.data).map(|kind| kind.mime_type()) != Some(image.mime.as_str()) {
                return Ok(None);
            }
            // Coalesce timestamp writes. The memory tier tracks individual hits.
            if stale {
                let _ = self
                    .conn
                    .execute("UPDATE preview SET touched=unixepoch() WHERE id=?", [id]);
            }
            Ok(Some(image))
        } else {
            Ok(None)
        }
    }

    fn details(&self, digest: [u8; 32]) -> rusqlite::Result<Option<Details>> {
        self.conn
            .query_row(
                "SELECT width,height,tile_height FROM preview WHERE digest=? LIMIT 1",
                [&digest],
                |row| {
                    Ok(Details {
                        width: row.get(0)?,
                        height: row.get(1)?,
                        tile_height: row.get(2)?,
                    })
                },
            )
            .optional()
    }

    fn used_pages(&self) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT page_count - freelist_count FROM pragma_page_count, pragma_freelist_count",
            [],
            |row| row.get(0),
        )
    }

    fn put(&self, key: Key, image: &Image, details: Details) -> rusqlite::Result<()> {
        if image.data.len() > MEMORY_LIMIT {
            return Ok(());
        }
        let required = image.data.len() as i64 / self.page_size + 4;
        if self.used_pages()? + required > self.max_pages {
            // Deleted pages are reused by SQLite. Bound eviction work per miss
            // and skip the write if enough room cannot be reclaimed in one pass.
            self.conn.execute(
                "DELETE FROM preview WHERE id IN
                (SELECT id FROM preview ORDER BY touched, id LIMIT 32)",
                [],
            )?;
            if self.used_pages()? + required > self.max_pages {
                return Ok(());
            }
        }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO preview (digest,variant,mime,width,height,tile_height)
             VALUES (?,?,?,?,?,?)",
            params![
                &key.digest,
                key.rendition.variant(),
                &image.mime,
                details.width,
                details.height,
                details.tile_height,
            ],
        )?;
        tx.execute(
            "INSERT INTO preview_body(preview_id, data) VALUES (?, ?)",
            params![tx.last_insert_rowid(), &image.data],
        )?;
        tx.commit()
    }
}

impl super::ImageCache {
    // Called on the database worker after the library transaction commits.
    pub(crate) fn preview_cleanup(&self) -> impl FnOnce(HashSet<[u8; 32]>) + Send + 'static {
        let variants = self.variants.clone();
        move |removed| {
            if removed.is_empty() {
                return;
            }
            if let Ok(mut memory) = variants.memory.lock() {
                memory.items.retain(|key, _| !removed.contains(&key.digest));
                memory
                    .metadata
                    .retain(|digest, _| !removed.contains(digest));
                memory.size = memory.items.values().map(|image| image.data.len()).sum();
            }
            if let Some(mut disk) = variants.disk.as_ref().and_then(|db| db.lock().ok()) {
                let _ = disk.purge(&removed);
            }
        }
    }

    // The importer's optional fingerprint index shares the disposable preview DB.
    pub(crate) fn with_import_index(
        &self,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<()>,
    ) {
        if let Some(mut disk) = self.variants.disk.as_ref().and_then(|db| db.lock().ok()) {
            let _ = work(&mut disk.conn);
        }
    }
}

pub(super) struct Variants {
    memory: Mutex<Memory>,
    disk: Option<Mutex<Disk>>,
}

impl Variants {
    pub fn open(path: &Path) -> Self {
        Self {
            memory: Mutex::default(),
            disk: Disk::open(path).map(Mutex::new),
        }
    }

    pub fn get(&self, key: Key) -> Option<Arc<Image>> {
        if let Ok(mut memory) = self.memory.lock() {
            if let Some(value) = memory.get(key) {
                return Some(value);
            }
        }
        let image = Arc::new(self.disk.as_ref()?.lock().ok()?.get(key).ok()??);
        if let Ok(mut memory) = self.memory.lock() {
            memory.insert(key, image.clone(), MEMORY_LIMIT);
        }
        Some(image)
    }

    pub fn details(&self, digest: [u8; 32]) -> Option<Details> {
        if let Ok(mut memory) = self.memory.lock() {
            if let Some(details) = memory.metadata.to_back(&digest) {
                return Some(*details);
            }
        }
        self.disk.as_ref()?.lock().ok()?.details(digest).ok()?
    }

    pub fn note(&self, digest: [u8; 32], details: Details) {
        if let Ok(mut memory) = self.memory.lock() {
            memory.metadata.insert(digest, details);
            if memory.metadata.len() > 4096 {
                memory.metadata.pop_front();
            }
        }
    }

    pub fn store(&self, key: Key, image: Image, details: Details, persist: bool) -> Image {
        self.note(key.digest, details);
        if persist {
            if let Some(disk) = self.disk.as_ref().and_then(|cache| cache.lock().ok()) {
                let _ = disk.put(key, &image, details);
            }
        }
        if image.data.len() <= MEMORY_LIMIT {
            // The response needs an owned buffer. Retain the exact-size copy
            // so a streaming PNG encoder's spare capacity is short-lived.
            let cached = Arc::new(image.clone());
            let key = if persist {
                key
            } else {
                Key {
                    rendition: Rendition::Original,
                    ..key
                }
            };
            if let Ok(mut memory) = self.memory.lock() {
                memory.insert(key, cached, MEMORY_LIMIT);
            }
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(value: u8) -> Key {
        Key {
            digest: [value; 32],
            rendition: Rendition::Inline(1280),
        }
    }

    fn example(size: usize) -> Image {
        Image {
            mime: "image/png".into(),
            data: vec![1; size],
        }
    }

    #[test]
    fn memory_evicts_by_bytes_and_recency() {
        let mut memory = Memory::default();
        memory.insert(key(1), Arc::new(example(6)), 10);
        memory.insert(key(2), Arc::new(example(4)), 10);
        memory.items.to_back(&key(1));
        memory.insert(key(3), Arc::new(example(2)), 10);
        assert!(!memory.items.contains_key(&key(2)));
        assert_eq!(memory.size, 8);
        memory.insert(key(3), Arc::new(example(1)), 10);
        assert_eq!(memory.size, 7);
    }

    #[test]
    fn native_profiles_share_one_buffer_but_smaller_sizes_and_tiles_do_not() {
        let variants = Variants {
            memory: Mutex::default(),
            disk: None,
        };
        let details = Details {
            width: 1200,
            height: 800,
            tile_height: None,
        };
        let mut image = example(1024);
        image.data.reserve(2048);
        variants.store(key(1), image, details, false);
        let profile = |rendition| {
            variants.get(Key {
                rendition,
                ..key(1)
            })
        };
        let inline = profile(Rendition::Inline(1280)).unwrap();
        let preview = profile(Rendition::Preview).unwrap();
        assert!(Arc::ptr_eq(&inline, &preview));
        assert_eq!(inline.data.capacity(), inline.data.len());
        assert!(profile(Rendition::Inline(640)).is_none());
        assert!(profile(Rendition::Tile(0)).is_none());
        assert_eq!(variants.memory.lock().unwrap().size, 1024);
    }

    #[test]
    fn disk_eviction_and_profile_isolation() -> rusqlite::Result<()> {
        let mut db = Disk::new(Connection::open_in_memory()?, 256 * 1024)?;
        let mut image = example(32 * 1024);
        image.data[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        let details = Details {
            width: 4096,
            height: 2048,
            tile_height: None,
        };
        for index in 0..20 {
            db.put(key(index), &image, details)?;
        }
        assert!(db.get(key(0))?.is_none());
        assert_eq!(db.details(key(19).digest)?, Some(details));
        assert_eq!(db.get(key(19))?.unwrap().data, image.data);
        assert!(db
            .get(Key {
                rendition: Rendition::Preview,
                ..key(19)
            })?
            .is_none());
        let pages: i64 = db
            .conn
            .query_row("PRAGMA page_count", [], |row| row.get(0))?;
        assert!(pages <= db.max_pages);
        db.purge(&HashSet::from([key(18).digest]))?;
        assert!(db.get(key(18))?.is_none());
        assert!(db.get(key(19))?.is_some());
        db.conn.execute("UPDATE preview_body SET data=X'01'", [])?;
        assert!(db.get(key(19))?.is_none());
        db.put(key(19), &image, details)?;
        assert_eq!(db.get(key(19))?.unwrap().data, image.data);
        Ok(())
    }
}
