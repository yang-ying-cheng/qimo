use crate::store::{Database, DbResult};
use rusqlite::Connection;
use serde::Serialize;
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::State;
use tokio::sync::Mutex;

// Leave the other pooled reader available to the editor and image requests.
static SCAN: Mutex<()> = Mutex::const_new(());
static LATEST: AtomicUsize = AtomicUsize::new(0);
const CHUNK: usize = 64 * 1024;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookOverview {
    documents: usize,
    characters: usize,
    updated_at: Option<i64>,
}

// Saved text is UTF-8. Counting leading bytes also works when a character
// spans two reads, and includes embedded NULs that SQLite length() skips.
fn characters(bytes: &[u8]) -> usize {
    bytes.iter().filter(|&&byte| byte & 0xc0 != 0x80).count()
}

fn overview(
    conn: &Connection,
    base_id: i64,
    cancelled: impl Fn() -> bool,
) -> DbResult<Option<BookOverview>> {
    // Keep the directory and body reads in the same SQLite snapshot. Borrow
    // ordinary text directly from the row and stream only oversized values.
    let mut stmt = conn.prepare_cached(
        "SELECT d.updated_at, b.id,
                CASE WHEN b.id IS NULL THEN ''
                     WHEN octet_length(b.plain_text) <= ?2 THEN b.plain_text END
         FROM document d LEFT JOIN document_body b ON b.document_id = d.id
         WHERE d.base_id = ?1 AND d.deleted_at IS NULL",
    )?;
    let mut rows = stmt.query((base_id, CHUNK))?;
    let mut totals = BookOverview::default();
    let mut buffer = [0; CHUNK];
    loop {
        if cancelled() {
            return Ok(None);
        }
        let Some(row) = rows.next()? else { break };
        totals.documents += 1;
        totals.updated_at = totals.updated_at.max(Some(row.get(0)?));
        if let Some(text) = row.get_ref(2)?.as_bytes_or_null()? {
            totals.characters += characters(text);
            continue;
        }

        let mut body = conn.blob_open("main", "document_body", "plain_text", row.get(1)?, true)?;
        loop {
            if cancelled() {
                return Ok(None);
            }
            let read = body.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            totals.characters += characters(&buffer[..read]);
        }
    }
    Ok(Some(totals))
}

#[tauri::command]
pub async fn book_overview(
    db: State<'_, Database>,
    base_id: Option<i64>,
) -> Result<Option<BookOverview>, String> {
    // A null id cancels on leaving the overview without queuing a new read.
    let ticket = LATEST.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let Some(base_id) = base_id else {
        return Ok(None);
    };
    let cancelled = move || LATEST.load(Ordering::Relaxed) != ticket;
    // Only the newest waiter gets a reader.
    let _scan = SCAN.lock().await;
    if cancelled() {
        return Ok(None);
    }
    db.read(move |conn| overview(conn, base_id, cancelled))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> DbResult<Connection> {
        let mut conn = Connection::open_in_memory()?;
        crate::store::initialize(&mut conn)?;
        conn.execute_batch("INSERT INTO knowledge_base(name) VALUES ('工作'), ('个人');")?;
        Ok(conn)
    }

    #[test]
    fn empty_book_has_no_modification_time() -> DbResult<()> {
        let conn = fixture()?;
        assert_eq!(
            serde_json::to_value(overview(&conn, 1, || false)?)?,
            json!({"documents": 0, "characters": 0, "updatedAt": null})
        );
        Ok(())
    }

    #[test]
    fn counts_live_documents_including_empty_parents_and_only_saved_text() -> DbResult<()> {
        let conn = fixture()?;
        conn.execute_batch(
            "INSERT INTO document(id,base_id,parent_id,updated_at,deleted_at) VALUES
                (1,1,NULL,1700000000001,NULL), (2,1,1,1700000000000,NULL),
                (3,1,1,1700000000002,1), (4,2,NULL,1700000000003,NULL);
             INSERT INTO document_body(document_id,content_lake,plain_text) VALUES
                (3,'','回收站'), (4,'','另一个知识库');",
        )?;
        let text = "栖墨 🌿\nA\0B";
        conn.execute(
            "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (2,'<p/>',?)",
            [text],
        )?;
        let stats = overview(&conn, 1, || false)?.unwrap();
        assert_eq!(stats.documents, 2);
        assert_eq!(stats.characters, text.chars().count());
        assert_eq!(stats.updated_at, Some(1_700_000_000_001));
        Ok(())
    }

    #[test]
    fn streams_text_across_utf8_boundaries_using_body_row_ids() -> DbResult<()> {
        let conn = fixture()?;
        conn.execute_batch("INSERT INTO document(id,base_id) VALUES (42,1);")?;
        let text = "a".repeat(CHUNK - 1) + "📖" + &"书".repeat(CHUNK);
        conn.execute(
            "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (42,'',?)",
            [&text],
        )?;
        assert_eq!(
            overview(&conn, 1, || false)?.unwrap().characters,
            text.chars().count()
        );
        Ok(())
    }

    #[test]
    fn interrupted_scan_discards_partial_counts_inside_large_documents() -> DbResult<()> {
        let conn = fixture()?;
        conn.execute_batch("INSERT INTO document(id,base_id) VALUES (42,1);")?;
        conn.execute(
            "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (42,'',?)",
            ["a".repeat(CHUNK * 4)],
        )?;
        let checks = std::cell::Cell::new(0);
        let result = overview(&conn, 1, || {
            checks.set(checks.get() + 1);
            checks.get() >= 3
        });
        assert!(result?.is_none());
        assert_eq!(overview(&conn, 1, || false)?.unwrap().characters, CHUNK * 4);
        Ok(())
    }
}
