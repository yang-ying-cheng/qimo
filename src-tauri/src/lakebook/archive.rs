//! Index the TAR without extracting filenames to disk. Only one note is decoded at a time.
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
struct DocInfo {
    id: i64,
    slug: String,
    title: String,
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
    slug: String,
    body_draft_asl: Option<String>,
    body_asl: Option<String>,
    body_draft: Option<String>,
    body: Option<String>,
    content_updated_at: Option<String>,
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
    pub fn open(path: &Path) -> DbResult<Self> {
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
        let by_id: HashMap<_, _> = docs.iter().map(|d| (d.id, &d.slug)).collect();
        let mut nodes = Vec::with_capacity(docs.len());
        let mut seen = HashSet::new();
        let mut parents = Vec::new();
        let mut uuids = HashSet::new();
        for batch in toc_batches(&book.toc) {
            for item in serde_yaml_ng::from_str::<Vec<TocItem>>(batch)? {
                let slug = match item.kind.as_str() {
                    "META" => continue,
                    "TITLE" => None,
                    "DOC" => {
                        let slug = item
                            .doc_id
                            .parse::<i64>()
                            .ok()
                            .and_then(|id| by_id.get(&id))
                            .copied()
                            .cloned()
                            .unwrap_or(item.url);
                        if slug.is_empty() || !seen.insert(slug.clone()) {
                            return Err(format!("文档标识缺失或重复（{}）", item.title).into());
                        }
                        Some(slug)
                    }
                    _ => return Err(format!("暂不支持该目录类型（{}）", item.kind).into()),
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
            if seen.insert(doc.slug.clone()) {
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

    pub fn document(&self, index: usize) -> DbResult<(String, Option<String>)> {
        let node = &self.nodes[index];
        let slug = node.slug.as_ref().ok_or("目录分组没有正文")?;
        let entry = self
            .entries
            .get(&format!("{slug}.json"))
            .ok_or_else(|| format!("缺少文档文件（{}）", node.title))?;
        let DocumentFile { doc } = entry.json(&self.file)?;
        if doc.slug != *slug {
            return Err(format!("文档标识不匹配（{}）", node.title).into());
        }
        let lake = doc
            .body_draft_asl
            .filter(|v| !v.trim().is_empty())
            .or(doc.body_asl)
            .unwrap_or_default();
        if lake.is_empty()
            && [doc.body, doc.body_draft]
                .iter()
                .flatten()
                .any(|v| !v.is_empty())
        {
            return Err(format!("文档缺少可编辑的 Lake 正文（{}）", node.title).into());
        }
        Ok((lake, doc.content_updated_at))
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
