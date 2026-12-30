//! Markdown image inserts stay alongside the source note, never in SQLite.
use super::{directory, io_error, is_markdown, open_file, Folders, Result};
use crate::images::{inspect_asset, MAX_SOURCE};
use percent_encoding::percent_decode_str;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};
use tauri::{
    ipc::{InvokeBody, Request},
    State,
};
use tempfile::NamedTempFile;

#[derive(Serialize)]
pub struct Asset {
    path: String,
    width: u32,
    height: u32,
}

// Never trust an existing filename alone, even if it contains the digest.
fn matches_existing(path: &Path, bytes: &[u8]) -> Result<bool> {
    let mut file = match open_file(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(io_error(e)),
    };
    let conflict = "同名图片内容不一致，已保留原文件";
    if file.metadata().map_err(io_error)?.len() != bytes.len() as u64 {
        return Err(conflict.into());
    }
    let mut buffer = [0; 64 * 1024];
    for part in bytes.chunks(buffer.len()) {
        let chunk = &mut buffer[..part.len()];
        file.read_exact(chunk).map_err(io_error)?;
        if chunk != part {
            return Err(conflict.into());
        }
    }
    Ok(true)
}

fn write(state: &Folders, id: &str, note: &str, bytes: &[u8]) -> Result<Asset> {
    if bytes.is_empty() || bytes.len() > MAX_SOURCE {
        return Err("原图为空或超过 256 MiB".into());
    }
    let note_path = Path::new(note);
    if !is_markdown(note_path) {
        return Err("请先打开 Markdown 文件".into());
    }
    // Open the real note with O_NOFOLLOW_ANY before creating a sibling directory.
    let _note = open_file(&state.resolve(id, note)?).map_err(io_error)?;
    let (mime, width, height) = inspect_asset(bytes)?;
    let ext = match mime.as_str() {
        "image/jpeg" => "jpg",
        _ => mime.strip_prefix("image/").ok_or("无法确定图片类型")?,
    };
    let name = format!("{:x}.{ext}", Sha256::digest(bytes));
    let directory = note_path.with_file_name("assets");
    let path = directory.join(&name);
    let path = path.to_str().ok_or("图片路径无效")?.to_owned();
    let target = state.resolve(id, &path)?;
    let parent = target.parent().ok_or("图片路径无效")?;
    if let Err(err) = fs::create_dir(parent) {
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(io_error(err));
        }
    }
    directory::verify(parent)?;
    if !matches_existing(&target, bytes)? {
        let mut temp = NamedTempFile::new_in(parent).map_err(io_error)?;
        temp.write_all(bytes).map_err(io_error)?;
        temp.as_file().sync_all().map_err(io_error)?;
        directory::verify(parent)?;
        if let Err(err) = temp.persist_noclobber(&target) {
            if err.error.kind() != io::ErrorKind::AlreadyExists
                || !matches_existing(&target, bytes)?
            {
                return Err(io_error(err.error));
            }
        }
    }
    Ok(Asset {
        path,
        width,
        height,
    })
}

#[tauri::command]
pub async fn save_folder_image(state: State<'_, Folders>, request: Request<'_>) -> Result<Asset> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("请传入图片二进制数据".into());
    };
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .ok_or("缺少目标文件路径")
    };
    let id = header("x-qimo-folder")?;
    let note = percent_decode_str(header("x-qimo-note")?)
        .decode_utf8()
        .map_err(|_| "文件路径编码无效")?;
    // Borrow the binary request directly. Serialize with note writes so that
    // the editor never sees an uploaded URL before the file is durable.
    tokio::task::block_in_place(|| {
        let _guard = state.writer.lock().unwrap();
        write(&state, id, &note, bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
    const PNG: &[u8] = include_bytes!("../../../tests/fixtures/note-512.png");

    #[test]
    fn nested_images_are_relative_and_deduplicated_without_overwrite() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let state = Folders::new(&root);
        let id = state.catalog(|catalog| catalog.add(root.clone()))?.id;
        fs::create_dir(root.join("测试 #1"))?;
        let path = "测试 #1/笔记.MD";
        fs::write(root.join(path), "# 你好")?;
        let asset = write(&state, &id, path, PNG)?;
        assert_eq!((asset.width, asset.height), (512, 512));
        assert_eq!(
            asset.path,
            format!("测试 #1/assets/{:x}.png", Sha256::digest(PNG))
        );
        assert_eq!(fs::read(root.join(&asset.path))?, PNG);
        assert_eq!(write(&state, &id, path, PNG)?.path, asset.path);
        assert_eq!(fs::read_dir(root.join("测试 #1/assets"))?.count(), 1);
        fs::write(root.join(&asset.path), "existing")?;
        assert!(write(&state, &id, path, PNG).is_err());
        assert_eq!(fs::read(root.join(&asset.path))?, b"existing");
        assert_eq!(fs::read_to_string(root.join(path))?, "# 你好");
        assert!(!root.join("qimo.db").exists());
        Ok(())
    }

    #[test]
    fn rejects_links_bad_files_and_unauthorized_paths() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let root = dir.join("notes");
        fs::create_dir(&root)?;
        let state = Folders::new(&dir);
        let id = state.catalog(|catalog| catalog.add(root.clone()))?.id;
        fs::write(root.join("note.md"), "")?;
        fs::write(dir.join("outside.md"), "")?;
        symlink(dir.join("outside.md"), root.join("link.md"))?;
        for path in [
            "link.md",
            "../outside.md",
            ".missing.md",
            "missing.md",
            "file.txt",
        ] {
            assert!(write(&state, &id, path, PNG).is_err());
        }
        assert!(write(&state, "unknown", "note.md", PNG).is_err());
        assert!(write(&state, &id, "note.md", b"plain text").is_err());
        assert!(!root.join("assets").exists());
        let outside = dir.join("elsewhere");
        fs::create_dir(&outside)?;
        symlink(&outside, root.join("assets"))?;
        assert!(write(&state, &id, "note.md", PNG).is_err());
        assert_eq!(fs::read_dir(&outside)?.count(), 0);
        Ok(())
    }
}
