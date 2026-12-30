use super::*;
use std::{
    os::unix::fs::{symlink, PermissionsExt},
    sync::mpsc,
    time::{Duration, Instant},
};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

#[test]
fn catalog_only_retains_authorized_paths_and_removal_keeps_files() -> TestResult {
    let config = tempfile::tempdir()?;
    let source = tempfile::tempdir()?;
    let root = source.path().canonicalize()?;
    let note = root.join("原文.md");
    fs::write(&note, "原文")?;
    let state = Folders::new(config.path());
    let folder = state.catalog(|c| c.add(root.clone()))?;
    let duplicate = state.catalog(|c| c.add(root.clone()))?;
    assert_eq!(folder.id, duplicate.id);
    let paths: Vec<PathBuf> =
        serde_json::from_slice(&fs::read(config.path().join("folders.json"))?)?;
    assert_eq!(paths, [root]);
    let reopened = Folders::new(config.path());
    assert_eq!(reopened.resolve(&folder.id, "原文.md")?, note);
    reopened.catalog(|c| c.remove(&folder.id))?;
    assert!(Folders::new(config.path()).root(&folder.id).is_err());
    assert_eq!(fs::read_to_string(note)?, "原文");
    Ok(())
}

#[test]
fn tree_is_paged_sorted_and_ignores_symlinks_and_non_markdown() -> TestResult {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let mut cache = DirectoryCache::default();
    fs::create_dir_all(dir.join("folder/nested"))?;
    fs::write(dir.join("folder/nested/inside.md"), "")?;
    fs::create_dir(dir.join(".hidden"))?;
    fs::write(dir.join(".hidden.md"), "")?;
    fs::write(dir.join("ignore.txt"), "")?;
    symlink(dir.join("folder"), dir.join("alias"))?;
    symlink(dir.join("ignore.txt"), dir.join("alias.md"))?;
    for i in 0..1005 {
        File::create(dir.join(format!("{i:04}.MD")))?;
    }
    let names = vec!["folder".into(), "0501.MD".into(), "missing.md".into()];
    let page = cache.page(&dir, 0, Some(names))?;
    assert_eq!(page.total, 1006);
    assert_eq!(page.entries.len(), 500);
    assert_eq!(page.entries[0].name, "folder");
    assert_eq!(page.positions.unwrap(), [Some(0), Some(502), None]);
    assert_eq!(cache.page(&dir, 1000, None)?.entries.len(), 6);
    fs::remove_file(dir.join("1004.MD"))?;
    assert_eq!(cache.page(&dir, 1000, None)?.entries.len(), 5);
    assert!(cache.page(&dir, usize::MAX, None)?.entries.is_empty());
    assert_eq!(
        cache.page(&dir.join("folder"), 0, None)?.entries[0].name,
        "nested"
    );
    Ok(())
}

#[test]
fn links_and_escapes_never_expose_a_note_or_an_image() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    let root = dir.join("folder");
    let other = dir.join("other");
    fs::create_dir(&root)?;
    fs::create_dir(&other)?;
    let state = Folders::new(&dir);
    let id = state.catalog(|c| c.add(root.clone()))?.id;
    fs::write(other.join("outside.md"), "never")?;
    let png = b"\x89PNG\r\n\x1a\n";
    fs::write(other.join("outside.png"), png)?;
    fs::write(root.join("a b.png"), png)?;
    fs::write(root.join("text.png"), "no")?;
    symlink(&other, root.join("dir"))?;
    symlink(other.join("outside.md"), root.join("note.md"))?;
    assert!(state.resolve(&id, "/other/outside.md").is_err());
    assert!(state.resolve(&id, "../other/outside.md").is_err());
    assert!(state.resolve(&id, ".hidden/note.md").is_err());
    assert!(markdown::read(&state.resolve(&id, "dir/outside.md")?, None).is_err());
    assert!(markdown::read(&state.resolve(&id, "note.md")?, None).is_err());
    assert!(directory::verify(&root.join("dir")).is_err());
    let fetch = |path: &str| image(&state, &format!("/{id}/{path}"));
    assert!(fetch("%2e%2e/other/outside.png").is_none());
    assert!(fetch("dir/outside.png").is_none());
    assert!(fetch("text.png").is_none());
    assert_eq!(fetch("a%20b.png").unwrap().body(), png);
    Ok(())
}

#[test]
fn save_preserves_utf8_bom_crlf_and_mode_and_detects_external_edits() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let note = tmp.path().canonicalize()?.join("笔记.MD");
    fs::write(&note, "\u{feff}标题\r\n正文\r\n")?;
    fs::set_permissions(&note, fs::Permissions::from_mode(0o640))?;
    let old = markdown::read(&note, None)?;
    assert_eq!(old.text.as_deref(), Some("标题\n正文\n"));
    let revision = markdown::save(&note, "标题\n修改", &old.revision)?;
    assert_eq!(fs::read_to_string(&note)?, "\u{feff}标题\r\n修改");
    assert_eq!(fs::metadata(&note)?.permissions().mode() & 0o777, 0o640);
    assert_eq!(markdown::read(&note, None)?.revision, revision);
    assert!(markdown::read(&note, Some(&revision))?.text.is_none());
    fs::write(&note, "\u{feff}标题\r\n其他")?;
    assert_eq!(
        markdown::read(&note, Some(&revision))?.text.as_deref(),
        Some("标题\n其他")
    );
    assert!(markdown::save(&note, "我的草稿", &revision)
        .unwrap_err()
        .starts_with("CONFLICT:"));
    assert!(markdown::save_copy(&note, "我的草稿").is_err());
    assert_eq!(fs::read_to_string(&note)?, "\u{feff}标题\r\n其他");
    fs::remove_file(&note)?;
    assert!(markdown::save(&note, "我的草稿", &revision)
        .unwrap_err()
        .starts_with("MISSING:"));
    assert!(!note.exists());
    let copy = note.with_file_name("副本.md");
    markdown::save_copy(&copy, "我的草稿")?;
    assert_eq!(fs::read_to_string(copy)?, "我的草稿");
    assert!(markdown::save_copy(&note.with_extension("html"), "").is_err());
    Ok(())
}

#[test]
#[ignore = "requires host access to filesystem events"]
fn watcher_detects_nested_files_atomic_replacement_and_removal() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let dir = root.join("sub");
    fs::create_dir(&dir)?;
    let file = dir.join("note.md");
    let (tx, rx) = mpsc::channel();
    let _watch = watch::subscribe(&root, move |changes| {
        eprintln!("event batch: {changes:?}");
        let _ = tx.send(changes);
    })?;
    let changed = || {
        let deadline = Instant::now() + Duration::from_secs(4);
        while let Ok(paths) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if paths.iter().any(|name| name == "sub/note.md") {
                return true;
            }
        }
        false
    };
    // Give FSEvents a separate batch for the recent creation of the root.
    // Otherwise the file event is correctly folded into a full refresh.
    std::thread::sleep(Duration::from_millis(150));
    fs::write(&file, "one")?;
    assert!(changed(), "create");
    let external = dir.join(".temporary");
    fs::write(&external, "two")?;
    fs::rename(&external, &file)?;
    assert!(changed(), "replace");
    fs::remove_file(file)?;
    assert!(changed(), "remove");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "creates 100,000 temporary Markdown files"]
fn wide_folder_benchmark() -> TestResult {
    fn footprint() -> f64 {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
        // RUSAGE_INFO_V2 selects the matching output layout, read only on success.
        unsafe {
            assert_eq!(
                libc::proc_pid_rusage(
                    std::process::id() as i32,
                    libc::RUSAGE_INFO_V2,
                    usage.as_mut_ptr().cast()
                ),
                0
            );
            usage.assume_init().ri_phys_footprint as f64 / 1048576.
        }
    }

    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let mut cache = DirectoryCache::default();
    for i in 0..100_000 {
        File::create(root.join(format!("笔记-{i:06}.md")))?;
    }
    let before = footprint();
    let start = Instant::now();
    let page = cache.page(&root, 0, None)?;
    let first = start.elapsed();
    assert_eq!(page.total, 100_000);
    assert_eq!(page.entries.len(), 500);
    let mut jumps = Vec::new();
    for i in 0..200 {
        let now = Instant::now();
        let offset = ((i * 137) % 200) * 500;
        let page = cache.page(&root, offset, None)?;
        jumps.push(now.elapsed());
        assert_eq!(page.entries[0].name, format!("笔记-{offset:06}.md"));
    }
    jumps.sort();
    let after = footprint();
    eprintln!("100k/page500 first={first:?}, jump median={:?} p95={:?}, process={before:.1} → {after:.1} MiB (+{:.1} MiB)", jumps[100], jumps[189], after-before);
    tmp.close()?;
    Ok(())
}
