#[cfg(test)]
mod tests;
mod validation;
pub(crate) use validation::{attachment_id, local_source};

use crate::store::{initialize, version, Database, DbResult};
use rusqlite::{
    backup::{Backup, StepResult},
    Connection, OpenFlags,
};
use std::{
    fs::File,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

type Progress<'a> = &'a dyn Fn(&str);

fn timestamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn copy_database(
    source: &Connection,
    destination: &mut Connection,
    label: &str,
    progress: Progress<'_>,
) -> DbResult<()> {
    progress(label);
    let mut previous = -1;
    let transfer = Backup::new(source, destination)?;
    // Lock contention is bounded by SQLite's busy_timeout. Never spin indefinitely.
    loop {
        match transfer.step(1024)? {
            StepResult::Done => return Ok(()),
            StepResult::More => {
                let pages = transfer.progress();
                if pages.pagecount > 0 {
                    let percent = i64::from(pages.pagecount - pages.remaining) * 100
                        / i64::from(pages.pagecount);
                    if percent != previous {
                        progress(&format!("{label} {percent}%"));
                        previous = percent;
                    }
                }
                std::thread::yield_now();
            }
            _ => return Err("数据库正在使用，无法完成复制，请稍后再试".into()),
        }
    }
}

fn snapshot(conn: &Connection, path: &Path, label: &str, progress: Progress<'_>) -> DbResult<()> {
    // Never overwrite another backup, the running database, or a link to it.
    if let Err(error) = File::create_new(path) {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            return Err("文件已存在，请选择新的备份文件名".into());
        }
        return Err(error.into());
    }
    let result = (|| {
        let mut destination = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        copy_database(conn, &mut destination, label, progress)?;
        // Publish a self-contained database, even when the source uses WAL.
        destination.execute_batch("PRAGMA journal_mode = DELETE;")?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

fn restore(
    conn: &mut Connection,
    source_path: &Path,
    safety_copy: &Path,
    progress: Progress<'_>,
) -> DbResult<()> {
    let mut source = Connection::open_with_flags(source_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.execute_batch("PRAGMA trusted_schema = OFF;")?;
    let source = source.transaction()?;
    let schema_version = version(&source).map_err(|err| format!("无法识别备份文件（{err}）"))?;
    if schema_version == 0 {
        return Err("不能从空文件恢复资料库".into());
    }
    progress("正在检查备份完整性…");
    let integrity: String = source.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" || source.prepare("PRAGMA foreign_key_check")?.exists([])? {
        return Err("备份数据不完整，恢复已取消".into());
    }
    // Upgrade a copy only. A failed migration cannot modify either user's file.
    let mut staged;
    let ready: &Connection = if schema_version == 1 {
        staged = Connection::open("")?;
        copy_database(&source, &mut staged, "正在升级旧版备份", progress)?;
        initialize(&mut staged)?;
        &staged
    } else {
        &source
    };
    progress("正在检查文档、图片和附件引用…");
    validation::references(ready)?;
    crate::store::book_icon::verify_all(ready)?;
    progress("正在逐张校验原图…");
    validation::originals(ready)?;
    progress("正在校验附件…");
    crate::attachments::verify_all(ready)?;
    snapshot(conn, safety_copy, "正在创建安全副本", progress)
        .map_err(|err| format!("无法创建安全副本，已取消恢复（{err}）"))?;
    crate::store::reset_media_index(conn)?;
    copy_database(ready, conn, "正在恢复资料库", progress)
}

#[tauri::command]
pub async fn backup_database(app: AppHandle, db: State<'_, Database>) -> Result<bool, String> {
    let file = app
        .dialog()
        .file()
        .set_title("备份栖墨知识库")
        .add_filter("栖墨数据库", &["db"])
        .set_file_name(format!("栖墨-{}.db", timestamp()))
        .blocking_save_file();
    let Some(file) = file else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|error| error.to_string())?;
    db.read(move |conn| {
        let tx = conn.transaction()?;
        let progress = |message: &str| {
            let _ = app.emit("qimo-transfer", message);
        };
        progress("正在检查文档、图片和附件引用…");
        validation::references(&tx)?;
        crate::store::book_icon::verify_all(&tx)?;
        snapshot(&tx, &path, "正在备份资料库", &progress)
    })
    .await?;
    Ok(true)
}

#[tauri::command]
pub async fn restore_database(app: AppHandle, db: State<'_, Database>) -> Result<bool, String> {
    let file = app
        .dialog()
        .file()
        .set_title("选择栖墨备份")
        .add_filter("栖墨数据库", &["db"])
        .blocking_pick_file();
    let Some(file) = file else {
        return Ok(false);
    };
    let source = file.into_path().map_err(|error| error.to_string())?;
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    let safety_copy = directory.join(format!("栖墨-恢复前-{}.db", timestamp()));
    db.restore(move |conn| {
        if source.canonicalize()? == directory.join("qimo.db").canonicalize()? {
            return Err("不能把正在使用的数据库作为恢复来源".into());
        }
        restore(conn, &source, &safety_copy, &|message| {
            let _ = app.emit("qimo-transfer", message);
        })
    })
    .await?;
    Ok(true)
}
