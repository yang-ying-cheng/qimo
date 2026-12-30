//! The disk listing is authoritative. A Qimo export only supplies ordering,
//! original display titles and distinctions not encoded by Markdown filenames.
use super::{folders, DbResult, HashMap, HashSet, Node, Path, PathBuf};
use crate::export::catalog::{Kind, OUTLINE};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
};
use unicode_normalization::UnicodeNormalization;

struct Record {
    order: usize,
    kind: Kind,
    title: Option<String>,
}

#[derive(Default)]
struct Outline {
    entries: HashMap<String, Record>,
    attachments: HashSet<String>,
}

impl Outline {
    // Corrupt, oversized or missing metadata falls back to ordinary folder import.
    // No path supplied by this file is ever opened or used to walk the tree.
    fn load(root: &Path) -> Option<Self> {
        const MAX_SIZE: u64 = 128 * 1024 * 1024;
        const MAX_LINE: u64 = 1024 * 1024;
        let file = folders::open_file(&root.join(OUTLINE)).ok()?;
        if file.metadata().ok()?.len() > MAX_SIZE {
            return None;
        }
        let mut reader = BufReader::new(file.take(MAX_SIZE + 1));
        let mut line = String::new();
        let mut outline = Self::default();
        loop {
            line.clear();
            let size = (&mut reader).take(MAX_LINE).read_line(&mut line).ok()?;
            if size == 0 {
                break;
            }
            if size as u64 == MAX_LINE {
                return None;
            }
            let (path, kind, title): (String, Kind, Option<String>) =
                serde_json::from_str(&line).ok()?;
            if kind == Kind::Attachment {
                let file = Path::new(&path);
                if folders::is_markdown(file) && file.parent()?.file_name()? == "attachments" {
                    outline.attachments.insert(path);
                }
                continue;
            }
            let order = outline.entries.len();
            if outline
                .entries
                .insert(path, Record { order, kind, title })
                .is_some()
            {
                return None;
            }
        }
        (!outline.entries.is_empty()).then_some(outline)
    }

    fn remove(&mut self, path: &str) -> Option<Record> {
        self.entries.remove(path).or_else(|| {
            if self.entries.is_empty() || path.is_ascii() {
                return None;
            }
            // A decomposing filesystem may return a different spelling of the same name.
            self.entries.remove(&path.nfc().collect::<String>())
        })
    }
}

fn is_attachment(files: &HashSet<String>, path: &str) -> bool {
    files.contains(path)
        || (!files.is_empty()
            && !path.is_ascii()
            && !unicode_normalization::is_nfc(path)
            && files.contains(&path.nfc().collect::<String>()))
}

fn checked_dir(root: &Path, relative: &Path) -> DbResult<PathBuf> {
    let dir = root.join(relative);
    if dir.canonicalize()? != dir {
        return Err("导入时目录路径发生变化".into());
    }
    Ok(dir)
}

// Skip only nonempty resource-only trees. A real "images" group (including
// one with additional Markdown files or subfolders) must remain visible.
fn resources(root: &Path, relative: &Path, attachments: &HashSet<String>) -> DbResult<bool> {
    let name = relative
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let container = name.ends_with(".assets");
    if !container && !matches!(name, "images" | "attachments") {
        return Ok(false);
    }
    let dir = checked_dir(root, relative)?;
    let mut found = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let kind = entry.file_type()?;
        if container {
            if !kind.is_dir()
                || !matches!(name.to_str(), Some("images" | "attachments"))
                || !resources(root, &relative.join(name), attachments)?
            {
                return Ok(false);
            }
        } else if !kind.is_file()
            || (folders::is_markdown(Path::new(&name))
                && !is_attachment(attachments, &relative.join(name).to_string_lossy()))
        {
            return Ok(false);
        }
        found = true;
    }
    Ok(found)
}

struct Sibling {
    node: Node,
    dir: Option<PathBuf>,
    order: usize,
}

pub(super) fn read(root: &Path) -> DbResult<(Vec<Node>, HashSet<String>)> {
    let mut outline = Outline::load(root).unwrap_or_default();
    let listed = outline.entries.len();
    let mut stack = vec![(PathBuf::new(), None)];
    let mut nodes = Vec::new();
    while let Some((relative, parent)) = stack.pop() {
        let dir = checked_dir(root, &relative)?;
        let mut siblings: Vec<Sibling> = Vec::new();
        let mut directories = HashMap::new();
        // entries() lists folders first, so a parent note can adopt the matching
        // directory before node indices are assigned. Other notes remain distinct.
        for item in folders::entries(&dir)? {
            let path = relative.join(&item.name);
            let disk = path.to_str().ok_or("无效的文档路径")?;
            let record = outline.remove(disk);
            let kind = record.as_ref().map(|row| row.kind);
            let order = record
                .as_ref()
                .map_or(listed + siblings.len(), |row| row.order);
            let title = record
                .and_then(|row| row.title)
                .filter(|s| !s.trim().is_empty());
            let (title, slug, dir) = if item.directory {
                if kind != Some(Kind::Group) && resources(root, &path, &outline.attachments)? {
                    continue;
                }
                directories.insert(item.name.clone(), siblings.len());
                (title.unwrap_or(item.name), None, Some(path))
            } else {
                if is_attachment(&outline.attachments, disk) {
                    continue;
                }
                let stem = item.name.rsplit_once('.').ok_or("无效的文档文件名")?.0;
                let title = title.unwrap_or_else(|| stem.to_owned());
                if let Some(&index) = directories.get(stem) {
                    // Legacy exports only created a matching directory when
                    // writing children. Keep an unrelated empty group intact.
                    let legacy_parent = listed == 0
                        && fs::read_dir(checked_dir(&dir, Path::new(stem))?)?
                            .next()
                            .transpose()?
                            .is_some();
                    if legacy_parent || kind == Some(Kind::Parent) {
                        directories.remove(stem);
                        let branch = &mut siblings[index];
                        branch.node.title = title;
                        branch.node.slug = Some(disk.to_owned());
                        branch.order = order;
                        continue;
                    }
                }
                let empty_group = kind == Some(Kind::Empty)
                    && folders::open_file(&root.join(&path))?.metadata()?.len() == 0;
                (title, (!empty_group).then(|| disk.to_owned()), None)
            };
            siblings.push(Sibling {
                node: Node {
                    title,
                    slug,
                    parent,
                },
                order,
                dir,
            });
        }
        if listed > 0 {
            siblings.sort_unstable_by_key(|s| s.order);
        }
        nodes.reserve(siblings.len());
        for sibling in siblings {
            if let Some(path) = sibling.dir {
                stack.push((path, Some(nodes.len())));
            }
            nodes.push(sibling.node);
        }
    }
    if nodes.is_empty() || (listed == 0 && !nodes.iter().any(|node| node.slug.is_some())) {
        return Err("文件夹中没有可导入的 .md 文件".into());
    }
    Ok((nodes, outline.attachments))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_folders_merge_parent_notes_without_hiding_real_groups() -> DbResult<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        for path in [
            "主题/空分组",
            "主题/images",
            "主题/attachments",
            "主题.assets/images",
            "主题.assets/attachments",
            "空目录",
            "images",
            "attachments",
            "保留.assets",
        ] {
            fs::create_dir_all(root.join(path))?;
        }
        for path in [
            "主题.MD",
            "主题/子文档.md",
            "空目录.md",
            "images/索引.md",
            "保留.assets/真实笔记.md",
        ] {
            fs::write(root.join(path), "正文")?;
        }
        for path in [
            "主题/images/1.png",
            "主题/attachments/1.txt",
            "主题.assets/images/1.png",
            "主题.assets/attachments/1.txt",
        ] {
            fs::write(root.join(path), "资源")?;
        }
        for corrupt in [false, true] {
            if corrupt {
                fs::write(root.join(OUTLINE), "not a catalog")?;
            }
            let (nodes, attachments) = read(&root)?;
            assert!(attachments.is_empty());
            let parent = nodes.iter().position(|n| n.title == "主题").unwrap();
            assert_eq!(nodes[parent].slug.as_deref(), Some("主题.MD"));
            assert!(nodes
                .iter()
                .any(|n| n.parent == Some(parent) && n.title == "子文档"));
            assert!(nodes
                .iter()
                .any(|n| n.parent == Some(parent) && n.title == "空分组"));
            let mut names: Vec<_> = nodes.iter().map(|n| n.title.as_str()).collect();
            names.sort_unstable();
            let mut expected = [
                "主题",
                "空分组",
                "子文档",
                "空目录",
                "空目录",
                "images",
                "索引",
                "attachments",
                "保留.assets",
                "真实笔记",
            ];
            expected.sort_unstable();
            assert_eq!(names, expected);
        }
        Ok(())
    }

    #[test]
    fn metadata_never_overrides_added_missing_or_edited_notes() -> DbResult<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        fs::create_dir(root.join("目录"))?;
        fs::write(root.join("目录.md"), "独立笔记")?;
        fs::write(root.join("补写.md"), "已编辑")?;
        fs::write(
            root.join(OUTLINE),
            concat!(
                "[\"补写.md\",\"empty\",null]\n",
                "[\"目录\",\"group\",null]\n",
                "[\"已删除.md\",\"note\",null]\n",
                "[\"../外部.md\",\"note\",null]\n",
            ),
        )?;
        let (nodes, _) = read(&root)?;
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].slug.as_deref(), Some("补写.md"));
        assert!(nodes[1].slug.is_none());
        assert_eq!(nodes[2].slug.as_deref(), Some("目录.md"));
        Ok(())
    }
}
