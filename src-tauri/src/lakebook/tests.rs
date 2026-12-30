use super::*;
use serde_json::json;
use std::time::Instant;
use std::{cell::RefCell, fs::File};
use tempfile::NamedTempFile;

const OUTLINE: &str = "
- type: META
- type: TITLE
  title: '2026'
  uuid: g
- type: DOC
  title: 同名
  uuid: n
  doc_id: '2'
  parent_uuid: g
  level: 1
- type: DOC
  title: 同名
  uuid: m
  doc_id: '1'
";

fn fixture(outline: &str, image: &str) -> DbResult<NamedTempFile> {
    fn add(tar: &mut tar::Builder<&File>, path: &str, bytes: &[u8]) -> DbResult<()> {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        tar.append_data(&mut header, path, bytes)?;
        Ok(())
    }

    let file = NamedTempFile::new()?;
    let mut tar = tar::Builder::new(file.as_file());
    let meta = json!({
        "book": {"name":"测试导入", "path":"https://www.yuque.com/a/b", "tocYml":outline},
        "docs": [
            {"id":1,"slug":"first","title":"同名"},
            {"id":2,"slug":"second","title":"同名"}
        ]
    });
    let manifest = json!({"meta":meta.to_string()});
    add(&mut tar, "book/$meta.json", manifest.to_string().as_bytes())?;
    let doc = json!({"doc":{"slug":"first", "body_asl":"<p>已发布</p>"}});
    add(&mut tar, "book/first.json", doc.to_string().as_bytes())?;
    let draft = format!(
        r#"<p>导入关键词<a href="first">跳转</a><img src="{image}"><img src="{image}"></p><card name="file" type="block" value='data:{{"src":"assets/demo.txt","name":"说明.txt"}}'></card>"#
    );
    let doc = json!({"doc":{"slug":"second","body_asl":"<p>旧正文</p>","body_draft_asl":draft}});
    add(&mut tar, "book/second.json", doc.to_string().as_bytes())?;
    add(&mut tar, "book/assets/demo.txt", b"sample attachment")?;
    add(
        &mut tar,
        "book/assets/photo.png",
        include_bytes!("../../../tests/fixtures/note-512.png"),
    )?;
    tar.finish()?;
    drop(tar);
    Ok(file)
}

#[test]
fn imports_ordered_tree_draft_links_and_deduplicated_blobs() -> DbResult<()> {
    let input = fixture(OUTLINE, "assets/photo.png")?;
    let mut conn = Connection::open_in_memory()?;
    crate::store::initialize(&mut conn)?;
    let progress = RefCell::new(Vec::new());
    let report = |p: &Progress| {
        progress
            .borrow_mut()
            .push((p.stage.clone(), p.done, p.total))
    };
    let prepare = || -> DbResult<Plan> {
        let mut plan = Plan::prepare(input.path(), &report)?;
        plan.media
            .fetch(&plan.book.nodes, &mut plan.progress, &report)?;
        Ok(plan)
    };
    conn.execute_batch(
        "CREATE TEMP TRIGGER fail_body BEFORE INSERT ON document_body
                        BEGIN SELECT RAISE(ABORT,'test failure'); END;",
    )?;
    let error = prepare()?
        .commit(&mut conn, &report)
        .err()
        .ok_or("expected import failure")?;
    assert!(error.to_string().contains("test failure"));
    assert_eq!(crate::store::version(&conn)?, 2);
    for table in ["image", "knowledge_base", "document"] {
        assert!(!conn
            .prepare(&format!("SELECT 1 FROM {table}"))?
            .exists([])?);
    }
    assert!(!conn.table_exists(None, "attachment")?);
    conn.execute_batch("DROP TRIGGER fail_body")?;

    let result = prepare()?.commit(&mut conn, &report)?;
    assert_eq!(
        (
            result.documents,
            result.groups,
            result.images,
            result.attachments
        ),
        (2, 1, 1, 1)
    );
    assert_eq!(crate::store::version(&conn)?, 3);
    assert_eq!(progress.borrow().last(), Some(&("提交知识库".into(), 1, 1)));
    let initial = |focus| -> DbResult<serde_json::Value> {
        Ok(serde_json::to_value(crate::store::workspace(
            &conn,
            Some(result.base_id),
            focus,
        )?)?)
    };
    let loaded = initial(Some(result.focus_id))?;
    let roots = &loaded["docs"];
    let child = &loaded["initialChildren"][0];
    assert_eq!(roots[0]["title"], "2026");
    assert_eq!(child["parentId"], roots[0]["id"]);
    assert_eq!(child["id"], result.focus_id);
    assert_eq!(child["title"], roots[1]["title"]);
    assert!(roots[1]["parentId"].is_null());
    assert_eq!(initial(None)?["initialChildren"], loaded["initialChildren"]);
    let lake: String = conn.query_row(
        "SELECT content_lake FROM document_body
         WHERE document_id=? AND plain_text LIKE '%导入关键词%'",
        [result.focus_id],
        |row| row.get(0),
    )?;
    assert_eq!(lake.matches("qimo://localhost/images/").count(), 2);
    assert!(lake.contains(&format!(
        "https://qimo.invalid/documents/{}",
        roots[1]["id"]
    )));
    assert!(lake.contains("https://qimo.invalid/attachments/"));
    assert!(lake.contains("说明.txt"));
    let data: Vec<u8> =
        conn.query_row("SELECT data FROM attachment_chunk", [], |row| row.get(0))?;
    assert_eq!(data, b"sample attachment");
    let photo: Vec<u8> = conn.query_row("SELECT data FROM image", [], |row| row.get(0))?;
    assert_eq!(
        photo,
        include_bytes!("../../../tests/fixtures/note-512.png").as_slice()
    );
    assert!(conn
        .prepare("SELECT 1 FROM document_search WHERE document_id=?")?
        .exists([result.focus_id])?);

    let again = prepare()?.commit(&mut conn, &report)?;
    assert_eq!(again.name, "测试导入（2）");
    for table in ["attachment", "attachment_chunk", "image"] {
        let count: i64 =
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
        assert_eq!(count, 1);
    }
    assert!(!conn.prepare("PRAGMA foreign_key_check")?.exists([])?);
    Ok(())
}

#[test]
fn missing_media_untrusted_sources_and_invalid_parents_stop_before_writing() -> DbResult<()> {
    let broken = OUTLINE.replace("parent_uuid: g", "parent_uuid: unknown");
    for (outline, src, reason) in [
        (broken.as_str(), "assets/photo.png", "目录父节点"),
        (OUTLINE, "file:///etc/hosts", "缺少资源"),
        (
            OUTLINE,
            "https://cdn.nlark.com.example.invalid/yuque/a.png",
            "不属于受支持",
        ),
    ] {
        let input = fixture(outline, src)?;
        let err = Plan::prepare(input.path(), &|_| {})
            .err()
            .ok_or("expected invalid file")?;
        assert!(err.to_string().contains(reason), "{err}");
    }
    Ok(())
}

// Explicit, private sample only. Refuse to reuse a database path, even if empty.
#[test]
#[ignore = "requires a local Lakebook sample and an unused verification path"]
fn import_sample() -> DbResult<()> {
    let sample = std::env::var("QIMO_LAKEBOOK_SAMPLE")?;
    let target = std::env::var("QIMO_LAKEBOOK_OUTPUT")?;
    let memory = |label: &str| {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
        // SAFETY: V2 matches the kernel's output layout and we read only on success.
        unsafe {
            if libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V2,
                usage.as_mut_ptr().cast(),
            ) == 0
            {
                eprintln!("memory {label}: {}", usage.assume_init().ri_phys_footprint);
            }
        }
    };
    let start = Instant::now();
    memory("start");
    let report = |p: &Progress| {
        if p.done % 25 == 0 || p.done == p.total {
            eprintln!(
                "{} {}/{} {} B ({:.2}s)",
                p.stage,
                p.done,
                p.total,
                p.bytes,
                start.elapsed().as_secs_f64()
            )
        }
    };
    std::fs::File::create_new(&target)?;
    let db = Database::open(Path::new(&target))?;
    let run = |db: &Database| -> DbResult<Imported> {
        if let Some(exe) = std::env::var_os("QIMO_LAKEBOOK_EXE") {
            return worker::import(Path::new(&exe), Path::new(&sample), false, db, &report);
        }
        let plan = Plan::prepare(Path::new(&sample), &report)?;
        let cache = ImageCache::open(&Path::new(&target).with_extension("preview.db"));
        memory("prepared");
        db.import_blocking(|conn| plan.run(conn, &cache, &report, || Ok(())))
    };
    memory("idle");
    let result = run(&db)?;
    memory("released");
    eprintln!(
        "docs={} groups={} images={} attachments={}",
        result.documents, result.groups, result.images, result.attachments
    );
    if std::env::var_os("QIMO_LAKEBOOK_REPEAT").is_some() {
        drop(db);
        let repeat = Instant::now();
        let db = Database::open(Path::new(&target))?;
        let second = run(&db)?;
        assert_eq!(second.bytes, result.bytes);
        eprintln!(
            "重复导入 {:.4}s 复用 {} 项资源",
            repeat.elapsed().as_secs_f64(),
            second.reused
        );
        memory("reopened");
    }
    Ok(())
}
