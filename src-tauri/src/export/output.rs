use super::{
    catalog::{Kind, OUTLINE},
    DbResult, Format,
};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Seek, Write},
    path::{Path, PathBuf},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

type Writer = ZipWriter<BufWriter<File>>;
type Outline = BufWriter<tempfile::SpooledTempFile>;

pub(super) enum Output {
    Folder {
        root: PathBuf,
        outline: Outline,
    },
    Zip {
        archive: Box<Writer>,
        prefix: String,
        outline: Outline,
    },
}

impl Output {
    pub fn new(path: &Path, name: &str, format: Format) -> DbResult<Self> {
        // Keep small catalogs in RAM and spool long paths / large books to
        // an automatically removed scratch file. No extra copy of the bodies.
        let outline = BufWriter::new(tempfile::spooled_tempfile(1024 * 1024));
        if format != Format::Zip {
            fs::create_dir(path)?;
            return Ok(Self::Folder {
                root: path.into(),
                outline,
            });
        }

        let file = File::create_new(path)?;
        let mut archive = ZipWriter::new(BufWriter::with_capacity(128 * 1024, file));
        let prefix = format!("{name}/");
        archive.add_directory(&prefix, SimpleFileOptions::default())?;
        Ok(Self::Zip {
            archive: Box::new(archive),
            prefix,
            outline,
        })
    }

    pub fn outline(&mut self) -> &mut Outline {
        match self {
            Self::Folder { outline, .. } | Self::Zip { outline, .. } => outline,
        }
    }

    // Attachments with a Markdown extension would otherwise become notes.
    pub fn file(
        &mut self,
        path: &str,
        options: SimpleFileOptions,
        write: impl FnOnce(&mut dyn Write) -> DbResult<()>,
    ) -> DbResult<()> {
        if crate::folders::is_markdown(Path::new(path)) && self.outline().stream_position()? > 0 {
            Kind::Attachment.write(self.outline(), path, None)?;
        }
        self.write(path, options, write)
    }

    fn write(
        &mut self,
        path: &str,
        options: SimpleFileOptions,
        write: impl FnOnce(&mut dyn Write) -> DbResult<()>,
    ) -> DbResult<()> {
        match self {
            Self::Folder { root, .. } => {
                let target = root.join(path);
                let mut file = match File::create_new(&target) {
                    Ok(file) => file,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        fs::create_dir_all(target.parent().ok_or("导出路径无效")?)?;
                        File::create_new(target)?
                    }
                    Err(e) => return Err(e.into()),
                };
                write(&mut file)
            }
            Self::Zip {
                archive, prefix, ..
            } => {
                archive.start_file(format!("{prefix}{path}"), options)?;
                write(archive)
            }
        }
    }

    pub fn markdown(&mut self, path: &str, heading: Option<&str>, body: &str) -> DbResult<()> {
        // Deflating tiny notes costs more than writing them. Only text is compressed.
        let options = if body.len() < 512 {
            stored()
        } else {
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .compression_level(Some(1))
        };
        self.write(path, options, |file| {
            if let Some(heading) = heading {
                file.write_all(heading.as_bytes())?;
            }
            file.write_all(body.as_bytes())?;
            Ok(())
        })
    }

    pub fn finish(mut self) -> DbResult<()> {
        let writer = self.outline();
        if writer.stream_position()? > 0 {
            writer.flush()?;
            let mut outline = std::mem::replace(writer.get_mut(), tempfile::spooled_tempfile(0));
            outline.rewind()?;
            self.write(
                OUTLINE,
                SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Deflated)
                    .compression_level(Some(1)),
                |file| {
                    io::copy(&mut outline, file)?;
                    Ok(())
                },
            )?;
        }
        if let Self::Zip { archive, .. } = self {
            let mut file = archive.finish()?;
            file.flush()?;
            file.get_ref().sync_all()?;
        }
        Ok(())
    }
}

pub(super) fn stored() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
}

// Publish on the destination volume only after the final file has closed.
// RENAME_EXCL also protects an empty folder or symlink created while exporting.
#[cfg(target_os = "macos")]
pub(crate) fn publish_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: Both C strings outlive this call. Neither pointer is retained.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(super) fn publish(from: &Path, parent: &Path, name: &str, format: Format) -> DbResult<PathBuf> {
    let extension = if format == Format::Zip { ".zip" } else { "" };
    let mut stem = name.to_owned();
    for n in 2.. {
        let destination = parent.join(format!("{stem}{extension}"));
        match publish_new(from, &destination) {
            Ok(()) => return Ok(destination),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => stem = format!("{name} ({n})"),
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}
