use super::{folders, DbResult, HashMap, Media, Path};
use crate::{
    lakebook::content::encode,
    markdown::{events, html_image},
};
use percent_encoding::percent_decode_str;
use pulldown_cmark::{html, CodeBlockKind, Event, LinkType, Tag, TagEnd};
use serde_json::json;
use std::{
    borrow::Cow,
    collections::HashSet,
    path::{Component, PathBuf},
};
use tauri::Url;

enum Target<'a> {
    Image(Cow<'a, str>),
    Attachment(String, String),
    Document(String),
    Link(String),
}

enum Reference<'a> {
    Image,
    Link { attachments: &'a HashSet<String> },
}

fn relative(root: &Path, note: &str, path: &Path) -> Option<String> {
    let joined = if path.is_absolute() {
        path.strip_prefix(root).ok()?.to_owned()
    } else {
        Path::new(note).parent()?.join(path)
    };
    let mut path = PathBuf::new();
    for item in joined.components() {
        match item {
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            Component::Normal(name) if !name.as_encoded_bytes().starts_with(b".") => {
                path.push(name)
            }
            _ => return None,
        }
    }
    path.file_name()?;
    path.into_os_string().into_string().ok()
}

fn target<'a>(
    root: &Path,
    note: &str,
    src: &'a str,
    reference: Reference<'_>,
) -> Option<Target<'a>> {
    let image = matches!(reference, Reference::Image);
    let src = src.trim();
    if image && src.starts_with("data:image/") {
        return Some(Target::Image(src.into()));
    }
    if !image && src.starts_with('#') {
        return Some(Target::Document(note.to_owned()));
    }
    let url = if src.starts_with("//") {
        Some(Url::parse(&format!("https:{src}")).ok()?)
    } else {
        Url::parse(src).ok()
    };
    let path = if let Some(mut url) = url {
        match url.scheme() {
            "http" | "https"
                if url.username().is_empty()
                    && url.password().is_none()
                    && url.host_str() != Some("qimo.invalid") =>
            {
                return Some(if image {
                    url.set_fragment(None);
                    Target::Image(Cow::Owned(url.into()))
                } else {
                    Target::Link(url.into())
                })
            }
            "mailto" if !image && crate::links::is_mail(&url) => {
                return Some(Target::Link(url.into()))
            }
            "file" => url.to_file_path().ok()?,
            _ => return None,
        }
    } else {
        let path = src.split(['?', '#']).next().filter(|s| !s.is_empty())?;
        PathBuf::from(percent_decode_str(path).decode_utf8().ok()?.as_ref())
    };
    let path = relative(root, note, &path)?;
    let file = Path::new(&path);
    match reference {
        Reference::Image => Some(Target::Image(Cow::Owned(path))),
        Reference::Link { attachments }
            if folders::is_markdown(file) && !attachments.contains(&path) =>
        {
            Some(Target::Document(path))
        }
        Reference::Link { .. } => {
            let name = file.file_name()?.to_str()?.to_owned();
            Some(Target::Attachment(path, name))
        }
    }
}

// Only ask the selected volume about a spelling mismatch. An unconditional
// lowercase index would silently join distinct notes on a case-sensitive disk.
fn resolve_alias(root: &Path, key: &str, documents: &HashSet<&str>) -> Option<String> {
    let path = root.join(key);
    let _file = folders::open_file(&path).ok()?;
    let actual = path.canonicalize().ok()?;
    let slug = actual.strip_prefix(root).ok()?.to_str()?;
    documents.contains(slug).then(|| slug.to_owned())
}

// Only the shared Markdown parser can emit raw HTML. Its allowed tags are
// <br> and <img> with escaped src/alt attributes and no scriptable fields.
pub(super) fn scan(
    root: &Path,
    index: usize,
    note: &str,
    text: &str,
    media: &mut Media,
    (documents, aliases): (&HashSet<&str>, &mut HashMap<String, String>),
    attachments: &HashSet<String>,
) -> DbResult<()> {
    let mut collect = |src: &str, reference: Reference<'_>| -> DbResult<()> {
        let image = matches!(reference, Reference::Image);
        match target(root, note, src, reference) {
            Some(Target::Image(src)) => media.collect_file(root, index, &src, None)?,
            Some(Target::Attachment(path, name)) => {
                media.collect_file(root, index, &path, Some(&name))?
            }
            Some(Target::Document(key))
                if !documents.contains(key.as_str()) && !aliases.contains_key(&key) =>
            {
                if let Some(actual) = resolve_alias(root, &key, documents) {
                    aliases.insert(key, actual);
                } else {
                    media.warn(note, format!("未找到链接指向的文档「{src}」"));
                }
            }
            None if image => media.warn(note, "已跳过文件夹外或地址无效的图片"),
            _ => {}
        }
        Ok(())
    };
    for event in events(text) {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => collect(&dest_url, Reference::Image)?,
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) if link_type != LinkType::Email => {
                collect(&dest_url, Reference::Link { attachments })?
            }
            Event::InlineHtml(raw) => {
                if let Some((url, _)) = html_image(&raw) {
                    collect(&url, Reference::Image)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn image_card<'a>(root: &Path, note: &str, media: &Media, src: &str, alt: &str) -> Event<'a> {
    if let Some(Target::Image(key)) = target(root, note, src, Reference::Image) {
        if let Some(local) = media.local(&key, None).ok().filter(|s| !s.is_empty()) {
            let value = encode(&json!({"src":local, "status":"done", "title":alt}));
            return Event::InlineHtml(
                format!(r#"<card type="inline" name="image" value="{value}"></card>"#).into(),
            );
        }
        if key.starts_with("http://") || key.starts_with("https://") {
            return Event::Text("".into());
        }
    }
    Event::Text(format!("〔图片未导入 {alt}〕").into())
}

fn caption<'a>(parser: &mut impl Iterator<Item = Event<'a>>, end: TagEnd) -> String {
    let mut text = String::new();
    let mut depth = 1;
    for event in parser {
        match event {
            Event::Text(s) | Event::Code(s) => text.push_str(&s),
            Event::Start(tag) if tag.to_end() == end => depth += 1,
            Event::End(kind) if kind == end => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    text
}

// Emit ordinary Lake-compatible HTML with native cards for images and code.
// Links are rebuilt from approved destinations. Markdown source is never HTML.
pub(super) fn body(
    root: &Path,
    note: &str,
    text: &str,
    media: &Media,
    targets: &HashMap<&str, i64>,
    aliases: &HashMap<String, String>,
    attachments: &HashSet<String>,
) -> (String, String) {
    let mut parser = events(text).peekable();
    let mut task_id = 0;
    let mut task_paragraph = false;
    let mut lake = String::with_capacity(text.len());
    let mut plain = String::new();
    let mut linked = false;
    let mut missing = None;
    let rendered = std::iter::from_fn(|| {
        let event = parser.next()?;
        Some(match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                let alt = caption(&mut parser, TagEnd::Image);
                plain.push_str(&alt);
                image_card(root, note, media, &dest_url, &alt)
            }
            Event::InlineHtml(raw) => {
                if let Some((url, alt)) = html_image(&raw) {
                    plain.push_str(&alt);
                    image_card(root, note, media, &url, &alt)
                } else {
                    Event::HardBreak
                }
            }
            event @ Event::Start(Tag::Link {
                link_type: LinkType::Email,
                ..
            }) => {
                linked = true;
                event
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let href = match target(root, note, &dest_url, Reference::Link { attachments }) {
                    Some(Target::Link(href)) => Some(href),
                    Some(Target::Document(key)) => {
                        let path = aliases.get(&key).unwrap_or(&key);
                        let suffix = dest_url.find(['?', '#']).map_or("", |i| &dest_url[i..]);
                        let href = targets
                            .get(path.as_str())
                            .map(|id| format!("https://qimo.invalid/documents/{id}{suffix}"));
                        if href.is_none() {
                            missing = Some(format!("〔文档未导入 {dest_url}〕"));
                        }
                        href
                    }
                    Some(Target::Attachment(path, name)) => {
                        let href = media
                            .local(&path, Some(&name))
                            .ok()
                            .filter(|s| !s.is_empty());
                        if href.is_none() {
                            missing = Some(format!("〔附件未导入 {dest_url}〕"));
                        }
                        href
                    }
                    _ => None,
                };
                linked = href.is_some();
                if let Some(href) = href {
                    Event::Start(Tag::Link {
                        link_type,
                        dest_url: href.into(),
                        title,
                        id,
                    })
                } else {
                    Event::Text("".into())
                }
            }
            Event::End(TagEnd::Link) if !linked => {
                let message = missing.take().unwrap_or_default();
                plain.push_str(&message);
                Event::Text(message.into())
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let mode = match &kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("plain")
                    }
                    _ => "plain",
                };
                let code = caption(&mut parser, TagEnd::CodeBlock);
                plain.push_str(&code);
                let value =
                    encode(&json!({"mode":mode,"code":code.strip_suffix('\n').unwrap_or(&code)}));
                Event::Html(
                    format!(r#"<card type="block" name="codeblock" value="{value}"></card>"#)
                        .into(),
                )
            }
            Event::Rule => {
                Event::Html(r#"<card type="block" name="hr" value="data:%7B%7D"></card>"#.into())
            }
            Event::Start(Tag::Item) => {
                // Loose Markdown lists wrap the first line in a paragraph.
                // Lake expects the checkbox to be the first child of the item.
                let paragraph = matches!(parser.peek(), Some(Event::Start(Tag::Paragraph)));
                if paragraph {
                    parser.next();
                }
                if let Some(&Event::TaskListMarker(done)) = parser.peek() {
                    parser.next();
                    task_id += 1;
                    task_paragraph = paragraph;
                    plain.push_str(if done { "[X] " } else { "[ ] " });
                    Event::Html(format!(
                        r#"<li id="qimo-task-{task_id}" class="lake-list-node lake-list-task"><card type="inline" name="checkbox" value="data:{done}"></card>"#
                    ).into())
                } else if paragraph {
                    Event::Html("<li><p>".into())
                } else {
                    Event::Start(Tag::Item)
                }
            }
            Event::End(TagEnd::Paragraph) if task_paragraph => {
                task_paragraph = false;
                plain.push('\n');
                Event::Html("".into())
            }
            other => {
                match &other {
                    Event::Text(s) | Event::Code(s) => plain.push_str(s),
                    Event::SoftBreak
                    | Event::HardBreak
                    | Event::End(
                        TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::TableCell,
                    ) if !plain.ends_with('\n') => plain.push('\n'),
                    _ => {}
                }
                other
            }
        })
    });
    html::push_html(&mut lake, rendered);
    plain.truncate(plain.trim_end_matches('\n').len());
    (lake, plain)
}
