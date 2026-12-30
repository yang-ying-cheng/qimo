use super::*;
use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Tag};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read, path::Component};

#[derive(Default)]
pub(super) struct Media {
    pub files: String,
    images: BTreeSet<String>,
}

fn relative_asset(note: &str, src: &str) -> Option<String> {
    if src.contains(':') {
        return None;
    }
    let decoded = percent_decode_str(src.split(['?', '#']).next()?)
        .decode_utf8()
        .ok()?;
    let mut path = Path::new(note).parent()?.to_owned();
    for part in Path::new(decoded.as_ref()).components() {
        match part {
            Component::Normal(name) if !name.as_encoded_bytes().starts_with(b".") => {
                path.push(name)
            }
            Component::ParentDir if path.pop() => (),
            Component::CurDir => (),
            _ => return None,
        }
    }
    path.to_str().map(str::to_owned)
}

pub(super) fn markdown(note: &str, text: &str) -> Media {
    let mut media = Media::default();
    if !text.contains(['[', '<']) {
        return media;
    }
    for event in crate::markdown::events(text) {
        let src = match event {
            Event::Start(Tag::Image { dest_url, .. }) => dest_url.to_string(),
            Event::InlineHtml(tag) => match crate::markdown::html_image(&tag) {
                Some((src, _)) => src,
                None => continue,
            },
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some(name) = dest_url
                    .split(['?', '#'])
                    .next()
                    .and_then(|src| src.rsplit('/').next())
                    .filter(|name| name.contains('.') && !folders::is_markdown(Path::new(name)))
                {
                    media
                        .files
                        .push_str(&percent_decode_str(name).decode_utf8_lossy());
                    media.files.push('\n');
                }
                continue;
            }
            _ => continue,
        };
        if let Some(path) = relative_asset(note, &src) {
            media.images.insert(path);
        }
    }
    media
}

pub(super) fn lake(conn: &Connection, text: &str) -> DbResult<Media> {
    let mut media = Media::default();
    if !text.contains("qimo") {
        return Ok(media);
    }
    // The same URL can be a raw attribute, an encoded card value or a cover.
    let decoded = percent_decode_str(text).decode_utf8_lossy();
    for part in decoded.split("qimo://localhost/images/").skip(1) {
        if let Ok(id) = part
            .split(|c: char| !c.is_ascii_digit())
            .next()
            .unwrap_or_default()
            .parse::<i64>()
        {
            media.images.insert(id.to_string());
        }
    }
    if decoded.contains("qimo.invalid/attachments/") && conn.table_exists(None, "attachment")? {
        let mut lookup = conn.prepare_cached("SELECT name FROM attachment WHERE sha256=?")?;
        for tag in text.split('<').skip(1) {
            let Some(digest) = crate::backup::attachment_id(tag) else {
                continue;
            };
            if let Some(name) = crate::attachments::tag_name(tag) {
                media.files.push_str(&name);
                media.files.push('\n');
            } else if let Some(name) = lookup
                .query_row([digest], |r| r.get::<_, String>(0))
                .optional()?
            {
                media.files.push_str(&name);
                media.files.push('\n');
            }
        }
    }
    Ok(media)
}

impl Media {
    pub fn save(&self, conn: &Connection, source: &str, path: &str, ocr: bool) -> DbResult<()> {
        conn.prepare_cached("DELETE FROM picture WHERE source=? AND path=?")?
            .execute([source, path])?;
        if ocr {
            let mut insert =
                conn.prepare_cached("INSERT INTO picture(source,path,asset) VALUES(?,?,?)")?;
            for image in &self.images {
                insert.execute([source, path, image])?;
            }
        }
        Ok(())
    }
}

fn hash(path: &Path) -> DbResult<String> {
    let mut file = folders::open_file(path)?;
    if file.metadata()?.len() > crate::images::MAX_SOURCE as u64 {
        return Err("原图过大".into());
    }
    let mut hash = Sha256::new();
    std::io::copy(
        &mut (&mut file).take(crate::images::MAX_SOURCE as u64),
        &mut hash,
    )?;
    Ok(format!("{:X}", hash.finalize()))
}

#[cfg(target_os = "macos")]
fn recognize(app: &AppHandle, file: Option<PathBuf>, asset: &str) -> DbResult<String> {
    use crate::images::{ocr, ImageCache};
    let cache = app.state::<ImageCache>();
    let text = if let Some(path) = file {
        tauri::async_runtime::block_on(ocr::recognize_file(&cache, path))?
    } else {
        tauri::async_runtime::block_on(ocr::recognize(
            &app.state::<Database>(),
            &cache,
            asset.parse()?,
        ))?
    };
    Ok(text)
}

#[cfg(not(target_os = "macos"))]
fn recognize(_: &AppHandle, _: Option<PathBuf>, _: &str) -> DbResult<String> {
    Err("需要 macOS 文本识别".into())
}

fn recognize_one(app: &AppHandle, conn: &Connection, source: &str, asset: &str) -> DbResult<()> {
    let file = (!source.is_empty())
        .then(|| app.state::<Folders>().resolve(source, asset))
        .transpose()?;
    let key = if let Some(path) = file.as_ref() {
        hash(path)?
    } else {
        app.state::<Database>().read_blocking(|db| {
            Ok(
                db.query_row("SELECT hex(sha256) FROM image WHERE id=?", [asset], |r| {
                    r.get::<_, String>(0)
                })?,
            )
        })?
    };
    if !conn
        .prepare_cached("SELECT 1 FROM recognized WHERE digest=?")?
        .exists([&key])?
    {
        let text = recognize(app, file, asset)?;
        conn.execute(
            "INSERT INTO recognized(digest,content) VALUES(?,?)",
            [&key, &text],
        )?;
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    conn.execute(
        "UPDATE picture SET digest=? WHERE source=? AND asset=?",
        params![key, source, asset],
    )?;
    Ok(())
}

pub(super) fn drain(app: &AppHandle, state: &Discovery, conn: &Connection) -> DbResult<()> {
    loop {
        {
            let worker = state.worker.lock().unwrap();
            if !worker.preferences.ocr || worker.preferences.paused || !worker.changes.is_empty() {
                break;
            }
        }
        let Some((source, asset)) = conn
            .prepare_cached(
                "SELECT source,asset FROM picture WHERE digest IS NULL ORDER BY id DESC LIMIT 1",
            )?
            .query_row([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .optional()?
        else {
            break;
        };
        let result = recognize_one(app, conn, &source, &asset);
        if result.is_err() {
            conn.execute(
                "UPDATE picture SET digest='' WHERE source=? AND asset=?",
                [source, asset],
            )?;
        }
        let mut worker = state.worker.lock().unwrap();
        worker.status.pending = worker.status.pending.saturating_sub(1);
        if result.is_ok() {
            worker.status.recognized += 1
        } else {
            worker.status.failed += 1
        }
    }
    Ok(())
}
