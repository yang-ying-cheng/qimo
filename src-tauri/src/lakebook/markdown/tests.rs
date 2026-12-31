use super::*;
use crate::lakebook::{transfer::MOCK_PORT, ImageCache, Imported};
use rusqlite::Connection;
use std::{
    fs,
    io::{BufRead, BufReader},
    net::TcpListener,
    os::unix::fs::symlink,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

const IMAGE: &[u8] = include_bytes!("../../../../tests/fixtures/note-512.png");

fn memory() -> DbResult<Connection> {
    let mut db = Connection::open_in_memory()?;
    crate::store::initialize(&mut db)?;
    Ok(db)
}

pub(crate) fn import(db: &mut Connection, root: &Path) -> DbResult<Imported> {
    let temp = tempfile::tempdir()?;
    let cache = ImageCache::open(&temp.path().join("preview.db"));
    Plan::prepare_folder(root, &|_| {})?.run(db, &cache, &|_| {}, || Ok(()))
}

fn read(db: &Connection, title: &str) -> DbResult<(String, String)> {
    Ok(db.query_row(
        "SELECT content_lake,plain_text FROM document_body b JOIN document d ON b.document_id=d.id WHERE title=?",
        [title],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

#[test]
fn markdown_tasks_import_as_interactive_lake_rows() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    fs::write(
        root.join("清单.md"),
        "- [ ] 采购\n  - [X] 茶叶\n\n- [x] 包装\n\n- 普通条目\n\n`- [ ] 示例`",
    )?;
    let mut db = memory()?;
    import(&mut db, &root)?;
    let (lake, text) = read(&db, "清单")?;
    assert_eq!(lake.matches("lake-list-task").count(), 3, "{lake}");
    assert_eq!(
        lake.matches(r#"name="checkbox" value="data:true""#).count(),
        2
    );
    assert!(lake.contains(r#"name="checkbox" value="data:false""#));
    assert!(text.contains("茶叶") && text.contains("普通条目"));
    assert!(lake.contains("<code>- [ ] 示例</code>"));
    let exported = crate::export::render::render(&lake, false, |_, _| Ok(None))?;
    for task in ["- [ ] 采购", "- [x] 茶叶", "- [x] 包装"] {
        assert!(exported.contains(task), "{exported}");
    }
    Ok(())
}

#[test]
fn markdown_preserves_hierarchy_assets_forward_links_and_snapshot() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?.join("文档集");
    let sub = root.join("章节");
    fs::create_dir_all(&sub)?;
    fs::write(root.join("封 面.png"), IMAGE)?;
    fs::write(root.join("附件.txt"), "保留附件")?;
    fs::write(root.join(".hidden.md"), "忽略")?;
    fs::write(root.join("说明.md"), "[下一篇](章节/第二篇.MD#part)")?;
    fs::write(sub.join("第二篇.MD"), "\u{feff}# 标题\n\n**粗体**\n\n![描述](../封%20面.png)\n\n<img src=\"../封 面.png\" alt=\"图二\" onerror=\"evil()\">\n\n[附件](../附件.txt)\n\n```rust\nfn main() {}\n```\n\n| 姓名 | 地区 |\n|---|---|\n| 夏 | 北京 |")?;
    let mut db = memory()?;
    let make_plan = || Plan::prepare_folder(&root, &|_| {});
    db.execute_batch("CREATE TEMP TRIGGER fail_body BEFORE INSERT ON document_body BEGIN SELECT RAISE(ABORT,'test failure'); END;")?;
    assert!(make_plan()?.commit(&mut db, &|_| {}).is_err());
    for table in ["image", "knowledge_base", "document"] {
        assert!(!db.prepare(&format!("SELECT 1 FROM {table}"))?.exists([])?);
    }
    db.execute_batch("DROP TRIGGER fail_body")?;
    let mut plan = make_plan()?;
    fs::write(sub.join("第二篇.MD"), "外部内容")?;
    plan.media
        .fetch(plan.book.nodes(), &mut plan.progress, &|_| {})?;
    let result = plan.commit(&mut db, &|_| {})?;
    assert_eq!(result.name, "文档集");
    assert_eq!(
        (
            result.documents,
            result.groups,
            result.images,
            result.attachments
        ),
        (2, 1, 1, 1)
    );
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    let id: i64 = db.query_row("SELECT d.id FROM document d JOIN document p ON d.parent_id=p.id WHERE d.title='第二篇' AND p.title='章节'", [], |row|row.get(0))?;
    assert!(read(&db, "说明")?
        .0
        .contains(&format!("https://qimo.invalid/documents/{id}#part")));
    let (lake, text) = read(&db, "第二篇")?;
    assert!(lake.contains("<h1>标题</h1>"));
    assert!(lake.contains("<strong>粗体</strong>"));
    assert!(lake.contains("name=\"codeblock\""));
    assert!(lake.contains("<table>"));
    assert_eq!(lake.matches("name=\"image\"").count(), 2);
    assert_eq!(
        lake.matches("qimo%3A%2F%2Flocalhost%2Fimages%2F").count(),
        2
    );
    assert!(lake.contains("https://qimo.invalid/attachments/"));
    assert!(!lake.contains("onerror"));
    assert!(text.contains("fn main() {}") && text.contains("图二"));
    assert_eq!(
        db.query_row("SELECT data FROM image", [], |row| row.get::<_, Vec<u8>>(0))?,
        IMAGE
    );
    assert_eq!(
        db.query_row("SELECT data FROM attachment_chunk", [], |row| row
            .get::<_, Vec<u8>>(0))?,
        "保留附件".as_bytes()
    );
    assert!(db
        .prepare("SELECT 1 FROM document_search WHERE document_id=?")?
        .exists([id])?);
    assert_eq!(fs::read_to_string(sub.join("第二篇.MD"))?, "外部内容");
    assert_eq!(import(&mut db, &root)?.name, "文档集（2）");
    Ok(())
}

#[test]
fn markdown_links_follow_volume_spelling_and_preserve_anchors_and_email() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    fs::create_dir(root.join("Notes"))?;
    fs::write(root.join("Notes/README.md"), "## 章节")?;
    let alias = "notes/readme.md";
    let insensitive = root.join(alias).is_file();
    let target = if insensitive {
        alias
    } else {
        "Notes/README.md"
    };
    fs::write(
        root.join("start.md"),
        format!("## hello\n\n[说明]({target}#%E7%AB%A0%E8%8A%82) [页内](#hello) [联系](mailto:qa@example.invalid) <other@example.invalid> [缺失](gone.md#abc) [附件](gone.pdf)"),
    )?;
    let mut db = memory()?;
    let result = import(&mut db, &root)?;
    assert_eq!(result.warnings.len(), 2, "{:?}", result.warnings);
    let id = |title: &str| {
        db.query_row("SELECT id FROM document WHERE title=?", [title], |row| {
            row.get::<_, i64>(0)
        })
    };
    let (lake, text) = read(&db, "start")?;
    assert!(
        lake.contains(&format!(
            "https://qimo.invalid/documents/{}#%E7%AB%A0%E8%8A%82",
            id("README")?
        )),
        "{lake}"
    );
    assert!(lake.contains(&format!(
        "https://qimo.invalid/documents/{}#hello",
        id("start")?
    )));
    assert!(lake.contains("href=\"mailto:qa@example.invalid\""));
    assert!(lake.contains("href=\"mailto:other@example.invalid\""));
    assert!(text.contains("缺失〔文档未导入 gone.md#abc〕"));
    assert!(text.contains("附件〔附件未导入 gone.pdf〕"));
    Ok(())
}

#[test]
fn markdown_never_reads_escaped_paths_or_downloads_arbitrary_links() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?.join("范围");
    fs::create_dir_all(&root)?;
    let outside = temp.path().join("outside.png");
    fs::write(&outside, IMAGE)?;
    symlink(&outside, root.join("link.png"))?;
    symlink(temp.path(), root.join("loop"))?;
    fs::write(root.join("bad.md"), format!(
        "![外部一](%2E%2E/outside.png) ![外部二](link.png) ![外部三](file://{}) ![缺失](gone.png)\n\n[文本](javascript:evil) [正常链接](https://example.org/)\n\n`![测试](test.png)`\n\n<script>alert(1)</script>",
        outside.display()
    ))?;
    let mut db = memory()?;
    let result = import(&mut db, &root)?;
    assert_eq!((result.groups, result.images, result.documents), (0, 0, 1));
    assert_eq!(result.warnings.len(), 4);
    let (lake, _) = read(&db, "bad")?;
    assert!(lake.contains("https://example.org/"));
    assert!(!lake.contains("<script"));
    assert!(!lake.contains("javascript:"));
    assert_eq!(lake.matches("图片未导入").count(), 4);
    Ok(())
}

pub(crate) fn image_server(
    total: usize,
) -> DbResult<thread::JoinHandle<std::io::Result<Vec<String>>>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    MOCK_PORT.store(listener.local_addr()?.port(), Ordering::Relaxed);
    let server = thread::spawn(move || -> std::io::Result<Vec<String>> {
        let start = Instant::now();
        let mut requests = Vec::new();
        while requests.len() < total && start.elapsed() < Duration::from_secs(8) {
            let (mut socket, _) = match listener.accept() {
                Ok(result) => result,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(err) => return Err(err),
            };
            socket.set_nonblocking(false)?;
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let request = line.split_whitespace().nth(1).unwrap().to_owned();
            while !line.is_empty() && line != "\r\n" {
                line.clear();
                reader.read_line(&mut line)?;
            }
            match request.as_str() {
                "/start?s=a%2Fb&v=2" => socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /image\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?,
                "/bad" => socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?,
                "/missing" => socket.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?,
                "/image" => {
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",IMAGE.len())?;
                    socket.write_all(IMAGE)?;
                }
                _ => panic!("unexpected request {request}"),
            }
            requests.push(request);
        }
        requests.sort();
        Ok(requests)
    });
    Ok(server)
}

#[test]
#[ignore = "requires permission to listen on the loopback interface"]
fn markdown_web_download_follows_checked_redirects_and_stores_only_once() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    fs::write(temp.path().join("图文.md"), "![远程](http://image.qimo.invalid/start?s=a%2Fb&v=2)\n\n![重复](http://image.qimo.invalid/start?s=a%2Fb&v=2)\n\n![禁止](http://image.qimo.invalid/bad)\n\n![内网](http://127.0.0.1/a)")?;
    let _guard = crate::lakebook::transfer::MOCK_LOCK.lock().unwrap();
    let server = image_server(3)?;
    let mut db = memory()?;
    let result = import(&mut db, &temp.path().canonicalize()?)?;
    assert_eq!(
        server.join().unwrap()?,
        ["/bad", "/image", "/start?s=a%2Fb&v=2"]
    );
    assert_eq!(result.images, 1, "{:?}", result.warnings);
    assert_eq!(result.warnings.len(), 2);
    let (lake, _) = read(&db, "图文")?;
    assert_eq!(
        lake.matches("qimo%3A%2F%2Flocalhost%2Fimages%2F").count(),
        2
    );
    assert!(!lake.contains("http://"));
    assert_eq!(
        db.query_row("SELECT data FROM image", [], |r| r.get::<_, Vec<u8>>(0))?,
        IMAGE
    );
    Ok(())
}

#[test]
fn markdown_warns_for_invalid_images_and_imports_embedded_pngs() -> DbResult<()> {
    use base64::Engine;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    fs::write(root.join("bad.png"), b"<html>not a PNG</html>")?;
    let image = base64::engine::general_purpose::STANDARD.encode(IMAGE);
    fs::write(
        root.join("图集.md"),
        format!("![照片](data:image/png;base64,{image}) ![损坏](bad.png)"),
    )?;
    let mut db = memory()?;
    let result = import(&mut db, &root)?;
    assert_eq!(result.images, 1);
    assert_eq!(result.bytes, IMAGE.len() as u64);
    assert_eq!(result.warnings.len(), 1);
    let (lake, _) = read(&db, "图集")?;
    assert!(lake.contains("name=\"image\"") && !lake.contains("base64"));
    assert!(lake.contains("图片未导入 损坏"));
    Ok(())
}

#[test]
#[ignore = "uses a local worker executable and creates 10,000 disposable Markdown notes"]
fn folder_worker_benchmark() -> DbResult<()> {
    use crate::lakebook::{worker, Database};
    let executable = std::env::var("QIMO_FOLDER_TEST_EXE")?;
    let temp = tempfile::tempdir()?;
    let scratch = temp.path().canonicalize()?;
    let root = scratch.join("导入压测");
    fs::create_dir(&root)?;
    fs::write(root.join("图.png"), IMAGE)?;
    let body = "正文包含 **格式** 和 [内链](0.md)，用于测试多文档的导入。\n\n".repeat(8);
    for group in 0..100 {
        let dir = root.join(format!("分组 {group}"));
        fs::create_dir(&dir)?;
        for number in 0..100 {
            fs::write(
                dir.join(format!("{number}.md")),
                format!("# 笔记 {number}\n\n{body}![图](../图.png)"),
            )?;
        }
    }
    let db = Database::open(&scratch.join("test.db"))?;
    let start = Instant::now();
    let result = worker::import(Path::new(&executable), &root, true, &db, &|_| {})?;
    let elapsed = start.elapsed();
    assert_eq!(
        (result.documents, result.groups, result.images),
        (10_000, 100, 1)
    );
    assert!(result.warnings.is_empty());
    db.import_blocking(|conn| {
        let count: usize = conn.query_row(
            "SELECT count(*) FROM document_body WHERE instr(content_lake,'qimo%3A%2F%2Flocalhost%2Fimages%2F')>0 AND instr(content_lake,'https://qimo.invalid/documents/')>0", [], |r|r.get(0),
        )?;
        assert_eq!(count, 10_000);
        Ok(())
    })?;
    #[cfg(target_os = "macos")]
    {
        let mut stats = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: getrusage fills the rusage structure only on success.
        let peak = unsafe {
            assert_eq!(
                libc::getrusage(libc::RUSAGE_CHILDREN, stats.as_mut_ptr()),
                0
            );
            stats.assume_init().ru_maxrss as f64 / 1048576.
        };
        eprintln!("10,000 notes/100 groups with one shared image, worker {elapsed:?}, peak RSS {peak:.1} MiB");
    }
    drop(db);
    temp.close()?;
    Ok(())
}

#[test]
fn unreadable_markdown_skips_only_the_bad_note() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    fs::write(root.join("坏文件.md"), [0xff, 0xfe])?;
    fs::write(root.join("正常.md"), "有效正文 [链接](坏文件.md)")?;
    let mut db = memory()?;
    let result = import(&mut db, &root)?;
    assert_eq!(result.documents, 1);
    assert_eq!(result.skipped.len(), 1);
    assert_eq!(result.skipped[0].title, "坏文件");
    let (lake, _) = read(&db, "正常")?;
    assert!(lake.contains("有效正文") && !lake.contains("qimo.invalid/documents"));
    Ok(())
}
