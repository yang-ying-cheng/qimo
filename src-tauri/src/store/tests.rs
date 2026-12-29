use super::*;
use crate::test_support::Scratch;

fn fixture() -> DbResult<Connection> {
    let mut conn = Connection::open_in_memory()?;
    initialize(&mut conn)?;
    conn.execute(
        "INSERT INTO knowledge_base(name) VALUES ('工作'),('生活')",
        [],
    )?;
    Ok(conn)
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
    let empty = load_body(&conn, id, None)?;
    assert_eq!(empty.content.as_deref(), Some(""));
    assert!(load_body(&conn, id, empty.tag.clone())?.content.is_none());
    let text = "新正文";
    save(&mut conn, id, "同名", text, text, &search::signature(text))?;
    let changed = load_body(&conn, id, empty.tag)?;
    assert_eq!(changed.content.as_deref(), Some(text));
    assert!(load_body(&conn, id, changed.tag.clone())?.content.is_none());
    tree::trash(&conn, id)?;
    assert!(load_body(&conn, id, changed.tag).is_err());
    assert!(content_tag(&"a".repeat(2 * 1024 * 1024 + 1)).is_none());
    Ok(())
}

#[test]
fn discarded_reads_do_not_change_recents_or_update_modification_times() -> DbResult<()> {
    let conn = fixture()?;
    let a = tree::create(&conn, 1, None)?;
    let b = tree::create(&conn, 2, None)?;
    conn.execute("UPDATE document SET updated_at=10", [])?;
    load_body(&conn, a, None)?;
    load_body(&conn, b, None)?;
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
    assert!(load_body(&conn, a, None).is_err());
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
