use super::{book_icon, search, tree, update_title, DbResult};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

// Legacy and imported documents are published by default. Keep their creation
// dates unknown rather than backfilling metadata or copying their bodies.
pub(super) const SCHEMA: &str = "
    CREATE TABLE document_publication (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        document_id INTEGER NOT NULL UNIQUE REFERENCES document(id) ON DELETE CASCADE,
        created_at INTEGER NOT NULL,
        published INTEGER NOT NULL CHECK (published IN (0,1))
    );
    CREATE TABLE document_draft (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        document_id INTEGER NOT NULL UNIQUE REFERENCES document(id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        content_lake TEXT NOT NULL,
        plain_text TEXT NOT NULL
    );
    PRAGMA user_version = 5;";

pub(crate) fn installed(conn: &Connection) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='document_draft'",
    )?
    .exists([])
}

fn ensure(tx: &Transaction<'_>) -> DbResult<()> {
    if !installed(tx)? {
        if !tx.table_exists(None, "attachment")? {
            tx.execute_batch(crate::attachments::SCHEMA)?;
        }
        if !book_icon::installed(tx)? {
            tx.execute_batch(book_icon::SCHEMA)?;
        }
        tx.execute_batch(SCHEMA)?;
    }
    Ok(())
}

fn track(tx: &Transaction<'_>, id: i64, published: bool) -> DbResult<()> {
    ensure(tx)?;
    tx.execute(
        "INSERT INTO document_publication(document_id, created_at, published)
         SELECT id, updated_at, ? FROM document WHERE id=?",
        params![published, id],
    )?;
    Ok(())
}

pub(super) fn track_copy(tx: &Transaction<'_>, id: i64) -> DbResult<()> {
    track(tx, id, true)
}

pub(crate) fn create(conn: &mut Connection, base: i64, parent: Option<i64>) -> DbResult<i64> {
    create_named(conn, base, parent, None)
}

pub(super) fn create_named(
    conn: &mut Connection,
    base: i64,
    parent: Option<i64>,
    title: Option<&str>,
) -> DbResult<i64> {
    let tx = conn.transaction()?;
    let id = tree::create(&tx, base, parent)?;
    if let Some(title) = title.map(str::trim).filter(|value| !value.is_empty()) {
        update_title(&tx, id, title)?;
    }
    track(&tx, id, false)?;
    tx.execute(
        "INSERT INTO document_draft(document_id, title, content_lake, plain_text)
         SELECT id, title, '', '' FROM document WHERE id=?",
        [id],
    )?;
    tx.commit()?;
    Ok(id)
}

pub(super) fn created_at(conn: &Connection, id: i64) -> DbResult<Option<i64>> {
    if !installed(conn)? {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT created_at FROM document_publication WHERE document_id=?",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn is_published(conn: &Connection, id: i64) -> DbResult<bool> {
    let sql = if installed(conn)? {
        "SELECT COALESCE(p.published, 1) FROM document d
         LEFT JOIN document_publication p ON p.document_id=d.id
         WHERE d.id=? AND d.deleted_at IS NULL"
    } else {
        "SELECT 1 FROM document WHERE id=? AND deleted_at IS NULL"
    };
    conn.prepare_cached(sql)?
        .query_row([id], |row| row.get(0))
        .optional()?
        .ok_or_else(|| "文档已删除或不存在，请刷新后重试".into())
}

pub(crate) fn save_draft(
    conn: &mut Connection,
    id: i64,
    title: &str,
    content: &str,
    text: &str,
) -> DbResult<Option<i64>> {
    let tx = conn.transaction()?;
    let changed = save_draft_in(&tx, id, title, content, text)?;
    tx.commit()?;
    Ok(changed)
}

pub(crate) fn save_draft_in(
    tx: &Transaction<'_>,
    id: i64,
    title: &str,
    content: &str,
    text: &str,
) -> DbResult<Option<i64>> {
    ensure(tx)?;
    let first_draft = !is_published(tx, id)?;
    if first_draft {
        // Only a first draft has no published title for the directory.
        update_title(tx, id, title)?;
    }
    tx.prepare_cached(
        "INSERT INTO document_draft(document_id, title, content_lake, plain_text) VALUES (?,?,?,?)
         ON CONFLICT(document_id) DO UPDATE SET title=excluded.title,
             content_lake=excluded.content_lake, plain_text=excluded.plain_text",
    )?
    .execute(params![id, title, content, text])?;
    Ok(first_draft.then_some(id))
}

pub(super) fn rename(conn: &mut Connection, id: i64, title: &str) -> DbResult<()> {
    let tx = conn.transaction()?;
    update_title(&tx, id, title)?;
    if installed(&tx)? {
        tx.execute(
            "UPDATE document_draft SET title=? WHERE document_id=?",
            params![title, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn publish(conn: &mut Connection, id: i64) -> DbResult<Option<i64>> {
    let tx = conn.transaction()?;
    let published = is_published(&tx, id)?;
    if !installed(&tx)? {
        return Ok(None);
    }
    let draft = tx
        .query_row(
            "SELECT title, plain_text FROM document_draft WHERE document_id=?",
            [id],
            |row| {
                let text = row.get_ref(1)?.as_str()?;
                Ok((row.get::<_, String>(0)?, search::signature(text)))
            },
        )
        .optional()?;
    let Some((title, signature)) = draft else {
        return if published {
            Ok(None)
        } else {
            Err("未发布文档缺少草稿".into())
        };
    };

    // Promote Lake content inside SQLite without round-tripping it through IPC
    // or a Rust String. Readers see the title, body and index in one snapshot.
    update_title(&tx, id, &title)?;
    tx.execute(
        "INSERT INTO document_body(document_id, content_lake, plain_text)
         SELECT document_id, content_lake, plain_text FROM document_draft WHERE document_id=?
         ON CONFLICT(document_id) DO UPDATE SET content_lake=excluded.content_lake,
             plain_text=excluded.plain_text",
        [id],
    )?;
    search::update_index(&tx, id, &signature)?;
    if !published {
        tx.execute(
            "UPDATE document_publication SET published=1 WHERE document_id=?",
            [id],
        )?;
    }
    tx.execute("DELETE FROM document_draft WHERE document_id=?", [id])?;
    tx.commit()?;
    Ok(Some(id))
}
