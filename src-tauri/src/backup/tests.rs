use super::*;
use crate::test_support::Scratch;

#[test]
fn snapshot_round_trip_includes_text_and_images() -> DbResult<()> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch(include_str!("../schema.sql"))?;
    conn.execute_batch(
        "INSERT INTO knowledge_base (name) VALUES ('测试');
         INSERT INTO document (base_id) VALUES (1);
         INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (1, '图文内容','图文内容');",
    )?;
    insert_image(&conn, &[0x89, 0xab])?;
    let scratch = Scratch::new("snapshot")?;
    let backup = scratch.0.join("backup.db");
    let safety_copy = scratch.0.join("before-restore.db");
    snapshot(&conn, &backup, "备份", &|_| {})?;
    assert!(snapshot(&conn, &backup, "备份", &|_| {}).is_err());
    conn.execute_batch("DELETE FROM document; DELETE FROM image;")?;
    restore(&mut conn, &backup, &safety_copy, &|_| {})?;
    let (text, bytes): (String, Vec<u8>) = conn.query_row(
        "SELECT content_lake, data FROM document_body CROSS JOIN image",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(text, "图文内容");
    assert_eq!(bytes, [0x89, 0xab]);

    let prior = Connection::open_with_flags(&safety_copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let count: i64 = prior.query_row("SELECT COUNT(*) FROM document", [], |row| row.get(0))?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
fn restore_v1_into_wal_does_not_upgrade_the_selected_file() -> DbResult<()> {
    let scratch = Scratch::new("upgrade")?;
    let backup = scratch.0.join("v1.db");
    let safety_copy = scratch.0.join("safety.db");
    let mut conn = Connection::open(scratch.0.join("active.db"))?;
    initialize(&mut conn)?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; INSERT INTO knowledge_base(name) VALUES ('现有');",
    )?;

    let legacy = Connection::open(&backup)?;
    legacy.execute_batch(include_str!("../store/v1.sql"))?;
    legacy.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('备份');
         INSERT INTO document(base_id,content_lake,plain_text) VALUES (1,'<p>离线</p>','离线');",
    )?;
    drop(legacy);
    let bytes = std::fs::read(&backup)?;
    restore(&mut conn, &backup, &safety_copy, &|_| {})?;
    assert_eq!(std::fs::read(&backup)?, bytes);
    assert_eq!(version(&conn)?, 2);
    assert!(conn
        .prepare("SELECT 1 FROM document_search WHERE document_id=1")?
        .exists([])?);
    let prior = Connection::open_with_flags(&safety_copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert!(prior
        .prepare("SELECT 1 FROM knowledge_base WHERE name='现有'")?
        .exists([])?);
    assert_eq!(
        prior.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))?,
        "delete"
    );
    Ok(())
}

#[test]
fn snapshot_from_reader_is_consistent_during_a_concurrent_write() -> DbResult<()> {
    let scratch = Scratch::new("concurrency")?;
    let database = Database::open(&scratch.0.join("active.db"))?;
    let backup = scratch.0.join("snapshot.db");
    let target = backup.clone();
    let safety = scratch.0.join("safety.db");
    tauri::async_runtime::block_on(async {
        database
            .run(|db| {
                db.execute("INSERT INTO knowledge_base(name) VALUES ('初始')", [])?;
                Ok(())
            })
            .await?;
        let writer = database.clone();
        database
            .read(move |db| {
                let tx = db.transaction()?;
                assert!(tx
                    .prepare("SELECT 1 FROM knowledge_base WHERE name='初始'")?
                    .exists([])?);
                std::thread::spawn(move || {
                    tauri::async_runtime::block_on(writer.run(|conn| {
                        conn.execute("UPDATE knowledge_base SET name='稍后'", [])?;
                        Ok(())
                    }))
                })
                .join()
                .unwrap()?;
                snapshot(&tx, &target, "备份", &|_| {})
            })
            .await?;
        database
            .restore(move |db| restore(db, &backup, &safety, &|_| {}))
            .await?;
        for _ in 0..2 {
            let name = database
                .read(|conn| {
                    Ok(conn.query_row("SELECT name FROM knowledge_base", [], |r| {
                        r.get::<_, String>(0)
                    })?)
                })
                .await?;
            assert_eq!(name, "初始");
        }
        Ok::<_, String>(())
    })?;
    Ok(())
}

#[test]
fn corrupt_backup_cannot_replace_active_database() -> DbResult<()> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("CREATE TABLE sentinel (id INTEGER PRIMARY KEY AUTOINCREMENT)")?;
    let invalid = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.png");
    let safety_copy = invalid.with_extension("unused.db");
    assert!(restore(&mut conn, &invalid, &safety_copy, &|_| {}).is_err());
    assert!(!safety_copy.exists());
    assert!(conn.table_exists(None, "sentinel")?);
    Ok(())
}

fn insert_image(conn: &Connection, bytes: &[u8]) -> DbResult<()> {
    use sha2::{Digest, Sha256};
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    conn.execute(
        "INSERT INTO image(sha256,mime_type,data) VALUES (?,'image/png',?)",
        rusqlite::params![&digest, bytes],
    )?;
    Ok(())
}

#[test]
fn missing_or_damaged_original_in_trash_never_replaces_active_data() -> DbResult<()> {
    let scratch = Scratch::new("missing-photo")?;
    let backup = scratch.0.join("problem.db");
    let safety = scratch.0.join("safety.db");
    let mut active = Connection::open_in_memory()?;
    initialize(&mut active)?;
    active.execute("INSERT INTO knowledge_base(name) VALUES ('当前')", [])?;
    let mut broken = Connection::open(&backup)?;
    initialize(&mut broken)?;
    broken.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('损坏');
         INSERT INTO document(base_id,deleted_at,trash_root_id) VALUES (1,456,1);",
    )?;
    let card = r#"<card name="image" type="inline" value="data:%7B%22src%22%3A%22qimo%3A%2F%2Flocalhost%2Fimages%2F1%22%7D"></card>"#;
    broken.execute(
        "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (1,?,'')",
        [card],
    )?;
    let result = restore(&mut active, &backup, &safety, &|_| {}).unwrap_err();
    assert!(result.to_string().contains("原图 1 缺失"));
    assert!(!safety.exists());
    let mut bytes = vec![7; 2 * 1024 * 1024 + 1];
    insert_image(&broken, &bytes)?;
    validation::references(&broken)?;
    validation::originals(&broken)?;
    *bytes.last_mut().unwrap() = 1;
    broken.execute("UPDATE image SET data=? WHERE id=1", [&bytes])?;
    let result = restore(&mut active, &backup, &safety, &|_| {}).unwrap_err();
    assert!(result.to_string().contains("原图 1 内容校验失败"));
    assert!(!safety.exists());
    assert!(active
        .prepare("SELECT 1 FROM knowledge_base WHERE name='当前'")?
        .exists([])?);
    Ok(())
}

#[test]
fn prose_and_code_containing_a_local_url_are_not_image_references() -> DbResult<()> {
    let mut conn = Connection::open_in_memory()?;
    initialize(&mut conn)?;
    conn.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('文档');
         INSERT INTO document(base_id) VALUES (1);",
    )?;
    let content = r#"<p>qimo://localhost/images/1</p><card name="codeblock" value="qimo://localhost/images/2"></card>"#;
    conn.execute(
        "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (1,?,'')",
        [content],
    )?;
    validation::references(&conn)?;
    Ok(())
}
