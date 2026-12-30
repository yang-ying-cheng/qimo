//! Markdown is authoritative. Lake is an editable projection of just the open file.
//! Source ranges also let us keep metadata and reference definitions outside the editor.
mod merge;
mod resources;

use crate::lakebook::encode_card;
use pulldown_cmark::{html, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use resources::Resources;
use serde_json::json;
use std::{collections::HashMap, ops::Range};

type Result<T> = std::result::Result<T, String>;

#[derive(serde::Serialize)]
pub struct Projection {
    content: String,
    links: HashMap<String, String>,
}

#[tauri::command]
pub async fn edit_markdown(
    text: String,
    id: String,
    root: String,
    path: String,
) -> Result<Projection> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut resources = Resources::new(&id, &root, &path);
        let mut lake = String::with_capacity(text.len());
        project(&text, &mut resources, Some(&mut lake));
        Projection {
            content: lake,
            links: resources.into_links(),
        }
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn merge_markdown(
    text: String,
    id: String,
    root: String,
    path: String,
    baseline: String,
    lake: String,
) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut resources = Resources::new(&id, &root, &path);
        let ranges = project(&text, &mut resources, None);
        merge::apply(&text, &ranges, &resources, &baseline, &lake)
    })
    .await
    .map_err(|error| error.to_string())?
}

type OffsetEvent<'a> = (Event<'a>, Range<usize>);

fn caption<'a>(events: &mut impl Iterator<Item = OffsetEvent<'a>>, end: TagEnd) -> String {
    let mut text = String::new();
    for (event, _) in events {
        match event {
            Event::End(tag) if tag == end => break,
            Event::Text(s) | Event::Code(s) => text.push_str(&s),
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            _ => {}
        }
    }
    text
}

fn block_card(name: &str, value: serde_json::Value) -> Event<'static> {
    let value = encode_card(&value);
    Event::Html(format!(r#"<card type="block" name="{name}" value="{value}"></card>"#).into())
}

fn fragment<'a>(
    source: &'a str,
    events: &mut impl Iterator<Item = OffsetEvent<'a>>,
    resources: &mut Resources<'a>,
    key: &str,
    output: Option<&mut String>,
) {
    let resources_only = output.is_none();
    let mut events = events.peekable();
    let mut list_depth = 0usize;
    let mut rendered = std::iter::from_fn(|| {
        let (event, range) = events.next()?;
        Some(match event {
            Event::Start(Tag::List(number)) => {
                let name = if number.is_some() { "ol" } else { "ul" };
                let start = number
                    .map(|n| format!(" start=\"{n}\""))
                    .unwrap_or_default();
                let tag =
                    format!(r#"<{name} list="{key}" data-lake-indent="{list_depth}"{start}>"#);
                list_depth += 1;
                Event::Html(tag.into())
            }
            Event::End(TagEnd::List(ordered)) => {
                list_depth -= 1;
                Event::Html(if ordered { "</ol>" } else { "</ul>" }.into())
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let alt = caption(&mut events, TagEnd::Image);
                Event::InlineHtml(resources.image(&dest_url, &alt, &source[range]).into())
            }
            Event::Start(Tag::Link {
                dest_url,
                title,
                id,
                link_type,
            }) => {
                // Lake drops an anchor wrapped around an image card. Keep a
                // linked image as one original token, including the outer URL.
                if let Some((
                    Event::Start(Tag::Image {
                        dest_url: image, ..
                    }),
                    span,
                )) = events.peek()
                {
                    if span.start == range.start + 1 && source[span.end..range.end].starts_with(']')
                    {
                        let src = image.clone();
                        events.next();
                        let alt = caption(&mut events, TagEnd::Image);
                        events.next(); // end of the enclosing link
                        return Some(Event::InlineHtml(
                            resources.image(&src, &alt, &source[range]).into(),
                        ));
                    }
                }
                let dest_url = if link_type == pulldown_cmark::LinkType::Email {
                    format!("mailto:{dest_url}").into()
                } else if matches!(link_type, pulldown_cmark::LinkType::WikiLink { .. }) {
                    format!("{}{dest_url}", crate::references::WIKI).into()
                } else {
                    dest_url
                };
                Event::Start(Tag::Link {
                    link_type: pulldown_cmark::LinkType::Inline,
                    dest_url: resources.link(&dest_url, &source[range]).into(),
                    title,
                    id,
                })
            }
            Event::Start(Tag::CodeBlock(_)) if resources_only => Event::Text("".into()),
            Event::Start(Tag::CodeBlock(kind)) => {
                let mode = match &kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("plain")
                    }
                    _ => "plain",
                };
                let code = caption(&mut events, TagEnd::CodeBlock);
                let code = code.strip_suffix('\n').unwrap_or(&code);
                block_card("codeblock", json!({"id":key,"mode":mode,"code":code}))
            }
            Event::Rule => block_card("hr", json!({"id":key})),
            Event::Start(Tag::HtmlBlock) => Event::Start(Tag::Paragraph),
            Event::End(TagEnd::HtmlBlock) => Event::End(TagEnd::Paragraph),
            Event::Html(raw) | Event::InlineHtml(raw) => {
                // Do not allow raw HTML from a file to create active WebView content.
                let tag = super::raw_tag(&raw);
                match tag.as_deref() {
                    Some("<br>") => Event::HardBreak,
                    Some(tag) => match super::html_image(tag) {
                        Some((src, alt)) => Event::InlineHtml(
                            resources
                                .image(&src, &alt, source[range].trim_end_matches('\n'))
                                .into(),
                        ),
                        None => Event::Text(raw),
                    },
                    None => Event::Text(raw),
                }
            }
            Event::TaskListMarker(done) => Event::Text(if done { "☑ " } else { "☐ " }.into()),
            Event::SoftBreak => Event::HardBreak,
            other => other,
        })
    });
    let Some(output) = output else {
        // Rebuild the resource map on save, without keeping a second copy of the editor.
        rendered.for_each(drop);
        return;
    };
    let mut html = String::new();
    html::push_html(&mut html, &mut rendered);
    // Lake turns pretty-printing whitespace into actual empty paragraphs.
    // Soft and hard breaks are already br tags. Code is encoded inside cards.
    html.retain(|c| c != '\n');
    let html = html.trim();
    if html.starts_with("<card ") {
        output.push_str(html);
    } else if html.starts_with("<ul") || html.starts_with("<ol") {
        output.push_str(&html.replace("</p><p>", "<br/><br/>"));
    } else if let Some(end) = html.find([' ', '>']) {
        output.push_str(&html[..end]);
        output.push_str(&format!(" id=\"{key}\""));
        output.push_str(&html[end..]);
    }
}

fn project<'a>(
    source: &'a str,
    resources: &mut Resources<'a>,
    mut output: Option<&mut String>,
) -> Vec<Range<usize>> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    let mut parser = Parser::new_ext(source, options).into_offset_iter();
    let mut ranges = Vec::new();
    while let Some((first, mut range)) = parser.next() {
        let metadata = matches!(first, Event::Start(Tag::MetadataBlock(_)));
        // Some nested structures are reordered or split into unrelated roots
        // by Lake. Keep only those blocks editable as literal Markdown.
        let mut literal = false;
        let mut in_list = 0;
        let mut depth = 0;
        let mut item = Some((first, range.clone()));
        let mut block = std::iter::from_fn(|| {
            let (event, span) = item.take()?;
            match &event {
                Event::Start(Tag::List(_)) => in_list += 1,
                Event::End(TagEnd::List(_)) => in_list -= 1,
                Event::Start(Tag::Heading { .. }) if in_list > 0 => literal = true,
                Event::Start(Tag::BlockQuote(_) | Tag::CodeBlock(_) | Tag::Table(_))
                | Event::Rule
                    if depth > 0 =>
                {
                    literal = true
                }
                _ => {}
            }
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth -= 1,
                _ => {}
            }
            if depth > 0 {
                item = parser.next();
            }
            Some((event, span))
        });
        if metadata {
            block.for_each(drop);
            continue;
        }
        // A start event covers the entire block. Keep the ending newline(s) in
        // the gap so a heading or list edit cannot consume the next paragraph.
        range.end = range.start + source[range.clone()].trim_end_matches('\n').len();
        let line = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
        if source[line..range.start].trim().is_empty() {
            range.start = line;
        }
        let key = format!("qm-{}", ranges.len());
        let offset = output.as_ref().map_or(0, |s| s.len());
        fragment(source, &mut block, resources, &key, output.as_deref_mut());
        if literal {
            if let Some(out) = output.as_deref_mut() {
                out.truncate(offset);
                let value = json!({"id":format!("qm-source-{}",ranges.len()),"mode":"markdown","code":&source[range.clone()]});
                html::push_html(out, std::iter::once(block_card("codeblock", value)));
            }
        }
        ranges.push(range);
    }
    if ranges.is_empty() {
        if let Some(out) = output {
            out.push_str("<p></p>");
        }
    }
    ranges
}

#[cfg(test)]
mod tests;
