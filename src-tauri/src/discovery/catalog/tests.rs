use super::*;
use serde_json::{json, Value};

struct Fixture {
    _temp: tempfile::TempDir,
    db: Database,
    state: Discovery,
    root: Folder,
}
impl Fixture {
    fn new() -> DbResult<Self> {
        let temp = tempfile::tempdir()?;
        let base = temp.path().canonicalize()?;
        let db = Database::open(&base.join("test.db"))?;
        let state = Discovery::new(&base);
        let root = Folder {
            id: "abc".into(),
            name: "工作".into(),
            path: base.join("workspace"),
        };
        fs::create_dir_all(root.path.join("项目"))?;
        Ok(Self {
            _temp: temp,
            db,
            state,
            root,
        })
    }

    fn seed(&self) -> DbResult<()> {
        self.db.write_blocking(|c| {
            c.execute_batch(
                "INSERT INTO knowledge_base(name) VALUES('技术'),('私有');
                INSERT INTO document(base_id,title) VALUES(1,'数据库索引'),(2,'数据库');
                INSERT INTO document_body(document_id,content_lake,plain_text) VALUES
                (1,'<img src=\"qimo://localhost/images/15\">','MySQL 联合索引'),
                (2,'','Oracle 优化');",
            )?;
            for (id, text) in [(1, "MySQL 联合索引"), (2, "Oracle 优化")] {
                c.execute(
                    "INSERT INTO document_search(document_id,signature) VALUES(?,?)",
                    params![id, store::search::signature(text)],
                )?;
            }
            store::publication::save_draft(c, 1, "待发布", "<p>草稿</p>", "秘密计划")?;
            Ok(())
        })?;
        fs::write(
            self.root.path.join("项目/装修计划.md"),
            "MySQL 联合索引\n![图](../image.png)\n[附件](合同%20A.pdf)",
        )?;
        fs::write(self.root.path.join("ignored.txt"), "MySQL")?;
        self.index()
    }

    fn index(&self) -> DbResult<()> {
        let db = open(&self.state.path)?;
        db.execute_batch("CREATE TEMP TABLE seen(id INTEGER PRIMARY KEY AUTOINCREMENT,path TEXT NOT NULL UNIQUE)")?;
        let books = store::open_reader(self.db.path())?;
        let mut writer = Writer {
            db: &db,
            books: &books,
            state: &self.state,
            preferences: self.state.preferences(),
            letters: Initials::default(),
            pending: 0,
        };
        walk(&self.root.path, |path, file| {
            writer
                .file(&self.root.id, path, file)
                .map_err(|e| e.to_string())
        })?;
        writer.finish(&self.root.id)?;
        writer.documents(None)?;
        writer.flush()
    }

    fn find(&self, term: &str, filter: Value) -> DbResult<Vec<Value>> {
        let filter = serde_json::from_value(filter)?;
        let matches = query::search(
            &self.db,
            &self.state,
            std::slice::from_ref(&self.root),
            term,
            0,
            &filter,
            &|| false,
        )?;
        Ok(serde_json::from_value(serde_json::to_value(matches)?)?)
    }
}

#[test]
fn mixed_sources_scope_syntax_drafts_and_live_scan() -> DbResult<()> {
    let f = Fixture::new()?;
    f.seed()?;
    assert_eq!(f.find("MySQL 索引", json!({}))?.len(), 2);
    let all = f.find("MySQL", json!({"all":true}))?;
    assert_eq!(all.len(), 2);
    assert!(all
        .iter()
        .all(|hit| hit.get("snippet").is_none() && hit.get("location").is_none()));
    assert_eq!(f.find("\"MySQL 联合索引\"", json!({}))?.len(), 2);
    assert_eq!(f.find("数据库 -Oracle", json!({}))?.len(), 1);
    assert_eq!(f.find("title:数据库", json!({}))?[0]["title"], "数据库");
    assert_eq!(f.find("title:数据库", json!({"baseId":1}))?.len(), 1);
    assert_eq!(f.find("秘密", json!({}))?[0]["draft"], true);
    assert_eq!(f.find("MySQL", json!({"scope":"books"}))?.len(), 1);
    assert_eq!(
        f.find("path:工作/项目 type:md after:2000-01-01", json!({}))?[0]["path"],
        "项目/装修计划.md"
    );
    assert_eq!(f.find("content:MySQL", json!({"folderId":"abc"}))?.len(), 1);
    assert_eq!(f.find("file:合同", json!({}))?[0]["matched"], "附件");
    #[cfg(target_os = "macos")]
    {
        assert_eq!(f.find("title:zxjh", json!({}))?.len(), 1);
        assert_eq!(f.find("sjksy", json!({}))?.len(), 1);
    }
    f.state.worker.lock().unwrap().preferences.folders = false;
    assert_eq!(
        f.find("content:联合索引", json!({"scope":"folders"}))?
            .len(),
        1
    );
    Ok(())
}

#[test]
fn index_updates_and_handles_missing_files_without_copying_contents() -> DbResult<()> {
    let f = Fixture::new()?;
    f.seed()?;
    let file = f.root.path.join("项目/装修计划.md");
    let before = fs::read(&file)?;
    f.index()?;
    assert_eq!(before, fs::read(&file)?);
    let db = open(&f.state.path)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM catalog", [], |r| r.get::<_, usize>(0))?,
        3
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM picture", [], |r| r.get::<_, usize>(0))?,
        0
    );
    assert!(!fs::read(&f.state.path)?
        .windows(before.len())
        .any(|s| s == before));
    fs::write(&file, "改过的新内容")?;
    f.index()?;
    assert_eq!(f.find("改过", json!({}))?.len(), 1);
    assert_eq!(f.find("MySQL", json!({"scope":"folders"}))?.len(), 0);
    fs::remove_file(file)?;
    f.index()?;
    assert!(f.find("title:装修", json!({}))?.is_empty());
    Ok(())
}

#[test]
fn picture_queue_links_both_sources_without_network_or_external_paths() -> DbResult<()> {
    let f = Fixture::new()?;
    f.state.worker.lock().unwrap().preferences.ocr = true;
    f.seed()?;
    fs::write(
        f.root.path.join("extra.md"),
        "![a](https://domain.example/a.png) ![](../outside.png)",
    )?;
    f.index()?;
    let db = open(&f.state.path)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM picture", [], |r| r.get::<_, usize>(0))?,
        2
    );
    db.execute_batch("UPDATE picture SET digest='a'; INSERT INTO recognized(digest,content) VALUES('a','订单编号 2203')")?;
    let hits = f.find("ocr:订单编号", json!({}))?;
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|hit| hit["image"] == "15"));
    assert!(hits.iter().any(|hit| hit["image"] == "image.png"));
    Ok(())
}

#[test]
#[ignore = "isolated 100k-document search benchmark"]
fn compare_search() -> DbResult<()> {
    use std::time::Instant;
    let f = Fixture::new()?;
    f.db.write_blocking(|c| {
        let tx = c.transaction()?;
        tx.execute("INSERT INTO knowledge_base(name) VALUES('基准')", [])?;
        {
            let mut doc = tx.prepare("INSERT INTO document(base_id,title) VALUES(1,?)")?;
            let mut body = tx.prepare(
                "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES(?,'',?)",
            )?;
            let mut sig =
                tx.prepare("INSERT INTO document_search(document_id,signature) VALUES(?,?)")?;
            for id in 1..=100000 {
                let text = format!(
                    "文档第{id}页，搜索中文正文与英文 MySQL 表，例子{:#x}",
                    id * 7919
                );
                doc.execute([format!("基准文稿{id}")])?;
                body.execute(params![id, text])?;
                sig.execute(params![id, store::search::signature(&text)])?;
            }
        }
        tx.commit()?;
        Ok(())
    })?;
    f.index()?;
    f.db.warm_search()?;
    let mut times = Vec::new();
    for i in 0..40 {
        let term = format!("第{}页", i * 913 + 7);
        let start = Instant::now();
        let hits = f.find(&term, json!({"scope":"books"}))?;
        assert_eq!(hits.len(), 1);
        times.push(start.elapsed().as_micros());
    }
    times.sort();
    let mut titles = Vec::new();
    for i in 0..40 {
        let term = format!("title:基准文稿{}", i * 331 + 736);
        let start = Instant::now();
        let hits = f.find(&term, json!({"scope":"books"}))?;
        assert!(!hits.is_empty());
        titles.push(start.elapsed().as_micros());
    }
    titles.sort();
    eprintln!(
        "100k titles, us p50={} p95={} max={}",
        titles[20], titles[37], titles[39]
    );
    eprintln!(
        "100k enhanced, us p50={} p95={} max={}",
        times[20], times[37], times[39]
    );
    Ok(())
}

#[test]
fn attachment_search_uses_content_addresses_and_never_reads_blobs() -> DbResult<()> {
    let f = Fixture::new()?;
    f.seed()?;
    let digest = "abcde123".repeat(8);
    f.db.write_blocking(|db| {
        db.execute(
            "INSERT INTO attachment(sha256,name) VALUES(?,'技术报告.pdf')",
            [&digest],
        )?;
        db.execute(
            "UPDATE document_body SET content_lake=? WHERE document_id=1",
            [format!(
                r#"<a href="https://qimo.invalid/attachments/{digest}">附件</a>"#
            )],
        )?;
        db.execute(
            "UPDATE document SET updated_at=updated_at+100 WHERE id=1",
            [],
        )?;
        Ok(())
    })?;
    f.index()?;
    assert_eq!(f.find("file:技术报告", json!({}))?[0]["id"], 1);
    Ok(())
}
