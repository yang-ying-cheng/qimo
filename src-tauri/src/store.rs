pub mod actions;
pub(crate) mod book_icon;
mod database;
mod deletion;
pub(crate) mod publication;
pub(crate) mod search;
pub mod tasks;
pub(crate) mod tree;

pub(crate) use database::{initialize, open_reader, version};
pub use database::{Database, DbResult};
pub(crate) use deletion::reset_media_index;
use deletion::Target;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::State;
pub(crate) use tree::validate_tree;

const TREE_PAGE_SIZE: usize = 80;
const PAGE_SIZE: usize = 30;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    books: Vec<Book>,
    base_id: Option<i64>,
    active_id: Option<i64>,
    docs: Vec<Document>,
    ancestors: Vec<Document>,
    #[serde(skip_serializing_if = "Option::is_none")]
    initial_children: Option<Vec<Document>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Book {
    id: i64,
    name: String,
    has_icon: bool,
    has_documents: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    id: i64,
    base_id: i64,
    parent_id: Option<i64>,
    title: String,
    last_opened_at: Option<i64>,
    has_children: bool,
    updated_at: i64,
}

#[derive(Serialize)]
pub struct Entry {
    #[serde(flatten)]
    doc: Document,
    path: String,
    snippet: String,
}

// Keep row decoding, the has_children lookup and every listing in sync.
const DOCUMENTS: &str = "
    SELECT d.id, d.base_id, d.parent_id, d.title, d.last_opened_at, EXISTS (
               SELECT 1 FROM document c
               WHERE c.base_id = d.base_id AND c.parent_id = d.id AND c.deleted_at IS NULL
           ), d.updated_at
    FROM document d";

impl Document {
    fn decode(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            base_id: row.get(1)?,
            parent_id: row.get(2)?,
            title: row.get(3)?,
            last_opened_at: row.get(4)?,
            has_children: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }

    fn get(conn: &Connection, id: i64) -> DbResult<Self> {
        let mut stmt = conn.prepare_cached(&format!("{DOCUMENTS} WHERE d.id=?"))?;
        Ok(stmt.query_row([id], Self::decode)?)
    }
}

impl Entry {
    fn new(conn: &Connection, doc: Document, snippet: String) -> DbResult<Self> {
        let mut stmt = conn.prepare_cached("SELECT name FROM knowledge_base WHERE id=?")?;
        let mut names = vec![stmt.query_row([doc.base_id], |r| r.get::<_, String>(0))?];
        if let Some(parent) = doc.parent_id {
            names.extend(
                tree::ancestors(conn, parent)?
                    .into_iter()
                    .map(|item| item.title),
            );
        }
        Ok(Self {
            doc,
            path: names.join(" / "),
            snippet,
        })
    }
}

pub(crate) fn workspace(
    conn: &Connection,
    requested: Option<i64>,
    focus: Option<i64>,
) -> DbResult<Workspace> {
    let has_icon = if book_icon::installed(conn)? {
        "EXISTS(SELECT 1 FROM book_icon i WHERE i.base_id=b.id)"
    } else {
        "0"
    };
    // The document_tree index covers this live-document check. Deletion also checks trash.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT b.id, b.name, {has_icon},
                EXISTS(SELECT 1 FROM document d WHERE d.base_id=b.id AND d.deleted_at IS NULL)
         FROM knowledge_base b ORDER BY b.sort_order, b.id"
    ))?;
    let books = stmt
        .query_map([], |row| {
            Ok(Book {
                id: row.get(0)?,
                name: row.get(1)?,
                has_icon: row.get(2)?,
                has_documents: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let document_and_base = |r: &Row<'_>| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?));
    let mut active = None;
    if let Some(id) = focus {
        active = conn
            .query_row(
                "SELECT id,base_id FROM document WHERE id=? AND deleted_at IS NULL",
                [id],
                document_and_base,
            )
            .optional()?;
    }
    let preferred = requested.filter(|id| books.iter().any(|book| book.id == *id));
    if active.is_none() {
        let recent = "SELECT id,base_id FROM document
                       WHERE deleted_at IS NULL AND last_opened_at IS NOT NULL";
        let sort = "ORDER BY last_opened_at DESC, id DESC LIMIT 1";
        active = if let Some(base) = preferred {
            conn.query_row(
                &format!("{recent} AND base_id=? {sort}"),
                [base],
                document_and_base,
            )
            .optional()?
        } else {
            conn.query_row(&format!("{recent} {sort}"), [], document_and_base)
                .optional()?
        };
    }
    let base_id = active
        .map(|(_, base)| base)
        .or(preferred)
        .or_else(|| books.first().map(|b| b.id));
    let docs = match base_id {
        Some(id) => tree::children(conn, id, None, None)?,
        None => Vec::new(),
    };
    let active_id = active
        .map(|(id, _)| id)
        .or_else(|| docs.first().map(|d| d.id));
    let ancestors = match active_id {
        Some(id) => tree::ancestors(conn, id)?,
        None => Vec::new(),
    };
    // Opening an imported book for the first time also works after a restart.
    let initial_children = match base_id {
        Some(id) if active.is_none() || focus.is_some() => tree::initial_children(conn, id, &docs)?,
        _ => None,
    };
    Ok(Workspace {
        books,
        base_id,
        active_id,
        docs,
        ancestors,
        initial_children,
    })
}

#[tauri::command]
pub async fn load_workspace(
    db: State<'_, Database>,
    base_id: Option<i64>,
    focus_id: Option<i64>,
) -> Result<Workspace, String> {
    db.read(move |conn| {
        let tx = conn.transaction()?;
        workspace(&tx, base_id, focus_id)
    })
    .await
}

#[tauri::command]
pub async fn list_children(
    db: State<'_, Database>,
    base_id: i64,
    parent_id: Option<i64>,
    after_id: Option<i64>,
) -> Result<Vec<Document>, String> {
    db.read(move |conn| tree::children(conn, base_id, parent_id, after_id))
        .await
}

fn listings(conn: &Connection, trash: bool, offset: usize) -> DbResult<Vec<Entry>> {
    let selection = if trash {
        "WHERE d.deleted_at IS NOT NULL AND d.trash_root_id=d.id ORDER BY d.deleted_at DESC,d.id DESC"
    } else {
        "WHERE d.deleted_at IS NULL AND d.last_opened_at IS NOT NULL ORDER BY d.last_opened_at DESC,d.id DESC"
    };
    let mut stmt = conn.prepare_cached(&format!("{DOCUMENTS} {selection} LIMIT ? OFFSET ?"))?;
    let docs = stmt.query_map(params![PAGE_SIZE, offset], Document::decode)?;
    docs.map(|doc| Entry::new(conn, doc?, String::new()))
        .collect()
}

#[tauri::command]
pub async fn recent_documents(
    db: State<'_, Database>,
    offset: Option<usize>,
) -> Result<Vec<Entry>, String> {
    db.read(move |conn| listings(conn, false, offset.unwrap_or(0)))
        .await
}

#[tauri::command]
pub async fn trash_documents(
    db: State<'_, Database>,
    offset: Option<usize>,
) -> Result<Vec<Entry>, String> {
    db.read(move |conn| listings(conn, true, offset.unwrap_or(0)))
        .await
}

#[tauri::command]
pub async fn search_documents(
    db: State<'_, Database>,
    query: String,
    offset: Option<usize>,
) -> Result<Vec<Entry>, String> {
    db.search(query, offset.unwrap_or(0)).await
}

fn require_change(count: usize) -> DbResult<()> {
    if count == 0 {
        return Err("内容不存在或已被移动，请刷新后重试".into());
    }
    Ok(())
}

fn book_name(name: &str) -> DbResult<&str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("知识库名称不能为空".into());
    }
    Ok(name)
}

pub(crate) fn insert_book(conn: &Connection, name: &str) -> DbResult<i64> {
    conn.execute(
        "INSERT INTO knowledge_base(name,sort_order)
         SELECT ?, COALESCE(MAX(sort_order), -1)+1 FROM knowledge_base",
        [book_name(name)?],
    )?;
    Ok(conn.last_insert_rowid())
}

#[tauri::command]
pub async fn create_book(db: State<'_, Database>, name: String) -> Result<i64, String> {
    db.run(move |conn| insert_book(conn, &name)).await
}

#[tauri::command]
pub async fn move_book(db: State<'_, Database>, id: i64, position: usize) -> Result<(), String> {
    db.run(move |conn| tree::move_book(conn, id, position))
        .await
}

#[tauri::command]
pub async fn rename_book(db: State<'_, Database>, id: i64, name: String) -> Result<(), String> {
    db.run(move |conn| {
        require_change(conn.execute(
            "UPDATE knowledge_base SET name = ? WHERE id = ?",
            params![book_name(&name)?, id],
        )?)
    })
    .await
}

async fn remove_resources(
    db: State<'_, Database>,
    cache: State<'_, crate::images::ImageCache>,
    target: Target,
    keep: Option<Vec<deletion::UndoMedia>>,
) -> Result<usize, String> {
    let purge = cache.preview_cleanup();
    db.restore(move |conn| {
        let removed = deletion::remove(conn, target, keep.as_deref().unwrap_or_default())?;
        let count = removed.images.len() + removed.attachments;
        purge(removed.images);
        Ok(count)
    })
    .await
}

#[tauri::command]
pub async fn delete_book(
    db: State<'_, Database>,
    cache: State<'_, crate::images::ImageCache>,
    id: i64,
    keep: Option<Vec<deletion::UndoMedia>>,
) -> Result<(), String> {
    remove_resources(db, cache, Target::Book(id), keep)
        .await
        .map(|_| ())
}

#[tauri::command]
pub async fn cleanup_unused_media(
    db: State<'_, Database>,
    cache: State<'_, crate::images::ImageCache>,
    keep: Option<Vec<deletion::UndoMedia>>,
) -> Result<usize, String> {
    remove_resources(db, cache, Target::Unused, keep).await
}

#[tauri::command]
pub async fn create_document(
    db: State<'_, Database>,
    base_id: i64,
    parent_id: Option<i64>,
    title: Option<String>,
) -> Result<i64, String> {
    db.edit_document(move |conn| match title {
        Some(title) => publication::create_named(conn, base_id, parent_id, Some(&title)),
        None => publication::create(conn, base_id, parent_id),
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    content: Option<String>,
    tag: Option<String>,
    title: String,
    published: bool,
    has_draft: bool,
}

// Oversized documents never stay mounted. Skip the extra pass over their text.
fn content_tag(content: &str) -> Option<String> {
    (content.len() <= 2 * 1024 * 1024).then(|| format!("{:x}", Sha256::digest(content)))
}

fn load_body(conn: &Connection, id: i64, known: Option<String>, draft: bool) -> DbResult<Body> {
    let drafts = publication::installed(conn)?;
    let mut stmt = conn.prepare_cached(if drafts {
        "SELECT CASE WHEN a.id IS NOT NULL AND (?2 OR p.published=0)
                     THEN a.content_lake ELSE COALESCE(b.content_lake, '') END,
                CASE WHEN a.id IS NOT NULL AND (?2 OR p.published=0) THEN a.title ELSE d.title END,
                COALESCE(p.published,1), a.id IS NOT NULL
         FROM document d
         LEFT JOIN document_publication p ON p.document_id=d.id
         LEFT JOIN document_draft a ON a.document_id=d.id
         LEFT JOIN document_body b ON b.document_id=d.id
         WHERE d.id=?1 AND d.deleted_at IS NULL"
    } else {
        "SELECT COALESCE(b.content_lake, ''), d.title, 1, 0 FROM document d
         LEFT JOIN document_body b ON b.document_id=d.id
         WHERE d.id=? AND d.deleted_at IS NULL"
    })?;
    let mut rows = if drafts {
        stmt.query(params![id, draft])?
    } else {
        stmt.query([id])?
    };
    let row = rows.next()?.ok_or("文档已删除或不存在，请刷新后重试")?;
    // Hash SQLite's borrowed text first. A cache hit does not need a second
    // copy of the document, even when the last modification time is unchanged.
    let content = row.get_ref(0)?.as_str()?;
    let tag = content_tag(content);
    let unchanged = tag.is_some() && known == tag;
    Ok(Body {
        content: (!unchanged).then(|| content.to_owned()),
        tag,
        title: row.get(1)?,
        published: row.get(2)?,
        has_draft: row.get(3)?,
    })
}

#[tauri::command]
pub async fn load_document(
    db: State<'_, Database>,
    id: i64,
    known: Option<String>,
    draft: Option<bool>,
) -> Result<Body, String> {
    db.read(move |conn| {
        let tx = conn.transaction()?;
        load_body(&tx, id, known, draft.unwrap_or_default())
    })
    .await
}

// A discarded navigation result must never affect recents. The UI acknowledges
// only accepted documents. Keep timestamps strictly ordered even within one ms.
fn record_open(conn: &Connection, id: i64) -> DbResult<()> {
    require_change(conn.execute(
        "UPDATE document SET last_opened_at = MAX(CAST(unixepoch('subsec') * 1000 AS INTEGER),
           COALESCE((SELECT last_opened_at + 1 FROM document
                     WHERE deleted_at IS NULL AND last_opened_at IS NOT NULL
                     ORDER BY last_opened_at DESC,id DESC LIMIT 1),0))
         WHERE id=? AND deleted_at IS NULL",
        [id],
    )?)
}

#[tauri::command]
pub async fn mark_opened(db: State<'_, Database>, id: i64) -> Result<(), String> {
    db.run(move |conn| record_open(conn, id)).await
}

pub(crate) fn update_title(conn: &Connection, id: i64, title: &str) -> DbResult<()> {
    require_change(conn.execute(
        "UPDATE document SET title = ?, updated_at = CAST(unixepoch('subsec') * 1000 AS INTEGER)
         WHERE id = ? AND deleted_at IS NULL",
        params![title, id],
    )?)
}

pub(crate) fn insert_imported_body(
    conn: &Connection,
    id: i64,
    content: &str,
    text: &str,
) -> DbResult<()> {
    conn.prepare_cached(
        "INSERT INTO document_body(document_id, content_lake, plain_text) VALUES (?,?,?)",
    )?
    .execute(params![id, content, text])?;
    search::insert_index(conn, id, &search::signature(text))
}

#[tauri::command]
pub async fn save_document(
    db: State<'_, Database>,
    id: i64,
    title: String,
    content: String,
    plain_text: String,
) -> Result<Option<String>, String> {
    let (content, tag) = tauri::async_runtime::spawn_blocking(move || {
        let tag = content_tag(&content);
        (content, tag)
    })
    .await
    .map_err(|error| error.to_string())?;
    db.edit_document(move |conn| publication::save_draft(conn, id, &title, &content, &plain_text))
        .await?;
    Ok(tag)
}

#[tauri::command]
pub async fn publish_document(db: State<'_, Database>, id: i64) -> Result<(), String> {
    db.edit_document(move |conn| publication::publish(conn, id))
        .await?;
    Ok(())
}

#[tauri::command]
pub async fn rename_document(
    db: State<'_, Database>,
    id: i64,
    title: String,
) -> Result<(), String> {
    db.edit_document(move |conn| {
        publication::rename(conn, id, &title)?;
        Ok(id)
    })
    .await?;
    Ok(())
}

#[tauri::command]
pub async fn move_document(
    db: State<'_, Database>,
    id: i64,
    parent_id: Option<i64>,
    before_id: Option<i64>,
    after_id: Option<i64>,
) -> Result<(), String> {
    db.run(move |conn| tree::move_branch(conn, id, parent_id, before_id, after_id))
        .await
}

#[tauri::command]
pub async fn branch_size(db: State<'_, Database>, id: i64) -> Result<i64, String> {
    db.read(move |conn| tree::size(conn, id)).await
}

#[tauri::command]
pub async fn trash_document(db: State<'_, Database>, id: i64) -> Result<(), String> {
    db.run(move |conn| tree::trash(conn, id)).await
}

#[tauri::command]
pub async fn restore_document(db: State<'_, Database>, id: i64) -> Result<bool, String> {
    db.run(move |conn| tree::restore(conn, id)).await
}

#[tauri::command]
pub async fn purge_document(
    db: State<'_, Database>,
    cache: State<'_, crate::images::ImageCache>,
    id: i64,
    keep: Option<Vec<deletion::UndoMedia>>,
) -> Result<(), String> {
    remove_resources(db, cache, Target::Trash(id), keep)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod benchmarks;
