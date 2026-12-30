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

pub(crate) fn events(text: &str) -> impl Iterator<Item = Event<'_>> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_WIKILINKS;
    Parser::new_ext(text, options).map(|event| match event {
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
    })
}

fn preview(text: &str) -> String {
    let mut html = String::with_capacity(text.len());
    html::push_html(&mut html, events(text));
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
