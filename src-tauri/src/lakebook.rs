//! Yuque exports contain a TAR directory, not a database. Resolve media before
//! acquiring the writer. Publish the usable entries together in one transaction.
mod archive;
mod content;
mod markdown;
mod media;
#[cfg(test)]
mod tests;
mod transfer;
mod worker;
pub(crate) use content::{decode as decode_card, encode as encode_card};
#[cfg(test)]
pub(crate) use markdown::tests::import as import_for_test;
pub(crate) use worker::run_if_requested;

use crate::images::ImageCache;
use crate::store::{insert_book, insert_imported_body, Database, DbResult};
use archive::{Archive, Document, Node};
use media::Media;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};
use tauri::{ipc::Channel, AppHandle, State};
use tauri_plugin_dialog::DialogExt;

type Report<'a> = &'a dyn Fn(&Progress);

#[derive(Deserialize, Serialize, Clone, Default)]
pub struct Progress {
    name: String,
    stage: String,
    current: String,
    done: usize,
    total: usize,
    documents: usize,
    images: usize,
    attachments: usize,
    reused: usize,
    bytes: u64,
}

impl Progress {
    fn begin(&mut self, stage: &str, total: usize, report: Report<'_>) {
        self.stage = stage.to_owned();
        self.current.clear();
        self.done = 0;
        self.total = total;
        report(self);
    }
    fn resource(&mut self, bytes: u64, attachment: bool, title: &str, report: Report<'_>) {
        self.bytes += bytes;
        if attachment {
            self.attachments += 1;
        } else {
            self.images += 1;
        }
        self.advance(title, report);
    }

    fn advance(&mut self, current: &str, report: Report<'_>) {
        self.done += 1;
        self.current.clear();
        self.current.push_str(current);
        report(self);
    }
}

enum SkipReason {
    Failed(String),
    Unsupported(String),
}

type Skipped = BTreeMap<usize, SkipReason>;

#[derive(Deserialize, Serialize)]
struct SkippedEntry {
    title: String,
    reason: String,
    unsupported: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    name: String,
    base_id: Option<i64>,
    focus_id: i64,
    documents: usize,
    groups: usize,
    images: usize,
    attachments: usize,
    reused: usize,
    bytes: u64,
    skipped: Vec<SkippedEntry>,
    missing_images: usize,
    missing_attachments: usize,
    warnings: Vec<String>,
}

struct Plan<B = Archive> {
    book: B,
    media: Media,
    progress: Progress,
    skipped: Skipped,
}

impl Plan {
    fn prepare(path: &Path, report: Report<'_>) -> DbResult<Self> {
        let mut progress = Progress {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        };
        progress.begin("读取知识库目录", 0, report);
        let mut skipped = Skipped::new();
        let mut book = Archive::open(path, &mut skipped)?;
        progress.name = book.name.clone();
        progress.begin("解析文档和资源清单", book.nodes.len(), report);
        let mut media = Media::new()?;
        // Keep the offsets, not the Lake bodies. The second pass resolves new
        // database IDs, including links pointing to a later document.
        for index in 0..book.nodes.len() {
            if book.nodes[index].slug.is_some() && !skipped.contains_key(&index) {
                let failure = match book.document(index) {
                    Ok(Document::Lake(lake, _)) => {
                        match media.scan_document(&mut book, index, &lake) {
                            Ok(()) => None,
                            Err(err) if err.is::<std::io::Error>() => return Err(err),
                            Err(err) => Some(SkipReason::Failed(err.to_string())),
                        }
                    }
                    Ok(Document::Unsupported(reason)) => {
                        Some(SkipReason::Unsupported(reason.into()))
                    }
                    Err(err) => Some(SkipReason::Failed(err.to_string())),
                };
                if let Some(reason) = failure {
                    skipped.insert(index, reason);
                } else {
                    progress.documents += 1;
                }
            }
            progress.advance(&book.nodes[index].title, report);
        }
        Ok(Self {
            book,
            media,
            progress,
            skipped,
        })
    }
}

trait Book {
    fn name(&self) -> &str;
    fn nodes(&self) -> &[Node];
    fn body(
        &self,
        index: usize,
        media: &Media,
        targets: &HashMap<&str, i64>,
    ) -> DbResult<(String, String, Option<String>)>;

    fn unlisted(&self) -> usize {
        0
    }
}

impl Book for Archive {
    fn name(&self) -> &str {
        &self.name
    }

    fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    fn unlisted(&self) -> usize {
        self.unlisted
    }

    fn body(
        &self,
        index: usize,
        media: &Media,
        targets: &HashMap<&str, i64>,
    ) -> DbResult<(String, String, Option<String>)> {
        let (lake, updated) = match self.document(index)? {
            Document::Lake(lake, updated) => (lake, updated),
            Document::Unsupported(reason) => return Err(reason.into()),
        };
        let (lake, text) = content::rewrite(
            &lake,
            |src, name| media.local(src, name),
            |href| {
                let base = self.url.as_ref()?;
                let url = base.join(href).ok()?;
                if url.host_str() != base.host_str() {
                    return None;
                }
                let (prefix, slug) = url.path().rsplit_once('/')?;
                if prefix != base.path().trim_end_matches('/') {
                    return None;
                }
                targets
                    .get(slug)
                    .map(|id| format!("https://qimo.invalid/documents/{id}"))
            },
        )?;
        Ok((lake, text, updated))
    }
}

impl<B: Book> Plan<B> {
    fn run(
        mut self,
        conn: &mut Connection,
        cache: &ImageCache,
        report: Report<'_>,
        ready: impl FnOnce() -> DbResult<()>,
    ) -> DbResult<Imported> {
        if self.media.has_remote() {
            self.progress.begin("核对已导入的资源", 0, report);
            self.media.reuse(conn, cache);
        }
        self.media
            .fetch(self.book.nodes(), &mut self.progress, report)?;
        ready()?;
        let result = self.commit(conn, report)?;
        if result.base_id.is_some() {
            self.media.remember(cache);
        }
        Ok(result)
    }

    fn commit(&mut self, conn: &mut Connection, report: Report<'_>) -> DbResult<Imported> {
        let Self {
            book,
            media,
            progress,
            skipped,
        } = self;
        let nodes = book.nodes();
        let mut result = Imported {
            name: book.name().trim().to_owned(),
            ..Default::default()
        };
        if progress.documents == 0 && !skipped.is_empty() {
            result.record_skips(nodes, skipped);
            return Ok(result);
        }
        let mut tx = conn.transaction()?;
        let mut name = result.name.clone();
        let mut suffix = 1;
        while tx
            .prepare_cached("SELECT 1 FROM knowledge_base WHERE name=?")?
            .exists([&name])?
        {
            suffix += 1;
            name = format!("{}（{suffix}）", book.name().trim());
        }
        let base_id = insert_book(&tx, &name)?;
        media.store(&tx, nodes, progress, report)?;
        // Normally the scan has already found every bad record. If a second
        // read or rewrite fails, rebuild the IDs and forward links without it.
        loop {
            let before = skipped.len();
            let save = tx.savepoint()?;
            let (focus, groups) =
                write_documents(&save, base_id, book, media, skipped, progress, report)?;
            if skipped.len() == before {
                save.commit()?;
                result.focus_id = focus;
                result.groups = groups;
                break;
            }
            if progress.documents == 0 {
                result.record_skips(nodes, skipped);
                return Ok(result);
            }
        }
        progress.begin("提交知识库", 1, report);
        tx.commit()?;
        progress.advance("", report);
        result.base_id = Some(base_id);
        result.name = name;
        result.documents = progress.documents;
        result.images = progress.images;
        result.attachments = progress.attachments;
        result.reused = progress.reused;
        result.bytes = progress.bytes;
        media.finish_report(nodes, &mut result);
        let unlisted = (nodes.len() - book.unlisted()..nodes.len())
            .filter(|index| !skipped.contains_key(index))
            .count();
        if unlisted > 0 {
            result
                .warnings
                .push(format!("有 {unlisted} 篇文档不在原目录中，已加入目录末尾"));
        }
        result.record_skips(nodes, skipped);
        Ok(result)
    }
}

impl Imported {
    fn record_skips(&mut self, nodes: &[Node], skipped: &mut Skipped) {
        self.skipped = std::mem::take(skipped)
            .into_iter()
            .map(|(index, reason)| {
                let node = &nodes[index];
                let title = if node.title.trim().is_empty() {
                    node.slug
                        .clone()
                        .unwrap_or_else(|| format!("目录第 {} 项", index + 1))
                } else {
                    node.title.clone()
                };
                let (reason, unsupported) = match reason {
                    SkipReason::Failed(reason) => (reason, false),
                    SkipReason::Unsupported(reason) => (reason, true),
                };
                SkippedEntry {
                    title,
                    reason,
                    unsupported,
                }
            })
            .collect();
    }
}

fn write_documents(
    tx: &Connection,
    base_id: i64,
    book: &impl Book,
    media: &Media,
    skipped: &mut Skipped,
    progress: &mut Progress,
    report: Report<'_>,
) -> DbResult<(i64, usize)> {
    let nodes = book.nodes();
    progress.begin("写入目录和搜索索引", nodes.len(), report);
    let mut focus = None;
    let mut groups = 0;
    let mut ids = Vec::with_capacity(nodes.len());
    let mut targets = HashMap::new();
    {
        let mut stmt = tx
            .prepare("INSERT INTO document(base_id,parent_id,title,sort_order) VALUES (?,?,?,?)")?;
        for (i, node) in nodes.iter().enumerate() {
            let parent: Option<i64> = node.parent.and_then(|p| ids[p]);
            if skipped.contains_key(&i) {
                // Children of a skipped page retain their closest valid ancestor.
                ids.push(parent);
                continue;
            }
            // A title in a Lakebook or restored catalog may include the file
            // extension. Keep the original slug for links and media lookup.
            let title = node
                .title
                .rsplit_once('.')
                .filter(|(name, ext)| {
                    node.slug.is_some() && !name.trim().is_empty() && ext.eq_ignore_ascii_case("md")
                })
                .map_or(node.title.as_str(), |(name, _)| name.trim_end());
            stmt.execute(params![base_id, parent, title, (i + 1) * 1024])?;
            let id = tx.last_insert_rowid();
            ids.push(Some(id));
            if let Some(slug) = &node.slug {
                targets.insert(slug.as_str(), id);
                focus.get_or_insert(id);
            } else {
                groups += 1;
            }
        }
    }
    for (i, &id) in ids.iter().enumerate() {
        if nodes[i].slug.is_some() && !skipped.contains_key(&i) {
            let id = id.ok_or("无法确定导入文档编号")?;
            let (lake, text, updated) = match book.body(i, media, &targets) {
                Ok(body) => body,
                Err(err) if err.is::<std::io::Error>() => return Err(err),
                Err(err) => {
                    skipped.insert(i, SkipReason::Failed(err.to_string()));
                    progress.documents -= 1;
                    continue;
                }
            };
            insert_imported_body(tx, id, &lake, &text)?;
            if let Some(when) = updated {
                tx.prepare_cached(
                    "UPDATE document SET updated_at=COALESCE(
                            CAST(unixepoch(?, 'subsec')*1000 AS INTEGER),updated_at
                         ) WHERE id=?",
                )?
                .execute(params![when, id])?;
            }
        }
        progress.advance(&nodes[i].title, report);
    }
    Ok((
        focus
            .or_else(|| ids.into_iter().flatten().next())
            .unwrap_or_default(),
        groups,
    ))
}

#[tauri::command]
pub async fn import_lakebook(
    app: AppHandle,
    db: State<'_, Database>,
    on_progress: Channel<Progress>,
) -> Result<Option<Imported>, String> {
    let Some(selected) = app
        .dialog()
        .file()
        .set_title("导入语雀 Lakebook")
        .add_filter("语雀知识库", &["lakebook"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = selected.into_path().map_err(|e| e.to_string())?;
    import(path, db, on_progress, false).await
}

#[tauri::command]
pub async fn import_folder(
    app: AppHandle,
    db: State<'_, Database>,
    id: Option<String>,
    on_progress: Channel<Progress>,
) -> Result<Option<Imported>, String> {
    let path = if let Some(id) = id {
        crate::folders::root(&app, &id)?
    } else {
        let Some(selected) = app
            .dialog()
            .file()
            .set_title("导入文件夹")
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        selected
            .into_path()
            .map_err(|e| e.to_string())?
            .canonicalize()
            .map_err(|e| e.to_string())?
    };
    import(path, db, on_progress, true).await
}

async fn import(
    path: std::path::PathBuf,
    db: State<'_, Database>,
    on_progress: Channel<Progress>,
    folder: bool,
) -> Result<Option<Imported>, String> {
    let db = (*db).clone();
    tauri::async_runtime::spawn_blocking(move || {
        let executable = std::env::current_exe().map_err(|e| e.to_string())?;
        worker::import(&executable, &path, folder, &db, &|progress| {
            let _ = on_progress.send(progress.clone());
        })
        .map(Some)
        .map_err(|err| err.to_string())
    })
    .await
    .map_err(|err| err.to_string())?
}
