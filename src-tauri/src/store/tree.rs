use super::{require_change, DbResult, Document, DOCUMENTS, TREE_PAGE_SIZE};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;

// Gaps let almost all moves update one row even in a very large sibling set.
const GAP: i64 = 1024;

pub(super) fn move_book(conn: &mut Connection, id: i64, position: usize) -> DbResult<()> {
    let tx = conn.transaction()?;
    let mut ids = tx
        .prepare("SELECT id FROM knowledge_base ORDER BY sort_order,id")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let source = ids
        .iter()
        .position(|current| *current == id)
        .ok_or("知识库不存在")?;
    ids.remove(source);
    ids.insert(position.min(ids.len()), id);
    {
        let mut update =
            tx.prepare("UPDATE knowledge_base SET sort_order=?1 WHERE id=?2 AND sort_order!=?1")?;
        for (index, current) in ids.into_iter().enumerate() {
            update.execute(params![index, current])?;
        }
    }
    tx.commit()?;
    Ok(())
}

// Include the starting document. UNION stops traversal even if a damaged
// library contains a cycle.
const PARENTS: &str = "WITH RECURSIVE parents(id) AS (
    SELECT ?1 UNION
    SELECT d.parent_id FROM document d JOIN parents p ON d.id=p.id WHERE d.parent_id IS NOT NULL
)";

pub(super) fn ancestors(conn: &Connection, id: i64) -> DbResult<Vec<Document>> {
    let mut stmt = conn.prepare_cached(&format!(
        "{PARENTS} {DOCUMENTS} JOIN parents p ON d.id=p.id"
    ))?;
    let mut ancestors = stmt
        .query_map([id], |row| {
            let doc = Document::decode(row)?;
            Ok((doc.id, doc))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    // Never assume SQLite returns a recursive query in traversal order.
    let mut result = Vec::with_capacity(ancestors.len());
    let mut current = Some(id);
    while let Some(next) = current {
        let doc = ancestors.remove(&next).ok_or("文档路径无效")?;
        current = doc.parent_id;
        result.push(doc);
    }
    result.reverse();
    Ok(result)
}

pub(super) fn children(
    conn: &Connection,
    base: i64,
    parent: Option<i64>,
    after: Option<i64>,
) -> DbResult<Vec<Document>> {
    let start = match after {
        Some(id) => (sibling_order(conn, base, parent, id)?, id),
        None => (i64::MIN, 0),
    };
    let mut stmt = conn.prepare_cached(&format!(
        "{DOCUMENTS} WHERE d.base_id=?1 AND d.parent_id IS ?2 AND d.deleted_at IS NULL
         AND (d.sort_order,d.id) > (?3,?4)
         ORDER BY d.sort_order,d.id LIMIT ?5"
    ))?;
    let rows = stmt.query_map(
        params![base, parent, start.0, start.1, TREE_PAGE_SIZE],
        Document::decode,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// Both queries use partial indexes. A full page falls back to normal paging,
// even for a book with a single root and hundreds of thousands of children.
pub(super) fn initial_children(
    conn: &Connection,
    base: i64,
    roots: &[Document],
) -> DbResult<Option<Vec<Document>>> {
    if roots.len() >= TREE_PAGE_SIZE || !roots.iter().any(|d| d.has_children) {
        return Ok(None);
    }
    if conn.prepare_cached(
        "SELECT 1 FROM document WHERE base_id=? AND deleted_at IS NULL AND last_opened_at IS NOT NULL"
    )?.exists([base])? {
        return Ok(None);
    }
    let remaining = TREE_PAGE_SIZE - roots.len();
    let mut stmt = conn.prepare_cached(&format!(
        "{DOCUMENTS} WHERE d.base_id=? AND d.parent_id IS NOT NULL AND d.deleted_at IS NULL
         ORDER BY d.parent_id,d.sort_order,d.id LIMIT ?"
    ))?;
    let rows = stmt
        .query_map(params![base, remaining], Document::decode)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((rows.len() < remaining).then_some(rows))
}

fn sibling_order(conn: &Connection, base: i64, parent: Option<i64>, id: i64) -> DbResult<i64> {
    conn.query_row(
        "SELECT sort_order FROM document
         WHERE base_id=? AND parent_id IS ? AND id=? AND deleted_at IS NULL",
        params![base, parent, id],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| "目录已变更，请刷新后重试".into())
}

fn check_parent(conn: &Connection, base: i64, parent: Option<i64>) -> DbResult<()> {
    if let Some(parent) = parent {
        let valid = conn
            .prepare_cached(
                "SELECT 1 FROM document WHERE id=? AND base_id=? AND deleted_at IS NULL",
            )?
            .exists(params![parent, base])?;
        if !valid {
            return Err("请选择当前知识库内有效的父文档".into());
        }
    }
    Ok(())
}

pub(crate) fn create(conn: &Connection, base: i64, parent: Option<i64>) -> DbResult<i64> {
    check_parent(conn, base, parent)?;
    conn.execute(
        "INSERT INTO document(base_id,parent_id,sort_order)
         SELECT ?1,?2,COALESCE(MAX(sort_order),0)+?3 FROM document
         WHERE base_id=?1 AND parent_id IS ?2 AND deleted_at IS NULL",
        params![base, parent, GAP],
    )?;
    Ok(conn.last_insert_rowid())
}

fn insertion_order(
    conn: &Connection,
    id: i64,
    base: i64,
    parent: Option<i64>,
    before: Option<i64>,
    after: Option<i64>,
) -> DbResult<Option<i64>> {
    let Some(anchor) = before.or(after) else {
        let last: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sort_order),0) FROM document
             WHERE base_id=? AND parent_id IS ? AND deleted_at IS NULL AND id!=?",
            params![base, parent, id],
            |r| r.get(0),
        )?;
        return Ok(last.checked_add(GAP));
    };
    let order = sibling_order(conn, base, parent, anchor)?;
    let direction = if before.is_some() {
        "(sort_order,id) < (?4,?5) ORDER BY sort_order DESC,id DESC"
    } else {
        "(sort_order,id) > (?4,?5) ORDER BY sort_order,id"
    };
    let adjacent = conn
        .query_row(
            &format!(
                "SELECT sort_order FROM document
             WHERE base_id=?1 AND parent_id IS ?2 AND deleted_at IS NULL AND id!=?3
             AND {direction} LIMIT 1"
            ),
            params![base, parent, id, order, anchor],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    let Some(adjacent) = adjacent else {
        return Ok(if before.is_some() {
            order.checked_sub(GAP)
        } else {
            order.checked_add(GAP)
        });
    };
    let mid = order.midpoint(adjacent);
    Ok((mid != order && mid != adjacent).then_some(mid))
}

pub(super) fn move_branch(
    conn: &mut Connection,
    id: i64,
    parent: Option<i64>,
    before: Option<i64>,
    after: Option<i64>,
) -> DbResult<()> {
    move_to(conn, id, None, parent, before, after)
}

pub(super) fn relocate(
    conn: &mut Connection,
    id: i64,
    base: i64,
    parent: Option<i64>,
) -> DbResult<()> {
    move_to(conn, id, Some(base), parent, None, None)
}

fn move_to(
    conn: &mut Connection,
    id: i64,
    target_base: Option<i64>,
    parent: Option<i64>,
    before: Option<i64>,
    after: Option<i64>,
) -> DbResult<()> {
    if before.is_some() && after.is_some() || Some(id) == before || Some(id) == after {
        return Err("无效的目标位置".into());
    }
    let tx = conn.transaction()?;
    move_in(&tx, id, target_base, parent, before, after)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn move_in(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    target_base: Option<i64>,
    parent: Option<i64>,
    before: Option<i64>,
    after: Option<i64>,
) -> DbResult<()> {
    let source: i64 = tx.query_row(
        "SELECT base_id FROM document WHERE id=? AND deleted_at IS NULL",
        [id],
        |r| r.get(0),
    )?;
    let base = target_base.unwrap_or(source);
    if source != base
        && !tx
            .prepare("SELECT 1 FROM knowledge_base WHERE id=?")?
            .exists([base])?
    {
        return Err("目标知识库不存在".into());
    }
    check_parent(tx, base, parent)?;
    let cycle = tx
        .prepare_cached(&format!("{PARENTS} SELECT 1 FROM parents WHERE id=?2"))?
        .exists(params![parent, id])?;
    if cycle {
        return Err("不能移入自身或子文档".into());
    }

    let order = match insertion_order(tx, id, base, parent, before, after)? {
        Some(order) => order,
        None => {
            tx.execute(
                "WITH numbered AS MATERIALIZED (
                     SELECT id, row_number() OVER (ORDER BY sort_order,id)*?3 AS new_order
                     FROM document WHERE base_id=?1 AND parent_id IS ?2 AND deleted_at IS NULL
                 ) UPDATE document SET sort_order=n.new_order FROM numbered n WHERE document.id=n.id",
                params![base, parent, GAP],
            )?;
            insertion_order(tx, id, base, parent, before, after)?.ok_or("无法计算目标位置")?
        }
    };
    if source != base {
        // Keep independently trashed branches in their original book. Detach
        // their roots from moving parents to avoid cross-book parent links.
        tx.execute(
            &format!(
                "{BRANCH} UPDATE document SET parent_id=NULL
                 WHERE parent_id IN (SELECT id FROM branch) AND deleted_at IS NOT NULL"
            ),
            [id],
        )?;
        tx.execute(
            &format!("{BRANCH} UPDATE document SET base_id=?2 WHERE id IN (SELECT id FROM branch)"),
            params![id, base],
        )?;
    }
    tx.execute(
        "UPDATE document SET parent_id=?,sort_order=? WHERE id=?",
        params![parent, order, id],
    )?;
    Ok(())
}

// Previously trashed branches stay independently restorable, even if the parent is purged.
const BRANCH: &str = "WITH RECURSIVE branch(id) AS (
    SELECT id FROM document WHERE id=?1 AND deleted_at IS NULL
    UNION
    SELECT d.id FROM document d JOIN branch b ON d.parent_id=b.id WHERE d.deleted_at IS NULL
)";

pub(super) fn size(conn: &Connection, id: i64) -> DbResult<i64> {
    let count: i64 = conn.query_row(
        &format!(
            "{BRANCH} SELECT (SELECT count(*) FROM branch) +
                 (SELECT count(*) FROM document WHERE trash_root_id=?1)"
        ),
        [id],
        |r| r.get(0),
    )?;
    if count == 0 {
        return Err("文档不存在".into());
    }
    Ok(count)
}

pub(crate) fn trash(conn: &Connection, id: i64) -> DbResult<()> {
    require_change(conn.execute(
        &format!(
            "{BRANCH} UPDATE document SET trash_root_id=?1,
                  trash_parent_id=CASE WHEN id=?1 THEN parent_id END,
                  deleted_at=CAST(unixepoch('subsec')*1000 AS INTEGER)
                  WHERE id IN (SELECT id FROM branch)"
        ),
        [id],
    )?)
}

pub(super) fn restore(conn: &mut Connection, id: i64) -> DbResult<bool> {
    let tx = conn.transaction()?;
    let displaced: bool = tx
        .query_row(
            "SELECT trash_parent_id IS NOT NULL AND NOT EXISTS(
             SELECT 1 FROM document p WHERE p.id=d.trash_parent_id AND p.base_id=d.base_id AND p.deleted_at IS NULL
         ) FROM document d WHERE d.id=? AND d.trash_root_id=d.id AND d.deleted_at IS NOT NULL",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or("回收站中找不到此分支，请刷新后重试")?;
    require_change(tx.execute(
        "UPDATE document SET parent_id=CASE WHEN id!=?1 THEN parent_id WHEN ?2 THEN NULL ELSE trash_parent_id END,
                deleted_at=NULL,trash_root_id=NULL,trash_parent_id=NULL
         WHERE trash_root_id=?1",
        params![id, displaced],
    )?)?;
    tx.commit()?;
    Ok(displaced)
}

// SQLite foreign keys alone cannot rule out cycles, parents in a different
// book, or a trash group whose root cannot be restored.
pub(crate) fn validate_tree(conn: &Connection) -> DbResult<()> {
    let connected: bool = conn.query_row(
        "WITH RECURSIVE nodes(id) AS (
            SELECT id FROM document WHERE parent_id IS NULL
            UNION ALL
            SELECT d.id FROM document d JOIN nodes n ON d.parent_id=n.id
         ) SELECT (SELECT count(*) FROM nodes)=(SELECT count(*) FROM document)",
        [],
        |r| r.get(0),
    )?;
    if !connected {
        return Err("文档目录存在循环或缺失的父文档".into());
    }
    let invalid = conn
        .prepare(
            "SELECT 1 FROM document d
         LEFT JOIN document p ON p.id=d.parent_id
         LEFT JOIN document root ON root.id=d.trash_root_id
         WHERE p.base_id != d.base_id
            OR (d.deleted_at IS NULL AND p.deleted_at IS NOT NULL)
            OR (d.deleted_at IS NULL) != (d.trash_root_id IS NULL)
            OR (d.deleted_at IS NOT NULL AND (
                root.base_id IS NOT d.base_id OR root.trash_root_id IS NOT d.trash_root_id
                OR (d.id!=d.trash_root_id AND p.trash_root_id IS NOT d.trash_root_id)
            ))",
        )?
        .exists([])?;
    if invalid {
        return Err("文档目录或回收站分支关联无效，无法安全恢复".into());
    }
    Ok(())
}
