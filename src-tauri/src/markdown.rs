//! Reader and editor for local Markdown drafts.
pub(crate) mod editor;
use pulldown_cmark::{html, Event, Options, Parser};
use quick_xml::{escape::unescape, events::Event as Xml, Reader};

fn raw_tag(raw: &str) -> Option<String> {
    let mut reader = Reader::from_str(raw.trim());
    let (Xml::Start(tag) | Xml::Empty(tag)) = reader.read_event().ok()? else {
        return None;
    };
    if !matches!(reader.read_event(), Ok(Xml::Eof)) {
        return None;
    }
    if tag.name().as_ref().eq_ignore_ascii_case("br") {
        return Some("<br>".into());
    }
    if !tag.name().as_ref().eq_ignore_ascii_case("img") {
        return None;
    }
    let mut src = None;
    let mut alt = String::new();
    for attribute in tag.html_attributes() {
        let attr = attribute.ok()?;
        let value = quick_xml::escape::unescape(&attr.value).ok()?;
        if attr.key.as_ref().eq_ignore_ascii_case("src") {
            src = Some(quick_xml::escape::escape(value).into_owned());
        } else if attr.key.as_ref().eq_ignore_ascii_case("alt") {
            alt = quick_xml::escape::escape(value).into_owned();
        }
    }
    Some(format!(r#"<img src="{}" alt="{alt}">"#, src?))
}

pub(crate) fn html_image(raw: &str) -> Option<(String, String)> {
    let mut reader = Reader::from_str(raw);
    let Xml::Start(tag) = reader.read_event().ok()? else {
        return None;
    };
    if tag.name().as_ref() != "img" {
        return None;
    }
    let mut src = None;
    let mut alt = String::new();
    for item in tag.attributes() {
        let attr = item.ok()?;
        let value = unescape(&attr.value).ok()?.into_owned();
        match attr.key.as_ref() {
            "src" => src = Some(value),
            "alt" => alt = value,
            _ => {}
        }
    }
    Some((src?, alt))
}

fn parser(text: &str) -> Parser<'_> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_WIKILINKS;
    Parser::new_ext(text, options)
}

fn safe_event(event: Event<'_>) -> Event<'_> {
    match event {
        Event::Start(pulldown_cmark::Tag::Link {
            link_type: pulldown_cmark::LinkType::WikiLink { .. },
            dest_url,
            title,
            id,
        }) => Event::Start(pulldown_cmark::Tag::Link {
            link_type: pulldown_cmark::LinkType::Inline,
            dest_url: format!("{}{dest_url}", crate::references::WIKI).into(),
            title,
            id,
        }),
        Event::Html(raw) | Event::InlineHtml(raw) => match raw_tag(&raw) {
            Some(tag) => Event::InlineHtml(tag.into()),
            None => Event::Text(raw),
        },
        other => other,
    }
}

pub(crate) fn events(text: &str) -> impl Iterator<Item = Event<'_>> {
    parser(text).map(safe_event)
}

fn preview(text: &str) -> String {
    // Only the reader gets interactive controls. Walk successive source spans
    // once to convert the parser's byte offsets to JavaScript string indices.
    let (mut byte, mut offset) = (0, 0);
    let rendered = parser(text).into_offset_iter().map(|(event, range)| {
        let Event::TaskListMarker(checked) = event else {
            return safe_event(event);
        };
        let marker = range.end - 2; // the character immediately before ']'
        offset += text[byte..marker].encode_utf16().count();
        byte = marker;
        let state = if checked { " checked" } else { "" };
        Event::InlineHtml(
            format!(r#"<input type="checkbox" data-task-offset="{offset}" aria-label="待办事项"{state}> "#).into(),
        )
    });
    let mut html = String::with_capacity(text.len());
    html::push_html(&mut html, rendered);
    // Keep all destinations inert until the view checks the scheme and root.
    html.replace("<img src=", "<img data-src=")
        .replace("<a href=", "<a data-href=")
}

#[tauri::command]
pub async fn render_markdown(text: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || preview(&text))
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::preview;

    #[test]
    fn task_offsets_point_to_real_markers_in_javascript_strings() {
        let source = "# 计划🐦\n\n`- [ ] 示例`\n\n```\n- [ ] 示例\n```\n\n<input type=\"checkbox\" data-task-offset=\"0\">\n\n- [ ] 待办\n  - [X] 子任务\n\n> 1. [x] 已完成\n";
        let html = preview(source);
        assert_eq!(html.matches("<input ").count(), 3, "{html}");
        for marker in ["[ ] 待办", "[X] 子任务", "[x] 已完成"] {
            let offset = source[..source.find(marker).unwrap() + 1]
                .encode_utf16()
                .count();
            let tag = html
                .split_once(&format!("data-task-offset=\"{offset}\""))
                .unwrap()
                .1;
            assert_eq!(
                tag.split('>').next().unwrap().contains(" checked"),
                !marker.starts_with("[ ]")
            );
        }
        assert!(!html.contains("disabled"));
    }

    #[test]
    fn only_markdown_and_inert_resource_references_are_rendered() {
        let html = preview(
            "# 标题\n\n[另一个](../a.md) ![图](a%20b.png)\n\n<img src=\"../photo.jpg\" onerror=\"alert(1)\">\n\n<script>bad()</script>\n\n[link](javascript:bad)\n\n- [x] done",
        );
        assert!(html.contains("<h1>标题</h1>"));
        assert!(html.contains("data-href=\"../a.md\""));
        assert!(html.contains("data-src=\"a%20b.png\""));
        assert!(html.contains("data-src=\"../photo.jpg\""));
        assert!(html.contains("type=\"checkbox\""));
        for marker in ["<script", " onerror=", " href=", " src="] {
            assert!(!html.contains(marker), "{html}");
        }
    }
}
