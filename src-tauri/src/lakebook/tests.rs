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

fn add(tar: &mut tar::Builder<&File>, path: &str, bytes: &[u8]) -> DbResult<()> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o600);
    header.set_cksum();
    tar.append_data(&mut header, path, bytes)?;
    Ok(())
}

fn fixture(outline: &str, image: &str) -> DbResult<NamedTempFile> {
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
            result.base_id,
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

fn import(db: &mut Connection, file: &NamedTempFile) -> DbResult<Imported> {
    let tmp = tempfile::tempdir()?;
    let cache = ImageCache::open(&tmp.path().join("preview.db"));
    Plan::prepare(file.path(), &|_| {})?.run(db, &cache, &|_| {}, || Ok(()))
}

#[test]
fn invalid_directory_stops_but_missing_images_do_not() -> DbResult<()> {
    let broken = fixture(
        &OUTLINE.replace("parent_uuid: g", "parent_uuid: unknown"),
        "a",
    )?;
    assert!(Plan::prepare(broken.path(), &|_| {})
        .err()
        .unwrap()
        .to_string()
        .contains("目录父节点"));
    let mut db = Connection::open_in_memory()?;
    crate::store::initialize(&mut db)?;
    for src in [
        "file:///etc/hosts",
        "assets/missing.png",
        "data:image/png;base64,?!",
        "assets/demo.txt",
        "http://127.0.0.1/private",
        "https://user:secret@example.invalid/image",
    ] {
        let result = import(&mut db, &fixture(OUTLINE, src)?)?;
        assert_eq!(
            (
                result.documents,
                result.images,
                result.missing_images,
                result.attachments
            ),
            (2, 0, 1, 1),
            "{src}"
        );
        assert!(result.skipped.is_empty());
        assert_eq!(result.warnings.len(), 1);
        if src.starts_with("data:") {
            assert!(result.warnings[0].contains("内嵌资源编码损坏"));
        }
        let body: String = db.query_row(
            "SELECT content_lake FROM document_body WHERE document_id=?",
            [result.focus_id],
            |r| r.get(0),
        )?;
        assert!(body.contains("导入关键词") && !body.contains("<img"));
        assert!(!body.contains(src) && !result.warnings[0].contains("secret"));
    }
    Ok(())
}

fn mixed_archive(include_valid: bool) -> DbResult<NamedTempFile> {
    let file = NamedTempFile::new()?;
    let mut tar = tar::Builder::new(file.as_file());
    let mut toc = String::from(
        "
- type: TITLE
  title: 笔记
  uuid: g
- type: DOC
  title: 菜单大全
  uuid: t
  parent_uuid: g
  level: 1
  doc_id: '1'
",
    );
    if include_valid {
        toc.push_str(
            "
- type: DOC
  title: 正常子文档
  parent_uuid: t
  level: 2
  uuid: n
  url: good
",
        );
    }
    toc.push_str(
        "
- type: SHEET
  title: 商品表
  uuid: u
  url: other
- type: DOC
  title: 缺文件
  uuid: f
  url: lost
- type: DOC
  title: 解析错误
  uuid: b
  url: broken
- type: DOC
  title: 坏标签
  uuid: z
  url: markup
- type: DOC
  title: 无正文
  uuid: c
  url: legacy
",
    );
    let meta = json!({"book":{"name":"混合导入","path":"https://www.yuque.com/x/y","tocYml":toc},
        "docs":[{"id":1,"slug":"sheet","title":"菜单大全","type":"Sheet"}]});
    add(
        &mut tar,
        "$meta.json",
        json!({"meta":meta.to_string()}).to_string().as_bytes(),
    )?;
    add(&mut tar, "broken.json", b"{bad json")?;
    add(&mut tar, "markup.json",json!({"doc":{"slug":"markup","body_asl":"<img src='https://example.invalid/never.png'><script>bad"}}).to_string().as_bytes())?;
    add(
        &mut tar,
        "legacy.json",
        json!({"doc":{"slug":"legacy","body":"other"}})
            .to_string()
            .as_bytes(),
    )?;
    let lake = r#"<table><tr><td>单元格</td></tr></table><p>前<card name="image" value='data:{"src":"gone.png"}'></card>后<card name="file" value='data:{"src":"gone.pdf","name":"附件.pdf"}'></card><a href="sheet">表格</a></p>"#;
    add(
        &mut tar,
        "good.json",
        json!({"doc":{"slug":"good","body_asl":lake}})
            .to_string()
            .as_bytes(),
    )?;
    tar.finish()?;
    drop(tar);
    Ok(file)
}

#[test]
fn skipped_entries_preserve_valid_children_and_do_not_leave_empty_books() -> DbResult<()> {
    let mut db = Connection::open_in_memory()?;
    crate::store::initialize(&mut db)?;
    for valid in [false, true] {
        let file = mixed_archive(valid)?;
        let plan = Plan::prepare(file.path(), &|_| {})?;
        assert!(!plan.media.has_remote());
        let result = import(&mut db, &file)?;
        assert_eq!(result.base_id.is_some(), valid);
        assert_eq!(result.documents, usize::from(valid));
        assert_eq!(result.groups, usize::from(valid));
        assert_eq!(
            result
                .skipped
                .iter()
                .map(|s| s.title.as_str())
                .collect::<Vec<_>>(),
            [
                "菜单大全",
                "商品表",
                "缺文件",
                "解析错误",
                "坏标签",
                "无正文"
            ]
        );
        assert!(result.skipped[0].reason.contains("表格"));
        assert_eq!(result.skipped.iter().filter(|s| s.unsupported).count(), 3);
        assert_eq!(
            db.query_row("SELECT count(*) FROM knowledge_base", [], |r| r
                .get::<_, usize>(0))?,
            usize::from(valid)
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM document", [], |r| r
                .get::<_, usize>(0))?,
            result.documents + result.groups
        );
        if valid {
            assert_eq!((result.missing_images, result.missing_attachments), (1, 1));
            let body: String = db.query_row(
                "SELECT content_lake FROM document_body b JOIN document d ON b.document_id=d.id
                 JOIN document p ON d.parent_id=p.id WHERE d.id=? AND p.title='笔记'",
                [result.focus_id],
                |r| r.get(0),
            )?;
            assert!(body.contains("<td>单元格</td>") && body.contains("前后附件.pdf"));
            assert!(!body.contains("qimo.invalid") && !body.contains("<card"));
        }
    }
    Ok(())
}

#[test]
fn late_failure_cannot_leave_a_dangling_forward_link() -> DbResult<()> {
    let mut db = Connection::open_in_memory()?;
    crate::store::initialize(&mut db)?;
    let file = fixture(OUTLINE, "assets/photo.png")?;
    let mut plan = Plan::prepare(file.path(), &|_| {})?;
    plan.book.entries.remove("first.json");
    let tmp = tempfile::tempdir()?;
    let cache = ImageCache::open(&tmp.path().join("preview.db"));
    let result = plan.run(&mut db, &cache, &|_| {}, || Ok(()))?;
    assert_eq!((result.documents, result.skipped.len()), (1, 1));
    let body: String = db.query_row("SELECT content_lake FROM document_body", [], |r| r.get(0))?;
    assert!(body.contains("跳转") && !body.contains("qimo.invalid/documents"));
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

#[test]
#[ignore = "requires permission to listen on the loopback interface"]
fn lakebook_web_download_keeps_reachable_external_images_after_failures() -> DbResult<()> {
    let _guard = transfer::MOCK_LOCK.lock().unwrap();
    let server = markdown::tests::image_server(4)?;
    let mut db = Connection::open_in_memory()?;
    crate::store::initialize(&mut db)?;
    let src = r#"http://image.qimo.invalid/missing"><img src="http://image.qimo.invalid/bad"><img src="http://image.qimo.invalid/start?s=a%2Fb&amp;v=2"#;
    let result = import(&mut db, &fixture(OUTLINE, src)?)?;
    assert_eq!(
        server.join().unwrap()?,
        ["/bad", "/image", "/missing", "/start?s=a%2Fb&v=2"]
    );
    assert_eq!(
        (
            result.documents,
            result.images,
            result.attachments,
            result.missing_images
        ),
        (2, 1, 1, 2)
    );
    assert!(result.warnings.iter().any(|s| s.contains("404")));
    assert!(result.warnings.iter().any(|s| s.contains("内网")));
    let body: String = db.query_row(
        "SELECT content_lake FROM document_body WHERE document_id=?",
        [result.focus_id],
        |r| r.get(0),
    )?;
    assert_eq!(body.matches("qimo://localhost/images/").count(), 2);
    assert!(body.contains("导入关键词") && !body.contains("image.qimo.invalid"));
    let data: Vec<u8> = db.query_row("SELECT data FROM image", [], |r| r.get(0))?;
    assert_eq!(
        data,
        include_bytes!("../../../tests/fixtures/note-512.png").as_slice()
    );
    Ok(())
}

#[test]
fn lakebook_accepts_public_image_urls_without_a_yuque_prefix() {
    for (src, expected) in [
        (
            "//photos.example.org/file.png",
            "https://photos.example.org/file.png",
        ),
        (
            "http://img.example.com/a?token=1#preview",
            "http://img.example.com/a?token=1",
        ),
        (
            "https://cdn.nlark.com/yuque/a.png",
            "https://cdn.nlark.com/yuque/a.png",
        ),
    ] {
        assert_eq!(transfer::remote(src, false).unwrap(), expected);
    }
    assert!(transfer::remote("file:///etc/hosts", false).is_err());
    assert!(transfer::remote("https://user:secret@example.org/file.png", false).is_err());
    assert!(transfer::remote("https://files.example.org/file.pdf", true).is_err());
}
