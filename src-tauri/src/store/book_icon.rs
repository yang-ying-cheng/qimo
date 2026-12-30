use super::{Database, DbResult};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension};
use std::io::Cursor;
use tauri::State;

pub(super) const SCHEMA: &str = "
    CREATE TABLE book_icon (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        base_id INTEGER NOT NULL UNIQUE REFERENCES knowledge_base(id) ON DELETE CASCADE,
        png BLOB NOT NULL CHECK (typeof(png)='blob' AND length(png) BETWEEN 1 AND 131072)
    );
    PRAGMA user_version = 4;";

const MAX_BYTES: usize = 128 * 1024;
const INVALID: &str = "知识库图标须为 128×128 的静态 PNG，且不超过 128 KiB";

fn validate(data: &[u8]) -> DbResult<()> {
    if data.is_empty() || data.len() > MAX_BYTES {
        return Err(INVALID.into());
    }
    // Bound both compressed metadata and decoded pixels, including for a restored backup.
    let mut input = Cursor::new(data);
    let mut decoder = png::Decoder::new(&mut input);
    decoder.set_limits(png::Limits { bytes: 1024 * 1024 });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let header = decoder.read_header_info().map_err(|_| INVALID)?;
    if header.width != 128 || header.height != 128 {
        return Err(INVALID.into());
    }
    let mut reader = decoder.read_info().map_err(|_| INVALID)?;
    if reader.info().animation_control.is_some() {
        return Err(INVALID.into());
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or(INVALID)?];
    reader.next_frame(&mut pixels).map_err(|_| INVALID)?;
    reader.finish().map_err(|_| INVALID)?;
    if input.position() != data.len() as u64 {
        return Err(INVALID.into());
    }
    Ok(())
}

fn decode(encoded: &str) -> DbResult<Vec<u8>> {
    if encoded.len() > MAX_BYTES.div_ceil(3) * 4 {
        return Err(INVALID.into());
    }
    let data = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    validate(&data)?;
    Ok(data)
}

// The writer can create this table after both readers have cached the old
// schema. Execute a statement to refresh that cache before choosing the query.
pub(super) fn installed(conn: &Connection) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='book_icon'")?
        .exists([])
}

pub(crate) fn save(conn: &mut Connection, base_id: i64, png: Option<&str>) -> DbResult<()> {
    let data = png.map(decode).transpose()?;
    let tx = conn.transaction()?;
    if !tx
        .prepare_cached("SELECT 1 FROM knowledge_base WHERE id=?")?
        .exists([base_id])?
    {
        return Err("知识库不存在，请刷新后重试".into());
    }
    let installed = installed(&tx)?;
    if let Some(data) = data {
        if !installed {
            // Schema v4 is a strict superset of v3. Later attachment imports
            // must never reinstall the v3 schema and lower user_version.
            if !tx.table_exists(None, "attachment")? {
                tx.execute_batch(crate::attachments::SCHEMA)?;
            }
            tx.execute_batch(SCHEMA)?;
        }
        tx.execute(
            "INSERT INTO book_icon(base_id, png) VALUES (?, ?)
             ON CONFLICT(base_id) DO UPDATE SET png=excluded.png",
            params![base_id, data],
        )?;
    } else if installed {
        tx.execute("DELETE FROM book_icon WHERE base_id=?", [base_id])?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn load(conn: &Connection, base_id: i64) -> DbResult<Option<String>> {
    if !installed(conn)? {
        return Ok(None);
    }
    let mut stmt = conn.prepare_cached("SELECT png FROM book_icon WHERE base_id=?")?;
    Ok(stmt
        .query_row([base_id], |row| {
            Ok(STANDARD.encode(row.get_ref(0)?.as_blob()?))
        })
        .optional()?)
}

pub(crate) fn verify_all(conn: &Connection) -> DbResult<()> {
    if installed(conn)? {
        let mut stmt = conn.prepare("SELECT png FROM book_icon")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            validate(row.get_ref(0)?.as_blob()?)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn set_book_icon(
    db: State<'_, Database>,
    base_id: i64,
    png: Option<String>,
) -> Result<(), String> {
    db.run(move |conn| save(conn, base_id, png.as_deref()))
        .await
}

#[tauri::command]
pub async fn get_book_icon(
    db: State<'_, Database>,
    base_id: i64,
) -> Result<Option<String>, String> {
    db.read(move |conn| load(conn, base_id)).await
}
