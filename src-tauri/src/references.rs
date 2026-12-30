//! Local document links. Only destinations, short labels and source revision
//! metadata are cached, separately from both the library and the user's files.
mod index;
mod links;

use crate::{
    folders::{self, Folders},
    note::NoteRef,
    store::{publication, Database, DbResult},
};
pub(crate) use index::track_moves;
use links::{key, note};
pub(crate) use links::{markdown_destination, rewrite_markdown, WIKI};
pub(crate) use links::{parse, target};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::{collections::HashMap, path::Path};
use tauri::{async_runtime::spawn_blocking, AppHandle, Manager};

fn title(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn body(conn: &Connection, id: i64) -> DbResult<(String, String, String)> {
    if publication::installed(conn)? {
        let row = conn
            .prepare_cached(
                "SELECT t.title,t.content_lake,t.plain_text FROM document_draft t
            JOIN document d ON d.id=t.document_id WHERE d.id=? AND d.deleted_at IS NULL",
            )?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        if let Some(row) = row {
            return Ok(row);
        }
    }
    Ok(conn
        .prepare_cached(
            "SELECT d.title,b.content_lake,b.plain_text FROM document d
            JOIN document_body b ON b.document_id=d.id WHERE d.id=? AND d.deleted_at IS NULL",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
}

fn read(app: &AppHandle, note: &NoteRef) -> DbResult<String> {
    match note {
        NoteRef::Document { id } => app
            .state::<Database>()
            .read_blocking(|c| Ok(body(c, *id)?.1)),
        NoteRef::File { folder_id, path } => {
            let dest = app.state::<Folders>().resolve(folder_id, path)?;
            Ok(folders::markdown::read(&dest, None)?
                .text
                .unwrap_or_default())
        }
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> DbResult<T> + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(move || work().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
pub(crate) struct Reference {
    target: Option<NoteRef>,
    title: String,
    label: String,
    href: String,
    draft: bool,
}

#[derive(Serialize)]
struct Page {
    entries: Vec<Reference>,
    total: usize,
    page: usize,
    pages: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Results {
    incoming: Page,
    outgoing: Page,
    origin: String,
    updated_at: Option<i64>,
    scanning: bool,
    error: Option<String>,
}

#[tauri::command]
pub(crate) async fn get_references(
    app: AppHandle,
    source: NoteRef,
    incoming_page: usize,
    outgoing_page: usize,
) -> Result<Results, String> {
    blocking(move || index::list(&app, &source, incoming_page, outgoing_page)).await
}

#[tauri::command]
pub(crate) async fn reference_changed(
    app: AppHandle,
    source: Option<NoteRef>,
) -> Result<(), String> {
    blocking(move || index::changed(&app, source)).await
}

#[tauri::command]
pub(crate) async fn reference_headings(
    app: AppHandle,
    source: NoteRef,
) -> Result<Vec<String>, String> {
    blocking(move || {
        let text = read(&app, &source)?;
        Ok(parse(&text, matches!(source, NoteRef::File { .. })).1)
    })
    .await
}

#[tauri::command]
pub(crate) async fn reference_preview(
    app: AppHandle,
    source: NoteRef,
    href: String,
) -> Result<Reference, String> {
    blocking(move || index::lookup(&app, &source, href)).await
}

fn repair(text: &str, source: &NoteRef, href: &str, to: &NoteRef) -> DbResult<String> {
    // Reader HTML percent-encodes non-ASCII URLs. Match the destination and
    // fragment separately, so a literal %23 in a filename stays unambiguous.
    fn same_url(a: &str, b: &str) -> bool {
        use percent_encoding::percent_decode_str;
        let (ap, ah) = a.split_once('#').unwrap_or((a, ""));
        let (bp, bh) = b.split_once('#').unwrap_or((b, ""));
        percent_decode_str(ap).eq(percent_decode_str(bp))
            && percent_decode_str(ah).eq(percent_decode_str(bh))
    }
    let mut edits = Vec::new();
    for link in parse(text, matches!(source, NoteRef::File { .. })).0 {
        if link.image || !same_url(&link.href, href) {
            continue;
        }
        let mut dest = links::destination(source, to);
        if let Some((_, heading)) = link.href.split_once('#') {
            dest.push('#');
            dest.push_str(heading);
        }
        if link.href.starts_with(WIKI)
            && link
                .range
                .as_ref()
                .is_some_and(|r| text[r.end..].starts_with("]]"))
        {
            dest.push('|');
            dest.push_str(&link.label);
        }
        edits.push(link.replacement(dest).ok_or("请在源码中修改该链接")?);
    }
    if edits.is_empty() {
        return Err("链接已更改，请刷新后再试".into());
    }
    Ok(links::apply(text, edits)?)
}

#[tauri::command]
pub(crate) async fn repair_reference(
    app: AppHandle,
    source: NoteRef,
    href: String,
    to: NoteRef,
) -> Result<(), String> {
    blocking(move || {
        match &source {
            NoteRef::Document { id } => app.state::<Database>().write_blocking(|c| {
                let (title, lake, plain) = body(c, *id)?;
                let edited = repair(&lake, &source, &href, &to)?;
                publication::save_draft(c, *id, &title, &edited, &plain)?;
                Ok(())
            })?,
            NoteRef::File { folder_id, path } => {
                let folders = app.state::<Folders>();
                let _lock = folders.writer.lock().map_err(|_| "文件夹忙，请稍后重试")?;
                let file = folders.resolve(folder_id, path)?;
                let doc = folders::markdown::read(&file, None)?;
                let edited = repair(doc.text.as_deref().unwrap_or_default(), &source, &href, &to)?;
                folders::markdown::save(&file, &edited, &doc.revision)?;
            }
        }
        index::changed(&app, Some(source))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> NoteRef {
        NoteRef::File {
            folder_id: "dir".into(),
            path: path.into(),
        }
    }

    #[test]
    fn roundtrip_four_source_and_target_pairs() {
        let doc = NoteRef::Document { id: 1 };
        let other = NoteRef::Document { id: 42 };
        for source in [&doc, &file("a/b.md")] {
            for to in [&other, &file("x/一 二#(3).md")] {
                let href = links::destination(source, to);
                assert_eq!(target(source, &href, false), Some(to.clone()));
                assert_eq!(note(&key(to)), Some(to.clone()));
            }
        }
        for url in [
            "../../../a.md",
            "/%2e%2e/a.md",
            "file:///a.md",
            "https://example.com/a.md",
            "qimo://files/x/../a.md",
        ] {
            assert!(target(&file("a/b.md"), url, false).is_none())
        }
    }

    #[test]
    fn markdown_rename_updates_relative_links_only() {
        let md = "# Heading\n\n[别名](../b.md#anchor \"Title\") [[../b#章节|别名]] ![asset](img/x.png)\n\n<img alt=\"img\" src=\"img/y.png\">\n\n`[code](../b.md)`\n\n[引用][ref]\n\n[ref]: ../b.md\n";
        let moves = HashMap::from([("b.md".into(), "new/b.md".into())]);
        let next = rewrite_markdown(md, "dir", "old/a.md", "new/a.md", &moves).unwrap();
        assert_eq!(next,"# Heading\n\n[别名](b.md#anchor \"Title\") [[b#章节|别名]] ![asset](../old/img/x.png)\n\n<img alt=\"img\" src=\"../old/img/y.png\">\n\n`[code](../b.md)`\n\n[引用][ref]\n\n[ref]: b.md\n");
        let links = parse(&next, true).0;
        assert_eq!(links.len(), 5);
        assert_eq!(links[1].label, "别名");
    }

    #[test]
    fn repair_preserves_labels_headers_and_other_links() {
        let md = "[[old#Anchor|保留]] [文字](old.md) `[[old#Anchor|保留]]`";
        let edited = repair(md, &file("a.md"), "qimo://wiki/old#Anchor", &file("new.md")).unwrap();
        assert_eq!(
            edited,
            "[[new.md#Anchor|保留]] [文字](old.md) `[[old#Anchor|保留]]`"
        );
        let encoded = repair(
            "[[旧]]",
            &file("a.md"),
            "qimo://wiki/%E6%97%A7",
            &file("new.md"),
        )
        .unwrap();
        assert_eq!(encoded, "[[new.md|旧]]");
        let url = "https://qimo.invalid/documents/1";
        let lake =
            format!(r#"<!doctype lake><h2>章节</h2><p><a href="{url}"><span>文字</span></a></p>"#);
        let (links, titles) = parse(&lake, false);
        assert_eq!(titles, ["章节"]);
        assert_eq!(links[0].label, "文字");
        let edited = repair(&lake, &NoteRef::Document { id: 3 }, url, &file("a.md")).unwrap();
        assert_eq!(
            edited,
            lake.replace(url, "https://qimo.invalid/files/dir/a.md")
        );
    }
}
