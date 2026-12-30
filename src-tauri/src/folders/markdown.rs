use super::{io_error, is_markdown, open_file, regular_file, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{self, BufWriter, Read, Seek, Write},
    path::Path,
};
use tempfile::NamedTempFile;

const BOM: &[u8] = b"\xef\xbb\xbf";
const CONFLICT: &str = "CONFLICT: 文件已在其他应用中修改，未覆盖磁盘内容。";

#[derive(Serialize)]
pub struct Document {
    pub(crate) text: Option<String>,
    pub(crate) revision: String,
}

fn check(path: &Path) -> Result<()> {
    if is_markdown(path) {
        Ok(())
    } else {
        Err("请选择扩展名为 .md 的 Markdown 文件".into())
    }
}

pub(crate) fn read(path: &Path, known_revision: Option<&str>) -> Result<Document> {
    check(path)?;
    let mut file = open_file(path).map_err(io_error)?;
    // Our own saves also produce filesystem events. Verify the digest in a
    // fixed buffer without reading the entire text back through the webview.
    if let Some(known) = known_revision {
        let (revision, _, _) = inspect(&file)?;
        if revision == known {
            return Ok(Document {
                text: None,
                revision,
            });
        }
        file.rewind().map_err(io_error)?;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).map_err(|e| match e.kind() {
        io::ErrorKind::InvalidData => "目前仅支持 UTF-8 编码的 Markdown 文件".to_owned(),
        _ => io_error(e),
    })?;
    if text.contains('\0') {
        return Err("不支持二进制文件".into());
    }
    let revision = format!("{:x}", Sha256::digest(text.as_bytes()));
    if text.starts_with('\u{feff}') {
        text.drain(..BOM.len());
    }
    if text.contains('\r') {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }
    Ok(Document {
        text: Some(text),
        revision,
    })
}

// Verify the whole on-disk revision without retaining a second document.
// A textarea normalizes line endings, so reapply the original convention.
fn inspect(mut file: &File) -> Result<(String, bool, bool)> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut bom = None;
    let mut crlf = None;
    let mut prior_cr = false;
    loop {
        let read = file.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            break;
        }
        let bytes = &buffer[..read];
        hash.update(bytes);
        bom.get_or_insert_with(|| bytes.starts_with(BOM));
        if crlf.is_none() {
            if let Some(i) = bytes.iter().position(|&b| b == b'\n') {
                crlf = Some(if i == 0 {
                    prior_cr
                } else {
                    bytes[i - 1] == b'\r'
                });
            }
            prior_cr = bytes.last() == Some(&b'\r');
        }
    }
    Ok((
        format!("{:x}", hash.finalize()),
        bom.unwrap_or(false),
        crlf.unwrap_or(false),
    ))
}

fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (
            before.dev(),
            before.ino(),
            before.ctime(),
            before.ctime_nsec(),
        ) != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
        {
            return false;
        }
    }
    after.is_file()
        && before.len() == after.len()
        && before.modified().ok() == after.modified().ok()
}

fn preserve_metadata(original: &File, target: &File, before: &Metadata) -> io::Result<()> {
    target.set_permissions(before.permissions())?;
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // Include Finder tags and ACLs. Both descriptors are open regular files
        // for the duration of fcopyfile; only metadata is copied.
        let status = unsafe {
            libc::fcopyfile(
                original.as_raw_fd(),
                target.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_XATTR | libc::COPYFILE_ACL,
            )
        };
        if status != 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Unsupported {
                return Err(error);
            }
        }
    }
    Ok(())
}

pub(crate) fn save(path: &Path, text: &str, revision: &str) -> Result<String> {
    check(path)?;
    let original = regular_file(path, true).map_err(io_error)?;
    let before = original.metadata().map_err(io_error)?;
    let (current, bom, crlf) = inspect(&original)?;
    if current != revision {
        return Err(CONFLICT.into());
    }
    let parent = path.parent().ok_or("文件路径无效")?;
    let mut tmp = NamedTempFile::new_in(parent).map_err(io_error)?;
    let mut hash = Sha256::new();
    {
        let mut writer = BufWriter::new(&mut tmp);
        let mut write = |bytes: &[u8]| {
            hash.update(bytes);
            writer.write_all(bytes).map_err(io_error)
        };
        if bom {
            write(BOM)?;
        }
        if crlf {
            for line in text.split_inclusive('\n') {
                if let Some(content) = line.strip_suffix('\n') {
                    write(content.trim_end_matches('\r').as_bytes())?;
                    write(b"\r\n")?;
                } else {
                    write(line.as_bytes())?;
                }
            }
        } else {
            write(text.as_bytes())?;
        }
        writer.flush().map_err(io_error)?;
    }
    preserve_metadata(&original, tmp.as_file(), &before).map_err(io_error)?;
    tmp.as_file().sync_all().map_err(io_error)?;
    // Do not resurrect a removed file or overwrite a concurrent replacement
    // that happened while writing the temporary copy.
    if !unchanged(&before, &fs::symlink_metadata(path).map_err(io_error)?) {
        return Err(CONFLICT.into());
    }
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn save_copy(path: &Path, text: &str) -> Result<()> {
    check(path)?;
    let mut file = NamedTempFile::new_in(path.parent().ok_or("文件路径无效")?).map_err(io_error)?;
    file.write_all(text.as_bytes()).map_err(io_error)?;
    file.as_file().sync_all().map_err(io_error)?;
    file.persist_noclobber(path)
        .map_err(|e| match e.error.kind() {
            io::ErrorKind::AlreadyExists => "文件已存在，请选择新的文件名".to_owned(),
            _ => e.to_string(),
        })?;
    Ok(())
}
