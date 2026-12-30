use super::{publication, tree, Database, DbResult, Document};
use crate::backup::{attachment_id, local_source};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::{
    collections::HashSet,
    io::{BufRead, BufReader, Read},
};
use tauri::State;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentInfo {
    title: String,
    path: String,
    book: String,
    created_at: Option<i64>,
    updated_at: i64,
    characters: usize,
    images: usize,
    attachments: usize,
    bytes: u64,
}

const CHUNK: usize = 64 * 1024;

// Count occurrences for the document, but charge a shared asset's bytes only
// once. SQLite length(BLOB) reads the size without loading the actual file.
fn measure_body(conn: &Connection, body: i64, info: &mut DocumentInfo) -> DbResult<()> {
    let mut text = conn.blob_open("main", "document_body", "plain_text", body, true)?;
    let mut buffer = [0; CHUNK];
    loop {
        let n = text.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        // UTF-8 leading bytes include embedded NULs and handle split characters.
        info.characters += buffer[..n].iter().filter(|&&b| b & 0xc0 != 0x80).count();
    }

    let lake = conn.blob_open("main", "document_body", "content_lake", body, true)?;
    info.bytes = lake.len() as u64;
    let mut reader = BufReader::with_capacity(CHUNK, lake);
    let mut tag = Vec::new();
    let mut images = HashSet::new();
    let mut files = HashSet::new();
    while reader.skip_until(b'<')? != 0 {
        tag.clear();
        reader.read_until(b'>', &mut tag)?;
        let tag = std::str::from_utf8(&tag)?;
        if let Some(file) = attachment_id(tag) {
            info.attachments += 1;
            if !files.contains(file) {
                files.insert(file.to_owned());
            }
        } else if let Some(source) = local_source(tag) {
            let digits = source
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap_or_default();
            if let Ok(id) = digits.parse::<i64>() {
                info.images += 1;
                images.insert(id);
            }
        }
    }

    let mut image_size = conn.prepare("SELECT length(data) FROM image WHERE id=?")?;
    for id in images {
        info.bytes += image_size
            .query_row([id], |r| r.get::<_, u64>(0))
            .optional()?
            .unwrap_or_default();
    }
    if !files.is_empty() && conn.table_exists(None, "attachment")? {
        let mut file_size = conn.prepare(
            "SELECT COALESCE(SUM(length(c.data)),0) FROM attachment a
             JOIN attachment_chunk c ON c.attachment_id=a.id WHERE a.sha256=?",
        )?;
        for hash in files {
            info.bytes += file_size.query_row([hash], |r| r.get::<_, u64>(0))?;
        }
    }
    Ok(())
}

fn info(conn: &Connection, id: i64) -> DbResult<DocumentInfo> {
    if !publication::is_published(conn, id)? {
        return Err("文档尚未发布".into());
    }
    let mut parents = tree::ancestors(conn, id)?;
    let doc = parents.pop().ok_or("文档不存在")?;
    let mut result = DocumentInfo {
        title: doc.title,
        path: parents
            .into_iter()
            .map(|d| d.title)
            .collect::<Vec<_>>()
            .join(" / "),
        book: conn.query_row(
            "SELECT name FROM knowledge_base WHERE id=?",
            [doc.base_id],
            |r| r.get(0),
        )?,
        created_at: publication::created_at(conn, id)?,
        updated_at: doc.updated_at,
        ..DocumentInfo::default()
    };
    let body = conn
        .query_row(
            "SELECT id FROM document_body WHERE document_id=?",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(body) = body {
        measure_body(conn, body, &mut result)?;
    }
    Ok(result)
}

fn duplicate(conn: &mut Connection, id: i64) -> DbResult<i64> {
    let tx = conn.transaction()?;
    if !publication::is_published(&tx, id)? {
        return Err("请先发布文档再复制".into());
    }
    let doc = Document::get(&tx, id)?;
    let copy = tree::create(&tx, doc.base_id, doc.parent_id)?;
    super::update_title(&tx, copy, &format!("{}（副本）", doc.title))?;
    // Copy only the published snapshot and its matching search signature.
    // Media keys still refer to the same immutable rows.
    tx.execute(
        "INSERT INTO document_body(document_id,content_lake,plain_text)
         SELECT ?1,content_lake,plain_text FROM document_body WHERE document_id=?2",
        params![copy, id],
    )?;
    tx.execute(
        "INSERT INTO document_search(document_id,signature)
         SELECT ?1,signature FROM document_search WHERE document_id=?2",
        params![copy, id],
    )?;
    publication::track_copy(&tx, copy)?;
    tx.commit()?;
    Ok(copy)
}

#[tauri::command]
pub async fn document_info(db: State<'_, Database>, id: i64) -> Result<DocumentInfo, String> {
    db.read(move |conn| {
        let tx = conn.transaction()?;
        info(&tx, id)
    })
    .await
}

#[tauri::command]
pub async fn duplicate_document(db: State<'_, Database>, id: i64) -> Result<i64, String> {
    db.edit_document(move |conn| duplicate(conn, id)).await
}

#[tauri::command]
pub async fn relocate_document(
    db: State<'_, Database>,
    id: i64,
    base_id: i64,
    parent_id: Option<i64>,
) -> Result<(), String> {
    db.run(move |conn| tree::relocate(conn, id, base_id, parent_id))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{initialize, insert_imported_body, search, update_title};

    fn fixture() -> DbResult<Connection> {
        let mut db = Connection::open_in_memory()?;
        initialize(&mut db)?;
        db.execute(
            "INSERT INTO knowledge_base(name) VALUES ('工作'),('生活')",
            [],
        )?;
        Ok(db)
    }

    #[test]
    fn info_counts_local_references_and_deduplicates_their_bytes() -> DbResult<()> {
        let mut db = fixture()?;
        let parent = tree::create(&db, 1, None)?;
        let doc = tree::create(&db, 1, Some(parent))?;
        update_title(&db, parent, "笔记")?;
        update_title(&db, doc, "记录")?;
        db.execute_batch(crate::attachments::SCHEMA)?;
        let hash = "a".repeat(64);
        db.execute(
            "INSERT INTO attachment(sha256,name) VALUES (?,'文件')",
            [&hash],
        )?;
        db.execute_batch(
            "INSERT INTO attachment_chunk(attachment_id,data) VALUES (1,zeroblob(17)),(1,zeroblob(8));
             INSERT INTO image(sha256,mime_type,data) VALUES (zeroblob(32),'image/png',zeroblob(200));"
        )?;
        let lake = format!(
            r#"<p>{}qimo://localhost/images/1</p>
               <img src="qimo://localhost/images/1?width=10"/>
               <card name="image" value="%22src%22%3A%22qimo%3A%2F%2Flocalhost%2Fimages%2F1%22" />
               <a href="https://qimo.invalid/attachments/{hash}">A</a>
               <a href="https://qimo.invalid/attachments/{hash}">B</a>"#,
            "x".repeat(CHUNK - 20)
        );
        let text = format!("{}中文🦀\0A", "a".repeat(CHUNK - 1));
        insert_imported_body(&db, doc, &lake, &text)?;
        let stats = info(&db, doc)?;
        assert_eq!(stats.created_at, None);
        assert_eq!(stats.book, "工作");
        assert_eq!(stats.path, "笔记");
        assert_eq!(stats.title, "记录");
        assert_eq!(stats.characters, text.chars().count());
        assert_eq!((stats.images, stats.attachments), (2, 2));
        assert_eq!(stats.bytes, lake.len() as u64 + 225);

        let copy = duplicate(&mut db, doc)?;
        db.execute("DELETE FROM document WHERE id=?", [doc])?;
        let stats = info(&db, copy)?;
        assert_eq!(stats.bytes, lake.len() as u64 + 225);
        assert!(stats.created_at.is_some());
        Ok(())
    }

    #[test]
    fn duplicate_copies_only_the_published_snapshot_with_a_new_index_entry() -> DbResult<()> {
        let mut db = fixture()?;
        let parent = tree::create(&db, 1, None)?;
        let doc = publication::create(&mut db, 1, Some(parent))?;
        publication::save_draft(&mut db, doc, "标题", "<p>正文</p>", "正文")?;
        assert!(duplicate(&mut db, doc).is_err());
        publication::publish(&mut db, doc)?;
        tree::create(&db, 1, Some(doc))?;
        publication::save_draft(&mut db, doc, "未发布", "<p>草稿</p>", "草稿")?;

        let copy = duplicate(&mut db, doc)?;
        let entry = Document::get(&db, copy)?;
        assert_eq!(entry.title, "标题（副本）");
        assert_eq!(entry.parent_id, Some(parent));
        assert!(!entry.has_children);
        assert!(publication::is_published(&db, copy)?);
        assert_eq!(search::search(&db, "正文", 0)?.len(), 2);
        publication::publish(&mut db, doc)?;
        let found = search::search(&db, "正文", 0)?;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].doc.id, copy);
        assert_eq!(info(&db, copy)?.title, "标题（副本）");
        tree::trash(&db, copy)?;
        assert!(duplicate(&mut db, copy).is_err());
        assert!(info(&db, copy).is_err());
        Ok(())
    }

    #[test]
    fn relocation_moves_live_descendants_and_preserves_trash() -> DbResult<()> {
        let mut db = fixture()?;
        let root = tree::create(&db, 1, None)?;
        let child = tree::create(&db, 1, Some(root))?;
        let trashed = tree::create(&db, 1, Some(child))?;
        let leaf = tree::create(&db, 1, Some(trashed))?;
        let detached = tree::create(&db, 1, Some(root))?;
        let target = tree::create(&db, 2, None)?;
        tree::create(&db, 2, Some(target))?;
        update_title(&db, target, "目标")?;
        update_title(&db, root, "资料")?;
        insert_imported_body(&db, child, "<p>搜索</p>", "搜索")?;
        tree::trash(&db, trashed)?;
        tree::trash(&db, detached)?;

        for (book, parent) in [
            (1, Some(root)),
            (1, Some(child)),
            (1, Some(trashed)),
            (1, Some(target)),
            (2, Some(child)),
            (3, None),
        ] {
            assert!(tree::relocate(&mut db, root, book, parent).is_err());
        }
        assert!(tree::relocate(&mut db, trashed, 2, None).is_err());
        assert_eq!(tree::size(&db, root)?, 2);
        tree::relocate(&mut db, root, 2, Some(target))?;
        tree::validate_tree(&db)?;
        assert_eq!(tree::children(&db, 2, Some(target), None)?[1].id, root);
        assert_eq!(Document::get(&db, child)?.base_id, 2);
        assert_eq!(
            search::search(&db, "搜索", 0)?[0].path,
            "生活 / 目标 / 资料"
        );
        assert!(tree::restore(&mut db, trashed)?);
        let restored = Document::get(&db, trashed)?;
        assert_eq!((restored.base_id, restored.parent_id), (1, None));
        assert_eq!(Document::get(&db, leaf)?.parent_id, Some(trashed));
        tree::relocate(&mut db, root, 2, None)?;
        assert_eq!(info(&db, child)?.path, "资料");
        tree::relocate(&mut db, root, 1, None)?;
        assert_eq!(Document::get(&db, child)?.base_id, 1);
        assert!(!tree::restore(&mut db, detached)?);
        assert_eq!(Document::get(&db, detached)?.parent_id, Some(root));
        tree::validate_tree(&db)
    }
}
