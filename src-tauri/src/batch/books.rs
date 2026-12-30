use super::{text::Matcher, Action, Change, DbResult, NoteRef, Request, Work};
use crate::store::{publication, tree, update_title};
use rusqlite::{params, Transaction};
use sha2::Digest;
use std::collections::{HashMap, HashSet};

struct Row {
    id: i64,
    base: i64,
    parent: Option<i64>,
    title: String,
    updated: i64,
}

// Expand branches in SQLite using the parent index. UNION deduplicates overlapping selections.
// Keep only metadata in memory, including when "all" spans a six-digit document count.
fn scope(req: &Request) -> DbResult<(HashSet<i64>, &'static str)> {
    let ids = req
        .notes
        .iter()
        .map(|note| match note {
            NoteRef::Document { id } => Ok(*id),
            _ => Err("请单独选择知识库中的文档"),
        })
        .collect::<Result<HashSet<_>, _>>()?;
    if req.all && req.base_id.is_none() {
        return Err("请选择知识库".into());
    }
    let selected = if req.all {
        "SELECT id FROM document WHERE base_id=?2 AND deleted_at IS NULL AND id NOT IN (SELECT value FROM json_each(?1))"
    } else {
        "SELECT id FROM document WHERE id IN (SELECT value FROM json_each(?1)) AND deleted_at IS NULL AND (?2 IS NULL OR base_id=?2)"
    };
    Ok((ids, selected))
}

// Export previews stream the ordered index. No tree, changes vector or complete list of titles
// survives this pass. Hash revision metadata in chunks to avoid per-field digest overhead.
fn export_selection(tx: &Transaction<'_>, work: &mut Work) -> DbResult<()> {
    let (ids, selected) = scope(&work.req)?;
    let mut stmt = tx.prepare(&format!(
        "SELECT id,updated_at FROM document WHERE id IN ({selected}) ORDER BY id"
    ))?;
    let mut title = tx.prepare_cached("SELECT title FROM document WHERE id=?")?;
    let mut rows = stmt.query(params![serde_json::to_string(&ids)?, work.req.base_id])?;
    let mut buffer = Vec::with_capacity(65536);
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let updated: i64 = row.get(1)?;
        buffer.extend_from_slice(&id.to_le_bytes());
        buffer.extend_from_slice(&updated.to_le_bytes());
        if buffer.len() == 65536 {
            work.progress(count, "正在核对文档")?;
            work.digest.update(&buffer);
            buffer.clear();
        }
        if count < 80 {
            work.output
                .examples
                .push(title.query_row([id], |r| r.get(0))?);
        }
        if work.apply {
            work.output.exports.push(NoteRef::Document { id });
        }
        count += 1;
    }
    work.digest.update(&buffer);
    if count == 0 {
        return Err("未选择文档".into());
    }
    if !work.req.all && count != ids.len() {
        return Err("文档已变化，请重新选择".into());
    }
    work.output.total = count;
    work.output.changed = count;
    Ok(())
}

fn selection(tx: &Transaction<'_>, req: &Request) -> DbResult<Vec<Row>> {
    let (ids, selected) = scope(req)?;
    let expand = matches!(req.action, Action::Move | Action::Copy | Action::Delete);
    let children = if expand {
        "UNION SELECT d.id FROM document d JOIN chosen c ON d.parent_id=c.id WHERE d.deleted_at IS NULL"
    } else {
        ""
    };
    let mut stmt = tx.prepare(&format!(
        "WITH RECURSIVE chosen(id) AS ({selected} {children})
         SELECT d.id,d.base_id,d.parent_id,d.title,d.updated_at
         FROM chosen c JOIN document d ON d.id=c.id ORDER BY d.base_id,d.parent_id,d.sort_order,d.id"
    ))?;
    let mut rows = stmt
        .query_map(params![serde_json::to_string(&ids)?, req.base_id], |r| {
            Ok(Row {
                id: r.get(0)?,
                base: r.get(1)?,
                parent: r.get(2)?,
                title: r.get(3)?,
                updated: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Err("未选择文档".into());
    }
    if !req.all && rows.iter().filter(|r| ids.contains(&r.id)).count() != ids.len() {
        return Err("部分文档已移动或删除，请重新选择".into());
    }
    if req.all && expand && rows.iter().any(|row| ids.contains(&row.id)) {
        return Err("选中的父文档包含已排除的子文档，请同时取消选择其父文档".into());
    }
    if expand {
        let selected = rows.iter().map(|r| r.id).collect::<HashSet<_>>();
        let mut children: HashMap<i64, Vec<Row>> = HashMap::new();
        for row in std::mem::take(&mut rows) {
            children
                .entry(
                    row.parent
                        .filter(|id| selected.contains(id))
                        .unwrap_or_default(),
                )
                .or_default()
                .push(row);
        }
        let mut pending = children.remove(&0).unwrap_or_default();
        pending.reverse();
        while let Some(row) = pending.pop() {
            if let Some(nodes) = children.remove(&row.id) {
                pending.extend(nodes.into_iter().rev())
            }
            rows.push(row);
        }
        if !children.is_empty() {
            return Err("检测到循环目录".into());
        }
    }
    Ok(rows)
}

fn duplicate(
    tx: &Transaction<'_>,
    source: i64,
    base: i64,
    parent: Option<i64>,
    title: &str,
    drafts: bool,
) -> DbResult<i64> {
    let id = tree::create(tx, base, parent)?;
    update_title(tx, id, title)?;
    for sql in [
        "INSERT INTO document_body(document_id,content_lake,plain_text) SELECT ?,content_lake,plain_text FROM document_body WHERE document_id=?",
        "INSERT INTO document_search(document_id,signature) SELECT ?,signature FROM document_search WHERE document_id=?",
    ] {
        tx.prepare_cached(sql)?.execute([id,source])?;
    }
    if drafts {
        tx.prepare_cached("INSERT INTO document_publication(document_id,created_at,published)
            SELECT ?1,updated_at,COALESCE((SELECT published FROM document_publication WHERE document_id=?2),1)
            FROM document WHERE id=?1")?.execute([id,source])?;
        tx.prepare_cached("INSERT INTO document_draft(document_id,title,content_lake,plain_text)
            SELECT ?1,CASE WHEN title=(SELECT title FROM document WHERE id=?2) THEN ?3 ELSE title END,content_lake,plain_text
            FROM document_draft WHERE document_id=?2")?.execute(params![id,source,title])?;
    }
    Ok(id)
}

fn broken(tx: &Transaction<'_>, lake: &str) -> DbResult<Vec<String>> {
    let mut missing = Vec::new();
    crate::export::render::render(lake, false, |url, _| {
        let path = url.split(['?', '#']).next().unwrap_or_default();
        let Some((prefix, id)) = path.rsplit_once('/') else {
            return Ok(None);
        };
        let sql = match prefix {
            "https://qimo.invalid/documents" => {
                "SELECT 1 FROM document WHERE id=? AND deleted_at IS NULL"
            }
            "https://qimo.invalid/attachments" => "SELECT 1 FROM attachment WHERE sha256=?",
            "qimo://localhost/images"
            | "qimo://localhost/originals"
            | "qimo://localhost/preview" => "SELECT 1 FROM image WHERE id=?",
            _ => return Ok(None),
        };
        if !tx
            .prepare_cached(sql)
            .and_then(|mut s| s.exists([id]))
            .unwrap_or(false)
        {
            missing.push(url.to_owned());
        }
        Ok(None)
    })?;
    Ok(missing)
}

// Check final names before writing. One streaming pass over affected books
// avoids a quadratic sibling lookup for every rename.
fn validate_rename(
    tx: &Transaction<'_>,
    rows: &[Row],
    req: &Request,
    matcher: &Matcher,
) -> DbResult<()> {
    let mut changed = HashSet::new();
    let mut names = HashSet::new();
    let mut bases = HashSet::new();
    for (index, row) in rows.iter().enumerate() {
        super::check_cancel()?;
        let title = matcher.rename(req, index, &row.title)?;
        if title == row.title {
            continue;
        }
        changed.insert(row.id);
        bases.insert(row.base);
        if !names.insert((row.base, row.parent, title.clone())) {
            return Err(format!("同级文档重名：{title}").into());
        }
    }
    if changed.is_empty() || (req.all && req.notes.is_empty() && changed.len() == rows.len()) {
        return Ok(());
    }
    let mut stmt = tx.prepare(
        "SELECT id,base_id,parent_id,title FROM document
        WHERE deleted_at IS NULL AND base_id IN (SELECT value FROM json_each(?))",
    )?;
    let mut current = stmt.query([serde_json::to_string(&bases)?])?;
    while let Some(row) = current.next()? {
        super::check_cancel()?;
        if changed.contains(&row.get::<_, i64>(0)?) {
            continue;
        }
        let key = (row.get(1)?, row.get(2)?, row.get(3)?);
        if names.contains(&key) {
            return Err(format!("同级已存在文档：{}", key.2).into());
        }
    }
    Ok(())
}

pub(super) fn process(tx: &Transaction<'_>, work: &mut Work) -> DbResult<()> {
    if work.req.action == Action::Export {
        return export_selection(tx, work);
    }
    let rows = selection(tx, &work.req)?;
    work.output.total = rows.len();
    let action = work.req.action;
    let options = &work.req.options;
    let target = options.base.unwrap_or_default();
    let parent = options.parent;
    if matches!(action, Action::Move | Action::Copy) {
        if !tx
            .prepare("SELECT 1 FROM knowledge_base WHERE id=?")?
            .exists([target])?
        {
            return Err("请选择目标知识库".into());
        }
        if let Some(id) = parent {
            if rows.iter().any(|row| row.id == id) {
                return Err("不能移入自身或子文档".into());
            }
            if !tx
                .prepare("SELECT 1 FROM document WHERE id=? AND base_id=? AND deleted_at IS NULL")?
                .exists([id, target])?
            {
                return Err("目标文档已移动或删除".into());
            }
        }
    }
    let matcher = Matcher::new(&work.req)?;
    let drafts = publication::installed(tx)?;
    let mut seen = HashMap::new();
    if action == Action::Rename {
        validate_rename(tx, &rows, &work.req, &matcher)?;
    }
    for (index, row) in rows.into_iter().enumerate() {
        work.progress(index, &row.title)?;
        let id = row.id;
        work.digest.update(id.to_le_bytes());
        work.digest.update(row.updated.to_le_bytes());
        work.digest
            .update(row.parent.unwrap_or_default().to_le_bytes());
        work.digest.update(row.base.to_le_bytes());
        work.digest.update(row.title.as_bytes());
        let mut title = row.title.clone();
        let mut example = row.title.clone();
        let mut to = id;
        let ancestor = row.parent.and_then(|p| seen.get(&p)).copied();
        let root = ancestor.is_none();
        match action {
            Action::Move => {
                if root && work.apply {
                    tree::move_in(tx, id, Some(target), parent, None, None)?
                }
            }
            Action::Copy => {
                if root && row.parent == parent && row.base == target {
                    title.push_str("（副本）");
                }
                if work.apply {
                    to = duplicate(tx, id, target, ancestor.or(parent), &title, drafts)?;
                }
                example = format!("{} → {title}", row.title);
            }
            Action::Delete => {
                if root && work.apply {
                    tree::trash(tx, id)?
                }
            }
            Action::Rename => {
                title = matcher.rename(&work.req, index, &row.title)?;
                if row.title == title {
                    continue;
                }
                example = format!("{} → {title}", row.title);
                if work.apply {
                    update_title(tx, id, &title)?;
                    if drafts {
                        tx.prepare_cached("UPDATE document_draft SET title=? WHERE document_id=?")?
                            .execute(params![title, id])?;
                    }
                }
            }
            Action::Replace | Action::Check => {
                let sql = if drafts {
                    "SELECT COALESCE(a.title,d.title),COALESCE(a.content_lake,b.content_lake,'')
                     FROM document d LEFT JOIN document_body b ON b.document_id=d.id
                     LEFT JOIN document_draft a ON a.document_id=d.id WHERE d.id=?"
                } else {
                    "SELECT d.title,COALESCE(b.content_lake,'') FROM document d LEFT JOIN document_body b ON b.document_id=d.id WHERE d.id=?"
                };
                let (old_title, lake): (String, String) = tx
                    .prepare_cached(sql)?
                    .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                if action == Action::Check {
                    for url in broken(tx, &lake)? {
                        work.record(|| format!("{} · {url}", row.title))
                    }
                    continue;
                }
                work.digest.update(old_title.as_bytes());
                work.digest.update(lake.as_bytes());
                let (content, plain) = matcher.lake(&lake)?;
                let next_title = if work.req.options.titles {
                    matcher.rename(&work.req, index, &old_title)?
                } else {
                    old_title.clone()
                };
                if next_title == old_title && content == lake {
                    continue;
                }
                if work.apply {
                    publication::save_draft_in(tx, id, &next_title, &content, &plain)?;
                }
                example = super::text::preview(&old_title, &next_title, &lake, &content);
                if !publication::is_published(tx, id)? {
                    title = next_title;
                }
            }
            _ => return Err("请选择本地文件夹".into()),
        }
        if matches!(action, Action::Move | Action::Copy | Action::Delete) {
            seen.insert(id, to);
        }
        work.record(|| example);
        if work.apply {
            work.output.changes.push(Change {
                from: (action != Action::Copy).then_some(NoteRef::Document { id }),
                to: (action != Action::Delete).then_some(NoteRef::Document { id: to }),
                title: Some(title),
            });
        }
    }
    Ok(())
}
