use super::{
    catalog::{clean, relative, Catalog, Names, Note},
    output::{stored, Output},
    DbResult, Layout, Progress,
};
use crate::attachments;
use base64::{engine::general_purpose::STANDARD, read::DecoderReader};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tauri::Url;

#[derive(Default)]
pub(super) struct Cache {
    images: HashMap<i64, &'static str>,
    inline: HashSet<[u8; 32]>,
    attachments: HashMap<String, String>,
    legacy_names: attachments::LegacyNames,
    names: Names,
    buffer: Vec<u8>,
}

impl Cache {
    pub fn begin(&mut self, layout: Layout, new_directory: bool, pdf: bool) {
        let reset = layout == Layout::Document || (layout == Layout::Directory && new_directory);
        if reset || pdf {
            self.images.clear();
            self.inline.clear();
        }
        if reset {
            self.attachments.clear();
            self.names = Names::default();
        }
    }
}

pub(super) struct Resources<'a> {
    pub db: &'a Connection,
    pub catalog: &'a Catalog,
    pub note: &'a Note,
    pub layout: Layout,
    pub cache: &'a mut Cache,
    pub output: &'a mut Output,
    pub progress: &'a mut Progress,
    // The native print worker reads only the current note's temporary originals.
    pub pdf_assets: Option<&'a Path>,
}

fn extension(mime: &str) -> DbResult<&'static str> {
    Ok(match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/avif" => "avif",
        "image/heif" => "heif",
        "image/heic" => "heic",
        "image/tiff" => "tiff",
        _ => return Err(format!("图片格式不受支持（{mime}）").into()),
    })
}

impl Resources<'_> {
    pub fn resolve(&mut self, url: &str, _label: Option<&str>) -> DbResult<Option<String>> {
        if url.starts_with("data:image/") {
            return self.inline(url).map(Some);
        }
        let path = url.split(['?', '#']).next().unwrap_or_default();
        if let Some(id) = path.strip_prefix("https://qimo.invalid/documents/") {
            let Some(target) = id.parse().ok().and_then(|id| self.catalog.path(id)) else {
                return Ok(None);
            };
            let mut link = relative(&self.note.path, target);
            if let Some((_, fragment)) = url.split_once('#') {
                link.push('#');
                link.push_str(
                    &percent_encoding::utf8_percent_encode(
                        &percent_encoding::percent_decode_str(fragment).decode_utf8_lossy(),
                        percent_encoding::NON_ALPHANUMERIC,
                    )
                    .to_string(),
                );
            }
            return Ok(Some(link));
        }
        if let Some(id) = path.strip_prefix("https://qimo.invalid/attachments/") {
            return self.attachment(id, url).map(Some);
        }
        if let Some(id) = path.strip_prefix("qimo://localhost/").and_then(|s| {
            s.strip_prefix("images/")
                .or_else(|| s.strip_prefix("originals/"))
                .or_else(|| s.strip_prefix("preview/"))
        }) {
            return self
                .image(id.parse().map_err(|_| "无效的本地图片引用")?)
                .map(Some);
        }
        Ok(None)
    }

    fn location(&self, folder: &str, name: &str) -> String {
        match self.layout {
            Layout::Shared => format!("{folder}/{name}"),
            Layout::Directory => {
                let dir = self.note.path.rsplit_once('/').map_or("", |(dir, _)| dir);
                if dir.is_empty() {
                    format!("{folder}/{name}")
                } else {
                    format!("{dir}/{folder}/{name}")
                }
            }
            Layout::Document => {
                let stem = self.note.path.strip_suffix(".md").unwrap();
                format!("{stem}.assets/{folder}/{name}")
            }
        }
    }

    fn attachment(&mut self, id: &str, url: &str) -> DbResult<String> {
        if let Some(name) = self.cache.attachments.get(url) {
            return Ok(relative(
                &self.note.path,
                &self.location("attachments", name),
            ));
        }
        let (row, original) = attachments::find(self.db, id)?;
        let original = match attachments::reference_name(url) {
            Some(name) => name,
            None => self.cache.legacy_names.resolve(self.db, id, original)?,
        };
        let leaf = original.rsplit(['/', '\\', ':']).next().unwrap_or_default();
        let (base, ext) = match leaf.rsplit_once('.') {
            Some((base, ext)) if !base.is_empty() && !ext.is_empty() && ext.len() <= 32 => {
                (base, format!(".{}", clean(ext, "bin")))
            }
            _ => (leaf, String::new()),
        };
        let name = self.cache.names.unique(&clean(base, "附件"), &ext);
        let path = self.location("attachments", &name);
        // Attachment chunks can span more than 4 GiB. length(BLOB) reads only
        // SQLite record headers, without materializing the contents.
        let large = matches!(self.output, Output::Zip { .. })
            && self.db.prepare_cached(
                "SELECT coalesce(sum(length(data)),0) >= 4294967295 FROM attachment_chunk WHERE attachment_id=?",
            )?.query_row([row], |r| r.get::<_, bool>(0))?;
        self.output
            .file(&path, stored().large_file(large), |file| {
                attachments::copy(self.db, row, id, file)
            })?;
        self.cache.attachments.insert(url.to_owned(), name);
        self.progress.attachments += 1;
        Ok(relative(&self.note.path, &path))
    }

    fn image(&mut self, id: i64) -> DbResult<String> {
        if let Some(ext) = self.cache.images.get(&id) {
            return self.image_link(&format!("{id}.{ext}"));
        }
        let (mime, expected): (String, [u8; 32]) = self
            .db
            .prepare_cached("SELECT mime_type, sha256 FROM image WHERE id=?")?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("无法读取原图 {id}（{e}）"))?;
        let ext = extension(&mime)?;
        let name = format!("{id}.{ext}");
        let source = self.db.blob_open("main", "image", "data", id, true)?;
        self.write_image(&name, source, Some(expected))?;
        self.cache.images.insert(id, ext);
        self.image_link(&name)
    }

    fn inline(&mut self, url: &str) -> DbResult<String> {
        let (mime, data) = url
            .strip_prefix("data:")
            .and_then(|s| s.split_once(";base64,"))
            .ok_or("内嵌图片格式不受支持")?;
        let hash = Sha256::digest(data.as_bytes());
        let name = format!("inline-{hash:x}.{}", extension(mime)?);
        if self.cache.inline.insert(hash.into()) {
            self.write_image(&name, DecoderReader::new(data.as_bytes(), &STANDARD), None)?;
        }
        self.image_link(&name)
    }

    fn image_link(&self, name: &str) -> DbResult<String> {
        if let Some(dir) = self.pdf_assets {
            return Ok(Url::from_file_path(dir.join(name))
                .map_err(|_| "无法定位 PDF 图片")?
                .into());
        }
        Ok(relative(&self.note.path, &self.location("images", name)))
    }

    fn write_image(
        &mut self,
        name: &str,
        mut source: impl Read,
        expected: Option<[u8; 32]>,
    ) -> DbResult<()> {
        let path = self.location("images", name);
        let buffer = &mut self.cache.buffer;
        if buffer.is_empty() {
            buffer.resize(256 * 1024, 0);
        }
        let mut copy = |file: &mut dyn Write| -> DbResult<()> {
            let mut hash = Sha256::new();
            let mut empty = true;
            loop {
                let len = source.read(buffer)?;
                if len == 0 {
                    break;
                }
                empty = false;
                if expected.is_some() {
                    hash.update(&buffer[..len]);
                }
                file.write_all(&buffer[..len])?;
            }
            if empty || expected.is_some_and(|value| value[..] != hash.finalize()[..]) {
                return Err(format!("原图 {name} 内容校验失败").into());
            }
            Ok(())
        };
        if let Some(dir) = self.pdf_assets {
            copy(&mut File::create_new(dir.join(name))?)?;
        } else {
            self.output.file(&path, stored(), copy)?;
        }
        self.progress.images += 1;
        Ok(())
    }
}
