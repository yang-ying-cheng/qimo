use crate::store::{Database, DbResult};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tempfile::NamedTempFile;

pub(crate) const SCHEMA: &str = include_str!("attachments.sql");
const CHUNK_SIZE: usize = 1024 * 1024;
pub mod upload;

// The digest identifies the bytes. Each document owns its own display name.
pub(crate) fn named_url(link: &str, name: &str) -> String {
    format!(
        "{link}?name={}",
        utf8_percent_encode(filename(name), NON_ALPHANUMERIC)
    )
}

pub(crate) fn reference_name(link: &str) -> Option<String> {
    let query = link.split('#').next()?.split_once('?')?.1;
    let name = query
        .split('&')
        .find_map(|part| part.strip_prefix("name="))?;
    let name = percent_decode_str(name).decode_utf8().ok()?;
    Some(filename(&name).to_owned())
}

// Legacy URLs did not record the filename. If the bytes are used across
// books, the only name in SQLite may identify someone else's document.
// Scan only on the first such URL, once per export, without reading any BLOB.
#[derive(Default)]
pub(crate) struct LegacyNames(Option<HashSet<String>>);

impl LegacyNames {
    pub(crate) fn resolve(
        &mut self,
        db: &Connection,
        id: &str,
        original: String,
    ) -> DbResult<String> {
        if self.0.is_none() {
            let mut shared = HashSet::new();
            if db
                .prepare("SELECT 1 FROM knowledge_base LIMIT 1 OFFSET 1")?
                .exists([])?
            {
                let mut owners = HashMap::new();
                for table in ["document_body", "document_draft"] {
                    if table == "document_draft" && !crate::store::publication::installed(db)? {
                        continue;
                    }
                    let mut stmt = db.prepare(&format!(
                        "SELECT d.base_id,b.content_lake FROM {table} b JOIN document d
                         ON d.id=b.document_id WHERE instr(b.content_lake,'attachments')>0"
                    ))?;
                    let mut rows = stmt.query([])?;
                    while let Some(row) = rows.next()? {
                        let book: i64 = row.get(0)?;
                        let body = row.get_ref(1)?.as_str()?;
                        for key in body.split('<').filter_map(crate::backup::attachment_id) {
                            let owner = owners.entry(key.to_owned()).or_insert(book);
                            if *owner != book {
                                shared.insert(key.to_owned());
                            }
                        }
                    }
                }
            }
            self.0 = Some(shared);
        }
        if self.0.as_ref().is_some_and(|ids| ids.contains(id)) {
            let mut name = format!("附件-{}", &id[..8]);
            if let Some(ext) = Path::new(&original)
                .extension()
                .and_then(|s| s.to_str())
                .filter(|ext| ext.len() <= 10 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
            {
                name.push('.');
                name.push_str(ext);
            }
            return Ok(name);
        }
        Ok(original)
    }
}

pub(crate) fn tag_name(tag: &str) -> Option<String> {
    let link = tag.split_once("qimo.invalid/attachments/").map(|(_, s)| s);
    if let Some(link) = link {
        return reference_name(link.split('"').next()?);
    }
    let tag = percent_decode_str(tag).decode_utf8().ok()?;
    let (_, link) = tag.split_once("qimo.invalid/attachments/")?;
    reference_name(link.split('"').next()?)
}

// A filename from an imported archive or restored database is never a path.
fn filename(name: &str) -> &str {
    let leaf = name.rsplit(['/', '\\', ':']).next().unwrap_or("").trim();
    if matches!(leaf, "" | "." | "..") || leaf.chars().any(char::is_control) {
        "附件"
    } else {
        leaf
    }
}

#[cfg(test)]
pub(crate) fn store(db: &Connection, name: &str, path: &Path) -> DbResult<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    store_prehashed(db, name, path, hash.finalize().into())
}

pub(crate) fn store_prehashed(
    db: &Connection,
    name: &str,
    path: &Path,
    digest: [u8; 32],
) -> DbResult<String> {
    store_stream(db, name, digest, || {
        if !path.symlink_metadata()?.is_file() {
            return Err("附件不是普通文件".into());
        }
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok((file, len))
    })
}

fn store_stream<R: Read>(
    db: &Connection,
    name: &str,
    digest: [u8; 32],
    source: impl FnOnce() -> DbResult<(R, u64)>,
) -> DbResult<String> {
    let digest: sha2::digest::Output<Sha256> = digest.into();
    let id = format!("{digest:x}");

    // The importer may already hold a transaction for the entire book.
    db.execute_batch("SAVEPOINT import_attachment")?;
    let result = insert(db, &id, filename(name), source).and_then(|()| {
        db.execute_batch("RELEASE import_attachment")?;
        Ok(id)
    });
    if result.is_err() {
        let _ = db.execute_batch("ROLLBACK TO import_attachment; RELEASE import_attachment");
    }
    result
}

fn insert<R: Read>(
    db: &Connection,
    id: &str,
    name: &str,
    source: impl FnOnce() -> DbResult<(R, u64)>,
) -> DbResult<()> {
    if !db.table_exists(None, "attachment")? {
        db.execute_batch(SCHEMA)?;
    }
    let added = db
        .prepare_cached(
            "INSERT INTO attachment(sha256, name) VALUES (?, ?) ON CONFLICT(sha256) DO NOTHING",
        )?
        .execute([id, name])?;
    if added == 0 {
        return Ok(());
    }
    // A duplicate needs no file read. Verify new content while streaming it into SQLite.
    let (mut file, len) = source()?;
    let row = db.last_insert_rowid();
    let mut stmt =
        db.prepare_cached("INSERT INTO attachment_chunk(attachment_id, data) VALUES (?, ?)")?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; len.clamp(1, CHUNK_SIZE as u64) as usize];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        stmt.execute(params![row, &buffer[..n]])?;
    }
    if format!("{:x}", hash.finalize()) != id {
        return Err("附件在导入过程中被修改，请重新导入".into());
    }
    Ok(())
}

pub(crate) fn find(db: &Connection, id: &str) -> DbResult<(i64, String)> {
    if db.table_exists(None, "attachment")? {
        if let Some(value) = db
            .prepare_cached("SELECT id, name FROM attachment WHERE sha256=?")?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?
        {
            return Ok(value);
        }
    }
    Err("当前资料库中找不到此附件".into())
}

pub(crate) fn copy(db: &Connection, row: i64, id: &str, mut output: impl Write) -> DbResult<()> {
    let mut stmt =
        db.prepare_cached("SELECT data FROM attachment_chunk WHERE attachment_id=? ORDER BY id")?;
    let mut chunks = stmt.query([row])?;
    let mut hash = Sha256::new();
    while let Some(chunk) = chunks.next()? {
        let data = chunk.get_ref(0)?.as_blob()?;
        hash.update(data);
        output.write_all(data)?;
    }
    if format!("{:x}", hash.finalize()) != id {
        return Err(format!("附件 {row} 内容校验失败").into());
    }
    Ok(())
}

pub(crate) fn verify_all(db: &Connection) -> DbResult<()> {
    if db.table_exists(None, "attachment")? {
        let mut stmt = db.prepare("SELECT id, sha256 FROM attachment")?;
        let mut attachments = stmt.query([])?;
        while let Some(row) = attachments.next()? {
            copy(db, row.get(0)?, row.get_ref(1)?.as_str()?, io::sink())?;
        }
    }
    Ok(())
}

fn export(db: &Connection, id: &str, path: &Path) -> DbResult<()> {
    // A restore can run while the save dialog is open. Look up the hash again.
    let (row, _) = find(db, id)?;
    let mut file = NamedTempFile::new_in(path.parent().ok_or("附件导出路径无效")?)?;
    copy(db, row, id, &mut file)?;
    file.as_file().sync_all()?;
    // Only publish a complete, verified file. Never overwrite a library or a symlink.
    match file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
            Err("文件已存在，请选择新的文件名".into())
        }
        Err(err) => Err(err.error.into()),
    }
}

#[tauri::command]
pub async fn export_attachment(
    app: AppHandle,
    db: State<'_, Database>,
    id: String,
    name: Option<String>,
) -> Result<bool, String> {
    let key = id.clone();
    let name = db
        .read(move |conn| {
            let (_, original) = find(conn, &key)?;
            match name {
                Some(name) => Ok(name),
                None => LegacyNames::default().resolve(conn, &key, original),
            }
        })
        .await?;
    let Some(destination) = app
        .dialog()
        .file()
        .set_title("附件另存为")
        .set_file_name(filename(&name))
        .blocking_save_file()
    else {
        return Ok(false);
    };
    let path = destination.into_path().map_err(|err| err.to_string())?;
    db.read(move |conn| export(conn, &id, &path)).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{store, test_support::Scratch};
    use std::fs;

    #[test]
    fn prehashed_attachment_rejects_modified_file_without_aborting_book() -> DbResult<()> {
        let scratch = Scratch::new("prehashed-attachment")?;
        let path = scratch.0.join("input");
        let digest = Sha256::digest(b"original").into();
        let mut db = Connection::open_in_memory()?;
        store::initialize(&mut db)?;
        let tx = db.transaction()?;
        fs::write(&path, b"modified")?;
        assert!(store_prehashed(&tx, "input", &path, digest).is_err());
        assert!(!tx.table_exists(None, "attachment")?);
        fs::write(&path, b"original")?;
        let id = store_prehashed(&tx, "input", &path, digest)?;
        tx.commit()?;
        assert_eq!(id, format!("{:x}", Sha256::digest(b"original")));
        verify_all(&db)
    }

    #[test]
    fn attachment_chunks_deduplicate_and_round_trip() -> DbResult<()> {
        let scratch = Scratch::new("attachment")?;
        let path = scratch.0.join("book.db");
        let source = scratch.0.join("input");
        let target = scratch.0.join("output");
        let mut bytes = vec![7; CHUNK_SIZE * 2 + 13];
        bytes[CHUNK_SIZE] = 12;
        fs::write(&source, &bytes)?;
        let mut db = Connection::open(&path)?;
        store::initialize(&mut db)?;
        assert_eq!(store::version(&db)?, 2);
        let tx = db.transaction()?;
        let id = store(&tx, "../资料.bin", &source)?;
        assert_eq!(id, format!("{:x}", Sha256::digest(&bytes)));
        assert_eq!(id, store(&tx, "副本.bin", &source)?);
        tx.commit()?;
        drop(db);

        let mut db = Connection::open(&path)?;
        store::initialize(&mut db)?;
        assert_eq!(store::version(&db)?, 3);
        assert_eq!(find(&db, &id)?.1, "资料.bin");
        let chunks: i64 =
            db.query_row("SELECT count(*) FROM attachment_chunk", [], |r| r.get(0))?;
        assert_eq!(chunks, 3);
        export(&db, &id, &target)?;
        assert_eq!(fs::read(&target)?, bytes);
        assert!(export(&db, &id, &source).is_err());
        assert_eq!(fs::read(&source)?, bytes);
        db.execute("DELETE FROM attachment_chunk WHERE id=2", [])?;
        let partial = scratch.0.join("partial");
        assert!(export(&db, &id, &partial).is_err());
        assert!(!partial.exists());
        Ok(())
    }

    #[test]
    fn attachment_schema_rolls_back_with_book_and_supports_empty_files() -> DbResult<()> {
        let scratch = Scratch::new("empty-attachment")?;
        let path = scratch.0.join("empty");
        File::create(&path)?;
        let mut db = Connection::open_in_memory()?;
        store::initialize(&mut db)?;
        let tx = db.transaction()?;
        let id = store(&tx, "empty", &path)?;
        tx.rollback()?;
        assert_eq!(store::version(&db)?, 2);
        assert!(find(&db, &id).is_err());
        assert_eq!(store(&db, "empty", &path)?, id);
        let output = scratch.0.join("empty-copy");
        export(&db, &id, &output)?;
        assert_eq!(fs::metadata(output)?.len(), 0);
        Ok(())
    }
}

#[cfg(test)]
mod reference_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_shared_links_do_not_disclose_another_books_filename() -> DbResult<()> {
        let mut db = Connection::open_in_memory()?;
        crate::store::initialize(&mut db)?;
        db.execute_batch(
            "INSERT INTO knowledge_base(name) VALUES ('私密'),('公开');
             INSERT INTO document(base_id) VALUES(1),(2);",
        )?;
        let key = "1".repeat(64);
        let link = format!("https://qimo.invalid/attachments/{key}");
        let html = format!(r#"<a href="{link}">下载</a>"#);
        db.execute(
            "INSERT INTO document_body(document_id, content_lake, plain_text) VALUES (1,?,'')",
            [&html],
        )?;
        let old_name = "私人资料.txt";
        assert_eq!(
            LegacyNames::default().resolve(&db, &key, old_name.into())?,
            old_name
        );
        db.execute(
            "INSERT INTO document_body(document_id, content_lake, plain_text) VALUES (2,?,'')",
            [&html],
        )?;
        assert_eq!(
            LegacyNames::default().resolve(&db, &key, old_name.into())?,
            "附件-11111111.txt"
        );
        let name = "公开 #1&%.txt";
        let url = named_url(&link, name);
        let value = crate::lakebook::encode_card(&json!({"src":url}));
        for tag in [
            format!(r#"a href="{url}""#),
            format!(r#"card name="file" value="{value}""#),
        ] {
            assert_eq!(crate::backup::attachment_id(&tag), Some(key.as_str()));
            assert_eq!(tag_name(&tag).as_deref(), Some(name));
        }
        Ok(())
    }
}
