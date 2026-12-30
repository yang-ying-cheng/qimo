use super::*;
use crate::store;
use rusqlite::Connection;
use serde_json::json;

pub(super) fn work(input: serde_json::Value, apply: bool) -> Work {
    let req: Request = serde_json::from_value(input).unwrap();
    Work {
        digest: Sha256::new().chain_update(serde_json::to_vec(&req).unwrap()),
        req,
        apply,
        output: Report::default(),
        on_progress: Channel::new(|_| Ok(())),
        last: Instant::now(),
    }
}

fn run(conn: &mut Connection, input: serde_json::Value, token: Option<&str>) -> DbResult<Report> {
    let mut work = work(input, token.is_some());
    let tx = conn.transaction()?;
    books::process(&tx, &mut work)?;
    work.verify(token)?;
    if token.is_some() {
        tx.commit()?;
    }
    Ok(work.output)
}

fn fixture() -> DbResult<Connection> {
    let mut db = Connection::open_in_memory()?;
    store::initialize(&mut db)?;
    db.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('第一本'),('第二本');
        INSERT INTO document(id,base_id,parent_id,title,sort_order) VALUES
        (1,1,NULL,'甲',1),(2,1,1,'乙',1),(3,1,2,'丙',1),(4,1,NULL,'丁',2);
        INSERT INTO document_body(document_id,content_lake,plain_text)
        VALUES (2,'<p>原文</p>','原文');",
    )?;
    Ok(db)
}

#[test]
fn batch_subtrees_are_copied_once_and_move_cycles_are_rejected() -> DbResult<()> {
    let mut db = fixture()?;
    store::publication::save_draft(&mut db, 2, "乙", "<p>草稿</p>", "草稿")?;
    let mut req = json!({"action":"copy","baseId":1,"notes":[{"id":1},{"id":2}],"all":false,"options":{"base":2}});
    let preview = run(&mut db, req.clone(), None)?;
    assert_eq!(preview.changed, 3);
    let done = run(&mut db, req.clone(), Some(&preview.token))?;
    assert_eq!(done.changes.len(), 3);
    assert_eq!(
        db.query_row("SELECT count(*) FROM document WHERE base_id=2", [], |r| r
            .get::<_, i64>(
            0
        ))?,
        3
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM document_draft", [], |r| r
            .get::<_, i64>(0))?,
        2
    );
    req["action"] = json!("move");
    req["options"] = json!({"base":1,"parent":3});
    assert!(run(&mut db, req.clone(), None).is_err());
    req["options"] = json!({"base":2});
    let preview = run(&mut db, req.clone(), None)?;
    run(&mut db, req, Some(&preview.token))?;
    store::validate_tree(&db)?;
    assert_eq!(
        db.query_row("SELECT count(*) FROM document WHERE base_id=2", [], |r| r
            .get::<_, i64>(
            0
        ))?,
        6
    );
    Ok(())
}

#[test]
fn batch_replace_only_touches_drafts_and_stale_preview_rolls_back() -> DbResult<()> {
    let mut db = fixture()?;
    let req = json!({"action":"replace","baseId":1,"notes":[],"all":true,
        "options":{"find":"原文","replacement":"新 < 文"}});
    let preview = run(&mut db, req.clone(), None)?;
    assert_eq!(preview.changed, 1);
    db.execute("UPDATE document SET title='外部变更' WHERE id=4", [])?;
    assert!(run(&mut db, req.clone(), Some(&preview.token)).is_err());
    assert!(!store::publication::installed(&db)?);
    let preview = run(&mut db, req.clone(), None)?;
    run(&mut db, req, Some(&preview.token))?;
    assert_eq!(
        db.query_row("SELECT content_lake FROM document_draft", [], |r| r
            .get::<_, String>(0))?,
        "<p>新 &lt; 文</p>"
    );
    assert_eq!(
        db.query_row("SELECT plain_text FROM document_body", [], |r| r
            .get::<_, String>(0))?,
        "原文"
    );
    Ok(())
}

#[test]
fn batch_delete_restores_overlapping_branches_together() -> DbResult<()> {
    let mut db = fixture()?;
    let req =
        json!({"action":"delete","baseId":1,"notes":[{"id":1},{"id":3}],"all":false,"options":{}});
    let preview = run(&mut db, req.clone(), None)?;
    let done = run(&mut db, req, Some(&preview.token))?;
    assert_eq!(done.changed, 3);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM document WHERE trash_root_id=1",
            [],
            |r| r.get::<_, i64>(0)
        )?,
        3
    );
    store::validate_tree(&db)?;
    Ok(())
}

#[test]
fn batch_all_is_scoped_excluded_and_bounded_at_one_hundred_thousand() -> DbResult<()> {
    let mut db = fixture()?;
    db.execute_batch(
        "WITH RECURSIVE rows(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM rows WHERE n<99996)
        INSERT INTO document(base_id,title,sort_order) SELECT 1,'文档'||n,n+2 FROM rows;",
    )?;
    let req = json!({"action":"export","baseId":1,"notes":[{"id":4}],"all":true,"options":{"format":"zip"}});
    let start = Instant::now();
    let preview = run(&mut db, req, None)?;
    eprintln!("100k metadata preview: {:?}", start.elapsed());
    assert_eq!(preview.changed, 99_999);
    assert!(preview.changes.is_empty());
    assert_eq!(preview.examples.len(), 80);
    Ok(())
}

#[test]
fn batch_validates_exclusions_and_existing_sibling_names_before_commit() -> DbResult<()> {
    let mut db = fixture()?;
    let req = json!({"action":"delete","baseId":1,"all":true,"notes":[{"id":2}],"options":{}});
    assert!(run(&mut db, req, None).is_err());
    let req = json!({"action":"rename","baseId":1,"all":false,"notes":[{"id":1}],"options":{"name":"丁"}});
    assert!(run(&mut db, req, None).is_err());
    let req = json!({"action":"rename","baseId":1,"all":true,"notes":[],"options":{"number":2,"start":1}});
    let preview = run(&mut db, req.clone(), None)?;
    assert_eq!(preview.changed, 4);
    run(&mut db, req, Some(&preview.token))?;
    assert_eq!(
        db.query_row("SELECT title FROM document WHERE id=1", [], |r| r
            .get::<_, String>(0))?,
        "01甲"
    );
    Ok(())
}
