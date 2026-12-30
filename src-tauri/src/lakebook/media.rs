use super::{
    archive::{Archive, Node},
    transfer::{self, Content},
    Progress, Report,
};
use crate::{attachments, images, store::DbResult};
use base64::engine::general_purpose::STANDARD;
use curl::easy::Easy;
use percent_encoding::percent_decode_str;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};
use tempfile::TempDir;

const WORKERS: usize = 6;
const INDEX_LIMIT: usize = 32_768;

type Key = ([u8; 32], bool);

fn key(src: &str, attachment: bool) -> Key {
    (Sha256::digest(src.as_bytes()).into(), attachment)
}

fn inline(src: &str, path: &Path, image: bool) -> DbResult<Content> {
    let (kind, body) = src.split_once(',').ok_or("内嵌资源损坏")?;
    if !kind.ends_with(";base64") {
        return Err("内嵌资源格式不支持".into());
    }
    let reader = base64::read::DecoderReader::new(body.as_bytes(), &STANDARD);
    transfer::stage(reader, path, image)
}

enum Data {
    Remote(String),
    Staged(Content),
    Existing(Content),
    Missing,
}

struct Asset {
    data: Data,
    source: Option<[u8; 32]>,
    name: Option<String>,
    document: usize,
    local: String,
}

impl Asset {
    fn existing(&self, conn: &Connection, content: Content) -> rusqlite::Result<Option<String>> {
        if self.name.is_some() {
            if !conn.table_exists(None, "attachment")? {
                return Ok(None);
            }
            let digest: sha2::digest::Output<Sha256> = content.digest.into();
            let id = format!("{digest:x}");
            let found = conn.prepare_cached(
                "SELECT 1 FROM attachment a WHERE sha256=? AND
                 (SELECT COALESCE(SUM(length(data)),0) FROM attachment_chunk WHERE attachment_id=a.id)=?",
            )?.exists(params![id,content.size])?;
            return Ok(found.then(|| format!("https://qimo.invalid/attachments/{id}")));
        }
        conn.prepare_cached("SELECT id FROM image WHERE sha256=? AND length(data)=?")?
            .query_row(params![content.digest, content.size], |r| {
                let id: i64 = r.get(0)?;
                Ok(format!("qimo://localhost/images/{id}"))
            })
            .optional()
    }
}

// A folder can contain thousands of stale references. Keep useful diagnostics
// without sending an unbounded error list to the webview.
#[derive(Default)]
struct Warnings {
    items: Vec<String>,
    extra: usize,
}

impl Warnings {
    fn add(&mut self, title: &str, message: impl std::fmt::Display) {
        if self.items.len() < 100 {
            self.items.push(format!("《{title}》{message}"));
        } else {
            self.extra += 1;
        }
    }
}

pub(super) struct Media {
    dir: TempDir,
    index: HashMap<Key, usize>,
    assets: Vec<Asset>,
    warnings: Option<Warnings>,
}

impl Media {
    pub fn new() -> DbResult<Self> {
        Ok(Self {
            dir: tempfile::Builder::new().prefix("qimo-import-").tempdir()?,
            index: HashMap::new(),
            assets: Vec::new(),
            warnings: None,
        })
    }

    pub fn folder() -> DbResult<Self> {
        Ok(Self {
            warnings: Some(Warnings::default()),
            ..Self::new()?
        })
    }

    pub fn warn(&mut self, title: &str, message: impl std::fmt::Display) {
        if let Some(warnings) = &mut self.warnings {
            warnings.add(title, message);
        }
    }

    pub fn take_warnings(&mut self) -> Vec<String> {
        let mut warnings = self.warnings.take().unwrap_or_default();
        if warnings.extra > 0 {
            warnings
                .items
                .push(format!("另有 {} 条提示未列出", warnings.extra));
        }
        warnings.items
    }

    pub fn collect_file(
        &mut self,
        root: &Path,
        document: usize,
        title: &str,
        src: &str,
        name: Option<&str>,
    ) -> DbResult<()> {
        let key = key(src, name.is_some());
        if self.index.contains_key(&key) {
            return Ok(());
        }
        let path = self.dir.path().join(self.assets.len().to_string());
        let data = if src.starts_with("http://") || src.starts_with("https://") {
            Data::Remote(src.to_owned())
        } else if src.starts_with("data:") {
            match inline(src, &path, true) {
                Ok(content) => Data::Staged(content),
                Err(err)
                    if err
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::StorageFull) =>
                {
                    return Err(err)
                }
                Err(_) => {
                    self.warn(title, "内嵌图片损坏，无法导入");
                    Data::Missing
                }
            }
        } else {
            match crate::folders::open_file(&root.join(src)) {
                Ok(file)
                    if name.is_none() && file.metadata()?.len() > images::MAX_SOURCE as u64 =>
                {
                    self.warn(title, format!("图片「{src}」大于 256 MiB，无法导入"));
                    Data::Missing
                }
                Ok(file) => Data::Staged(transfer::stage(file, &path, name.is_none())?),
                Err(_) => {
                    self.warn(title, format!("无法读取文件夹内资源「{src}」"));
                    Data::Missing
                }
            }
        };
        self.index.insert(key, self.assets.len());
        self.assets.push(Asset {
            data,
            source: None,
            name: name.map(str::to_owned),
            document,
            local: String::new(),
        });
        Ok(())
    }

    pub fn collect(
        &mut self,
        archive: &mut Archive,
        document: usize,
        src: &str,
        name: Option<&str>,
        document_hash: impl FnOnce() -> [u8; 32],
    ) -> DbResult<()> {
        let key = key(src, name.is_some());
        if self.index.contains_key(&key) {
            return Ok(());
        }
        let path = self.dir.path().join(self.assets.len().to_string());
        let mut source = None;
        let data = if src.starts_with("https://") {
            // Bind the mapping to an unchanged referring document, URL and media kind.
            source = Some(
                Sha256::new()
                    .chain_update(document_hash())
                    .chain_update(key.0)
                    .chain_update([u8::from(key.1)])
                    .finalize()
                    .into(),
            );
            Data::Remote(transfer::validate(src)?)
        } else if src.starts_with("data:") {
            Data::Staged(inline(src, &path, name.is_none())?)
        } else {
            // Resolve archive members only. A path in a document cannot open a local file.
            let member = percent_decode_str(src.trim_start_matches("./")).decode_utf8()?;
            let entry = archive
                .entries
                .get(member.as_ref())
                .ok_or("导出包内缺少资源文件")?;
            Data::Staged(transfer::stage(
                entry.read(&mut archive.file)?,
                &path,
                name.is_none(),
            )?)
        };
        self.index.insert(key, self.assets.len());
        self.assets.push(Asset {
            data,
            source,
            name: name.map(str::to_owned),
            document,
            local: String::new(),
        });
        Ok(())
    }

    pub fn has_remote(&self) -> bool {
        self.assets
            .iter()
            .any(|a| matches!(a.data, Data::Remote(_)))
    }

    // The index holds only fingerprints and lengths. Never trust IDs across
    // backups: resolve by digest in the current library and again at commit.
    pub fn reuse(&mut self, conn: &Connection, cache: &images::ImageCache) {
        cache.with_import_index(|disk| {
            if !disk.table_exists(None, "import_source")? {
                return Ok(());
            }
            let tx = disk.transaction()?;
            {
                let mut lookup =
                    tx.prepare("SELECT digest,size FROM import_source WHERE source=?")?;
                for asset in &mut self.assets {
                    let Some(source) = asset.source else { continue };
                    let content = lookup
                        .query_row([source], |row| {
                            Ok(Content {
                                digest: row.get(0)?,
                                size: row.get(1)?,
                            })
                        })
                        .optional()?;
                    if let Some(content) = content {
                        if asset.existing(conn, content)?.is_some() {
                            asset.data = Data::Existing(content);
                        }
                    }
                }
            }
            tx.commit()
        });
    }

    pub fn remember(&self, cache: &images::ImageCache) {
        let mut fresh = self
            .assets
            .iter()
            .filter_map(|a| match (&a.source, &a.data) {
                (Some(source), Data::Staged(content)) => Some((source, content)),
                _ => None,
            })
            .take(INDEX_LIMIT)
            .peekable();
        if fresh.peek().is_none() {
            return;
        }
        cache.with_import_index(|disk| {
            let tx = disk.transaction()?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS import_source (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    source BLOB NOT NULL UNIQUE,
                    digest BLOB NOT NULL,
                    size INTEGER NOT NULL
                );",
            )?;
            {
                let mut insert = tx.prepare(
                    "INSERT OR REPLACE INTO import_source(source,digest,size) VALUES(?,?,?)",
                )?;
                for (source, content) in fresh {
                    insert.execute(params![source, content.digest, content.size])?;
                }
            }
            tx.execute(
                "DELETE FROM import_source WHERE id <= (SELECT MAX(id) FROM import_source) - ?",
                [INDEX_LIMIT],
            )?;
            tx.commit()
        });
    }

    pub fn fetch(
        &mut self,
        nodes: &[Node],
        progress: &mut Progress,
        report: Report<'_>,
    ) -> DbResult<()> {
        let total = self.assets.len();
        if total == 0 {
            return Ok(());
        }
        progress.begin("取回原图和附件", total, report);
        let mut pending = Vec::new();
        for (i, asset) in self.assets.iter_mut().enumerate() {
            if matches!(asset.data, Data::Existing(_)) {
                progress.reused += 1;
            }
            match &mut asset.data {
                Data::Missing => progress.advance(&nodes[asset.document].title, report),
                Data::Remote(url) => pending.push((i, std::mem::take(url), asset.name.is_none())),
                Data::Staged(content) | Data::Existing(content) => {
                    progress.resource(
                        content.size,
                        asset.name.is_some(),
                        &nodes[asset.document].title,
                        report,
                    );
                }
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let next = AtomicUsize::new(0);
        let stopped = AtomicBool::new(false);
        let dir = self.dir.path();
        let folder = self.warnings.is_some();
        thread::scope(|scope| -> DbResult<()> {
            let (tx, rx) = mpsc::sync_channel(WORKERS);
            for _ in 0..pending.len().min(WORKERS) {
                let tx = tx.clone();
                let (pending, next, stopped) = (&pending, &next, &stopped);
                scope.spawn(move || {
                    let mut client = Easy::new();
                    while !stopped.load(Ordering::Relaxed) {
                        let Some((i, url, image)) =
                            pending.get(next.fetch_add(1, Ordering::Relaxed))
                        else {
                            break;
                        };
                        let result = transfer::download(
                            &mut client,
                            url,
                            &dir.join(i.to_string()),
                            *image,
                            stopped,
                            folder,
                        )
                        .map_err(|e| e.to_string());
                        let failed = !folder && result.is_err();
                        if tx.send((*i, result)).is_err() || failed {
                            stopped.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                });
            }
            drop(tx);
            for (i, result) in rx {
                let asset = &mut self.assets[i];
                let title = &nodes[asset.document].title;
                let content = match result {
                    Ok(content) => content,
                    Err(err) => {
                        let Some(warnings) = &mut self.warnings else {
                            return Err(
                                format!("《{title}》的第 {} 号资源获取失败。{err}", i + 1).into()
                            );
                        };
                        warnings.add(title, format!("网络图片未能导入，{err}"));
                        asset.data = Data::Missing;
                        progress.advance(title, report);
                        continue;
                    }
                };
                asset.data = Data::Staged(content);
                progress.resource(content.size, asset.name.is_some(), title, report);
            }
            Ok(())
        })
    }

    pub fn store(
        &mut self,
        db: &Connection,
        nodes: &[Node],
        progress: &mut Progress,
        report: Report<'_>,
    ) -> DbResult<()> {
        if self.assets.is_empty() {
            return Ok(());
        }
        progress.begin("校验并写入资源", self.assets.len(), report);
        for (i, asset) in self.assets.iter_mut().enumerate() {
            let title = &nodes[asset.document].title;
            asset.local = match asset.data {
                Data::Remote(_) => return Err("尚未完成资源下载".into()),
                Data::Missing => String::new(),
                Data::Existing(content) => asset
                    .existing(db, content)?
                    .ok_or("本地资料库已变更，请重新导入")?,
                Data::Staged(content) => {
                    let path = self.dir.path().join(i.to_string());
                    let address = if let Some(name) = &asset.name {
                        let id = attachments::store_prehashed(db, name, &path, content.digest)?;
                        format!("https://qimo.invalid/attachments/{id}")
                    } else {
                        match images::import_original(db, &path, content.digest, content.size) {
                            Ok(id) => format!("qimo://localhost/images/{id}"),
                            Err(err)
                                if self.warnings.is_some()
                                    && !err.is::<rusqlite::Error>()
                                    && !err.is::<std::io::Error>() =>
                            {
                                self.warnings
                                    .as_mut()
                                    .unwrap()
                                    .add(title, format!("图片未能导入，{err}"));
                                progress.images -= 1;
                                progress.bytes -= content.size;
                                String::new()
                            }
                            Err(err) => {
                                return Err(format!("《{title}》中的原图校验失败。{err}").into())
                            }
                        }
                    };
                    // A failed transaction is retried from the original archive.
                    // Reclaim staging space as the WAL grows; TempDir covers errors.
                    fs::remove_file(path)?;
                    address
                }
            };
            progress.advance(title, report);
        }
        Ok(())
    }

    pub fn local(&self, src: &str, name: Option<&str>) -> Result<String, String> {
        let id = self
            .index
            .get(&key(src, name.is_some()))
            .ok_or("导入期间资源清单发生变化")?;
        let link = &self.assets[*id].local;
        match name {
            Some(name) if !link.is_empty() => Ok(attachments::named_url(link, name)),
            _ => Ok(link.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_media_survive_restart_but_are_not_reused_after_restore() -> DbResult<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("preview.db");
        let cache = images::ImageCache::open(&path);
        let mut db = Connection::open_in_memory()?;
        crate::store::initialize(&mut db)?;
        let mut media = Media::new()?;
        for (i, name) in [None, Some("sample.txt".to_string())]
            .into_iter()
            .enumerate()
        {
            let path = media.dir.path().join(i.to_string());
            let bytes: &[u8] = if name.is_none() {
                include_bytes!("../../../tests/fixtures/note-512.png")
            } else {
                b"memo"
            };
            let content = transfer::stage(bytes, &path, name.is_none())?;
            media.assets.push(Asset {
                data: Data::Staged(content),
                source: Some([i as u8; 32]),
                name,
                document: 0,
                local: String::new(),
            });
        }
        let nodes = [Node {
            title: "test".into(),
            slug: None,
            parent: None,
        }];
        let tx = db.transaction()?;
        media.store(&tx, &nodes, &mut Progress::default(), &|_| {})?;
        tx.commit()?;
        media.remember(&cache);
        drop(cache);
        assert_eq!(media.dir.path().read_dir()?.count(), 0);
        let cached = images::ImageCache::open(&path);
        for asset in &mut media.assets {
            asset.data = Data::Remote(String::new());
        }
        media.reuse(&db, &cached);
        assert!(!media.has_remote());
        let mut progress = Progress::default();
        media.fetch(&nodes, &mut progress, &|_| {})?;
        assert_eq!(progress.reused, 2);

        db.execute_batch("DELETE FROM image;DELETE FROM attachment;")?;
        assert!(media.store(&db, &nodes, &mut progress, &|_| {}).is_err());
        for asset in &mut media.assets {
            asset.data = Data::Remote(String::new());
        }
        media.reuse(&db, &cached);
        assert!(media
            .assets
            .iter()
            .all(|asset| matches!(asset.data, Data::Remote(_))));
        Ok(())
    }
}
