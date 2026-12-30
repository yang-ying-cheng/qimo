//! Import snapshots live in the short-lived worker. Group and note paths are
//! indexed once. Snapshotting to disk keeps memory bounded by the active note
//! and lets the second pass resolve forward links without rereading live files.
mod render;
#[cfg(test)]
mod tests;

use super::{Book, DbResult, Media, Node, Plan, Progress, Report};
use crate::folders;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufWriter, Read, Write},
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
};

pub(super) struct Folder {
    name: String,
    root: PathBuf,
    nodes: Vec<Node>,
    offsets: Vec<u64>,
    snapshot: File,
}

fn catalog(root: &Path) -> DbResult<Vec<Node>> {
    let mut stack = vec![(PathBuf::new(), None)];
    let mut nodes = Vec::new();
    while let Some((relative, parent)) = stack.pop() {
        let dir = root.join(&relative);
        if dir.canonicalize()? != dir {
            return Err("导入时目录路径发生变化".into());
        }
        for item in folders::entries(&dir)? {
            let path = relative.join(&item.name);
            let (title, slug) = if item.directory {
                stack.push((path, Some(nodes.len())));
                (item.name, None)
            } else {
                let title = path.file_stem().unwrap().to_string_lossy().into_owned();
                (title, Some(path.to_string_lossy().into_owned()))
            };
            nodes.push(Node {
                title,
                slug,
                parent,
            });
        }
    }
    if !nodes.iter().any(|node| node.slug.is_some()) {
        return Err("文件夹中没有可导入的 .md 文件".into());
    }
    Ok(nodes)
}

fn read_note(path: &Path) -> DbResult<String> {
    const LIMIT: u64 = 128 * 1024 * 1024;
    let file = folders::open_file(path)?;
    let size = file.metadata()?.len();
    if size > LIMIT {
        return Err("单篇 Markdown 超过 128 MiB，无法安全导入".into());
    }
    let mut text = String::with_capacity(size as usize);
    file.take(size + 1).read_to_string(&mut text)?;
    if text.len() as u64 != size {
        return Err("读取时文件已变更，请重试".into());
    }
    if text.contains('\0') {
        return Err("不支持二进制文件".into());
    }
    Ok(text)
}

impl Plan<Folder> {
    pub(super) fn prepare_folder(path: &Path, report: Report<'_>) -> DbResult<Self> {
        let root = path.to_owned();
        let name = root
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .ok_or("请选择有名称的文件夹")?
            .to_owned();
        let mut progress = Progress {
            name: name.clone(),
            ..Default::default()
        };
        progress.begin("读取 Markdown 目录", 0, report);
        let nodes = catalog(&root)?;
        let mut snapshot = BufWriter::new(tempfile::tempfile()?);
        let mut offsets = Vec::with_capacity(nodes.len() + 1);
        let mut offset = 0;
        let mut media = Media::folder()?;
        progress.begin("解析 Markdown 和资源清单", nodes.len(), report);
        for (index, node) in nodes.iter().enumerate() {
            offsets.push(offset);
            if let Some(relative) = &node.slug {
                let text = read_note(&root.join(relative)).map_err(|e| {
                    format!("无法读取《{relative}》，请确认文件可读并采用 UTF-8 编码。{e}")
                })?;
                let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
                render::scan(&root, index, relative, text, &mut media)?;
                snapshot.write_all(text.as_bytes())?;
                offset += text.len() as u64;
                progress.documents += 1;
            }
            progress.advance(&node.title, report);
        }
        offsets.push(offset);
        let book = Folder {
            name,
            root,
            nodes,
            offsets,
            snapshot: snapshot.into_inner()?,
        };
        Ok(Self {
            book,
            media,
            progress,
        })
    }
}

impl Book for Folder {
    fn name(&self) -> &str {
        &self.name
    }

    fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    fn body(
        &self,
        index: usize,
        media: &Media,
        targets: &HashMap<&str, i64>,
    ) -> DbResult<(String, String, Option<String>)> {
        let start = self.offsets[index];
        let mut bytes = vec![0; (self.offsets[index + 1] - start) as usize];
        self.snapshot.read_exact_at(&mut bytes, start)?;
        let note = self.nodes[index]
            .slug
            .as_deref()
            .ok_or("文件夹分组没有正文")?;
        let (lake, text) = render::body(
            &self.root,
            note,
            std::str::from_utf8(&bytes)?,
            media,
            targets,
        );
        Ok((lake, text, None))
    }
}
