use crate::store::{publication, validate_tree, DbResult};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

// Lake serializes an image as a <card name="image" ...> with an
// encodeURIComponent-encoded JSON payload. Limit scanning to image tags so a
// pasted URL in prose or code does not require an image row.
pub(crate) fn local_source(tag: &str) -> Option<&str> {
    const ENCODED: &str = "%22src%22%3A%22qimo%3A%2F%2Flocalhost%2Fimages%2F";
    const RAW: &str = "qimo://localhost/images/";
    if tag.starts_with("card ") && tag.contains("name=\"image\"") {
        tag.split_once(ENCODED)
            .or_else(|| tag.split_once(RAW))
            .map(|(_, tail)| tail)
    } else if tag.starts_with("img ") {
        tag.split_once("src=\"")?.1.strip_prefix(RAW)
    } else {
        None
    }
}

pub(crate) fn attachment_id(tag: &str) -> Option<&str> {
    let link = if tag.starts_with("a ") {
        tag.split_once("href=\"https://qimo.invalid/attachments/")?
            .1
    } else if tag.starts_with("card ")
        && (tag.contains("name=\"file\"")
            || tag.contains("name=\"attachment\"")
            || tag.contains("name=\"localdoc\""))
    {
        tag.split_once("https%3A%2F%2Fqimo.invalid%2Fattachments%2F")
            .or_else(|| tag.split_once("https%3A%2F%2Fqimo%2Einvalid%2Fattachments%2F"))
            .or_else(|| tag.split_once("https://qimo.invalid/attachments/"))?
            .1
    } else {
        return None;
    };
    let id = link.get(..64)?;
    let suffix = &link[64..];
    (id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && ["\"", "?", "%22", "%3F", "&quot;"]
            .iter()
            .any(|s| suffix.starts_with(s)))
    .then_some(id)
}

// Check every local media reference including those in the trash. A BLOB is
// never fetched by this pass. It also runs before generating a user backup.
pub(super) fn references(conn: &Connection) -> DbResult<()> {
    validate_tree(conn)?;
    let mut docs = if publication::installed(conn)? {
        if conn
            .prepare(
                "SELECT 1 FROM document_publication p WHERE p.published=0
                 AND NOT EXISTS (SELECT 1 FROM document_draft a WHERE a.document_id=p.document_id)",
            )?
            .exists([])?
        {
            return Err("未发布文档缺少草稿，无法安全迁移资料库".into());
        }
        conn.prepare(
            "SELECT document_id, content_lake FROM document_body
             UNION ALL SELECT document_id, content_lake FROM document_draft",
        )?
    } else {
        conn.prepare("SELECT document_id, content_lake FROM document_body")?
    };
    let mut images = conn.prepare("SELECT 1 FROM image WHERE id=?")?;
    let mut attachments = conn
        .table_exists(None, "attachment")?
        .then(|| conn.prepare("SELECT 1 FROM attachment WHERE sha256=?"))
        .transpose()?;
    let mut rows = docs.query([])?;
    while let Some(row) = rows.next()? {
        let doc = row.get::<_, i64>(0)?;
        let lake = row.get_ref(1)?.as_str()?;
        for element in lake.split('<').skip(1) {
            let Some((tag, _)) = element.split_once('>') else {
                continue;
            };
            if let Some(id) = attachment_id(tag) {
                let exists = match &mut attachments {
                    Some(stmt) => stmt.exists([id])?,
                    None => false,
                };
                if !exists {
                    return Err(format!("文档 {doc} 引用的附件缺失，无法安全迁移资料库").into());
                }
                continue;
            }
            let Some(source) = local_source(tag) else {
                continue;
            };
            let digits = source
                .split(|ch: char| !ch.is_ascii_digit())
                .next()
                .unwrap_or_default();
            let id: i64 = digits
                .parse()
                .map_err(|_| format!("文档 {doc} 含无效的本地图片地址"))?;
            if !images.exists([id])? {
                return Err(format!("文档 {doc} 引用的原图 {id} 缺失，无法安全迁移资料库").into());
            }
        }
    }
    Ok(())
}

// SQLite integrity_check validates B-tree structure but not arbitrary changes
// within an image. Hash one chunk at a time before replacing any active data.
pub(super) fn originals(conn: &Connection) -> DbResult<()> {
    let mut stmt = conn.prepare("SELECT id, sha256 FROM image ORDER BY id")?;
    let mut rows = stmt.query([])?;
    let mut chunk = vec![0; 1024 * 1024];
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        let digest = row.get_ref(1)?.as_blob()?;
        let blob = conn.blob_open("main", "image", "data", id, true)?;
        let mut sha = Sha256::new();
        for start in (0..blob.len()).step_by(chunk.len()) {
            let size = (blob.len() - start).min(chunk.len());
            blob.read_at_exact(&mut chunk[..size], start)?;
            sha.update(&chunk[..size]);
        }
        if blob.is_empty() || sha.finalize()[..] != digest[..] {
            return Err(format!("备份中的原图 {id} 内容校验失败，当前资料库未更改").into());
        }
    }
    Ok(())
}
