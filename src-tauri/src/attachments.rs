use crate::store::{Database, DbResult};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tempfile::NamedTempFile;

pub(crate) const SCHEMA: &str = include_str!("attachments.sql");
const CHUNK_SIZE: usize = 1024 * 1024;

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
    let digest: sha2::digest::Output<Sha256> = digest.into();
    let id = format!("{digest:x}");

    // The importer may already hold a transaction for the entire book.
    db.execute_batch("SAVEPOINT import_attachment")?;
    let result = insert(db, &id, filename(name), path).and_then(|()| {
        db.execute_batch("RELEASE import_attachment")?;
        Ok(id)
    });
    if result.is_err() {
        let _ = db.execute_batch("ROLLBACK TO import_attachment; RELEASE import_attachment");
    }
    result
}

fn insert(db: &Connection, id: &str, name: &str, path: &Path) -> DbResult<()> {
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
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err("附件不是普通文件".into());
    }
    let mut file = File::open(path)?;
    let row = db.last_insert_rowid();
    let mut stmt =
        db.prepare_cached("INSERT INTO attachment_chunk(attachment_id, data) VALUES (?, ?)")?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; metadata.len().clamp(1, CHUNK_SIZE as u64) as usize];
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
) -> Result<bool, String> {
    let key = id.clone();
    let (_, name) = db.read(move |conn| find(conn, &key)).await?;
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
