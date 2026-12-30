use super::*;
use crate::attachments;
use percent_encoding::percent_decode_str;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, io::Read};
use zip::{CompressionMethod, ZipArchive};

const IMAGE: &[u8] = include_bytes!("../../../tests/fixtures/note-512.png");

fn fixture() -> DbResult<Connection> {
    let mut db = Connection::open_in_memory()?;
    crate::store::initialize(&mut db)?;
    db.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('技术'), ('其他');
         INSERT INTO document(id, base_id, parent_id, title, sort_order) VALUES
           (1,1,NULL,'分组',1), (2,1,1,'甲 #1',1), (3,1,2,'子文档',1),
           (4,1,1,'甲 #1',2), (5,1,NULL,'空白',2), (6,2,NULL,'不应导出',1),
           (7,1,NULL,'已删除',3);
         UPDATE document SET deleted_at=1 WHERE id=7;",
    )?;
    db.execute(
        "INSERT INTO image(sha256,mime_type,data) VALUES (?,'image/png',?)",
        rusqlite::params![&Sha256::digest(IMAGE)[..], IMAGE],
    )?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("file");
    fs::write(&path, vec![89u8; 1_048_700])?;
    let hash = attachments::store(&db, "附件 1.bin", &path)?;
    let lake = format!(
        r#"<p>正文<img src="qimo://localhost/images/1?w=200" alt="原图"></p>
        <a href="https://qimo.invalid/attachments/{hash}">材料</a>
        <p><a href="https://qimo.invalid/documents/4">同名文档</a></p>
        <img src="qimo://localhost/images/1">"#
    );
    for id in [2, 3, 4] {
        db.execute(
            "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (?,?,'正文')",
            rusqlite::params![id, lake],
        )?;
    }
    Ok(db)
}

fn job(dir: &tempfile::TempDir, format: Format, layout: Layout) -> Job {
    Job {
        id: 1,
        single: false,
        format,
        layout,
        database: PathBuf::new(),
        stage: dir.path().into(),
        name: "技术".into(),
    }
}

#[test]
fn standalone_markdown_exports_one_published_note_with_local_resources() -> DbResult<()> {
    let mut db = fixture()?;
    let parent = tempfile::tempdir()?;
    let dir = tempfile::tempdir_in(parent.path())?;
    let mut task = job(&dir, Format::Folder, Layout::Document);
    task.single = true;
    task.id = 2;
    task.name = "我的记录 #2".into();
    crate::store::publication::save_draft(&mut db, 2, "编辑中", "<p>未发布</p>", "未发布")?;
    let stages = RefCell::new(Vec::new());
    let counts = task.write(&db, |progress| {
        let json = serde_json::to_value(progress)?;
        assert_eq!(json["steps"], 3);
        assert_eq!(json["title"], "甲 #1");
        assert!(json["stage"].is_string());
        let update: Progress = serde_json::from_value(json)?;
        let step = update.document.unwrap().step;
        if step == 2 {
            assert_eq!((update.done, update.images, update.attachments), (0, 1, 1));
        }
        stages.borrow_mut().push(step);
        Ok(())
    })?;
    let mut stages = stages.into_inner();
    stages.dedup();
    assert_eq!(stages, [1, 2, 3]);
    assert_eq!(
        (counts.done, counts.total, counts.images, counts.attachments),
        (1, 1, 1, 1)
    );
    let source = task.target().join("我的记录 #2.md");
    assert_eq!(fs::read_dir(task.target())?.count(), 2);
    let destination = parent.path().join("我的记录 #2.md");
    let assets = destination.with_extension("assets");

    fs::write(&destination, "已有文件")?;
    assert!(document::publish(&source, &destination).is_err());
    assert_eq!(fs::read_to_string(&destination)?, "已有文件");
    assert!(!assets.exists());
    fs::remove_file(&destination)?;
    document::publish(&source, &destination)?;
    let raw = fs::read_to_string(destination)?;
    let markdown = percent_decode_str(&raw).decode_utf8()?;
    assert!(markdown.starts_with("# 甲 #1\n\n正文"), "{markdown}");
    assert!(!markdown.contains("未发布"));
    assert!(!markdown.contains("qimo"));
    assert!(markdown.contains("![原图](我的记录 #2.assets/images/1.png)"));
    assert!(markdown.contains("[材料](我的记录 #2.assets/attachments/附件 1.bin)"));
    assert_eq!(fs::read(assets.join("images/1.png"))?, IMAGE);
    assert_eq!(
        fs::read(assets.join("attachments/附件 1.bin"))?,
        vec![89u8; 1_048_700]
    );
    Ok(())
}

#[test]
fn book_preserves_unpublished_notes_but_standalone_requires_publication() -> DbResult<()> {
    use crate::store::publication;
    let mut db = fixture()?;
    let id = publication::create(&mut db, 1, None)?;
    publication::save_draft(&mut db, id, "新建", "<p>草稿</p>", "草稿")?;
    assert!(catalog::published_title(&db, 7).is_err());
    assert!(catalog::published_title(&db, id).is_err());
    let dir = tempfile::tempdir()?;
    let book = job(&dir, Format::Folder, Layout::Shared);
    book.write(&db, |_| Ok(()))?;
    assert_eq!(fs::read_to_string(book.target().join("新建.md"))?, "草稿\n");
    publication::publish(&mut db, id)?;
    assert_eq!(catalog::published_title(&db, id)?, "新建");
    Ok(())
}

#[test]
fn folder_and_zip_match_for_every_layout() -> DbResult<()> {
    let db = fixture()?;
    for (layout, copies, image) in [
        (Layout::Shared, 1, "../../images/1.png"),
        (Layout::Directory, 2, "images/1.png"),
        (Layout::Document, 3, "子文档.assets/images/1.png"),
    ] {
        let dir = tempfile::tempdir()?;
        let folder = job(&dir, Format::Folder, layout);
        let reports = RefCell::new(Vec::new());
        let counts = folder.write(&db, |p| {
            assert!(p.document.is_none());
            reports.borrow_mut().push(p.done);
            Ok(())
        })?;
        assert_eq!(
            (counts.done, counts.total, counts.images, counts.attachments),
            (4, 4, copies, copies)
        );
        assert_eq!(reports.borrow().first(), Some(&0));
        assert_eq!(reports.borrow().last(), Some(&4));
        let root = folder.target();
        assert!(root.join("空白.md").is_file());
        assert!(root.join("分组/甲 #1.md").is_file());
        assert!(root.join("分组/甲 #1 (2).md").is_file());
        assert!(!root.join("分组.md").exists());
        assert!(!root.join("已删除.md").exists());
        assert!(!root.join("不应导出.md").exists());
        let child = root.join("分组/甲 #1");
        let raw = fs::read_to_string(child.join("子文档.md"))?;
        let text = percent_decode_str(&raw).decode_utf8()?;
        assert!(text.contains("](../甲 #1 (2).md)"), "{text}");
        assert!(text.contains(&format!("![原图]({image})")), "{text}");
        assert!(!text.contains("qimo"));
        assert_eq!(fs::read(child.join(image))?, IMAGE);
        let attachment = image.replace("images/1.png", "attachments/附件 1.bin");
        assert!(text.contains(&format!("[材料]({attachment})")), "{text}");
        assert_eq!(fs::read(child.join(attachment))?, vec![89u8; 1_048_700]);

        let packed = tempfile::tempdir()?;
        let zip = job(&packed, Format::Zip, layout);
        zip.write(&db, |_| Ok(()))?;
        let mut archive = ZipArchive::new(fs::File::open(zip.target())?)?;
        assert_eq!(archive.len(), 1 + 4 + copies * 2);
        for n in 0..archive.len() {
            let mut entry = archive.by_index(n)?;
            let relative = entry.name().strip_prefix("技术/").unwrap().to_owned();
            if relative.is_empty() {
                continue;
            }
            if !relative.ends_with(".md") {
                assert_eq!(entry.compression(), CompressionMethod::Stored);
            }
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            assert_eq!(fs::read(root.join(relative))?, data);
        }
    }
    Ok(())
}

#[test]
fn never_replaces_existing_files_or_publishes_damaged_resources() -> DbResult<()> {
    let db = fixture()?;
    let dir = tempfile::tempdir()?;
    let parent = dir.path();
    fs::create_dir(parent.join("技术"))?;
    fs::write(parent.join("技术 (2)"), "已有文件")?;
    let task = job(&dir, Format::Folder, Layout::Shared);
    task.write(&db, |_| Ok(()))?;
    let result = output::publish(&task.target(), parent, &task.name, task.format)?;
    assert_eq!(result, parent.join("技术 (3)"));
    assert_eq!(fs::read_to_string(parent.join("技术 (2)"))?, "已有文件");
    db.execute("UPDATE image SET data=x'00'", [])?;
    {
        let hidden = tempfile::tempdir_in(parent)?;
        let damaged = job(&hidden, Format::Zip, Layout::Shared);
        let error = damaged.write(&db, |_| Ok(())).err().unwrap().to_string();
        assert!(error.contains("校验失败"), "{error}");
    }
    assert_eq!(fs::read_dir(parent)?.count(), 3);
    Ok(())
}

#[test]
fn portable_names_and_nested_links() -> DbResult<()> {
    use catalog::{clean, relative, Names};
    assert_eq!(clean(" .. ", "替代"), "替代");
    assert_eq!(clean("../A:B\\C", ""), "_A_B_C");
    assert_eq!(clean("CON", ""), "_CON");
    assert!(clean(&"😀".repeat(100), "").len() <= 160);
    let mut names = Names::default();
    assert_eq!(names.unique("A", ".txt"), "A.txt");
    assert_eq!(names.unique("a (2)", ".TXT"), "a (2).TXT");
    assert_eq!(names.unique("a", ".txt"), "a (3).txt");
    assert_eq!(
        relative("a/b/c.md", "a/file (2)#.md"),
        "../file%20%282%29%23.md"
    );
    assert_eq!(relative("a/c.md", "a/c.md"), "c.md");

    let db = fixture()?;
    db.execute("UPDATE document SET parent_id=3 WHERE id=1", [])?;
    assert!(Catalog::read(&db, 1, Format::Folder, Layout::Shared).is_err());
    Ok(())
}
