use super::*;
use crate::test_support::{icon_png, Scratch};

fn fixture() -> DbResult<Connection> {
    let mut conn = Connection::open_in_memory()?;
    initialize(&mut conn)?;
    conn.execute(
        "INSERT INTO knowledge_base(name) VALUES ('工作'),('生活')",
        [],
    )?;
    Ok(conn)
}

// Search tests inject arbitrary signatures, including false positives.
fn save(
    conn: &mut Connection,
    id: i64,
    title: &str,
    content: &str,
    text: &str,
    signature: &[u8],
) -> DbResult<()> {
    publication::save_draft(conn, id, title, content, text)?;
    publication::publish(conn, id)?;
    search::update_index(conn, id, signature)
}

#[test]
fn deleting_book_purges_its_tree_drafts_trash_and_only_unshared_media() -> DbResult<()> {
    let mut conn = fixture()?;
    let scratch = Scratch::new("book-delete")?;
    let file = scratch.0.join("attachment");
    let media = |id: u8| -> DbResult<String> {
        let digest: [u8; 32] = Sha256::digest([id]).into();
        conn.execute(
            "INSERT INTO image(id,sha256,mime_type,data) VALUES (?,?,'image/png',?)",
            params![id, digest, [id]],
        )?;
        std::fs::write(&file, [id])?;
        let key = crate::attachments::store(&conn, "附件", &file)?;
        Ok(format!(
            r#"<img src="qimo://localhost/images/{id}?w=100"><a href="https://qimo.invalid/attachments/{key}">附件</a>"#
        ))
    };
    let body = media(1)?;
    let draft = media(2)?.replace(
        r#"<img src="qimo://localhost/images/2?w=100">"#,
        r#"<card name="image" value="data:%7B%22src%22%3A%22qimo%3A%2F%2Flocalhost%2Fimages%2F2%22%7D"></card>"#,
    );
    let trash = media(3)?;
    let shared_draft = media(4)?;
    let shared_trash = media(5)?;
    let root = tree::create(&conn, 1, None)?;
    let content = format!("{body}{shared_draft}{shared_trash}");
    insert_imported_body(&conn, root, &content, "删除目标")?;
    publication::save_draft(&mut conn, root, "草稿", &draft, "")?;
    let child = tree::create(&conn, 1, Some(root))?;
    insert_imported_body(&conn, child, &trash, "")?;
    tree::trash(&conn, child)?;
    book_icon::save(&mut conn, 1, Some(&icon_png(128, 32)?))?;

    // References exclusively in another book's draft or trash must survive.
    let retained = publication::create(&mut conn, 2, None)?;
    publication::save_draft(&mut conn, retained, "保留", &shared_draft, "")?;
    let deleted = tree::create(&conn, 2, None)?;
    insert_imported_body(&conn, deleted, &shared_trash, "")?;
    tree::trash(&conn, deleted)?;

    let removed = deletion::remove(&mut conn, Target::Book(1), &[])?.images;
    assert_eq!(removed.len(), 3);
    for id in 1..=3u8 {
        let digest: [u8; 32] = Sha256::digest([id]).into();
        assert!(removed.contains(&digest));
    }
    assert!(!conn
        .prepare("SELECT 1 FROM knowledge_base WHERE id=1")?
        .exists([])?);
    assert!(!conn
        .prepare("SELECT 1 FROM document WHERE base_id=1")?
        .exists([])?);
    assert!(!conn.prepare("SELECT 1 FROM book_icon")?.exists([])?);
    assert!(!conn.prepare("PRAGMA foreign_key_check")?.exists([])?);
    assert_eq!(
        load_body(&conn, retained, None, true)?.content,
        Some(shared_draft)
    );
    tree::restore(&mut conn, deleted)?;
    assert_eq!(
        load_body(&conn, deleted, None, false)?.content,
        Some(shared_trash)
    );
    for table in ["image", "attachment", "attachment_chunk"] {
        let ids = conn
            .prepare(&format!("SELECT id FROM {table} ORDER BY id"))?
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(ids, [4, 5], "{table}");
    }
    crate::attachments::verify_all(&conn)?;
    Ok(())
}

#[test]
fn deleting_book_rolls_back_entire_operation_and_supports_legacy_libraries() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = tree::create(&conn, 1, None)?;
    let lake = r#"<img src="qimo://localhost/images/1">"#;
    insert_imported_body(&conn, id, lake, "可恢复")?;
    conn.execute_batch(
        "INSERT INTO image(sha256,mime_type,data) VALUES (X'01','image/png',X'02');
         CREATE TEMP TRIGGER fail_cleanup BEFORE DELETE ON image
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )?;
    assert!(deletion::remove(&mut conn, Target::Book(1), &[]).is_err());
    assert_eq!(
        load_body(&conn, id, None, false)?.content.as_deref(),
        Some(lake)
    );
    assert!(conn.prepare("SELECT 1 FROM image")?.exists([])?);
    assert_eq!(workspace(&conn, None, None)?.books.len(), 2);
    conn.execute_batch("DROP TRIGGER fail_cleanup")?;
    deletion::remove(&mut conn, Target::Book(1), &[])?;
    deletion::remove(&mut conn, Target::Book(2), &[])?;
    assert!(workspace(&conn, None, None)?.books.is_empty());
    assert_eq!(version(&conn)?, 2);
    Ok(())
}

#[test]
fn first_draft_is_reopenable_and_only_enters_body_search_on_publish() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = publication::create(&mut conn, 1, None)?;
    let created = publication::created_at(&conn, id)?;
    assert_eq!(created, Some(Document::get(&conn, id)?.updated_at));
    let initial = load_body(&conn, id, None, false)?;
    assert!(!initial.published && initial.has_draft);
    assert_eq!(initial.content.as_deref(), Some(""));

    publication::save_draft(&mut conn, id, "第一篇", "<p>草稿内容</p>", "草稿内容")?;
    let reopened = load_body(&conn, id, None, false)?;
    assert!(!reopened.published && reopened.has_draft);
    assert_eq!(reopened.content.as_deref(), Some("<p>草稿内容</p>"));
    assert_eq!(Document::get(&conn, id)?.title, "第一篇");
    assert!(search::search(&conn, "草稿内容", 0)?.is_empty());
    assert!(!conn.prepare("SELECT 1 FROM document_body")?.exists([])?);

    publication::publish(&mut conn, id)?;
    let preview = load_body(&conn, id, reopened.tag, false)?;
    assert!(preview.published && !preview.has_draft);
    assert!(preview.content.is_none());
    assert_eq!(preview.title, "第一篇");
    assert_eq!(publication::created_at(&conn, id)?, created);
    assert_eq!(search::search(&conn, "草稿内容", 0)?.len(), 1);

    // Publishing an empty document and repeating a completed update are valid.
    let blank = publication::create(&mut conn, 1, None)?;
    assert_eq!(publication::publish(&mut conn, blank)?, Some(blank));
    assert_eq!(publication::publish(&mut conn, blank)?, None);
    assert!(publication::is_published(&conn, blank)?);
    assert!(!conn.prepare("SELECT 1 FROM document_draft")?.exists([])?);
    Ok(())
}

#[test]
fn draft_update_preserves_the_published_snapshot_until_commit() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = tree::create(&conn, 1, None)?;
    conn.execute("UPDATE document SET title='旧标题', updated_at=42", [])?;
    insert_imported_body(&conn, id, "<p>大海</p>", "大海")?;
    publication::publish(&mut conn, id)?;
    assert_eq!(version(&conn)?, 2);
    let initial = load_body(&conn, id, None, false)?;
    assert!(initial.published && !initial.has_draft);

    let indexed = publication::save_draft(&mut conn, id, "新标题", "<p>森林</p>", "森林")?;
    assert_eq!(indexed, None);
    assert_eq!(version(&conn)?, 5);
    assert_eq!(publication::created_at(&conn, id)?, None);
    let draft = load_body(&conn, id, initial.tag, true)?;
    assert!(draft.published && draft.has_draft);
    assert_eq!(draft.title, "新标题");
    assert_eq!(draft.content.as_deref(), Some("<p>森林</p>"));
    let preview = load_body(&conn, id, draft.tag, false)?;
    assert!(preview.published && preview.has_draft);
    assert_eq!(preview.title, "旧标题");
    assert_eq!(preview.content, initial.content);
    assert_eq!(Document::get(&conn, id)?.updated_at, 42);

    conn.execute_batch(
        "CREATE TEMP TRIGGER fail_publish BEFORE DELETE ON document_draft
         BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )?;
    assert!(publication::publish(&mut conn, id).is_err());
    assert_eq!(Document::get(&conn, id)?.title, "旧标题");
    assert_eq!(load_body(&conn, id, None, false)?.content, initial.content);
    assert_eq!(load_body(&conn, id, None, true)?.content, draft.content);
    assert_eq!(search::search(&conn, "大海", 0)?.len(), 1);
    assert!(search::search(&conn, "森林", 0)?.is_empty());
    conn.execute_batch("DROP TRIGGER fail_publish")?;

    publication::publish(&mut conn, id)?;
    assert_eq!(Document::get(&conn, id)?.title, "新标题");
    assert_eq!(load_body(&conn, id, None, false)?.content, draft.content);
    assert!(search::search(&conn, "大海", 0)?.is_empty());
    assert_eq!(search::search(&conn, "森林", 0)?.len(), 1);
    Ok(())
}

#[test]
fn reading_tasks_patch_only_the_matching_rows_in_publication_and_draft() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = tree::create(&conn, 1, None)?;
    let first = r#"<li id="a" class="lake-list-node lake-list-task"><card type="inline" name="checkbox" value="data:false"></card><span>同名</span></li>"#;
    let second = r#"<li id="other" data-lake-id="b" class="lake-list-task"><card value='data:false' name='checkbox'/><span>同名</span></li>"#;
    let media =
        r#"<img src="qimo://localhost/images/1"><card name="file" value="data:false"></card>"#;
    let published = format!("<ul>{first}{second}</ul>{media}");
    let draft = format!("<p>未发布</p><ul>{second}{first}</ul>");
    insert_imported_body(&conn, id, &published, "[ ] 同名\n[ ] 同名")?;
    publication::save_draft(
        &mut conn,
        id,
        "新标题",
        &draft,
        "未发布\n[ ] 同名\n[ ] 同名",
    )?;
    let toggle = |checked| tasks::Task {
        id: "b".into(),
        index: 1,
        checked,
    };

    let before = load_body(&conn, id, None, false)?;
    tasks::save(&mut conn, id, &[toggle(true)])?;
    let after = load_body(&conn, id, before.tag, false)?;
    assert!(after.has_draft && after.published);
    assert_eq!(after.title, before.title);
    assert_eq!(
        after.content,
        Some(published.replace("'data:false'", "'data:true'"))
    );
    let private = load_body(&conn, id, None, true)?;
    assert_eq!(private.title, "新标题");
    assert_eq!(
        private.content,
        Some(draft.replace("'data:false'", "'data:true'"))
    );
    assert_eq!(search::search(&conn, "[X] 同名", 0)?.len(), 1);
    assert!(search::search(&conn, "未发布", 0)?.is_empty());

    conn.execute_batch(
        "CREATE TEMP TRIGGER fail_task BEFORE UPDATE ON document_draft
        BEGIN SELECT RAISE(ABORT, 'test failure'); END;",
    )?;
    assert!(tasks::save(&mut conn, id, &[toggle(false)]).is_err());
    assert_eq!(load_body(&conn, id, None, false)?.content, after.content);
    conn.execute_batch("DROP TRIGGER fail_task")?;
    tasks::save(&mut conn, id, &[toggle(false)])?;
    assert_eq!(load_body(&conn, id, None, false)?.content, Some(published));
    publication::publish(&mut conn, id)?;
    assert_eq!(load_body(&conn, id, None, false)?.content, Some(draft));
    Ok(())
}

#[test]
fn reading_tasks_support_legacy_lists_and_reject_stale_batches() -> DbResult<()> {
    let scratch = Scratch::new("reading-tasks")?;
    let path = scratch.0.join("library.db");
    let mut conn = Connection::open(&path)?;
    initialize(&mut conn)?;
    let base = insert_book(&conn, "清单")?;
    let id = tree::create(&conn, base, None)?;
    let lake = r#"<ul><li>普通</li><li class="lake-list-task"><card name="checkbox" value="false"/>待办</li><li class="lake-list-task" id="b"><card name="checkbox" value="true"/>完成</li></ul>"#;
    insert_imported_body(&conn, id, lake, "普通\n待办\n完成")?;
    let mut batch = [
        tasks::Task {
            id: "generated".into(),
            index: 0,
            checked: true,
        },
        tasks::Task {
            id: "stale".into(),
            index: 1,
            checked: false,
        },
    ];
    assert!(tasks::save(&mut conn, id, &batch).is_err());
    assert_eq!(
        load_body(&conn, id, None, false)?.content.as_deref(),
        Some(lake)
    );

    batch[1].id = "b".into();
    tasks::save(&mut conn, id, &batch)?;
    drop(conn);
    let mut conn = Connection::open(&path)?;
    initialize(&mut conn)?;
    let body = load_body(&conn, id, None, false)?;
    assert!(!body.has_draft);
    assert_eq!(
        body.content,
        Some(lake.replace("true", "false").replacen("false", "true", 1))
    );
    assert_eq!(version(&conn)?, 2);
    tree::trash(&conn, id)?;
    assert!(tasks::save(&mut conn, id, &batch).is_err());
    Ok(())
}

#[test]
fn shared_body_tag_still_returns_the_requested_versions_title() -> DbResult<()> {
    let mut conn = fixture()?;
    conn.execute_batch(crate::attachments::SCHEMA)?;
    let id = tree::create(&conn, 1, None)?;
    insert_imported_body(&conn, id, "不变", "不变")?;
    let original = load_body(&conn, id, None, false)?;
    publication::save_draft(&mut conn, id, "仅改标题", "不变", "不变")?;
    assert_eq!(version(&conn)?, 5);
    let draft = load_body(&conn, id, original.tag, true)?;
    assert!(draft.content.is_none() && draft.has_draft);
    assert_eq!(draft.title, "仅改标题");
    let published = load_body(&conn, id, draft.tag, false)?;
    assert!(published.content.is_none() && published.has_draft);
    assert_eq!(published.title, original.title);
    Ok(())
}

#[test]
fn drafts_follow_explicit_rename_trash_restore_and_permanent_deletion() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = publication::create(&mut conn, 1, None)?;
    publication::publish(&mut conn, id)?;
    publication::save_draft(&mut conn, id, "原名", "编辑中", "编辑中")?;
    publication::rename(&mut conn, id, "目录改名")?;
    tree::trash(&conn, id)?;
    assert!(publication::save_draft(&mut conn, id, "迟到", "", "").is_err());
    assert!(publication::publish(&mut conn, id).is_err());
    assert!(load_body(&conn, id, None, true).is_err());

    tree::restore(&mut conn, id)?;
    let draft = load_body(&conn, id, None, true)?;
    assert_eq!(draft.title, "目录改名");
    assert_eq!(draft.content.as_deref(), Some("编辑中"));
    assert_eq!(load_body(&conn, id, None, false)?.title, "目录改名");
    tree::trash(&conn, id)?;
    conn.execute("DELETE FROM document WHERE trash_root_id=?", [id])?;
    assert!(!conn.prepare("SELECT 1 FROM document_draft")?.exists([])?);
    assert!(!conn
        .prepare("SELECT 1 FROM document_publication")?
        .exists([])?);
    Ok(())
}

#[test]
fn pooled_readers_see_drafts_after_lazy_upgrade_and_reopening() -> DbResult<()> {
    let scratch = Scratch::new("draft-pool")?;
    let path = scratch.0.join("library.db");
    let db = Database::open(&path)?;
    let base = db.write_blocking(|conn| insert_book(conn, "笔记"))?;
    for _ in 0..2 {
        assert!(!db.read_blocking(|conn| Ok(publication::installed(conn)?))?);
    }
    let id = db.write_blocking(|conn| publication::create(conn, base, None))?;
    db.write_blocking(|conn| publication::save_draft(conn, id, "草稿", "正文", "正文"))?;
    for _ in 0..2 {
        let body = db.read_blocking(|conn| load_body(conn, id, None, false))?;
        assert!(!body.published && body.has_draft);
        assert_eq!(body.content.as_deref(), Some("正文"));
    }
    drop(db);
    let reopened = Database::open(&path)?;
    let body = reopened.read_blocking(|conn| load_body(conn, id, None, false))?;
    assert!(!body.published && body.has_draft);
    assert_eq!(body.title, "草稿");
    Ok(())
}

#[test]
fn workspace_marks_live_documents_for_each_book_without_switching() -> DbResult<()> {
    let mut db = fixture()?;
    let root = tree::create(&db, 2, None)?;
    tree::create(&db, 2, Some(root))?;

    let view = workspace(&db, Some(1), None)?;
    assert!(view.docs.is_empty());
    assert!(!view.books[0].has_documents);
    assert!(view.books[1].has_documents);

    tree::trash(&db, root)?;
    assert!(!workspace(&db, Some(1), None)?.books[1].has_documents);
    tree::restore(&mut db, root)?;
    assert!(workspace(&db, Some(1), None)?.books[1].has_documents);
    Ok(())
}

#[test]
fn book_icons_are_lazy_and_workspace_only_returns_presence() -> DbResult<()> {
    let mut db = fixture()?;
    let doc = tree::create(&db, 1, None)?;
    db.execute(
        "UPDATE document SET updated_at=1766000000123 WHERE id=?",
        [doc],
    )?;
    assert_eq!(book_icon::load(&db, 1)?, None);
    book_icon::save(&mut db, 1, None)?;
    let first = icon_png(128, 10)?;
    assert!(book_icon::save(&mut db, 99, Some(&first)).is_err());
    assert_eq!(version(&db)?, 2);
    assert!(!workspace(&db, None, None)?.books[0].has_icon);

    book_icon::save(&mut db, 1, Some(&first))?;
    assert_eq!(version(&db)?, 4);
    let data = serde_json::to_value(workspace(&db, Some(1), None)?)?;
    assert_eq!(
        data["books"][0],
        serde_json::json!({"id":1, "name":"工作", "hasIcon":true, "hasDocuments":true})
    );
    assert_eq!(data["books"][1]["hasIcon"], false);
    assert_eq!(data["books"][1]["hasDocuments"], false);
    assert_eq!(data["docs"][0]["updatedAt"], 1766000000123_i64);
    assert_eq!(book_icon::load(&db, 1)?.as_deref(), Some(first.as_str()));

    let second = icon_png(128, 20)?;
    book_icon::save(&mut db, 1, Some(&second))?;
    assert_eq!(book_icon::load(&db, 1)?.as_deref(), Some(second.as_str()));
    book_icon::save(&mut db, 1, None)?;
    assert_eq!(book_icon::load(&db, 1)?, None);
    assert!(!workspace(&db, None, None)?.books[0].has_icon);
    book_icon::save(&mut db, 2, Some(&first))?;
    db.execute("DELETE FROM knowledge_base WHERE id=2", [])?;
    assert!(!db.prepare("SELECT 1 FROM book_icon")?.exists([])?);
    Ok(())
}

#[test]
fn pooled_readers_see_the_first_custom_icon_without_reopening() -> DbResult<()> {
    let scratch = Scratch::new("book-icon-pool")?;
    let db = Database::open(&scratch.0.join("library.db"))?;
    let base_id = db.write_blocking(|conn| insert_book(conn, "笔记"))?;
    for _ in 0..2 {
        db.read_blocking(|conn| {
            assert!(!workspace(conn, Some(base_id), None)?.books[0].has_icon);
            Ok(())
        })?;
    }
    let icon = icon_png(128, 32)?;
    db.write_blocking(|conn| book_icon::save(conn, base_id, Some(&icon)))?;
    let saved = db.read_blocking(|conn| book_icon::load(conn, base_id))?;
    assert!(saved.as_ref() == Some(&icon));
    db.read_blocking(|conn| {
        assert!(workspace(conn, Some(base_id), None)?.books[0].has_icon);
        Ok(())
    })
}

#[test]
fn book_icon_validation_preserves_previous_bytes() -> DbResult<()> {
    let mut db = fixture()?;
    let valid = icon_png(128, 32)?;
    book_icon::save(&mut db, 1, Some(&valid))?;
    for bad in [
        "not base64".to_owned(),
        "AAAA".to_owned(),
        format!("data:image/png;base64,{valid}"),
        valid[..valid.len() - 12].to_owned(),
        icon_png(129, 1)?,
        "A".repeat(180_000),
    ] {
        assert!(book_icon::save(&mut db, 1, Some(&bad)).is_err());
    }
    assert_eq!(book_icon::load(&db, 1)?, Some(valid));
    Ok(())
}

#[test]
fn book_icons_preserve_attachments_and_allow_imports_under_v4() -> DbResult<()> {
    let scratch = Scratch::new("book-icons")?;
    let file = scratch.0.join("fixture");
    let path = scratch.0.join("library.db");
    let mut db = Connection::open(&path)?;
    initialize(&mut db)?;
    let base = insert_book(&db, "测试")?;
    std::fs::write(&file, b"attachment")?;
    let id = crate::attachments::store(&db, "a", &file)?;
    assert_eq!(version(&db)?, 3);
    let icon = icon_png(128, 123)?;
    book_icon::save(&mut db, base, Some(&icon))?;
    drop(db);
    let reopened = Database::import_connection(&path)?;
    assert_eq!(version(&reopened)?, 4);
    assert_eq!(book_icon::load(&reopened, base)?, Some(icon));
    assert_eq!(crate::attachments::store(&reopened, "b", &file)?, id);
    crate::attachments::verify_all(&reopened)?;
    Ok(())
}

#[test]
fn empty_and_incompatible_databases_are_not_populated() -> DbResult<()> {
    let mut conn = Connection::open_in_memory()?;
    initialize(&mut conn)?;
    let first = workspace(&conn, None, None)?;
    assert!(first.books.is_empty() && first.base_id.is_none() && first.active_id.is_none());
    conn.execute_batch("PRAGMA user_version=88")?;
    assert!(initialize(&mut conn).is_err());
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        88
    );
    conn.execute_batch("PRAGMA user_version=2;PRAGMA application_id=99")?;
    assert!(initialize(&mut conn).is_err());
    conn.execute_batch("PRAGMA application_id=0x51494d4f; DROP INDEX document_recent")?;
    assert!(initialize(&mut conn).is_err());
    assert!(!conn
        .prepare("SELECT 1 FROM sqlite_schema WHERE name='document_recent'")?
        .exists([])?);
    Ok(())
}

#[test]
fn migration_preserves_names_ids_lake_and_unmodified_image_pages() -> DbResult<()> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch(include_str!("v1.sql"))?;
    conn.execute_batch(
        "INSERT INTO knowledge_base(id,name) VALUES (4,'老师');
         INSERT INTO document(id,base_id,title) VALUES (23,4,'教学'),(300,4,'作废');
         DELETE FROM document WHERE id=300;
         INSERT INTO document(id,base_id,parent_id,content_lake,plain_text)
           VALUES (57,4,23,'<lake>桃李</lake>','桃李');
         INSERT INTO image(id,sha256,mime_type,data) VALUES (3,X'21','image/png',X'8950');",
    )?;
    let root = |db: &Connection| {
        db.query_row(
            "SELECT rootpage FROM sqlite_schema WHERE name='image'",
            [],
            |r| r.get::<_, i64>(0),
        )
    };
    let image_root = root(&conn)?;
    initialize(&mut conn)?;
    assert_eq!(version(&conn)?, 2);
    assert_eq!(root(&conn)?, image_root);
    assert_eq!(
        conn.query_row(
            "SELECT content_lake FROM document_body WHERE document_id=57",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "<lake>桃李</lake>"
    );
    let found = search::search(&conn, "桃李", 0)?;
    assert_eq!(found[0].path, "老师 / 教学");
    assert_eq!(found[0].doc.id, 57);
    assert!(tree::create(&conn, 4, None)? > 300);
    Ok(())
}

#[test]
fn only_unvisited_books_smaller_than_a_page_expand_on_first_open() -> DbResult<()> {
    let conn = fixture()?;
    let root = tree::create(&conn, 1, None)?;
    let leaf = tree::create(&conn, 1, Some(root))?;
    let view = || workspace(&conn, Some(1), Some(leaf));
    assert_eq!(view()?.initial_children.unwrap()[0].id, leaf);
    record_open(&conn, leaf)?;
    assert!(view()?.initial_children.is_none());
    conn.execute("UPDATE document SET last_opened_at=NULL WHERE id=?", [leaf])?;
    for _ in 2..TREE_PAGE_SIZE {
        tree::create(&conn, 1, Some(root))?;
    }
    assert!(view()?.initial_children.is_none());
    Ok(())
}

#[test]
fn navigation_pages_follow_exact_siblings_and_focus() -> DbResult<()> {
    let mut conn = fixture()?;
    tree::move_book(&mut conn, 2, 0)?;
    assert_eq!(workspace(&conn, None, None)?.base_id, Some(2));
    assert!(tree::move_book(&mut conn, 42, 0).is_err());
    for _ in 0..180 {
        tree::create(&conn, 1, None)?;
    }
    conn.execute("UPDATE document SET sort_order=0", [])?;
    let child = tree::create(&conn, 1, Some(172))?;
    let leaf = tree::create(&conn, 1, Some(child))?;
    conn.execute("UPDATE document SET last_opened_at=10 WHERE id=?", [leaf])?;
    let focused = workspace(&conn, Some(2), Some(leaf))?;
    assert_eq!(focused.base_id, Some(1));
    assert_eq!(focused.docs.len(), TREE_PAGE_SIZE);
    assert!(focused.ancestors[0].has_children);
    assert_eq!(
        focused.ancestors.iter().map(|d| d.id).collect::<Vec<_>>(),
        [172, child, leaf]
    );
    assert_eq!(workspace(&conn, None, None)?.active_id, Some(leaf));
    assert_eq!(workspace(&conn, Some(2), None)?.active_id, None);
    let mut loaded = focused.docs;
    while let Some(cursor) = loaded.last() {
        let page = tree::children(&conn, 1, None, Some(cursor.id))?;
        if page.is_empty() {
            break;
        }
        loaded.extend(page);
    }
    assert_eq!(
        loaded.iter().map(|d| d.id).collect::<Vec<_>>(),
        (1..=180).collect::<Vec<_>>()
    );
    assert!(tree::children(&conn, 1, None, Some(leaf)).is_err());
    assert!(tree::children(&conn, 2, None, Some(1)).is_err());
    assert!(tree::create(&conn, 2, Some(1)).is_err());
    tree::trash(&conn, leaf)?;
    assert_eq!(workspace(&conn, Some(1), Some(leaf))?.active_id, Some(1));
    Ok(())
}

#[test]
fn nested_moves_reject_cycles_and_cross_book_anchors() -> DbResult<()> {
    let mut conn = fixture()?;
    let a = tree::create(&conn, 1, None)?;
    let b = tree::create(&conn, 1, None)?;
    let c = tree::create(&conn, 1, Some(a))?;
    let d = tree::create(&conn, 1, Some(c))?;
    let other = tree::create(&conn, 2, None)?;
    for invalid in [a, c, d, other] {
        assert!(tree::move_branch(&mut conn, a, Some(invalid), None, None).is_err());
    }
    assert!(tree::move_branch(&mut conn, a, None, Some(other), None).is_err());
    assert!(tree::move_branch(&mut conn, a, None, Some(b), Some(b)).is_err());
    tree::move_branch(&mut conn, c, None, None, Some(a))?;
    assert_eq!(tree::children(&conn, 1, None, None)?[1].id, c);
    tree::move_branch(&mut conn, c, Some(b), None, None)?;
    assert_eq!(tree::size(&conn, b)?, 3);
    // More than ten moves into the same 1024-step gap must trigger safe re-spacing.
    for _ in 0..20 {
        let next = tree::create(&conn, 1, None)?;
        tree::move_branch(&mut conn, next, None, Some(b), None)?;
        let docs = tree::children(&conn, 1, None, None)?;
        assert_eq!(docs[docs.len() - 2].id, next);
    }
    Ok(())
}

#[test]
fn deleted_branches_restore_independently_after_parent_is_purged() -> DbResult<()> {
    let mut conn = fixture()?;
    let root = tree::create(&conn, 1, None)?;
    let child = tree::create(&conn, 1, Some(root))?;
    let leaf = tree::create(&conn, 1, Some(child))?;
    tree::trash(&conn, child)?;
    assert_eq!(tree::size(&conn, child)?, 2);
    assert_eq!(tree::size(&conn, root)?, 1);
    assert!(!tree::restore(&mut conn, child)?);
    tree::trash(&conn, child)?;
    tree::trash(&conn, root)?;
    assert!(tree::create(&conn, 1, Some(root)).is_err());
    assert!(save(&mut conn, leaf, "旧内容", "old", "old", &[]).is_err());
    assert_eq!(listings(&conn, true, 0)?.len(), 2);
    conn.execute("DELETE FROM document WHERE trash_root_id=?", [root])?;
    assert!(tree::restore(&mut conn, child)?);
    assert_eq!(Document::get(&conn, child)?.parent_id, None);
    assert_eq!(Document::get(&conn, leaf)?.parent_id, Some(child));
    assert_eq!(tree::size(&conn, child)?, 2);
    Ok(())
}

#[test]
fn title_hits_include_matching_body_once_then_continue_with_body_only_hits() -> DbResult<()> {
    let mut conn = fixture()?;
    let both = tree::create(&conn, 1, None)?;
    let body_only = tree::create(&conn, 2, None)?;
    for (id, title) in [(both, "Spring 笔记"), (body_only, "花园")] {
        let text = "第一段\n春天 Spring，第二次 Spring";
        save(&mut conn, id, title, "lake", text, &search::signature(text))?;
    }
    let result = search::search(&conn, "sPring", 0)?;
    assert_eq!(result.len(), 2);
    assert_eq!(result[0].doc.id, both);
    assert_eq!(result[0].snippet, "第一段 春天 Spring，第二次 Spring");
    assert_eq!(result[1].doc.id, body_only);
    let remaining = search::search(&conn, "spring", 1)?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].doc.id, body_only);
    Ok(())
}

#[test]
fn title_only_hits_skip_negative_signatures_and_never_show_unrelated_text() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = tree::create(&conn, 1, None)?;
    let title = "蓝莓日记";
    save(&mut conn, id, title, "lake", "", &[])?;
    assert!(search::search(&conn, "蓝莓", 0)?[0].snippet.is_empty());

    // Force a false positive: the title stays visible but the excerpt must not.
    save(&mut conn, id, title, "lake", "另一段文字", &[0xff; 32])?;
    assert!(search::search(&conn, "蓝莓", 0)?[0].snippet.is_empty());

    // Make plain_text unreadable. A negative signature must avoid fetching it.
    save(
        &mut conn,
        id,
        title,
        "lake",
        "文字",
        &search::signature("文字"),
    )?;
    conn.execute(
        "UPDATE document_body SET plain_text=X'FF' WHERE document_id=?",
        [id],
    )?;
    let result = search::search(&conn, "蓝莓", 0)?;
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].doc.id, id);
    assert!(result[0].snippet.is_empty());
    Ok(())
}

#[test]
fn search_matches_short_chinese_filters_false_hits_and_follows_moves() -> DbResult<()> {
    let mut conn = fixture()?;
    let root = tree::create(&conn, 1, None)?;
    let child = tree::create(&conn, 1, Some(root))?;
    let other = tree::create(&conn, 2, None)?;
    let text = format!(
        "{}梅雨%_ 早 Spring 雨后{}",
        "风".repeat(80),
        "笔记".repeat(60)
    );
    save(
        &mut conn,
        root,
        "随笔",
        "lake",
        "梅雨",
        &search::signature("梅雨"),
    )?;
    save(
        &mut conn,
        child,
        "故事",
        "lake",
        &text,
        &search::signature(&text),
    )?;
    save(
        &mut conn,
        other,
        "梅雨",
        "lake",
        "梅雨",
        &search::signature("梅雨"),
    )?;
    let found = search::search(&conn, " 梅雨 ", 0)?;
    assert_eq!(found.len(), 3);
    assert_eq!(found[0].doc.id, other);
    let leaf = found.iter().find(|hit| hit.doc.id == child).unwrap();
    assert_eq!(leaf.path, "工作 / 随笔");
    assert!(
        leaf.snippet.starts_with('…')
            && leaf.snippet.contains("梅雨")
            && leaf.snippet.ends_with('…')
    );
    assert_eq!(search::search(&conn, "早", 0)?.len(), 1);
    assert_eq!(search::search(&conn, "sPRING 雨", 0)?.len(), 1);
    assert_eq!(search::search(&conn, "%_", 0)?.len(), 1);
    tree::move_branch(&mut conn, child, None, None, None)?;
    assert_eq!(search::search(&conn, "早", 0)?[0].path, "工作");
    tree::trash(&conn, child)?;
    assert!(search::search(&conn, "早", 0)?.is_empty());
    tree::restore(&mut conn, child)?;
    // Simulate a signature collision. Exact verification excludes this result.
    save(&mut conn, child, "故事", "new", "已更改", &[0xff; 32])?;
    assert!(search::search(&conn, "早", 0)?.is_empty());
    assert_eq!(search::search(&conn, "已更改", 0)?.len(), 1);
    Ok(())
}

#[test]
fn result_pages_have_stable_limits_and_no_duplicates() -> DbResult<()> {
    let conn = fixture()?;
    for _ in 0..33 {
        tree::create(&conn, 1, None)?;
    }
    conn.execute("UPDATE document SET last_opened_at=1", [])?;
    for offset in [0, 30] {
        let recent = listings(&conn, false, offset)?;
        let search = search::search(&conn, "未命名", offset)?;
        assert_eq!(recent.len(), if offset == 0 { 30 } else { 3 });
        assert_eq!(search.len(), recent.len());
        assert_eq!(recent[0].doc.id, 33 - offset as i64);
        assert_eq!(search[0].doc.id, recent[0].doc.id);
    }
    for id in 1..=33 {
        tree::trash(&conn, id)?;
    }
    assert_eq!(listings(&conn, true, 30)?.len(), 3);
    assert!(listings(&conn, false, 0)?.is_empty());
    Ok(())
}

#[test]
fn superseded_search_stops_its_scan_and_yields_the_reader() -> DbResult<()> {
    use std::{cell::Cell, sync::mpsc, thread};
    let scratch = Scratch::new("cancel")?;
    let db = Database::open(&scratch.0.join("test.db"))?;
    tauri::async_runtime::block_on(db.run(|conn| {
        conn.execute_batch(
            "INSERT INTO knowledge_base(name) VALUES ('演示');
             WITH RECURSIVE ids(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM ids WHERE id < 256)
             INSERT INTO document(base_id,title) SELECT 1,'演示'||id FROM ids;
             INSERT INTO document_body(document_id,content_lake,plain_text)
                SELECT id,'<p>记录</p>','记录' FROM document;",
        )?;
        search::rebuild(conn)
    }))?;
    let older = db.clone();
    let (scanning, waiting) = mpsc::channel();
    let (resume, suspended) = mpsc::channel();
    let worker = thread::spawn(move || {
        let cancelled = older.begin_search();
        let visited = Cell::new(0);
        older
            .read_blocking(|conn| {
                let result = search::query_page(conn, "无结果", 0, || {
                    visited.set(visited.get() + 1);
                    if visited.get() == 16 {
                        scanning.send(()).unwrap();
                        suspended.recv().unwrap();
                    }
                    cancelled()
                })?;
                assert!(result.is_empty());
                Ok(())
            })
            .unwrap();
        visited.get()
    });
    waiting.recv()?;
    let latest = db.begin_search();
    resume.send(())?;
    let count = db.read_blocking(|conn| Ok(search::query_page(conn, "记录", 0, latest)?.len()))?;
    assert_eq!(count, PAGE_SIZE);
    assert_eq!(worker.join().unwrap(), 16);
    Ok(())
}

#[test]
fn unchanged_body_omits_payload_only_after_checking_current_sqlite_text() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = tree::create(&conn, 1, None)?;
    let empty = load_body(&conn, id, None, false)?;
    assert_eq!(empty.content.as_deref(), Some(""));
    assert!(load_body(&conn, id, empty.tag.clone(), false)?
        .content
        .is_none());
    let text = "新正文";
    save(&mut conn, id, "同名", text, text, &search::signature(text))?;
    let changed = load_body(&conn, id, empty.tag, false)?;
    assert_eq!(changed.content.as_deref(), Some(text));
    assert!(load_body(&conn, id, changed.tag.clone(), false)?
        .content
        .is_none());
    tree::trash(&conn, id)?;
    assert!(load_body(&conn, id, changed.tag, false).is_err());
    assert!(content_tag(&"a".repeat(2 * 1024 * 1024 + 1)).is_none());
    Ok(())
}

#[test]
fn discarded_reads_do_not_change_recents_or_update_modification_times() -> DbResult<()> {
    let conn = fixture()?;
    let a = tree::create(&conn, 1, None)?;
    let b = tree::create(&conn, 2, None)?;
    conn.execute("UPDATE document SET updated_at=10", [])?;
    load_body(&conn, a, None, false)?;
    load_body(&conn, b, None, false)?;
    assert!(listings(&conn, false, 0)?.is_empty());
    record_open(&conn, b)?;
    assert_eq!(listings(&conn, false, 0)?.len(), 1);
    record_open(&conn, a)?;
    let recent = listings(&conn, false, 0)?;
    assert_eq!(recent[0].doc.id, a);
    assert!(recent[0].doc.last_opened_at > recent[1].doc.last_opened_at);
    assert_eq!(workspace(&conn, None, None)?.active_id, Some(a));
    assert!(!conn
        .prepare("SELECT 1 FROM document WHERE updated_at!=10")?
        .exists([])?);
    tree::trash(&conn, a)?;
    assert!(load_body(&conn, a, None, false).is_err());
    assert!(record_open(&conn, a).is_err());
    assert_eq!(workspace(&conn, None, None)?.active_id, Some(b));
    Ok(())
}

#[test]
fn invalid_legacy_tree_rolls_back_schema_upgrade() -> DbResult<()> {
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch(include_str!("v1.sql"))?;
    conn.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('旧资料');
         INSERT INTO document(base_id,content_lake) VALUES (1,'保留内容');
         UPDATE document SET parent_id=id;",
    )?;
    let error = initialize(&mut conn).unwrap_err();
    assert!(error.to_string().contains("升级"));
    assert_eq!(version(&conn)?, 1);
    assert!(conn
        .prepare("SELECT 1 FROM document WHERE content_lake='保留内容'")?
        .exists([])?);
    assert!(conn.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?);
    Ok(())
}

#[test]
fn invalid_trash_group_and_foreign_book_parent_are_rejected() -> DbResult<()> {
    let mut conn = fixture()?;
    let root = tree::create(&conn, 1, None)?;
    let child = tree::create(&conn, 1, Some(root))?;
    tree::trash(&conn, root)?;
    tree::validate_tree(&conn)?;
    assert!(tree::restore(&mut conn, child)
        .unwrap_err()
        .to_string()
        .contains("回收站"));
    conn.execute("UPDATE document SET trash_root_id=512 WHERE id=?", [child])?;
    assert!(tree::validate_tree(&conn).is_err());
    conn.execute(
        "UPDATE document SET base_id=2, trash_root_id=? WHERE id=?",
        [root, child],
    )?;
    assert!(tree::validate_tree(&conn).is_err());
    Ok(())
}

#[test]
fn memory_filter_preserves_exact_order_pages_and_snippets() -> DbResult<()> {
    let mut conn = fixture()?;
    for n in 0..160 {
        let id = tree::create(&conn, 1, None)?;
        let title = if n % 5 == 0 {
            "流水账"
        } else {
            "其他题目"
        };
        let text = match n % 4 {
            0 => "流水账 😀统计 速记",
            1 => "流水账\nRust 模板",
            2 => "山水 %_模板",
            _ => "",
        };
        save(&mut conn, id, title, "lake", text, &search::signature(text))?;
    }
    let cache = search::Cache::default();
    cache.warm(&conn)?;
    assert!(cache.bytes() > 0);
    for term in [
        "流水账",
        "流",
        "题目",
        "😀",
        "%_",
        "rUsT 模",
        "山水",
        "无匹配",
    ] {
        for offset in [0, 30, 60, 90] {
            let expected = search::search(&conn, term, offset)?;
            let actual = search::cached_page(&conn, term, offset, || false, &cache)?;
            let compare = |rows: Vec<Entry>| {
                rows.into_iter()
                    .map(|r| (r.doc.id, r.path, r.snippet))
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                compare(expected),
                compare(actual),
                "{term} page starting at {offset}"
            );
        }
    }
    Ok(())
}

#[test]
fn memory_filter_follows_save_rename_create_trash_and_restore() -> DbResult<()> {
    let mut conn = fixture()?;
    let a = tree::create(&conn, 1, None)?;
    let b = tree::create(&conn, 1, Some(a))?;
    let text = "旧正文";
    save(&mut conn, b, "故事", "lake", text, &search::signature(text))?;
    tree::trash(&conn, a)?;
    let cache = search::Cache::default();
    cache.warm(&conn)?;
    let find = |conn: &Connection, term: &str| search::cached_page(conn, term, 0, || false, &cache);
    assert!(find(&conn, "旧正文")?.is_empty());
    tree::restore(&mut conn, a)?;
    assert_eq!(find(&conn, "旧正文")?[0].doc.id, b);
    cache.edit(|| {
        save(
            &mut conn,
            b,
            "新标题",
            "lake",
            "新正文",
            &search::signature("新正文"),
        )?;
        Ok(b)
    })?;
    assert!(find(&conn, "旧正文")?.is_empty());
    assert_eq!(find(&conn, "新正文")?[0].doc.id, b);
    let created = cache.edit(|| tree::create(&conn, 2, None))?;
    cache.edit(|| {
        conn.execute("UPDATE document SET title='封面' WHERE id=?", [created])?;
        Ok(created)
    })?;
    assert_eq!(find(&conn, "封面")?[0].doc.id, created);
    tree::trash(&conn, b)?;
    assert!(find(&conn, "新正文")?.is_empty());
    conn.execute("DELETE FROM document WHERE trash_root_id=?", [b])?;
    assert!(find(&conn, "新标题")?.is_empty());
    cache.clear();
    assert_eq!(cache.bytes(), 0);
    Ok(())
}

#[test]
fn private_autosaves_do_not_evict_the_published_search_filter() -> DbResult<()> {
    let mut conn = fixture()?;
    let mut ids = Vec::new();
    for _ in 0..300 {
        ids.push(tree::create(&conn, 1, None)?);
    }
    let cache = search::Cache::default();
    cache.warm(&conn)?;
    let memory = cache.bytes();
    assert!(memory > 0);
    for &id in &ids {
        cache.edit(|| publication::save_draft(&mut conn, id, "草稿", "新正文", "新正文"))?;
    }
    assert!(!cache.needs_build());
    assert_eq!(cache.bytes(), memory);
    let search = |conn: &Connection| search::cached_page(conn, "新正文", 0, || false, &cache);
    assert!(search(&conn)?.is_empty());
    cache.edit(|| publication::publish(&mut conn, ids[0]))?;
    let hits = search(&conn)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc.id, ids[0]);
    Ok(())
}

#[test]
fn memory_filter_large_notes_and_capacity_limits_use_sql_fallback() -> DbResult<()> {
    let mut conn = fixture()?;
    let id = tree::create(&conn, 1, None)?;
    let text = format!("{}索引末段", "前".repeat(51200));
    save(
        &mut conn,
        id,
        "长文",
        "lake",
        &text,
        &search::signature(&text),
    )?;
    let cache = search::Cache::default();
    cache.warm(&conn)?;
    assert_eq!(
        search::cached_page(&conn, "索引末段", 0, || false, &cache)?[0]
            .doc
            .id,
        id
    );
    for _ in 0..300 {
        cache.edit(|| tree::create(&conn, 1, None))?;
    }
    assert!(cache.needs_build());
    assert_eq!(
        search::cached_page(&conn, "索引末段", 0, || false, &cache)?[0]
            .doc
            .id,
        id
    );
    Ok(())
}

#[test]
fn restoring_same_ids_drops_the_previous_memory_filter() -> DbResult<()> {
    let scratch = Scratch::new("search-snapshot")?;
    let db = Database::open(&scratch.0.join("active.db"))?;
    tauri::async_runtime::block_on(async {
        db.run(|conn| {
            conn.execute("INSERT INTO knowledge_base(name) VALUES ('资料')", [])?;
            tree::create(conn, 1, None)?;
            tree::create(conn, 1, None)?;
            save(
                conn,
                1,
                "旧笔记",
                "lake",
                "旧正文",
                &search::signature("旧正文"),
            )
        })
        .await?;
        db.warm_search()?;
        assert_eq!(db.search("旧正文".to_string(), 0).await?.len(), 1);
        db.edit_document(|conn| {
            save(
                conn,
                1,
                "修改后",
                "lake",
                "新正文",
                &search::signature("新正文"),
            )?;
            Ok(1)
        })
        .await?;
        assert_eq!(db.search("新正文".to_string(), 0).await?.len(), 1);
        db.restore(|conn| {
            conn.execute("UPDATE document SET title='恢复第二篇' WHERE id=2", [])?;
            save(
                conn,
                1,
                "恢复后",
                "lake",
                "备份内容",
                &search::signature("备份内容"),
            )
        })
        .await?;
        db.warm_search()?;
        assert_eq!(db.search("恢复第二篇".to_string(), 0).await?[0].doc.id, 2);
        assert_eq!(db.search("备份内容".to_string(), 0).await?.len(), 1);
        assert!(db.search("新正文".to_string(), 0).await?.is_empty());
        Ok::<_, Box<dyn std::error::Error>>(())
    })
}

#[test]
fn purge_checks_shared_cards_drafts_trash_and_live_undo_then_reclaims_orphans() -> DbResult<()> {
    let mut conn = fixture()?;
    let scratch = Scratch::new("permanent-delete")?;
    let file = scratch.0.join("input");
    std::fs::write(&file, b"local bytes")?;
    let key = crate::attachments::store(&conn, "a.txt", &file)?;
    let payload =
        format!(r#"{{"src":"https://qimo.invalid/attachments/{key}?name=a.txt","status":"done"}}"#);
    let encoded =
        percent_encoding::utf8_percent_encode(&payload, percent_encoding::NON_ALPHANUMERIC);
    let card = format!(r#"<card type="inline" name="file" value="data:{encoded}"></card>"#);
    assert_eq!(crate::backup::attachment_id(&card[1..]), Some(key.as_str()));
    let link = format!(r#"<a href="https://qimo.invalid/attachments/{key}?name=b.txt">B</a>"#);
    assert_eq!(crate::backup::attachment_id(&link[1..]), Some(key.as_str()));
    let image = |id| format!(r#"<img src="qimo://localhost/images/{id}">"#);
    for id in 1..=5u8 {
        let hash: [u8; 32] = Sha256::digest([id]).into();
        conn.execute(
            "INSERT INTO image(id,sha256,mime_type,data) VALUES (?,?,'image/png',?)",
            params![id, hash, [id]],
        )?;
    }
    let root = tree::create(&conn, 1, None)?;
    insert_imported_body(
        &conn,
        root,
        &format!("{link}{}{}{}", image(1), image(2), image(3)),
        "",
    )?;
    let child = tree::create(&conn, 1, Some(root))?;
    publication::save_draft(&mut conn, child, "子", &image(4), "")?;
    let other = tree::create(&conn, 2, None)?;
    insert_imported_body(&conn, other, &image(2), "")?;
    publication::save_draft(&mut conn, other, "共享", &format!("{card}{}", image(3)), "")?;
    tree::trash(&conn, other)?;
    tree::trash(&conn, root)?;
    let kept = tree::create(&conn, 2, None)?;
    let pins = [deletion::UndoMedia {
        id: kept,
        assets: vec!["1".to_owned()],
    }];
    let removed = deletion::remove(&mut conn, Target::Trash(root), &pins)?;
    assert_eq!((removed.images.len(), removed.attachments), (1, 0));
    assert!(!conn.prepare("SELECT 1 FROM image WHERE id=4")?.exists([])?);
    assert!(!conn
        .prepare("SELECT 1 FROM document WHERE id=?")?
        .exists([child])?);
    assert!(conn.prepare("SELECT 1 FROM image WHERE id=5")?.exists([])?);
    assert_eq!(version(&conn)?, 5);
    let removed = deletion::remove(&mut conn, Target::Unused, &pins)?;
    assert_eq!((removed.images.len(), removed.attachments), (1, 0));
    assert!(conn.prepare("SELECT 1 FROM image WHERE id=1")?.exists([])?);
    publication::save_draft(&mut conn, kept, "共享草稿", &image(3), "")?;
    publication::save_draft(&mut conn, kept, "共享草稿修改", &image(3), "")?;
    let removed = deletion::remove(&mut conn, Target::Trash(other), &[])?;
    assert_eq!((removed.images.len(), removed.attachments), (1, 1));
    assert!(!conn.prepare("SELECT 1 FROM attachment_chunk")?.exists([])?);
    assert!(conn.prepare("SELECT 1 FROM image WHERE id=3")?.exists([])?);
    let removed = deletion::remove(&mut conn, Target::Unused, &[])?;
    assert_eq!(removed.images.len(), 1);
    publication::save_draft(&mut conn, kept, "无图片", "<p>文字</p>", "")?;
    publication::publish(&mut conn, kept)?;
    assert_eq!(
        deletion::remove(&mut conn, Target::Unused, &[])?
            .images
            .len(),
        1
    );
    assert!(!conn.prepare("SELECT 1 FROM image")?.exists([])?);
    Ok(())
}

#[test]
fn cleanup_rechecks_external_writes_and_legacy_schema_upgrades() -> DbResult<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("synthetic.db");
    let mut conn = Connection::open(&path)?;
    initialize(&mut conn)?;
    conn.execute_batch(
        "INSERT INTO knowledge_base(name) VALUES ('测试');
        INSERT INTO image(sha256,mime_type,data) VALUES (zeroblob(32),'image/png',X'01');",
    )?;
    let one = tree::create(&conn, 1, None)?;
    let url = r#"<img src="qimo://localhost/images/1">"#;
    insert_imported_body(&conn, one, url, "")?;
    deletion::remove(&mut conn, Target::Unused, &[])?;
    publication::save_draft(&mut conn, one, "first", "无图片", "")?;
    deletion::remove(&mut conn, Target::Unused, &[])?;
    let external = Database::import_connection(&path)?;
    let two = tree::create(&external, 1, None)?;
    insert_imported_body(&external, two, url, "")?;
    drop(external);
    tree::trash(&conn, one)?;
    assert!(deletion::remove(&mut conn, Target::Trash(one), &[])?
        .images
        .is_empty());
    assert!(conn.prepare("SELECT 1 FROM image WHERE id=1")?.exists([])?);
    Ok(())
}
