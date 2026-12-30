use super::{DbResult, Format, Layout};
use crate::store::publication;
use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io::Write};
use unicode_normalization::UnicodeNormalization;

// One record per exported node in sibling order. No database IDs or local
// absolute paths. Save the original title only if the disk name differs.
pub(crate) const OUTLINE: &str = ".qimo-catalog.v1.jsonl";

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Note,
    Parent,
    Group,
    Empty,
    Attachment,
}

impl Kind {
    pub(super) fn write(
        self,
        out: &mut dyn Write,
        path: &str,
        title: Option<&str>,
    ) -> DbResult<()> {
        serde_json::to_writer(&mut *out, &(path, self, title))?;
        out.write_all(b"\n")?;
        Ok(())
    }
}

pub(super) struct Note {
    pub id: i64,
    pub parent: Option<i64>,
    pub title: String,
    pub path: String,
    pub draft: bool,
}

pub(super) struct Catalog {
    pub notes: Vec<Note>,
    indices: HashMap<i64, usize>,
}

struct Entry {
    id: i64,
    title: String,
    has_body: bool,
    draft: bool,
}

pub(super) fn published_title(db: &Connection, id: i64) -> DbResult<String> {
    let title = db
        .query_row(
            "SELECT title FROM document WHERE id=? AND deleted_at IS NULL",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or("文档不存在或已删除")?;
    if !publication::is_published(db, id)? {
        return Err("请先发布文档".into());
    }
    Ok(title)
}

impl Catalog {
    // A single export never enumerates the rest of the book or its children.
    pub fn document(db: &Connection, id: i64, name: &str, format: Format) -> DbResult<Self> {
        let title = published_title(db, id)?;
        let stem = clean(name, "未命名文档");
        let ext = if format == Format::Pdf { "pdf" } else { "md" };
        Ok(Self {
            notes: vec![Note {
                id,
                parent: None,
                title,
                path: format!("{stem}.{ext}"),
                draft: false,
            }],
            indices: HashMap::from([(id, 0)]),
        })
    }

    // The partial document_tree index supplies sibling order. Never scan bodies in this pass.
    pub fn read(
        db: &Connection,
        id: i64,
        format: Format,
        layout: Layout,
        outline: &mut dyn Write,
    ) -> DbResult<Self> {
        Self::read_scope(db, id, None, format, layout, outline)
    }

    pub(super) fn selected(
        db: &Connection,
        ids: &[i64],
        format: Format,
        layout: Layout,
        outline: &mut dyn Write,
    ) -> DbResult<Self> {
        Self::read_scope(db, 0, Some(ids), format, layout, outline)
    }

    fn read_scope(
        db: &Connection,
        id: i64,
        ids: Option<&[i64]>,
        format: Format,
        layout: Layout,
        outline: &mut dyn Write,
    ) -> DbResult<Self> {
        // A full book also includes never-published notes. For previously
        // published notes, an in-progress edit must remain private.
        let (draft, join) = if publication::installed(db)? {
            (
                "p.published IS 0",
                "LEFT JOIN document_publication p ON p.document_id=d.id",
            )
        } else {
            ("0", "")
        };
        let scope = if ids.is_some() {
            "d.id IN (SELECT value FROM json_each(?))"
        } else {
            "d.base_id=?"
        };
        let mut query = db.prepare(&format!(
            "SELECT d.id, d.parent_id, d.title, b.id IS NOT NULL, {draft}
             FROM document d LEFT JOIN document_body b ON b.document_id=d.id {join}
             WHERE {scope} AND d.deleted_at IS NULL
             ORDER BY d.parent_id, d.sort_order, d.id"
        ))?;
        let mut groups = HashMap::<Option<i64>, Vec<Entry>>::new();
        let selected = ids.map(|items| {
            items
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
        });
        let mut rows = match ids {
            Some(items) => query.query([serde_json::to_string(items)?])?,
            None => query.query([id])?,
        };
        while let Some(row) = rows.next()? {
            let parent = row
                .get::<_, Option<i64>>(1)?
                .filter(|p| selected.as_ref().is_none_or(|ids| ids.contains(p)));
            groups.entry(parent).or_default().push(Entry {
                id: row.get(0)?,
                title: row.get(2)?,
                has_body: row.get(3)?,
                draft: row.get(4)?,
            });
        }

        if let Some(ids) = ids {
            if groups.values().map(Vec::len).sum::<usize>() != ids.len() {
                return Err("导出文档已变化，请重新选择".into());
            }
        }
        // Process siblings together. Resource deduplication for a directory can then
        // be discarded as soon as its last note is written.
        let mut pending = vec![(None, String::new())];
        let mut notes = Vec::new();
        let mut indices = HashMap::new();
        let ext = if format == Format::Pdf { ".pdf" } else { ".md" };
        while let Some((parent, dir)) = pending.pop() {
            let mut names = Names::default();
            let offset = pending.len();
            for entry in groups.remove(&parent).unwrap_or_default() {
                let branch = groups.contains_key(&Some(entry.id));
                let mut stem = clean(&entry.title, "未命名文档");
                if branch {
                    let key = stem.to_lowercase();
                    // Keep file and directory namespaces disjoint even for literal
                    // titles such as "images", "Report.md" and "Report.assets".
                    if key.ends_with(ext)
                        || (layout == Layout::Document && key.ends_with(".assets"))
                        || ((layout == Layout::Directory || parent.is_none())
                            && matches!(key.as_str(), "images" | "attachments"))
                    {
                        stem.push_str(" (目录)");
                    }
                }
                let stem = names.unique(&stem, "");
                let mut path = format!("{dir}{stem}");
                let title = (entry.title != stem).then_some(entry.title.as_str());
                let empty = !entry.has_body && !entry.draft;
                if branch {
                    pending.push((Some(entry.id), format!("{path}/")));
                    // Imported grouping nodes have no body. A parent with its own
                    // text gets both "Title.md" and "Title/Child.md".
                    if empty {
                        if format != Format::Pdf {
                            Kind::Group.write(outline, &path, title)?;
                        }
                        continue;
                    }
                }
                path.push_str(ext);
                if format != Format::Pdf {
                    let kind = if empty {
                        Kind::Empty
                    } else if branch {
                        Kind::Parent
                    } else {
                        Kind::Note
                    };
                    kind.write(outline, &path, title)?;
                }
                indices.insert(entry.id, notes.len());
                notes.push(Note {
                    id: entry.id,
                    parent,
                    title: entry.title,
                    path,
                    draft: entry.draft,
                });
            }
            pending[offset..].reverse();
        }
        if !groups.is_empty() {
            return Err("知识库中存在无法定位的目录，请检查父子关系".into());
        }
        Ok(Self { notes, indices })
    }

    pub fn path(&self, id: i64) -> Option<&str> {
        Some(&self.notes[*self.indices.get(&id)?].path)
    }
}

// Use a portable subset of Finder/Windows names. Reserve space for suffixes,
// extensions and the per-document resource directory. Never split a UTF-8 scalar.
pub(super) fn clean(value: &str, fallback: &str) -> String {
    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let mut name = String::new();
    for c in value.nfc() {
        if name.len() + c.len_utf8() > 160 {
            break;
        }
        if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
            name.push('_');
        } else {
            name.push(c);
        }
    }
    name.truncate(name.trim_end_matches([' ', '.']).len());
    if name.is_empty() {
        return fallback.to_owned();
    }
    let first = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (first.len() == 4
            && (first.starts_with("COM") || first.starts_with("LPT"))
            && first.as_bytes()[3].is_ascii_digit())
    {
        name.insert(0, '_');
    }
    name
}

#[derive(Default)]
pub(super) struct Names(HashMap<String, u32>);

impl Names {
    pub fn unique(&mut self, base: &str, extension: &str) -> String {
        let name = format!("{base}{extension}");
        use std::collections::hash_map::Entry;
        let key = match self.0.entry(name.to_lowercase()) {
            Entry::Vacant(slot) => {
                slot.insert(1);
                return name;
            }
            Entry::Occupied(slot) => slot.key().clone(),
        };
        loop {
            let counter = self.0.get_mut(&key).unwrap();
            *counter += 1;
            let name = format!("{base} ({counter}){extension}");
            if let Entry::Vacant(slot) = self.0.entry(name.to_lowercase()) {
                slot.insert(1);
                return name;
            }
        }
    }
}

const PATH_ESCAPES: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'%')
    .add(b'#')
    .add(b'(')
    .add(b')')
    .add(b'[')
    .add(b']')
    .add(b'?')
    .add(b'<')
    .add(b'>')
    .add(b'"')
    .add(b'&')
    .add(b'\\');

pub(super) fn relative(mut from: &str, mut to: &str) -> String {
    while let Some((dir, rest)) = from.split_once('/') {
        let Some(target) = to.strip_prefix(dir).and_then(|s| s.strip_prefix('/')) else {
            break;
        };
        from = rest;
        to = target;
    }
    let mut link = "../".repeat(from.matches('/').count());
    link.extend(utf8_percent_encode(to, PATH_ESCAPES));
    link
}
