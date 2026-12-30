use super::{publication, require_change, DbResult};
use percent_encoding::percent_decode_str;
use rusqlite::{params, Connection, TransactionBehavior};
use std::collections::HashSet;

#[derive(serde::Deserialize)]
pub struct UndoMedia {
    pub id: i64,
    pub assets: Vec<String>,
}

pub(super) enum Target {
    Book(i64),
    Trash(i64),
    Unused,
}

#[derive(Default)]
pub(super) struct Removed {
    pub images: HashSet<[u8; 32]>,
    pub attachments: usize,
}

// This index only lives on the single writer. Ordinary saves mark one document
// dirty, without parsing Lake, touching BLOBs or changing the backup format.
pub(crate) fn reset_media_index(conn: &Connection) -> rusqlite::Result<()> {
    for table in ["document_body", "document_draft"] {
        for op in ["INSERT", "UPDATE", "DELETE"] {
            conn.execute_batch(&format!("DROP TRIGGER IF EXISTS temp.media_{table}_{op}"))?;
        }
    }
    conn.execute_batch(
        "DROP TABLE IF EXISTS temp.media_revision;
         DROP TABLE IF EXISTS temp.media_refs;
         DROP TABLE IF EXISTS temp.media_dirty;
         DROP TABLE IF EXISTS temp.media_candidates;",
    )
}

fn refresh(conn: &Connection) -> DbResult<()> {
    // A background import uses a separate process and cannot fire our TEMP triggers.
    let version: i64 = conn.query_row("PRAGMA main.data_version", [], |r| r.get(0))?;
    let schema: i64 = conn.query_row("PRAGMA main.schema_version", [], |r| r.get(0))?;
    let rebuild = !conn.table_exists(Some("temp"), "media_revision")?
        || !conn
            .prepare("SELECT 1 FROM media_revision WHERE version=? AND schema_id=?")?
            .exists([version, schema])?;
    if rebuild {
        reset_media_index(conn)?;
        conn.execute_batch(
            "CREATE TEMP TABLE media_revision(
                id INTEGER PRIMARY KEY AUTOINCREMENT, version INTEGER, schema_id INTEGER);
             CREATE TEMP TABLE media_refs(
                id INTEGER PRIMARY KEY AUTOINCREMENT, document_id INTEGER NOT NULL,
                asset TEXT NOT NULL, UNIQUE(document_id,asset));
             CREATE INDEX temp.by_asset ON media_refs(asset);
             CREATE TEMP TABLE media_dirty(
                id INTEGER PRIMARY KEY AUTOINCREMENT, document_id INTEGER NOT NULL UNIQUE);
             CREATE TEMP TABLE media_candidates(
                id INTEGER PRIMARY KEY AUTOINCREMENT, asset TEXT NOT NULL UNIQUE);",
        )?;
        conn.execute(
            "INSERT INTO media_revision(version,schema_id) VALUES(?,?)",
            [version, schema],
        )?;
    } else if !conn.prepare("SELECT 1 FROM media_dirty")?.exists([])? {
        return Ok(());
    } else {
        conn.execute(
            "DELETE FROM media_refs WHERE document_id IN (SELECT document_id FROM media_dirty)",
            [],
        )?;
    }

    let mut insert =
        conn.prepare("INSERT OR IGNORE INTO media_refs(document_id,asset) VALUES(?,?)")?;
    for table in ["document_body", "document_draft"] {
        if table == "document_draft" && !publication::installed(conn)? {
            continue;
        }
        let filter = if rebuild {
            for (op, event, row) in [
                ("INSERT", "INSERT", "new"),
                ("UPDATE", "UPDATE OF content_lake", "new"),
                ("DELETE", "DELETE", "old"),
            ] {
                conn.execute_batch(&format!(
                    "CREATE TEMP TRIGGER media_{table}_{op} AFTER {event} ON main.{table}
                     BEGIN
                        INSERT INTO media_dirty(document_id) VALUES({row}.document_id)
                        ON CONFLICT(document_id) DO NOTHING;
                     END;"
                ))?;
            }
            ""
        } else {
            "WHERE document_id IN (SELECT document_id FROM media_dirty)"
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT document_id,content_lake FROM {table} {filter}"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let doc: i64 = row.get(0)?;
            scan(row.get_ref(1)?.as_str()?, |asset| {
                insert.execute(params![doc, asset])?;
                Ok(())
            })?;
        }
    }
    conn.execute("DELETE FROM media_dirty", [])?;
    Ok(())
}

// Include links in card JSON and metadata, even outside the visible viewport.
// Err on the side of retaining an asset if an unfamiliar block mentions it.
fn scan(lake: &str, mut found: impl FnMut(&str) -> DbResult<()>) -> DbResult<()> {
    if !lake.contains("qimo") {
        return Ok(());
    }
    for tag in lake.split('<').filter(|s| s.contains("qimo")) {
        let decoded = percent_decode_str(tag).decode_utf8_lossy();
        for tail in decoded.split("qimo://localhost/").skip(1) {
            let Some((kind, rest)) = tail.split_once('/') else {
                continue;
            };
            if matches!(kind, "images" | "preview" | "tiles" | "originals") {
                let digits = rest
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap_or_default();
                if let Ok(id) = digits.parse::<i64>() {
                    found(&id.to_string())?;
                }
            }
        }
        for tail in decoded.split("https://qimo.invalid/attachments/").skip(1) {
            if let Some(key) = tail
                .get(..64)
                .filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                found(key)?;
            }
        }
    }
    Ok(())
}

// A text-only branch can be purged without building the library-wide index.
// The trash_root_id index bounds this check to the requested subtree.
fn trash_has_media(conn: &Connection, root: i64) -> DbResult<bool> {
    for table in ["document_body", "document_draft"] {
        if table == "document_draft" && !publication::installed(conn)? {
            continue;
        }
        let mut query = conn.prepare(&format!(
            "SELECT 1 FROM document d JOIN {table} b ON b.document_id=d.id
             WHERE d.trash_root_id=? AND instr(b.content_lake,'qimo')>0 LIMIT 1"
        ))?;
        if query.exists([root])? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn remove(
    conn: &mut Connection,
    target: Target,
    keep: &[UndoMedia],
) -> DbResult<Removed> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let attachments = tx.table_exists(None, "attachment")?;
    let has_assets = match target {
        Target::Trash(id) if !trash_has_media(&tx, id)? => false,
        _ => {
            tx.prepare("SELECT 1 FROM image LIMIT 1")?.exists([])?
                || (attachments && tx.prepare("SELECT 1 FROM attachment LIMIT 1")?.exists([])?)
        }
    };
    if has_assets {
        refresh(&tx)?;
    }
    match target {
        Target::Book(id) => {
            tx.execute("DELETE FROM document WHERE base_id=?", [id])?;
            require_change(tx.execute("DELETE FROM knowledge_base WHERE id=?", [id])?)?;
        }
        Target::Trash(id) => {
            require_change(tx.execute(
                "DELETE FROM document WHERE trash_root_id=? AND deleted_at IS NOT NULL",
                [id],
            )?)?;
        }
        Target::Unused => (),
    }

    let mut removed = Removed::default();
    if has_assets {
        if matches!(target, Target::Unused) {
            // Covering indexes avoid scanning pages holding image data or chunks.
            tx.execute(
                "INSERT INTO media_candidates(asset)
                 SELECT CAST(i.id AS TEXT) FROM image i
                 WHERE NOT EXISTS(SELECT 1 FROM media_refs WHERE asset=CAST(i.id AS TEXT)) ORDER BY sha256",
                [],
            )?;
            if attachments {
                tx.execute(
                    "INSERT INTO media_candidates(asset)
                     SELECT sha256 FROM attachment a
                     WHERE NOT EXISTS(SELECT 1 FROM media_refs WHERE asset=a.sha256)",
                    [],
                )?;
            }
        } else {
            // Only the just-deleted branch is eligible. Both published content and
            // drafts cascade from document; the dirty set was drained before DELETE.
            tx.execute_batch(
                "INSERT OR IGNORE INTO media_candidates(asset)
                   SELECT asset FROM media_refs WHERE document_id IN (SELECT document_id FROM media_dirty);
                 DELETE FROM media_refs WHERE document_id IN (SELECT document_id FROM media_dirty);
                 DELETE FROM media_dirty;
                 DELETE FROM media_candidates WHERE EXISTS(
                   SELECT 1 FROM media_refs WHERE asset=media_candidates.asset);"
            )?;
        }
        {
            let mut exclude = tx.prepare("DELETE FROM media_candidates WHERE asset=?")?;
            let mut live =
                tx.prepare("SELECT 1 FROM document WHERE id=? AND deleted_at IS NULL")?;
            for page in keep {
                if live.exists([page.id])? {
                    for key in &page.assets {
                        exclude.execute([key])?;
                    }
                }
            }
            let mut delete = tx.prepare(
                "DELETE FROM image WHERE id IN (
                    SELECT CAST(asset AS INTEGER) FROM media_candidates WHERE length(asset)<20
                 ) RETURNING sha256",
            )?;
            let mut images = delete.query([])?;
            while let Some(row) = images.next()? {
                if let Ok(hash) = <[u8; 32]>::try_from(row.get_ref(0)?.as_blob()?) {
                    removed.images.insert(hash);
                }
            }
        }
        if attachments {
            removed.attachments = tx.execute(
                "DELETE FROM attachment WHERE sha256 IN (
                    SELECT asset FROM media_candidates WHERE length(asset)=64)",
                [],
            )?;
        }
        tx.execute("DELETE FROM media_candidates", [])?;
    }
    tx.commit()?;
    Ok(removed)
}
