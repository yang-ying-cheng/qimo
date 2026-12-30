//! Walk Lake once, without building a DOM or loading editor scripts.
//! Only the exporter's resolver may supply a URL that loads an image.
mod cards;
mod markdown;
#[cfg(test)]
mod tests;

use crate::store::DbResult;
use quick_xml::{
    escape::{escape, unescape},
    events::{BytesStart, Event},
    Reader,
};
use std::{borrow::Cow, fmt::Write};

type Resolver<'r> = dyn FnMut(&str, Option<&str>) -> DbResult<Option<String>> + 'r;

struct Renderer<'a, 'r> {
    source: &'a str,
    reader: Reader<&'a [u8]>,
    pdf: bool,
    resolve: &'r mut Resolver<'r>,
    first_row: bool,
}

pub(super) fn heading(title: &str) -> String {
    let mut heading = String::from("# ");
    markdown::text(&mut heading, &title.replace(['\r', '\n'], " "));
    heading.push_str("\n\n");
    heading
}

pub(crate) fn render(
    lake: &str,
    pdf: bool,
    mut resolve: impl FnMut(&str, Option<&str>) -> DbResult<Option<String>>,
) -> DbResult<String> {
    let mut reader = Reader::from_str(lake);
    // As with importing, the source is HTML and void tags need not self-close.
    let config = reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;

    let mut renderer = Renderer {
        source: lake,
        reader,
        pdf,
        resolve: &mut resolve,
        first_row: true,
    };
    let mut out = String::with_capacity(lake.len().min(128 * 1024));
    renderer.children(&mut out, "", Scope::default())?;
    out.truncate(out.trim_end().len());
    if !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

fn attr<'a>(tag: &'a BytesStart<'_>, key: &str) -> Option<Cow<'a, str>> {
    let value = tag
        .html_attributes()
        .flatten()
        .find(|a| a.key.0.eq_ignore_ascii_case(key))?
        .value;
    Some(match value {
        Cow::Borrowed(raw) => unescape(raw).unwrap_or(Cow::Borrowed(raw)),
        Cow::Owned(raw) => Cow::Owned(unescape(&raw).map(Cow::into_owned).unwrap_or(raw)),
    })
}

fn number(tag: &BytesStart<'_>, key: &str) -> Option<u32> {
    attr(tag, key)?.parse().ok()
}

#[derive(Clone, Copy, Default)]
struct Scope {
    depth: u8,
    verbatim: bool,
    list_indent: u32,
    list_number: Option<u32>,
    columns: usize,
}

impl Renderer<'_, '_> {
    fn text(&self, out: &mut String, value: &str) {
        if self.pdf {
            out.push_str(&escape(value));
        } else {
            markdown::text(out, value);
        }
    }

    fn children(&mut self, out: &mut String, until: &str, mut scope: Scope) -> DbResult<usize> {
        if scope.depth > 96 {
            return Err("正文嵌套层级过深".into());
        }
        loop {
            let start = self.reader.buffer_position() as usize;
            let event = self.reader.read_event().map_err(|_| "无法解析文档正文")?;
            let empty = matches!(event, Event::Empty(_));
            let value = match event {
                Event::Eof => break,
                Event::End(tag) if tag.name().0.eq_ignore_ascii_case(until) => break,
                Event::Start(tag) | Event::Empty(tag) => {
                    self.element(out, &tag, empty, &mut scope)?;
                    continue;
                }
                Event::Text(t) => t.into_inner(),
                Event::CData(t) => t.into_inner(),
                Event::GeneralRef(_) => {
                    let raw = &self.source[start..self.reader.buffer_position() as usize];
                    unescape(raw).unwrap_or(raw.into())
                }
                _ => continue,
            };
            if scope.verbatim {
                out.push_str(&value);
            } else if !(value.trim().is_empty() && value.contains('\n')) {
                self.text(out, &value);
            }
        }
        Ok(scope.columns)
    }

    fn element(
        &mut self,
        out: &mut String,
        tag: &BytesStart<'_>,
        empty: bool,
        parent: &mut Scope,
    ) -> DbResult<()> {
        let name = tag.name().0;
        let lower;
        let name = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            lower = name.to_ascii_lowercase();
            lower.as_str()
        } else {
            name
        };
        match name {
            "style" | "script" | "iframe" | "object" | "template" | "card" => {
                if name == "card" {
                    self.card(out, tag)?;
                }
                if !empty {
                    self.reader
                        .read_to_end(tag.name())
                        .map_err(|_| "文档卡片或标签未闭合")?;
                }
                return Ok(());
            }
            "img" | "meta" | "source" => return self.image_tag(out, tag, name),
            "br" => {
                out.push_str(if self.pdf {
                    "<br>"
                } else if parent.verbatim {
                    "\n"
                } else {
                    "  \n"
                });
                return Ok(());
            }
            "hr" => {
                self.rule(out);
                return Ok(());
            }
            "input" => {
                if attr(tag, "type").as_deref() == Some("checkbox") {
                    self.checkbox(out, attr(tag, "checked").is_some());
                }
                return Ok(());
            }
            "area" | "base" | "col" | "embed" | "link" | "param" | "track" | "wbr" => return Ok(()),
            _ => {}
        }
        let scope = Scope {
            depth: parent.depth + 1,
            verbatim: parent.verbatim,
            ..Scope::default()
        };
        if parent.verbatim {
            if !empty {
                self.children(out, name, scope)?;
            }
            return Ok(());
        }

        if name == "a" {
            let src = attr(tag, "href")
                .or_else(|| attr(tag, "data-href"))
                .unwrap_or_default();
            let url = self.link(&src, None)?;
            let start = out.len();
            if let Some(url) = &url {
                self.open_link(out, url);
            }
            if !empty {
                self.children(out, name, scope)?;
            }
            if let Some(url) = &url {
                self.close_link(out, url);
            } else if start == out.len() {
                self.text(out, &src);
            }
        } else if self.pdf {
            let shown = html_open(out, tag, name);
            if !empty {
                self.children(out, name, scope)?;
            }
            if shown {
                write!(out, "</{name}>")?;
            }
        } else if !empty || matches!(name, "td" | "th") {
            self.markdown(out, name, tag, scope, parent, empty)?;
        }
        Ok(())
    }

    fn link(&mut self, src: &str, title: Option<&str>) -> DbResult<Option<String>> {
        let src = src.trim();
        if let Some(local) = (self.resolve)(src, title)? {
            return Ok(Some(local));
        }
        if src.starts_with('#') {
            return Ok(Some(src.to_owned()));
        }
        Ok(tauri::Url::parse(src)
            .ok()
            .filter(|url| {
                matches!(url.scheme(), "http" | "https" | "mailto")
                    && url.host_str() != Some("qimo.invalid")
            })
            .map(Into::into))
    }

    fn open_link(&self, out: &mut String, url: &str) {
        if !self.pdf {
            out.push('[');
        } else if web_link(url) {
            write!(out, "<a href=\"{}\">", escape(url)).unwrap();
        }
    }

    fn close_link(&self, out: &mut String, url: &str) {
        if !self.pdf {
            markdown::destination(out, url);
        } else if web_link(url) {
            out.push_str("</a>");
        } else if !url.starts_with(['#', '/']) && !url.starts_with("file:") {
            // WebKit absolutizes relative hrefs against the temporary HTML.
            // Print a portable, human-readable reference instead of a dead file URL.
            let path = percent_encoding::percent_decode_str(url).decode_utf8_lossy();
            write!(
                out,
                " <small class=\"reference\">（{}）</small>",
                escape(path)
            )
            .unwrap();
        }
    }

    fn rule(&self, out: &mut String) {
        if self.pdf {
            out.push_str("<hr>");
        } else {
            markdown::paragraph(out);
            out.push_str("---\n\n");
        }
    }

    fn checkbox(&self, out: &mut String, checked: bool) {
        out.push_str(match (self.pdf, checked) {
            (true, true) => "☑ ",
            (true, false) => "☐ ",
            (false, true) => "[x] ",
            (false, false) => "[ ] ",
        });
    }
}

fn web_link(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:")
}

// Reconstruct only printable elements. Never forward a source URL, event handler,
// arbitrary HTML or CSS capable of loading an external resource.
fn html_open(out: &mut String, tag: &BytesStart<'_>, name: &str) -> bool {
    // Plain Lake spans wrap almost every run of text and only carry editor ids.
    if name == "span" && !tag.attributes_raw().contains("style") {
        return false;
    }
    if !matches!(
        name,
        "p" | "div"
            | "span"
            | "section"
            | "article"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "strong"
            | "b"
            | "em"
            | "i"
            | "u"
            | "del"
            | "s"
            | "strike"
            | "mark"
            | "sub"
            | "sup"
            | "blockquote"
            | "ul"
            | "ol"
            | "li"
            | "details"
            | "summary"
            | "pre"
            | "code"
            | "kbd"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
            | "caption"
            | "figure"
            | "figcaption"
    ) {
        return false;
    }
    let start = out.len();
    write!(out, "<{name}").unwrap();
    if name == "details" {
        out.push_str(" open");
    }
    if matches!(name, "td" | "th" | "ol") {
        for key in ["colspan", "rowspan", "start"] {
            if let Some(value) = number(tag, key) {
                write!(out, " {key}=\"{value}\"").unwrap();
            }
        }
    }
    if matches!(name, "blockquote" | "article") {
        if let Some(class) = attr(tag, "class").filter(|s| s.starts_with("lake-")) {
            write!(out, " class=\"{}\"", escape(class.as_ref())).unwrap();
        }
    }
    let before_style = out.len();
    out.push_str(" style=\"");
    if matches!(name, "p" | "ul" | "ol" | "blockquote") {
        if let Some(level) = number(tag, "data-lake-indent") {
            write!(out, "margin-left:{}em;", level.min(10) * 2).unwrap();
        }
    }
    if let Some(style) = attr(tag, "style") {
        for rule in style.split(';') {
            let Some((key, value)) = rule.split_once(':') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if (matches!(
                key,
                "color"
                    | "background-color"
                    | "font-family"
                    | "font-weight"
                    | "font-style"
                    | "font-size"
                    | "text-align"
                    | "text-indent"
                    | "text-decoration"
                    | "vertical-align"
                    | "line-height"
            ) || (key == "width" && name == "article"))
                && value.len() < 150
                && value
                    .chars()
                    .all(|c| c.is_alphanumeric() || " ,.#%-'\"()".contains(c))
                && (!value.contains('(') || value.starts_with("rgb(") || value.starts_with("rgba("))
            {
                write!(out, "{key}:{};", escape(value)).unwrap();
            }
        }
    }
    if out.len() == before_style + " style=\"".len() {
        out.truncate(before_style);
        if name == "span" {
            out.truncate(start);
            return false;
        }
    } else {
        out.push('"');
    }
    out.push('>');
    true
}
