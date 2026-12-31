//! Index the TAR without extracting filenames to disk. Only one note is decoded at a time.
use super::{SkipReason, Skipped};
use crate::store::DbResult;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::FileExt,
    path::Path,
};

#[derive(Clone, Copy)]
pub(super) struct Entry {
    offset: u64,
    size: u64,
}

impl Entry {
    pub fn read(self, file: &mut File) -> std::io::Result<impl Read + '_> {
        file.seek(SeekFrom::Start(self.offset))?;
        Ok(file.take(self.size))
    }

    fn json<T: serde::de::DeserializeOwned>(self, file: &File) -> DbResult<T> {
        if self.size > 128 * 1024 * 1024 {
            return Err("单条目录或文档超过 128 MiB，无法安全导入".into());
        }
        if self.size > 1024 * 1024 {
            // A large JSON record often contains several escaped copies of the
            // same body. Avoid retaining the raw record alongside decoded fields.
            let mut reader = file;
            reader.seek(SeekFrom::Start(self.offset))?;
            let input = std::io::BufReader::with_capacity(64 * 1024, reader.take(self.size));
            return Ok(serde_json::from_reader(input)?);
        }
        let mut bytes = vec![0; self.size as usize];
        file.read_exact_at(&mut bytes, self.offset)?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[derive(Deserialize)]
struct Manifest {
    meta: String,
}

#[derive(Deserialize)]
struct Metadata {
    book: Book,
    docs: Vec<DocInfo>,
}

#[derive(Deserialize)]
struct Book {
    #[serde(rename = "tocYml")]
    toc: String,
    #[serde(default)]
    path: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(from = "serde_json::Value")]
struct DocInfo {
    id: Option<i64>,
    slug: String,
    title: String,
    sheet: bool,
}

// The manifest can mix notes and other records with null or numeric fields.
// Decode one metadata row at a time so a bad entry does not reject the book.
impl From<serde_json::Value> for DocInfo {
    fn from(value: serde_json::Value) -> Self {
        let id = &value["id"];
        Self {
            id: id.as_i64().or_else(|| id.as_str()?.parse().ok()),
            slug: value["slug"].as_str().unwrap_or_default().into(),
            title: value["title"].as_str().unwrap_or_default().into(),
            sheet: ["type", "format", "doc_type", "docType"]
                .iter()
                .any(|&k| value[k].as_str().is_some_and(is_sheet)),
        }
    }
}

#[derive(Deserialize)]
struct TocItem {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    uuid: String,
    #[serde(default)]
    parent_uuid: String,
    #[serde(default)]
    doc_id: String,
    #[serde(default, alias = "docType")]
    doc_type: String,
    #[serde(default)]
    level: usize,
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
struct DocumentFile {
    doc: Body,
}

#[derive(Deserialize)]
struct Body {
    #[serde(rename = "type")]
    kind: Option<serde_json::Value>,
    format: Option<serde_json::Value>,
    #[serde(alias = "docType")]
    doc_type: Option<serde_json::Value>,
    slug: String,
    body_draft_asl: Option<String>,
    body_asl: Option<String>,
    body_draft: Option<String>,
    body: Option<String>,
    content_updated_at: Option<String>,
}

pub(super) enum Document {
    Lake(String, Option<String>),
    Unsupported(&'static str),
}

const SHEET: &str = "暂不支持独立表格";

fn is_sheet(kind: &str) -> bool {
    matches!(
        kind.to_ascii_lowercase().as_str(),
        "sheet" | "sheets" | "table" | "spreadsheet" | "lake_sheet" | "lakesheet" | "表格"
    )
}

fn sheet_metadata(fields: [&Option<serde_json::Value>; 3]) -> bool {
    fields
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .any(is_sheet)
}

pub(super) struct Node {
    pub title: String,
    pub parent: Option<usize>,
    pub slug: Option<String>,
}

pub(super) struct Archive {
    pub name: String,
    pub nodes: Vec<Node>,
    pub url: Option<tauri::Url>,
    pub entries: HashMap<String, Entry>,
    pub file: File,
    pub unlisted: usize,
}

// Yuque serializes a flat, top-level YAML sequence. Limit the parser's
// event buffer to a small batch. Split only at column-zero item boundaries.
// Nonstandard documents with shared anchors must be parsed together.
fn toc_batches(mut input: &str) -> impl Iterator<Item = &str> {
    const BATCH: usize = 64 * 1024;
    let split = input.len() > BATCH && !input.contains(": &") && !input.contains("- &");
    std::iter::from_fn(move || {
        if input.is_empty() {
            return None;
        }
        if split && input.len() > BATCH {
            let start = input.floor_char_boundary(BATCH);
            if let Some(next) = input[start..].find("\n- type:") {
                let (batch, rest) = input.split_at(start + next + 1);
                input = rest;
                return Some(batch);
            }
        }
        Some(std::mem::take(&mut input))
    })
}

impl Archive {
    pub fn open(path: &Path, skipped: &mut Skipped) -> DbResult<Self> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut entries = HashMap::new();
        let mut manifest = None;
        let mut tar = tar::Archive::new(&mut file);
        for entry in tar.entries_with_seek()? {
            let entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry
                .path()?
                .to_str()
                .ok_or("文件名编码无效")?
                .trim_start_matches("./")
                .to_owned();
            let offset = entry.raw_file_position();
            let size = entry.size();
            if offset > len || size > len - offset {
                return Err("导出包不完整，请重新导出".into());
            }
            if (path == "$meta.json" || path.ends_with("/$meta.json"))
                && manifest.replace(path.clone()).is_some()
            {
                return Err("导出包包含多份知识库目录".into());
            }
            if entries.insert(path, Entry { offset, size }).is_some() {
                return Err("导出包中存在同名文件".into());
            }
        }
        let meta_path = manifest.ok_or("未找到语雀知识库目录 $meta.json")?;
        let manifest: Manifest = entries[&meta_path].json(&file)?;
        let Metadata { book, docs } = serde_json::from_str(&manifest.meta)?;
        drop(manifest);
        let prefix = meta_path.trim_end_matches("$meta.json");
        let entries = entries
            .into_iter()
            .filter_map(|(mut path, entry)| {
                if !path.starts_with(prefix) {
                    return None;
                }
                path.drain(..prefix.len());
                Some((path, entry))
            })
            .collect::<HashMap<_, _>>();
        let by_id: HashMap<_, _> = docs.iter().filter_map(|d| Some((d.id?, d))).collect();
        let mut nodes = Vec::with_capacity(docs.len());
        let mut seen = HashSet::new();
        let mut listed_without_slug = HashSet::new();
        let mut parents = Vec::new();
        let mut uuids = HashSet::new();
        for batch in toc_batches(&book.toc) {
            for mut item in serde_yaml_ng::from_str::<Vec<TocItem>>(batch)? {
                if item.kind == "META" {
                    continue;
                }
                let slug = if item.kind == "TITLE" {
                    None
                } else {
                    let doc = item
                        .doc_id
                        .parse::<i64>()
                        .ok()
                        .and_then(|id| by_id.get(&id));
                    if let Some(d) = doc {
                        if item.title.trim().is_empty() {
                            item.title.clone_from(&d.title);
                        }
                        if d.slug.is_empty() {
                            listed_without_slug.insert(d.id);
                        }
                    }
                    let slug = doc
                        .map(|d| d.slug.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(item.url);
                    let duplicate = !slug.is_empty() && !seen.insert(slug.clone());
                    let reason = if is_sheet(&item.kind)
                        || is_sheet(&item.doc_type)
                        || doc.is_some_and(|d| d.sheet)
                    {
                        Some(SkipReason::Unsupported(SHEET.into()))
                    } else if item.kind != "DOC" {
                        Some(SkipReason::Unsupported(format!(
                            "暂不支持目录类型 {}",
                            item.kind
                        )))
                    } else if slug.is_empty() || duplicate {
                        Some(SkipReason::Failed("文档标识缺失或重复".into()))
                    } else {
                        None
                    };
                    if let Some(reason) = reason {
                        skipped.insert(nodes.len(), reason);
                    }
                    Some(slug)
                };
                // The serialized TOC is preorder. Cross-check depth against Yuque's parent pointer.
                if item.level > parents.len()
                    || item.uuid.is_empty()
                    || !uuids.insert(item.uuid.clone())
                {
                    return Err("目录层级不连续或节点重复".into());
                }
                parents.truncate(item.level);
                let parent = parents.last().map(|(id, _)| *id);
                if parents
                    .last()
                    .map(|(_, uuid): &(usize, String)| uuid.as_str())
                    .unwrap_or_default()
                    != item.parent_uuid
                {
                    return Err(format!("目录父节点不一致（{}）", item.title).into());
                }
                parents.push((nodes.len(), item.uuid));
                nodes.push(Node {
                    title: item.title,
                    parent,
                    slug,
                });
            }
        }
        drop(book.toc);
        drop(uuids);
        drop(by_id);
        let mut unlisted = 0;
        for doc in docs {
            if doc.slug.is_empty() && listed_without_slug.contains(&doc.id) {
                continue;
            }
            if doc.slug.is_empty() || seen.insert(doc.slug.clone()) {
                if doc.sheet {
                    skipped.insert(nodes.len(), SkipReason::Unsupported(SHEET.into()));
                } else if doc.slug.is_empty() {
                    skipped.insert(nodes.len(), SkipReason::Failed("文档标识缺失".into()));
                }
                nodes.push(Node {
                    title: doc.title,
                    parent: None,
                    slug: Some(doc.slug),
                });
                unlisted += 1;
            }
        }
        let name = book
            .name
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        if name.trim().is_empty() {
            return Err("知识库名为空".into());
        }
        Ok(Self {
            name,
            nodes,
            url: tauri::Url::parse(&format!("{}/", book.path.trim_end_matches('/'))).ok(),
            entries,
            file,
            unlisted,
        })
    }

    pub fn document(&self, index: usize) -> DbResult<Document> {
        let node = &self.nodes[index];
        let slug = node.slug.as_ref().ok_or("目录分组没有正文")?;
        let entry = self
            .entries
            .get(&format!("{slug}.json"))
            .ok_or("导出包中缺少文档文件")?;
        let DocumentFile { doc } =
            entry
                .json(&self.file)
                .map_err(|err| -> Box<dyn std::error::Error> {
                    if err.is::<serde_json::Error>() {
                        "文档数据无法解析".into()
                    } else {
                        err
                    }
                })?;
        if sheet_metadata([&doc.kind, &doc.format, &doc.doc_type]) {
            return Ok(Document::Unsupported(SHEET));
        }
        if doc.slug != *slug {
            return Err("文档标识不匹配".into());
        }
        let lake = doc
            .body_draft_asl
            .filter(|v| !v.trim().is_empty())
            .or(doc.body_asl)
            .unwrap_or_default();
        if lake.trim().is_empty()
            && [doc.body, doc.body_draft]
                .iter()
                .flatten()
                .any(|v| !v.is_empty())
        {
            return Ok(Document::Unsupported(
                "没有可编辑的 Lake 正文，可能是独立表格或其他专有格式",
            ));
        }
        Ok(Document::Lake(lake, doc.content_updated_at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_boundaries_preserve_unicode_titles_and_parent_pointers() -> DbResult<()> {
        let title = "测试".repeat(11000);
        let toc = format!("---\n- type: TITLE\n  uuid: a\n  title: '{title}'\n- type: DOC\n  uuid: b\n  parent_uuid: a\n  level: 1\n");
        let mut batches = toc_batches(&toc);
        let first = serde_yaml_ng::from_str::<Vec<TocItem>>(batches.next().unwrap())?;
        let second = serde_yaml_ng::from_str::<Vec<TocItem>>(batches.next().unwrap())?;
        assert_eq!(first[0].title, title);
        assert_eq!(first[0].uuid, second[0].parent_uuid);
        assert!(batches.next().is_none());
        Ok(())
    }
}
