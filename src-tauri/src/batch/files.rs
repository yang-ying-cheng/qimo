use super::{check_cancel, text::Matcher, Action, Change, DbResult, NoteRef, Work};
use crate::{
    discovery::walk,
    export::output::publish_new,
    folders::{directory::verify, is_markdown, markdown, open_file, Folders},
    references::{self, rewrite_markdown},
};
use sha2::Digest;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager};

fn reference(folder: &str, path: &str) -> NoteRef {
    NoteRef::File {
        folder_id: folder.into(),
        path: path.into(),
    }
}

fn validate_name(name: &str) -> DbResult<()> {
    if name.trim().is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\', ':', '\0', '\r', '\n'])
    {
        return Err("名称不能为空、以点开头或包含路径分隔符".into());
    }
    Ok(())
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else {
        format!("{parent}/{name}")
    }
}

fn title(relative: &str) -> String {
    Path::new(relative)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn directory(folders: &Folders, folder: &str, relative: &str) -> DbResult<PathBuf> {
    let path = folders.resolve(folder, relative)?;
    verify(&path)?;
    if !path.is_dir() {
        return Err("目标目录不存在".into());
    }
    Ok(path)
}

fn create(folders: &Folders, id: &str, work: &mut Work) -> DbResult<()> {
    let opts = &work.req.options;
    let parent = directory(folders, id, &opts.directory)?;
    let mut name = opts.name.trim().to_owned();
    validate_name(&name)?;
    let file = work.req.action == Action::NewFile;
    if file && !is_markdown(Path::new(&name)) {
        name.push_str(".md");
    }
    let target = parent.join(&name);
    if file {
        markdown::save_copy(&target, "")?;
    } else {
        fs::create_dir(target)?;
    }
    let path = join(&opts.directory, &name);
    work.output.changes.push(Change {
        from: None,
        to: Some(reference(id, &path)),
        title: Some(if file { title(&name) } else { name }),
    });
    work.output.changed = 1;
    work.output.total = 1;
    Ok(())
}

fn checked_walk(root: &Path, mut visit: impl FnMut(&str)) -> DbResult<()> {
    walk(root, |path, _| {
        check_cancel().map_err(|e| e.to_string())?;
        visit(path);
        Ok(())
    })?;
    Ok(())
}

fn selection(folders: &Folders, root: &Path, id: &str, work: &Work) -> DbResult<Vec<String>> {
    let mut selected = HashSet::new();
    for item in &work.req.notes {
        let NoteRef::File { folder_id, path } = item else {
            return Err("请单独选择本地文件".into());
        };
        if folder_id != id || path.is_empty() || path.contains("//") || path.ends_with('/') {
            return Err("请选择同一个文件夹内的文件".into());
        }
        let full = folders.resolve(id, path)?;
        if !work.req.options.subtree && !is_markdown(&full) {
            return Err("请选择 Markdown 文件".into());
        }
        selected.insert(path.clone());
    }
    if work.req.options.subtree
        && (work.req.all
            || selected.len() != 1
            || !matches!(
                work.req.action,
                Action::Move | Action::Rename | Action::Delete
            ))
    {
        return Err("请一次选择一个子文件夹".into());
    }
    let mut paths = if work.req.all {
        let mut paths = Vec::new();
        checked_walk(root, |path| {
            if !selected.contains(path) {
                paths.push(path.to_owned())
            }
        })?;
        paths
    } else {
        selected.into_iter().collect()
    };
    if paths.is_empty() {
        return Err("未选择 Markdown 文件".into());
    }
    paths.sort_unstable();
    Ok(paths)
}

fn destination(work: &Work, matcher: &Matcher, index: usize, original: &str) -> DbResult<String> {
    let opts = &work.req.options;
    let path = Path::new(original);
    let parent = path.parent().and_then(Path::to_str).unwrap_or("");
    let name = path
        .file_name()
        .and_then(|p| p.to_str())
        .ok_or("无效的文件名")?;
    let extension = path.extension().and_then(|p| p.to_str()).unwrap_or("md");
    Ok(match work.req.action {
        Action::Rename => {
            let stem = if opts.subtree {
                name.to_owned()
            } else {
                title(original)
            };
            let mut name = matcher.rename(&work.req, index, &stem)?;
            validate_name(&name)?;
            if !opts.subtree && (opts.name.is_empty() || !is_markdown(Path::new(&name))) {
                name.push('.');
                name.push_str(extension);
            }
            join(parent, &name)
        }
        Action::Move | Action::Copy => {
            if work.req.action == Action::Copy && parent == opts.directory {
                join(parent, &format!("{}（副本）.{extension}", title(original)))
            } else {
                join(&opts.directory, name)
            }
        }
        _ => original.to_owned(),
    })
}

struct Edit {
    path: String,
    original: String,
    revision: String,
}

#[derive(Default)]
struct Plan {
    // Rename each selected root once. Descendant paths are only needed for links and tabs.
    roots: Vec<(String, String)>,
    files: Vec<(String, String)>,
    edits: Vec<Edit>,
    moves: HashMap<String, String>,
}

fn plan(
    folders: &Folders,
    root: &Path,
    id: &str,
    matcher: &Matcher,
    work: &mut Work,
) -> DbResult<Plan> {
    let paths = selection(folders, root, id, work)?;
    let subtree = work.req.options.subtree;
    let action = work.req.action;
    if matches!(action, Action::Move | Action::Copy) {
        directory(folders, id, &work.req.options.directory)?;
    }
    let mut plan = Plan::default();
    let mut names = HashSet::new();
    work.output.total = paths.len();
    for (index, path) in paths.into_iter().enumerate() {
        work.progress(index, &path)?;
        let target = destination(work, matcher, index, &path)?;
        if matches!(action, Action::Move | Action::Rename) && path == target {
            continue;
        }
        let absolute = root.join(&path);
        let meta = if subtree {
            directory(folders, id, &path)?.metadata()?
        } else {
            open_file(&absolute)
                .map_err(|e| format!("{path}：{e}"))?
                .metadata()?
        };
        work.digest.update(path.as_bytes());
        work.digest.update(meta.len().to_le_bytes());
        work.digest
            .update(format!("{:?}", meta.modified()?).as_bytes());
        if target != path {
            let next = folders.resolve(id, &target)?;
            if subtree && next.starts_with(&absolute) {
                return Err("不能将文件夹移到自身内部".into());
            }
            if !names.insert(target.to_lowercase()) || next.try_exists()? {
                return Err(format!("文件已存在或重名：{target}").into());
            }
            plan.moves.insert(path.clone(), target.clone());
        }
        if action == Action::Export {
            // Stream titles and keep identities only for the worker. No journal is needed.
            work.record(|| path.clone());
            if work.apply {
                work.output.exports.push(reference(id, &path));
            }
            continue;
        }
        if subtree {
            checked_walk(&absolute, |child| {
                let source = join(&path, child);
                let dest = join(&target, child);
                if source != dest {
                    plan.moves.insert(source.clone(), dest.clone());
                }
                plan.files.push((source, dest));
            })?;
            work.output.warning = Some(format!(
                "将处理整个文件夹，包含 {} 篇 Markdown 及其他所有文件。",
                plan.files.len()
            ));
        } else {
            plan.files.push((path.clone(), target.clone()));
        }
        if !matches!(action, Action::Check | Action::Replace) {
            work.record(|| {
                if path == target {
                    path.clone()
                } else {
                    format!("{path} → {target}")
                }
            });
            plan.roots.push((path, target));
        }
    }
    Ok(plan)
}

fn check_links(
    app: &AppHandle,
    folders: &Folders,
    id: &str,
    path: &str,
    text: &str,
    work: &mut Work,
) -> DbResult<()> {
    let source = reference(id, path);
    for link in references::parse(text, true).0 {
        let resource = link.image || link.href.split('/').any(|part| part == "assets");
        let Some(note) = references::target(&source, &link.href, resource) else {
            continue;
        };
        let valid = match note {
            NoteRef::File { folder_id, path } => folders
                .resolve(&folder_id, &path)
                .ok()
                .is_some_and(|p| open_file(&p).is_ok()),
            NoteRef::Document { id } => {
                app.state::<crate::store::Database>().read_blocking(|db| {
                    Ok(db
                        .prepare_cached("SELECT 1 FROM document WHERE id=? AND deleted_at IS NULL")?
                        .exists([id])?)
                })?
            }
        };
        if !valid {
            work.record(|| format!("{path} · {}", link.href));
        }
    }
    Ok(())
}

fn inspect(
    app: &AppHandle,
    folders: &Folders,
    root: &Path,
    id: &str,
    plan: &mut Plan,
    matcher: &Matcher,
    work: &mut Work,
) -> DbResult<()> {
    let action = work.req.action;
    if matches!(action, Action::Delete | Action::Export) {
        return Ok(());
    }
    let mut others = Vec::new();
    if matches!(action, Action::Move | Action::Rename)
        && work.req.options.incoming
        && !plan.moves.is_empty()
    {
        checked_walk(root, |path| {
            if !plan.moves.contains_key(path) {
                others.push(path.to_owned())
            }
        })?;
    }
    work.output.total = plan.files.len() + others.len();
    let mut incoming = 0;
    for (i, (from, to)) in plan
        .files
        .iter()
        .map(|(a, b)| (a, b))
        .chain(others.iter().map(|path| (path, path)))
        .enumerate()
    {
        work.progress(i, from)?;
        let data = markdown::read(&root.join(from), None).map_err(|e| format!("{from}：{e}"))?;
        let source = data.text.unwrap_or_default();
        let next = match action {
            Action::Check => {
                check_links(app, folders, id, from, &source, work)?;
                continue;
            }
            Action::Replace => matcher.markdown(&source),
            _ => rewrite_markdown(&source, id, from, to, &plan.moves)?,
        };
        if next == source {
            continue;
        }
        if action == Action::Replace {
            work.record(|| super::text::preview(from, from, &source, &next));
        } else if from == to {
            incoming += 1;
        }
        work.digest.update(from.as_bytes());
        work.digest.update(data.revision.as_bytes());
        plan.edits.push(Edit {
            path: to.clone(),
            original: from.clone(),
            revision: data.revision,
        });
    }
    if incoming > 0 {
        work.output.warning = Some(format!(
            "{}另会同步更新 {incoming} 篇文档中的引用。",
            work.output.warning.as_deref().unwrap_or_default()
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn trash(path: &Path) -> DbResult<PathBuf> {
    use objc2_foundation::{NSFileManager, NSURL};
    let url = NSURL::from_file_path(path).ok_or("无效路径")?;
    let mut result = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut result))
        .map_err(|e| e.to_string())?;
    result
        .and_then(|url| url.to_file_path())
        .ok_or_else(|| "已移至废纸篓，但无法取得还原地址".into())
}

enum Undo {
    Restore(PathBuf, PathBuf),
    Remove(PathBuf, String),
    Content(PathBuf, PathBuf, String),
}

fn revision(path: &Path) -> DbResult<String> {
    let mut file = open_file(path)?;
    let mut digest = sha2::Sha256::new();
    io::copy(&mut file, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

impl Undo {
    fn run(self) -> DbResult<()> {
        match self {
            Self::Restore(current, previous) => publish_new(&current, &previous)?,
            Self::Remove(path, known) => {
                if revision(&path)? != known {
                    return Err("新文件已被修改".into());
                }
                fs::remove_file(path)?;
            }
            Self::Content(path, backup, known) => {
                let text = markdown::read(&backup, None)?.text.ok_or("备份文件无效")?;
                markdown::save(&path, &text, &known)?;
            }
        }
        Ok(())
    }
}

fn apply(root: &Path, id: &str, plan: &Plan, matcher: &Matcher, work: &mut Work) -> DbResult<()> {
    let action = work.req.action;
    let mut undo = Vec::new();
    // Store old contents on disk one file at a time. The UI only retains metadata.
    let journal = tempfile::Builder::new()
        .prefix(".qimo-batch-")
        .tempdir_in(root)?;
    let mut execute = || -> DbResult<()> {
        work.output.total = plan.roots.len() + plan.edits.len();
        for (index, (from, to)) in plan.roots.iter().enumerate() {
            work.progress(index, from)?;
            let old = root.join(from);
            let new = root.join(to);
            verify(&old)?;
            verify(new.parent().ok_or("目录不可用")?)?;
            match action {
                Action::Move | Action::Rename => {
                    publish_new(&old, &new)?;
                    undo.push(Undo::Restore(new, old));
                }
                Action::Copy => {
                    let mut source = open_file(&old)?;
                    let mut file =
                        tempfile::NamedTempFile::new_in(new.parent().ok_or("目录不可用")?)?;
                    io::copy(&mut source, &mut file)?;
                    file.as_file().sync_all()?;
                    let hash = revision(file.path())?;
                    file.persist_noclobber(&new)?;
                    undo.push(Undo::Remove(new, hash));
                }
                Action::Delete => {
                    let trashed = trash(&old)?;
                    undo.push(Undo::Restore(trashed, old));
                }
                _ => {}
            }
        }
        for (index, edit) in plan.edits.iter().enumerate() {
            work.progress(plan.roots.len() + index, &edit.path)?;
            let path = root.join(&edit.path);
            let data = markdown::read(&path, None)?;
            if data.revision != edit.revision {
                return Err(format!("{} 已在外部修改", edit.path).into());
            }
            let original = data.text.unwrap_or_default();
            let next = if action == Action::Replace {
                matcher.markdown(&original)
            } else {
                rewrite_markdown(&original, id, &edit.original, &edit.path, &plan.moves)?
            };
            let backup = journal.path().join(format!("{index}.md"));
            let mut file = File::create_new(&backup)?;
            io::copy(&mut open_file(&path)?, &mut file)?;
            let written = markdown::save(&path, &next, &data.revision)?;
            undo.push(Undo::Content(path, backup, written));
        }
        check_cancel()
    };
    if let Err(err) = execute() {
        let mut issues = Vec::new();
        for operation in undo.into_iter().rev() {
            if let Err(issue) = operation.run() {
                issues.push(issue.to_string());
            }
        }
        if !issues.is_empty() {
            return Err(format!(
                "{err}。部分文件无法自动还原：{}。备份位于 {}",
                issues.join("，"),
                journal.keep().display()
            )
            .into());
        }
        return Err(err);
    }
    Ok(())
}

pub(super) fn process(app: &AppHandle, work: &mut Work, token: Option<&str>) -> DbResult<()> {
    let folders = app.state::<Folders>();
    let id = work.req.folder_id.clone().ok_or("请选择本地文件夹")?;
    let root = folders.root(&id)?;
    verify(&root)?;
    let action = work.req.action;
    let _guard = if work.apply {
        Some(folders.writer.lock().map_err(|_| "当前文件夹正在保存")?)
    } else {
        None
    };
    if matches!(action, Action::NewFile | Action::NewFolder) {
        return create(&folders, &id, work);
    }
    let matcher = Matcher::new(&work.req)?;
    let mut plan = plan(&folders, &root, &id, &matcher, work)?;
    inspect(app, &folders, &root, &id, &mut plan, &matcher, work)?;
    work.verify(token)?;
    if !work.apply || matches!(action, Action::Check | Action::Export) {
        return Ok(());
    }
    apply(&root, &id, &plan, &matcher, work)?;
    drop(_guard);
    if matches!(action, Action::Move | Action::Rename) && !plan.moves.is_empty() {
        if let Err(e) = references::track_moves(app, &id, &plan.moves) {
            work.output.warning = Some(format!("文件已移动，更新链接索引失败：{e}"));
        }
    }
    if action != Action::Replace {
        for (from, to) in plan.files {
            work.output.changes.push(Change {
                from: (action != Action::Copy).then(|| reference(&id, &from)),
                to: (action != Action::Delete).then(|| reference(&id, &to)),
                title: Some(title(&to)),
            });
        }
    }
    for edit in plan.edits {
        if edit.original != edit.path {
            continue;
        }
        let note = reference(&id, &edit.path);
        work.output.changes.push(Change {
            from: Some(note.clone()),
            to: Some(note),
            title: Some(title(&edit.path)),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::tests::work;
    use serde_json::json;

    #[test]
    fn batch_failed_second_move_restores_first_and_preserves_existing_target() -> DbResult<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        fs::write(root.join("a.md"), "first")?;
        fs::write(root.join("b.md"), "second")?;
        fs::write(root.join("conflict.md"), "external")?;
        let mut work = work(
            json!({"action":"move","folderId":"fixture","all":true,"notes":[],"options":{}}),
            true,
        );
        let matcher = Matcher::new(&work.req)?;
        let plan = Plan {
            roots: vec![
                ("a.md".into(), "moved.md".into()),
                ("b.md".into(), "conflict.md".into()),
            ],
            ..Default::default()
        };
        assert!(apply(&root, "fixture", &plan, &matcher, &mut work).is_err());
        assert_eq!(fs::read_to_string(root.join("a.md"))?, "first");
        assert_eq!(fs::read_to_string(root.join("conflict.md"))?, "external");
        assert!(!root.join("moved.md").exists());
        assert_eq!(root.read_dir()?.count(), 3);
        Ok(())
    }

    #[test]
    fn batch_failed_replacement_preserves_bom_crlf_and_concurrent_edit() -> DbResult<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let original = "\u{feff}原文\r\n![原文](原文.png)\r\n";
        fs::write(root.join("a.md"), original)?;
        fs::write(root.join("b.md"), original)?;
        let mut work = work(
            json!({"action":"replace","folderId":"fixture","all":true,"notes":[],"options":{"find":"原文","replacement":"改过"}}),
            true,
        );
        let matcher = Matcher::new(&work.req)?;
        let mut plan = Plan::default();
        for path in ["a.md", "b.md"] {
            plan.edits.push(Edit {
                original: path.into(),
                path: path.into(),
                revision: revision(&root.join(path))?,
            });
        }
        fs::write(root.join("b.md"), "外部变更")?;
        assert!(apply(&root, "fixture", &plan, &matcher, &mut work).is_err());
        assert_eq!(fs::read_to_string(root.join("a.md"))?, original);
        assert_eq!(fs::read_to_string(root.join("b.md"))?, "外部变更");
        plan.edits.pop();
        apply(&root, "fixture", &plan, &matcher, &mut work)?;
        assert_eq!(
            fs::read_to_string(root.join("a.md"))?,
            original.replacen("原文", "改过", 1)
        );
        Ok(())
    }

    #[test]
    fn batch_folder_rejects_escapes_and_collisions_before_writing() -> DbResult<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let config = tempfile::tempdir()?;
        fs::write(
            config.path().join("folders.json"),
            serde_json::to_string(&[&root])?,
        )?;
        let folders = Folders::new(config.path());
        let id = format!(
            "{:x}",
            sha2::Sha256::digest(root.as_os_str().as_encoded_bytes())
        );
        fs::write(root.join("a.md"), "first")?;
        fs::write(root.join("b.md"), "second")?;
        for name in ["b", "../outside", "/tmp/a", "..", ".hidden"] {
            let mut work = work(
                json!({"action":"rename","folderId":id,"all":false,"notes":[{"folderId":id,"path":"a.md"}],"options":{"name":name}}),
                false,
            );
            let matcher = Matcher::new(&work.req)?;
            assert!(plan(&folders, &root, &id, &matcher, &mut work).is_err());
        }
        assert_eq!(root.read_dir()?.count(), 2);
        Ok(())
    }
}
