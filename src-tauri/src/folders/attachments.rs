//! Stream into a private file next to the Markdown note. Directory-relative
//! operations keep cancellation and publication anchored even if assets moves.
use super::{is_markdown, open_file, Folders};
use crate::store::DbResult;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub(crate) struct Attachment {
    id: String,
    note: String,
    dir: File,
    file: File,
    temp: CString,
    published: bool,
}

fn directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)
}

fn note_path(state: &Folders, id: &str, note: &str) -> DbResult<PathBuf> {
    if !is_markdown(Path::new(note))
        || note
            .split('/')
            .any(|s| s.is_empty() || s.starts_with('.') || s.contains('\\'))
    {
        return Err("请先打开 Markdown 文件".into());
    }
    let path = state.resolve(id, note)?;
    open_file(&path)?;
    Ok(path)
}

impl Attachment {
    pub(crate) fn new(
        state: &Folders,
        id: &str,
        note: &str,
        name: &str,
        token: &str,
    ) -> DbResult<Self> {
        if name.trim().is_empty()
            || name.starts_with('.')
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
        {
            return Err("附件文件名无效".into());
        }
        let _guard = state.writer.lock().map_err(|_| "无法写入附件")?;
        let path = note_path(state, id, note)?;
        let parent = directory(path.parent().ok_or("笔记路径无效")?)?;
        // SAFETY: the descriptor is open and the fixed leaf has no path components.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), c"assets".as_ptr(), 0o755) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
        }
        let dir = directory(&path.with_file_name("assets"))?;
        let temp = CString::new(format!(
            ".qimo-upload-{:x}",
            Sha256::digest(token.as_bytes())
        ))?;
        let flags =
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: openat creates a new file inside dir. The mode is promoted for varargs.
        let fd =
            unsafe { libc::openat(dir.as_raw_fd(), temp.as_ptr(), flags, 0o600 as libc::c_int) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
            id: id.to_owned(),
            note: note.to_owned(),
            dir,
            // SAFETY: this is the only owner of the descriptor returned above.
            file: unsafe { File::from_raw_fd(fd) },
            temp,
            published: false,
        })
    }

    pub(crate) fn append(&mut self, id: &str, note: &str, bytes: &[u8]) -> DbResult<()> {
        if id != self.id || note != self.note {
            return Err("附件目标笔记已更改".into());
        }
        self.file.write_all(bytes)?;
        Ok(())
    }

    fn owns_temp(&self) -> bool {
        let mut entry = std::mem::MaybeUninit::uninit();
        // SAFETY: fstatat fills the stat buffer on success. Never follow a
        // replacement symlink or delete another file that took this name.
        if unsafe {
            libc::fstatat(
                self.dir.as_raw_fd(),
                self.temp.as_ptr(),
                entry.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return false;
        }
        // SAFETY: fstatat succeeded.
        let entry = unsafe { entry.assume_init() };
        self.file
            .metadata()
            .is_ok_and(|f| f.dev() == entry.st_dev as u64 && f.ino() == entry.st_ino)
    }

    pub(crate) fn finish(mut self, state: &Folders, name: &str) -> DbResult<String> {
        self.file.sync_all()?;
        let _guard = state.writer.lock().map_err(|_| "无法写入附件")?;
        let path = note_path(state, &self.id, &self.note)?.with_file_name("assets");
        let now = directory(&path)?.metadata()?;
        let original = self.dir.metadata()?;
        if now.dev() != original.dev() || now.ino() != original.ino() {
            return Err("附件目录已更改".into());
        }
        if !self.owns_temp() || self.file.metadata()?.nlink() != 1 {
            return Err("附件临时文件已更改".into());
        }

        let fd = self.dir.as_raw_fd();
        let (stem, suffix) = name.rfind('.').map_or((name, ""), |i| name.split_at(i));
        for index in 1..=10_000 {
            let leaf = if index == 1 {
                name.to_owned()
            } else {
                format!("{stem} ({index}){suffix}")
            };
            let dest = CString::new(leaf.as_str())?;
            // SAFETY: both names are single validated leaves under the same open
            // directory. RENAME_EXCL never replaces a file created by a competitor.
            if unsafe {
                libc::renameatx_np(fd, self.temp.as_ptr(), fd, dest.as_ptr(), libc::RENAME_EXCL)
            } == 0
            {
                self.published = true;
                let relative = Path::new(&self.note).with_file_name("assets").join(leaf);
                let path = relative.to_str().ok_or("附件路径无效")?;
                const ESCAPES: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
                    .remove(b'/')
                    .remove(b'-')
                    .remove(b'_')
                    .remove(b'.');
                return Ok(format!(
                    "qimo-file://localhost/{}/{}",
                    self.id,
                    utf8_percent_encode(path, ESCAPES)
                ));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::AlreadyExists
                || !fs::symlink_metadata(path.join(leaf))?.is_file()
            {
                return Err(error.into());
            }
        }
        Err("同名附件过多，请修改文件名".into())
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        if !self.published && self.owns_temp() {
            // SAFETY: never traverse a replacement assets symlink during cleanup.
            unsafe {
                libc::unlinkat(self.dir.as_raw_fd(), self.temp.as_ptr(), 0);
            }
        }
    }
}
