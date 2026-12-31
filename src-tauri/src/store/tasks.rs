// Reading-mode changes apply to the publication without promoting a private
// draft or reserializing unrelated Lake cards in the viewer.
use super::{publication, search, Database, DbResult};
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use rusqlite::{params, Connection};
use std::{borrow::Cow, collections::HashMap};
use tauri::State;

#[derive(serde::Deserialize)]
pub struct Task {
    pub id: String,
    pub index: usize,
    pub checked: bool,
}

const CONFLICT: &str = "待办已变化，请重新打开文档";

fn attr<'a>(tag: &'a BytesStart<'_>, key: &str) -> Option<Cow<'a, str>> {
    tag.html_attributes()
        .flatten()
        .find(|a| a.key.0 == key)
        .map(|a| a.value)
}

// Lake's plain-text projection can include a prefix per task. Imported plain
// text may omit the prefixes, and code samples can also contain literal [ ].
fn update_markers(text: &str, count: usize, changes: &[(usize, bool)]) -> Option<String> {
    let mut offsets = Vec::with_capacity(changes.len());
    let mut found = 0;
    for line in text.lines().map(str::trim_start) {
        let Some(("[ ]" | "[X]", rest)) = line.split_at_checked(3) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with(' ') {
            continue;
        }
        if changes
            .get(offsets.len())
            .is_some_and(|&(index, _)| index == found)
        {
            offsets.push(text.substr_range(line)?.start + 1);
        }
        found += 1;
    }
    if found != count || offsets.len() != changes.len() {
        return None;
    }
    let mut out = text.to_owned();
    for (offset, &(_, checked)) in offsets.into_iter().zip(changes) {
        out.replace_range(offset..offset + 1, if checked { "X" } else { " " });
    }
    (out != text).then_some(out)
}

struct Patch {
    lake: String,
    text: Option<String>,
}

fn patch(
    conn: &Connection,
    sql: &str,
    id: i64,
    mut target: impl FnMut(usize, Option<&str>) -> Option<bool>,
) -> DbResult<Option<Patch>> {
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query([id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let lake = row.get_ref(0)?.as_str()?;
    let mut reader = Reader::from_str(lake);
    let config = reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;

    let mut count = 0;
    let mut changes = Vec::new();
    let mut copied = 0;
    let mut out = String::new();
    loop {
        let tag = match reader.read_event()? {
            Event::Start(tag) if tag.name().0 == "li" => tag,
            Event::Eof => break,
            _ => continue,
        };
        if !attr(&tag, "class").is_some_and(|class| {
            class
                .split_ascii_whitespace()
                .any(|c| c == "lake-list-task")
        }) {
            continue;
        }
        let id = attr(&tag, "data-lake-id").or_else(|| attr(&tag, "id"));
        let index = count;
        count += 1;
        let Some(checked) = target(index, id.as_deref()) else {
            continue;
        };

        let card = loop {
            match reader.read_event()? {
                Event::Text(t) if t.trim().is_empty() => continue,
                Event::Start(t) | Event::Empty(t) if t.name().0 == "card" => break t,
                _ => return Err(CONFLICT.into()),
            }
        };
        if attr(&card, "name").as_deref() != Some("checkbox") {
            return Err(CONFLICT.into());
        }
        let value = attr(&card, "value").ok_or(CONFLICT)?;
        let flag = value.strip_prefix("data:").unwrap_or(&value);
        if !matches!(flag, "true" | "false") {
            return Err(CONFLICT.into());
        }
        if checked == (flag == "true") {
            continue;
        }

        // The slice reader borrows attributes from the original input. Copy
        // untouched bytes verbatim, including imported metadata and media URLs.
        let range = lake.substr_range(flag).ok_or(CONFLICT)?;
        if copied == 0 {
            out.reserve(lake.len() + 1);
        }
        out.push_str(&lake[copied..range.start]);
        out.push_str(if checked { "true" } else { "false" });
        copied = range.end;
        changes.push((index, checked));
    }

    if changes.is_empty() {
        return Ok(None);
    }
    out.push_str(&lake[copied..]);
    Ok(Some(Patch {
        lake: out,
        text: update_markers(row.get_ref(1)?.as_str()?, count, &changes),
    }))
}

pub(super) fn save(conn: &mut Connection, id: i64, tasks: &[Task]) -> DbResult<Option<i64>> {
    let tx = conn.transaction()?;
    if !publication::is_published(&tx, id)? || tasks.is_empty() {
        return Err(CONFLICT.into());
    }

    let mut pending: HashMap<_, _> = tasks.iter().map(|task| (task.index, task)).collect();
    let mut shared = HashMap::new();
    let body = patch(
        &tx,
        "SELECT content_lake, plain_text FROM document_body WHERE document_id=?",
        id,
        |index, key| {
            let task = pending.get(&index)?;
            // Older imports have no persistent ID. Only the visible publication
            // may use position. A reordered draft must match a stable ID.
            if let Some(key) = key {
                if key != task.id {
                    return None;
                }
                shared.insert(task.id.as_str(), task.checked);
            }
            pending.remove(&index).map(|item| item.checked)
        },
    )?;
    if !pending.is_empty() {
        return Err(CONFLICT.into());
    }

    let mut indexed = None;
    if let Some(body) = body {
        tx.execute(
            "UPDATE document_body SET content_lake=?, plain_text=COALESCE(?,plain_text) WHERE document_id=?",
            params![body.lake, body.text, id],
        )?;
        if let Some(text) = body.text {
            search::update_index(&tx, id, &search::signature(&text))?;
            indexed = Some(id);
        }
        tx.execute(
            "UPDATE document SET updated_at=CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id=?",
            [id],
        )?;
    }

    if !shared.is_empty() && publication::installed(&tx)? {
        let draft = patch(
            &tx,
            "SELECT content_lake, plain_text FROM document_draft WHERE document_id=?",
            id,
            |_, key| shared.remove(key?),
        )?;
        if let Some(draft) = draft {
            tx.execute(
                "UPDATE document_draft SET content_lake=?, plain_text=COALESCE(?,plain_text) WHERE document_id=?",
                params![draft.lake, draft.text, id],
            )?;
        }
    }
    tx.commit()?;
    Ok(indexed)
}

#[tauri::command]
pub async fn set_document_tasks(
    db: State<'_, Database>,
    id: i64,
    tasks: Vec<Task>,
) -> Result<(), String> {
    db.edit_document(move |conn| save(conn, id, &tasks)).await?;
    Ok(())
}
