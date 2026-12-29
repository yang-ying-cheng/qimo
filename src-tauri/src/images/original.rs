//! Metadata lookups do not load the original BLOB. Range reads use short
//! transactions so even a long PNG decode releases the shared reader pool.
use super::{Database, DbResult, Image, MAX_SOURCE};
use rusqlite::{params, Connection, OptionalExtension};
use std::io::{self, Read, Seek, SeekFrom};

pub(super) fn store(
    conn: &Connection,
    image: &Image<impl AsRef<[u8]>>,
    digest: [u8; 32],
) -> DbResult<i64> {
    // Repeated pastes skip binding another large BLOB. The single writer
    // serializes this lookup and insert, with a unique index as backup.
    let existing = conn
        .query_row("SELECT id FROM image WHERE sha256 = ?", [&digest], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO image (sha256, mime_type, data) VALUES (?, ?, ?)",
        params![&digest, &image.mime, image.data.as_ref()],
    )?;
    Ok(conn.last_insert_rowid())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Original {
    pub id: i64,
    pub digest: [u8; 32],
    pub length: usize,
    pub png: bool,
}

impl Original {
    pub fn lookup(conn: &Connection, id: i64) -> DbResult<Option<Self>> {
        // SQLite answers length(BLOB) from the record header without reading
        // overflow pages.
        Ok(conn
            .prepare_cached(
                "SELECT sha256, length(data), mime_type='image/png' FROM image WHERE id=?",
            )?
            .query_row([id], |row| {
                Ok(Self {
                    id,
                    digest: row.get(0)?,
                    length: row.get(1)?,
                    png: row.get(2)?,
                })
            })
            .optional()?)
    }

    pub fn read(self, conn: &Connection) -> DbResult<Vec<u8>> {
        if self.length == 0 || self.length > MAX_SOURCE {
            return Err("原图为空或超过 256 MiB".into());
        }
        let mut bytes = vec![0; self.length];
        self.read_at(conn, &mut bytes, 0)?;
        Ok(bytes)
    }

    fn read_at(self, conn: &Connection, bytes: &mut [u8], offset: usize) -> DbResult<()> {
        // A restore can replace this ID between two reads. Check the hash
        // and open the BLOB in the same read snapshot.
        let tx = conn.unchecked_transaction()?;
        if !tx
            .prepare_cached("SELECT 1 FROM image WHERE id=? AND sha256=?")?
            .exists(params![self.id, &self.digest])?
        {
            return Err("资料库已更改，请重新打开图片".into());
        }
        let blob = tx.blob_open("main", "image", "data", self.id, true)?;
        if blob.len() != self.length {
            return Err("原图长度已更改".into());
        }
        blob.read_at_exact(bytes, offset)?;
        Ok(())
    }
}

// A decoder can keep a logical cursor between tile requests without pinning
// a connection, a snapshot, or the full image in memory.
pub(super) struct BlobReader {
    db: Database,
    source: Original,
    position: usize,
}

impl BlobReader {
    pub fn new(db: Database, source: Original) -> Self {
        Self {
            db,
            source,
            position: 0,
        }
    }
}

impl Read for BlobReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = buffer
            .len()
            .min(self.source.length.saturating_sub(self.position));
        if n == 0 {
            return Ok(0);
        }
        self.db
            .read_blocking(|conn| self.source.read_at(conn, &mut buffer[..n], self.position))
            .map_err(|error| io::Error::other(error.to_string()))?;
        self.position += n;
        Ok(n)
    }
}

impl Seek for BlobReader {
    fn seek(&mut self, origin: SeekFrom) -> io::Result<u64> {
        let next = match origin {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => (self.position as u64)
                .checked_add_signed(delta)
                .ok_or(io::ErrorKind::InvalidInput)?,
            SeekFrom::End(delta) => (self.source.length as u64)
                .checked_add_signed(delta)
                .ok_or(io::ErrorKind::InvalidInput)?,
        };
        if next > self.source.length as u64 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.position = next as usize;
        Ok(next)
    }
}
