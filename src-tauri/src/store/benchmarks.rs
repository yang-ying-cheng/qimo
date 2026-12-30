use super::*;
use std::{hint::black_box, time::Instant};

// Reproduce with cargo test --release hundred_thousand -- --ignored --nocapture.
// Uses a private, automatically discarded SQLite temporary database, never the app directory.
fn measure<T>(name: &str, work: impl Fn() -> DbResult<T>) -> DbResult<()> {
    black_box(work()?);
    let mut elapsed = Vec::new();
    for _ in 0..30 {
        let begin = Instant::now();
        black_box(work()?);
        elapsed.push(begin.elapsed());
    }
    elapsed.sort();
    println!("{name}: P50={:?}, P95={:?}", elapsed[14], elapsed[28]);
    Ok(())
}

#[test]
#[ignore = "synthetic 100k document benchmark"]
fn hundred_thousand_documents() -> DbResult<()> {
    benchmark(false)
}

#[test]
#[ignore = "synthetic 100k mixed notes, approximately 2 KiB of searchable text each"]
fn mixed_notes_search() -> DbResult<()> {
    benchmark(true)
}

fn benchmark(mixed: bool) -> DbResult<()> {
    let mut conn = Connection::open("")?;
    initialize(&mut conn)?;
    let tx = conn.transaction()?;
    tx.execute_batch(
        "WITH RECURSIVE books(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM books WHERE id<10)
         INSERT INTO knowledge_base(name) SELECT '测试库'||id FROM books;
         WITH RECURSIVE docs(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM docs WHERE id<100000)
         INSERT INTO document(id,base_id,title,sort_order,last_opened_at)
             SELECT id,1+(id-1)/10000,'文档'||id,id*1024,id FROM docs;",
    )?;
    if mixed {
        insert_mixed_body(&tx)?;
    } else {
        tx.execute_batch(
            "INSERT INTO document_body(document_id,content_lake,plain_text)
             SELECT id,'<p>'||id||'</p>',
                 '工作笔记 实现离线知识库。目录和笔记内容单独加载，原图按需读取。'
                  || id || CASE WHEN id%2500=0 THEN '远航计划' ELSE '办公文档' END
             FROM document;",
        )?;
    }
    search::rebuild(&tx)?;
    let bytes: i64 = tx.query_row(
        "SELECT SUM(length(signature)) FROM document_search",
        [],
        |r| r.get(0),
    )?;
    println!("signature payload: {:.1} MiB", bytes as f64 / 1048576.0);
    tx.commit()?;
    assert_eq!(workspace(&conn, None, None)?.active_id, Some(100000));
    assert_eq!(
        tree::children(&conn, 1, None, Some(9920))?.len(),
        TREE_PAGE_SIZE
    );
    assert_eq!(search::search(&conn, "远航", 0)?.len(), PAGE_SIZE);
    assert_eq!(search::search(&conn, "远航", 30)?.len(), 10);

    measure("workspace, 80 roots plus selected path", || {
        workspace(&conn, None, None)
    })?;
    measure("last 80 roots of 10000", || {
        tree::children(&conn, 1, None, Some(9920))
    })?;
    measure("recent, 30 results", || listings(&conn, false, 0))?;
    measure("common title, 30 results", || {
        search::search(&conn, "文档", 0)
    })?;
    measure("rare Chinese body, 40 hits, first 30", || {
        search::search(&conn, "远航", 0)
    })?;
    measure("single Chinese body character", || {
        search::search(&conn, "航", 0)
    })?;
    measure("full negative search", || {
        search::search(&conn, "不存在的关键词", 0)
    })?;

    let cache = search::Cache::default();
    let cold = Instant::now();
    let query = |term: &str, offset| search::cached_page(&conn, term, offset, || false, &cache);
    assert_eq!(query("远航", 0)?.len(), PAGE_SIZE);
    println!("cold before index: {:?}", cold.elapsed());
    let build = Instant::now();
    cache.warm(&conn)?;
    println!(
        "background index: {:?}, {:.2} MiB",
        build.elapsed(),
        cache.bytes() as f64 / 1048576.0
    );
    assert!(cache.bytes() > 0);
    assert_eq!(query("远航", 30)?.len(), 10);
    measure("warm title", || query("文档", 0))?;
    measure("warm rare Chinese body", || query("远航", 0))?;
    measure("warm single Chinese body", || query("航", 0))?;
    measure("warm negative", || query("不存在的关键词", 0))?;
    if mixed {
        measure_distinct_terms(&conn, &cache)?;
    }
    Ok(())
}

// Different terms in every trial. Extract rare adjacent characters inserted
// by the fixed-seed generator, and check both positive and negative results.
fn measure_distinct_terms(conn: &Connection, cache: &search::Cache) -> DbResult<()> {
    use std::collections::BTreeSet;
    let mut doubles = BTreeSet::new();
    let mut singles = BTreeSet::new();
    let mut stmt = conn.prepare("SELECT plain_text FROM document_body ORDER BY id LIMIT 30")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        for prefix in row.get_ref(0)?.as_str()?.split('，') {
            if let Some((_, suffix)) = prefix.rsplit_once(' ') {
                let term = suffix.chars().rev().take(2).collect::<Vec<_>>();
                if term.len() == 2
                    && term
                        .iter()
                        .all(|&ch| (0x4e00..0x4e00 + 8000).contains(&(ch as u32)))
                {
                    singles.insert(term[0].to_string());
                    doubles.insert(term.into_iter().rev().collect::<String>());
                }
            }
        }
    }
    let misses = (0..30)
        .map(|i| {
            let first = char::from_u32(0x9d00 + i).unwrap();
            let last = char::from_u32(0x9e00 + i).unwrap();
            format!("{first}{last}")
        })
        .collect();
    for (label, terms, expected_hit) in [
        ("different pairs", doubles, true),
        ("different singles", singles, true),
        ("different negatives", misses, false),
    ] {
        let mut times = Vec::new();
        let mut expected = Vec::new();
        let fields = |entries: Vec<Entry>| {
            entries
                .into_iter()
                .map(|e| (e.doc.id, e.path, e.snippet))
                .collect::<Vec<_>>()
        };
        for term in terms.iter().take(30) {
            let begin = Instant::now();
            let hits = search::cached_page(conn, term, 0, || false, cache)?;
            times.push(begin.elapsed());
            assert_eq!(!hits.is_empty(), expected_hit, "{term}");
            expected.push((term, fields(hits)));
        }
        assert_eq!(times.len(), 30);
        times.sort();
        println!("{label}: P50={:?}, P95={:?}", times[14], times[28]);
        let mut baseline = Vec::new();
        for (term, hits) in expected {
            let begin = Instant::now();
            let entries = search::search(conn, term, 0)?;
            baseline.push(begin.elapsed());
            assert_eq!(fields(entries), hits, "{term}");
        }
        baseline.sort();
        println!(
            "{label} baseline: P50={:?}, P95={:?}",
            baseline[14], baseline[28]
        );
    }
    Ok(())
}

fn insert_mixed_body(conn: &Connection) -> DbResult<()> {
    use std::fmt::Write;
    let mut insert = conn.prepare(
        "INSERT INTO document_body(document_id,content_lake,plain_text) VALUES (?1,?2,?3)",
    )?;
    let mut seed = 785415u32;
    let mut pick = |max: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed as usize) % max
    };
    let words = [
        "离线笔记",
        "资料库",
        "文件管理",
        "会议纪要",
        "分组",
        "查询",
        "备份",
        "项目里程碑",
        "说明文档",
        "设计流程",
        "开发计划",
        "最近访问",
        "教程",
        "样式",
        "笔记",
        "项目进度",
        "数量",
        "市场",
        "每日速记",
        "团队会议",
        "时间安排",
        "回顾",
        "活动",
        "摄影",
        "账单",
        "实践",
        "一周感想",
        "数据统计",
        "性能优化",
        "代码审查",
        "阅读",
        "附件",
        "同步",
        "模拟",
        "Swift",
        "macOS",
        "Rust",
        "Vue",
        "SQLite",
        "WebKit",
        "v1.2.4",
        "fn main()",
        "false",
        "true",
        "NULL",
        "config.toml",
        "DEFAULT",
        "api.v1",
        "2026-12-29",
    ];
    let mut total = 0;
    for id in 1..=100_000i64 {
        let target = 768 + pick(2561);
        let mut text = String::with_capacity(target + 80);
        while text.len() < target {
            match pick(10) {
                0 => write!(text, "\n\n## {}. ", pick(40))?,
                1 => writeln!(text, " #{}", pick(1_000_000))?,
                2 => {
                    for _ in 0..4 {
                        text.push(char::from_u32(0x4E00 + pick(8000) as u32).unwrap());
                    }
                    text.push('，');
                }
                _ => write!(text, "{} ", words[pick(words.len())])?,
            }
        }
        if id % 2500 == 0 {
            text.push_str("远航计划");
        }
        total += text.len();
        insert.execute(params![id, format!("<p>{text}</p>"), text])?;
    }
    println!("average text: {} bytes", total / 100_000);
    Ok(())
}

#[test]
#[ignore = "100k synthetic media references and repeated hard deletes"]
fn hundred_thousand_media_references() -> DbResult<()> {
    let mut db = Connection::open("")?;
    initialize(&mut db)?;
    db.execute_batch(
        "BEGIN;
         INSERT INTO knowledge_base(name) VALUES ('测试');
         WITH RECURSIVE docs(id) AS (VALUES(1) UNION ALL SELECT id+1 FROM docs WHERE id<100000)
         INSERT INTO document(id,base_id,title) SELECT id,1,'测试'||id FROM docs;
         INSERT INTO image(sha256,mime_type,data) VALUES(zeroblob(32),'image/png',X'01');
         INSERT INTO document_body(document_id,content_lake,plain_text)
             SELECT id, CASE WHEN id=1 THEN '纯文字' ELSE '<img src=\"qimo://localhost/images/1\">' END,'正文'
             FROM document;
         COMMIT;"
    )?;
    let mut times = Vec::new();
    for id in 1..=32 {
        tree::trash(&db, id)?;
        let start = Instant::now();
        let removed = deletion::remove(&mut db, Target::Trash(id), &[])?;
        let elapsed = start.elapsed();
        assert!(removed.images.is_empty());
        match id {
            1 => {
                assert!(!db.table_exists(Some("temp"), "media_refs")?);
                println!("text only {elapsed:?}");
            }
            2 => println!("cold with 99,999 shared references {elapsed:?}"),
            _ => times.push(elapsed),
        }
    }
    times.sort();
    println!("warm P50 {:?}, P95 {:?}", times[14], times[28]);
    assert_eq!(
        db.query_row("SELECT count(*) FROM media_refs", [], |r| r
            .get::<_, i64>(0))?,
        99_968
    );
    Ok(())
}
