//! One destination parser for indexing, link repair and filesystem moves.
//! Byte ranges always refer to the original source, never to rendered HTML.
use crate::note::NoteRef;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use quick_xml::{
    escape::{escape, unescape},
    events::Event as Xml,
    Reader,
};
use std::{
    collections::HashMap,
    ops::Range,
    path::{Component, Path, PathBuf},
};

const SAFE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');
const LOCAL: &str = "https://qimo.invalid/";
pub(crate) const WIKI: &str = "qimo://wiki/";

pub(super) fn key(note: &NoteRef) -> String {
    match note {
        NoteRef::Document { id } => format!("d:{id}"),
        NoteRef::File { folder_id, path } => format!("f:{folder_id}/{path}"),
    }
}

pub(super) fn note(key: &str) -> Option<NoteRef> {
    if let Some(id) = key.strip_prefix("d:") {
        return Some(NoteRef::Document {
            id: id.parse().ok()?,
        });
    }
    let (id, path) = key.strip_prefix("f:")?.split_once('/')?;
    Some(NoteRef::File {
        folder_id: id.into(),
        path: path.into(),
    })
}

fn decode(s: &str) -> Option<String> {
    percent_decode_str(s)
        .decode_utf8()
        .ok()
        .map(|s| s.into_owned())
}

fn normalize(parent: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains(['\\', '\0']) || path.split('/').next()?.contains(':')
    {
        return None;
    }
    let mut out = PathBuf::new();
    for part in Path::new(parent).join(path).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => out.push(name),
            Component::ParentDir if out.pop() => {}
            _ => return None,
        }
    }
    out.to_str().map(str::to_owned)
}

pub(crate) fn target(source: &NoteRef, href: &str, image: bool) -> Option<NoteRef> {
    let (raw, wiki) = href.strip_prefix(WIKI).map_or((href, false), |s| (s, true));
    let raw = raw.split(['?', '#']).next()?.trim();
    if raw.is_empty() {
        return href.contains('#').then(|| source.clone());
    }
    if let Some(local) = raw
        .strip_prefix(LOCAL)
        .or_else(|| raw.strip_prefix("qimo://"))
    {
        if let Some(id) = local.strip_prefix("documents/") {
            let id = id.parse().ok()?;
            return (id > 0).then_some(NoteRef::Document { id });
        }
        let (folder_id, path) = local.strip_prefix("files/")?.split_once('/')?;
        let path = normalize("", &decode(path)?)?;
        if !crate::folders::is_markdown(Path::new(&path)) {
            return None;
        }
        return Some(NoteRef::File {
            folder_id: folder_id.into(),
            path,
        });
    }
    let NoteRef::File { folder_id, path } = source else {
        return None;
    };
    let mut dest = decode(raw)?;
    if !image && !crate::folders::is_markdown(Path::new(&dest)) {
        if !wiki {
            return None;
        }
        dest.push_str(".md");
    }
    let path = normalize(Path::new(path).parent()?.to_str()?, &dest)?;
    Some(NoteRef::File {
        folder_id: folder_id.clone(),
        path,
    })
}

fn encode(path: &str) -> String {
    utf8_percent_encode(path, SAFE).to_string()
}

fn relative(source: &str, target: &str) -> String {
    let mut parent = Path::new(source).parent().unwrap_or(Path::new(""));
    let file = Path::new(target);
    let mut prefix = String::new();
    while !file.starts_with(parent) {
        let Some(next) = parent.parent() else { break };
        prefix.push_str("../");
        parent = next;
    }
    prefix
        + &encode(
            file.strip_prefix(parent)
                .ok()
                .and_then(Path::to_str)
                .unwrap_or(target),
        )
}

pub(super) fn destination(source: &NoteRef, target: &NoteRef) -> String {
    let prefix = if matches!(source, NoteRef::Document { .. }) {
        LOCAL
    } else {
        "qimo://"
    };
    match target {
        NoteRef::Document { id } => format!("{prefix}documents/{id}"),
        NoteRef::File { folder_id, path } => {
            if let NoteRef::File {
                folder_id: root,
                path: from,
            } = source
            {
                if root == folder_id {
                    return relative(from, path);
                }
            }
            format!("{prefix}files/{folder_id}/{}", encode(path))
        }
    }
}

pub(crate) fn markdown_destination(folder_id: &str, path: &str, href: &str) -> Option<String> {
    let source = NoteRef::File {
        folder_id: folder_id.into(),
        path: path.into(),
    };
    let to = target(&source, href, false)?;
    let mut url = destination(&source, &to);
    if let Some((_, heading)) = href.split_once('#') {
        url.push('#');
        url.push_str(heading);
    }
    Some(url)
}

#[derive(Default)]
pub(crate) struct Link {
    pub href: String,
    pub label: String,
    pub range: Option<Range<usize>>,
    pub image: bool,
    pub html: bool,
}

impl Link {
    pub fn replacement(&self, dest: String) -> Option<(Range<usize>, String)> {
        Some((
            self.range.clone()?,
            if self.html {
                escape(dest).into_owned()
            } else {
                dest
            },
        ))
    }
}

pub(super) fn markup(raw: &str, offset: usize, links: &mut Vec<Link>, headings: &mut Vec<String>) {
    let mut reader = Reader::from_str(raw);
    reader.config_mut().check_end_names = false;
    let mut heading = None;
    let mut active = None;
    loop {
        let start = reader.buffer_position() as usize;
        let Ok(event) = reader.read_event() else {
            break;
        };
        match event {
            Xml::Start(tag) | Xml::Empty(tag) => {
                let image = tag.name().as_ref().eq_ignore_ascii_case("img");
                if matches!(tag.name().as_ref(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                    heading = Some(String::new());
                }
                if !image && !tag.name().as_ref().eq_ignore_ascii_case("a") {
                    continue;
                }
                let mut link = Link {
                    image,
                    html: true,
                    ..Default::default()
                };
                for attr in tag.html_attributes().flatten() {
                    let name = attr.key.as_ref();
                    if !((image && name == "src")
                        || (!image && matches!(name, "href" | "data-href")))
                    {
                        continue;
                    }
                    let Ok(value) = unescape(&attr.value) else {
                        continue;
                    };
                    if let Some(start) =
                        (attr.value.as_ptr() as usize).checked_sub(raw.as_ptr() as usize)
                    {
                        if raw.get(start..start + attr.value.len()) == Some(&attr.value) {
                            link.range = Some(offset + start..offset + start + attr.value.len());
                        }
                    }
                    link.href = value.into_owned();
                    break;
                }
                if !link.href.is_empty() {
                    if !image {
                        active = Some(links.len())
                    }
                    links.push(link);
                }
            }
            Xml::End(end) => match end.name().as_ref() {
                "a" => active = None,
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    if let Some(title) = heading.take() {
                        headings.push(title)
                    }
                }
                _ => {}
            },
            Xml::Text(_) | Xml::GeneralRef(_) => {
                let data = &raw[start..reader.buffer_position() as usize];
                let text = unescape(data).unwrap_or_else(|_| data.into());
                if let Some(title) = &mut heading {
                    title.push_str(&text)
                }
                if let Some(i) = active {
                    links[i].label.push_str(&text)
                }
            }
            Xml::Eof => break,
            _ => {}
        }
    }
}

fn range_for(
    source: &str,
    span: Range<usize>,
    dest: &str,
    kind: &LinkType,
) -> Option<Range<usize>> {
    let raw = &source[span.clone()];
    let off = match kind {
        LinkType::WikiLink { .. } => 2,
        LinkType::Inline => {
            // A label can itself contain a bracketed image.
            let mut depth = 0;
            let mut escape = false;
            let mut at = None;
            for (i, c) in raw.char_indices() {
                if escape {
                    escape = false;
                    continue;
                }
                match c {
                    '\\' => escape = true,
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            at = Some(i + 2);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            at?
        }
        LinkType::Autolink => 1,
        _ => raw.find("]:")? + 2,
    };
    let url = raw.get(off..)?.trim_start().trim_start_matches('<');
    let start = span.end - url.len();
    if url.starts_with(dest) {
        return Some(start..start + dest.len());
    }
    // Markdown permits escaped parentheses, and HTML entities in destinations.
    let mut end = 0;
    let mut depth = 0;
    let mut escaped = false;
    for c in url.chars() {
        if escaped {
            escaped = false
        } else {
            match c {
                '\\' => escaped = true,
                '(' => depth += 1,
                ')' if depth > 0 => depth -= 1,
                ')' | '>' | ']' | '|' | ' ' | '\n' | '\t' => break,
                _ => {}
            }
        }
        end += c.len_utf8();
    }
    (end != 0).then_some(start..start + end)
}

pub(crate) fn parse(text: &str, md: bool) -> (Vec<Link>, Vec<String>) {
    let mut links = Vec::new();
    let mut headings = Vec::new();
    if !md {
        markup(text, 0, &mut links, &mut headings);
        return (links, headings);
    }
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    let parser = Parser::new_ext(text, options);
    let defs = parser
        .reference_definitions()
        .iter()
        .map(|(label, def)| (label.to_lowercase(), def.span.clone()))
        .collect::<HashMap<_, _>>();
    let mut active = Vec::<usize>::new();
    let mut title = None;
    for (event, span) in parser.into_offset_iter() {
        let image = matches!(event, Event::Start(Tag::Image { .. }));
        match event {
            Event::Start(
                Tag::Link {
                    link_type,
                    dest_url,
                    id,
                    ..
                }
                | Tag::Image {
                    link_type,
                    dest_url,
                    id,
                    ..
                },
            ) => {
                let range = if matches!(
                    link_type,
                    LinkType::Reference | LinkType::Shortcut | LinkType::Collapsed
                ) {
                    defs.get(&id.to_lowercase())
                        .cloned()
                        .and_then(|s| range_for(text, s, &dest_url, &link_type))
                } else {
                    range_for(text, span, &dest_url, &link_type)
                };
                let href = if matches!(link_type, LinkType::WikiLink { .. }) {
                    format!("{WIKI}{dest_url}")
                } else {
                    dest_url.into_string()
                };
                active.push(links.len());
                links.push(Link {
                    href,
                    label: String::new(),
                    image,
                    html: false,
                    range,
                });
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                active.pop();
            }
            Event::Start(Tag::Heading { .. }) => title = Some(String::new()),
            Event::End(TagEnd::Heading(_)) => {
                if let Some(s) = title.take() {
                    headings.push(s)
                }
            }
            Event::Text(value) | Event::Code(value) => {
                if let Some(s) = &mut title {
                    s.push_str(&value)
                }
                if let Some(&i) = active.last() {
                    links[i].label.push_str(&value)
                }
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                markup(&text[span.clone()], span.start, &mut links, &mut headings)
            }
            _ => {}
        }
    }
    (links, headings)
}

pub(super) fn apply(text: &str, mut edits: Vec<(Range<usize>, String)>) -> Result<String, String> {
    edits.sort_by_key(|(range, _)| range.start);
    edits.dedup();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (range, replace) in edits {
        out.push_str(
            text.get(pos..range.start)
                .ok_or("目标地址重叠，无法安全更新")?,
        );
        out.push_str(&replace);
        pos = range.end;
    }
    out.push_str(&text[pos..]);
    Ok(out)
}

pub(super) fn moved(path: &str, moves: &HashMap<String, String>) -> String {
    for prefix in Path::new(path).ancestors() {
        if let Some(to) = prefix.to_str().and_then(|s| moves.get(s)) {
            return format!("{to}{}", &path[prefix.as_os_str().len()..]);
        }
    }
    path.into()
}

pub(crate) fn rewrite_markdown(
    text: &str,
    folder_id: &str,
    from: &str,
    to: &str,
    moves: &HashMap<String, String>,
) -> Result<String, String> {
    let source = NoteRef::File {
        folder_id: folder_id.into(),
        path: from.into(),
    };
    let mut edits = Vec::new();
    for link in parse(text, true).0 {
        let raw = link.href.strip_prefix(WIKI).unwrap_or(&link.href);
        if raw.starts_with('#') {
            continue;
        }
        let Some(NoteRef::File {
            folder_id: root,
            path,
        }) = target(&source, &link.href, link.image).or_else(|| {
            // User attachments are regular Markdown links in a sibling assets folder.
            if raw
                .split(['?', '#'])
                .next()?
                .split('/')
                .any(|name| name == "assets")
            {
                target(&source, &link.href, true)
            } else {
                None
            }
        })
        else {
            continue;
        };
        if root != folder_id {
            continue;
        }
        let next = moved(&path, moves);
        if next == path && Path::new(from).parent() == Path::new(to).parent() {
            continue;
        }
        let suffix = &raw[raw.find(['?', '#']).unwrap_or(raw.len())..];
        let mut url = relative(to, &next);
        if link.href.starts_with(WIKI)
            && !raw[..raw.len() - suffix.len()]
                .to_lowercase()
                .ends_with(".md")
        {
            url.truncate(url.len().saturating_sub(3));
        }
        if let Some(edit) = link.replacement(url + suffix) {
            edits.push(edit)
        }
    }
    apply(text, edits)
}
