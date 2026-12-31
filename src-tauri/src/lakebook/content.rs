use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use quick_xml::{
    escape::{escape, unescape},
    events::{BytesStart, Event},
    Reader,
};
use serde_json::Value;
use std::{borrow::Cow, collections::BTreeMap, fmt::Write};

// Lake stores card values as data: + encodeURIComponent(JSON.stringify(value)).
// Keep the same spelling of local image URLs expected by backup validation.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

// A scan visits the same sources as a rewrite, returning None to leave each
// URL untouched. In particular, never clone a data URL just to discard it.
type Resource<'a> = dyn FnMut(&str, Option<&str>) -> Result<Option<String>, String> + 'a;
type Link<'a> = dyn FnMut(&str) -> Option<String> + 'a;
type Attributes<'a> = BTreeMap<&'a str, Cow<'a, str>>;

enum Change {
    Unchanged,
    Attributes,
    Replace(String),
}

fn attributes<'a>(tag: &'a BytesStart<'_>) -> Result<Attributes<'a>, String> {
    tag.html_attributes()
        .map(|a| {
            let a = a.map_err(|_| "无法解析文档标签属性")?;
            let value = match a.value {
                Cow::Borrowed(s) => unescape(s).unwrap_or(Cow::Borrowed(s)),
                Cow::Owned(s) => Cow::Owned(unescape(&s).map(Cow::into_owned).unwrap_or(s)),
            };
            Ok((a.key.0, value))
        })
        .collect()
}

pub(crate) fn decode(value: &str) -> Option<Value> {
    let data = value.strip_prefix("data:").unwrap_or(value);
    if data.starts_with('{') {
        serde_json::from_str(data).ok()
    } else {
        serde_json::from_str(&percent_decode_str(data).decode_utf8().ok()?).ok()
    }
}

pub(crate) fn encode(value: &Value) -> String {
    format!(
        "data:{}",
        utf8_percent_encode(&value.to_string(), COMPONENT)
    )
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.trim().is_empty())
}

fn image_field(value: &mut Value, resource: &mut Resource) -> Result<bool, String> {
    if let Some(obj) = value.as_object_mut() {
        let mut changed = false;
        for key in ["src", "url", "image"] {
            if let Some(field) = obj.get_mut(key) {
                changed |= image_field(field, resource)?;
            }
        }
        return Ok(changed);
    }
    let Some(src) = nonempty(value) else {
        return Ok(false);
    };
    let Some(local) = resource(src, None)? else {
        return Ok(false);
    };
    if local == src {
        return Ok(false);
    }
    *value = Value::String(local);
    Ok(true)
}

fn line(text: &mut String) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
}

// Only these keys can introduce media on a non-image, non-file card. Lake
// leaves their ASCII letters literal. Fall back to parsing for escaped letters
// or JSON Unicode escapes, including a percent-encoded backslash.
fn possible_cover(data: &str) -> bool {
    data.contains("cover")
        || data.contains("poster")
        || data.contains("\\u")
        || data.as_bytes().windows(3).any(|b| {
            matches!(
                b,
                [b'%', b'5', b'C' | b'c'] | [b'%', b'6', _] | [b'%', b'7', b'0'..=b'9']
            )
        })
}

fn card(
    attrs: &mut Attributes<'_>,
    resource: &mut Resource,
    link: &mut Link,
    plain: Option<&mut String>,
) -> Result<Change, String> {
    let name = attrs.get("name").map(|s| s.as_ref()).unwrap_or_default();
    let file = matches!(name, "file" | "localdoc" | "attachment");
    let image = matches!(name, "image" | "cover");
    let data = attrs.get("value");
    if plain.is_none() && !file && !image && !data.is_some_and(|v| possible_cover(v)) {
        return Ok(Change::Unchanged);
    }
    let Some(mut value) = data.and_then(|v| decode(v)) else {
        if file || image {
            resource("", file.then_some("附件"))?;
            return Ok(Change::Replace(String::new()));
        }
        return Ok(Change::Unchanged);
    };

    if file {
        let src = nonempty(&value["src"])
            .or_else(|| nonempty(&value["url"]))
            .unwrap_or_default();
        let filename = nonempty(&value["name"])
            .or_else(|| nonempty(&value["fileName"]))
            .unwrap_or("附件");
        let target = resource(src, Some(filename))?;
        let (Some(target), Some(plain)) = (target, plain) else {
            return Ok(Change::Replace(String::new()));
        };
        let anchor = if target.is_empty() {
            escape(filename).into_owned()
        } else {
            format!(
                r#"<a href="{}"><span>{}</span></a>"#,
                escape(&target),
                escape(filename)
            )
        };
        plain.push_str(filename);
        return Ok(Change::Replace(
            if attrs.get("type").is_some_and(|s| s == "block") {
                format!("<p>{anchor}</p>")
            } else {
                anchor
            },
        ));
    }

    let mut changed = false;
    if image {
        let src = nonempty(&value["src"])
            .or_else(|| nonempty(&value["url"]))
            .unwrap_or_default();
        let local = resource(src, None)?;
        if src.is_empty() || local.as_deref() == Some("") {
            return Ok(Change::Replace(String::new()));
        }
        if let Some(local) = local.filter(|local| local != src) {
            if value["url"] == src {
                value["url"] = Value::String(local.clone());
            }
            value["src"] = Value::String(local);
            value["status"] = Value::String("done".into());
            if let Some(obj) = value.as_object_mut() {
                obj.remove("errorMessage");
            }
            changed = true;
        }
    }
    // Only resource and navigation fields can be rewritten. A code sample,
    // title or OCR result containing the same URL must be left intact.
    for key in ["cover", "coverUrl", "coverImage", "poster"] {
        if let Some(field) = value.get_mut(key) {
            changed |= image_field(field, resource)?;
        }
    }
    let Some(plain) = plain else {
        return Ok(Change::Unchanged);
    };
    if image {
        if let Some(title) = nonempty(&value["title"]) {
            plain.push_str(title);
        }
    }
    if name == "codeblock" {
        if let Some(code) = nonempty(&value["code"]) {
            plain.push_str(code);
        }
    }
    let bookmark = matches!(
        name,
        "bookmarklink" | "bookmarkInline" | "bookmark" | "link"
    );
    if bookmark {
        if let Some(title) =
            nonempty(&value["detail"]["title"]).or_else(|| nonempty(&value["title"]))
        {
            plain.push_str(title);
        }
    }
    for key in ["src", "url", "link", "href"] {
        if !bookmark && key != "link" {
            continue;
        }
        if let Some(target) = nonempty(&value[key]).and_then(&mut *link) {
            value[key] = Value::String(target);
            changed = true;
        }
    }
    if !changed {
        return Ok(Change::Unchanged);
    }
    attrs.insert("value", Cow::Owned(encode(&value)));
    Ok(Change::Attributes)
}

fn srcset(value: &str, resource: &mut Resource) -> Result<Option<String>, String> {
    // A comma inside a URL (notably data:image/...) is part of the source.
    // Keep each candidate's width or density descriptor with its new URL.
    let mut output = String::new();
    let mut rest = value;
    let mut changed = false;
    while !rest.is_empty() {
        let candidate = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let end = candidate
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(candidate.len());
        let src = candidate[..end].trim_end_matches(',');
        if src.is_empty() {
            break;
        }
        let tail = &candidate[src.len()..];
        let descriptor_end = tail.find(',').unwrap_or(tail.len());
        let local = resource(src, None)?;
        if let Some(url) = local.as_deref() {
            changed |= url != src;
            if !url.is_empty() {
                if !output.is_empty() {
                    output.push_str(", ");
                }
                output.push_str(url);
                output.push_str(tail[..descriptor_end].trim_end());
            }
        }
        rest = &tail[descriptor_end..];
    }
    Ok(changed.then_some(output))
}

fn html_tag(
    name: &str,
    attrs: &mut Attributes<'_>,
    resource: &mut Resource,
    link: &mut Link,
    plain: Option<&mut String>,
) -> Result<Change, String> {
    if name == "meta"
        && !attrs
            .get("name")
            .is_some_and(|s| matches!(s.as_ref(), "cover" | "coverImage" | "cover-image"))
    {
        return Ok(Change::Unchanged);
    }
    let mut changed = false;
    for (&key, value) in attrs.iter_mut() {
        if value.trim().is_empty() {
            continue;
        }
        let replacement = match (name, key) {
            ("a", "href" | "data-href") => link(value),
            ("img" | "source", "srcset" | "data-srcset") => srcset(value, resource)?,
            (
                "img",
                "src" | "data-src" | "data-original" | "data-lake-src" | "data-original-src"
                | "data-origin-src",
            ) => resource(value, None)?,
            ("meta", "content") => {
                if let Some(mut cover) = decode(value).filter(Value::is_object) {
                    image_field(&mut cover, resource)?.then(|| encode(&cover))
                } else {
                    resource(value, None)?
                }
            }
            _ => None,
        };
        if let Some(target) = replacement.filter(|v| v != value.as_ref()) {
            *value = Cow::Owned(target);
            changed = true;
        }
    }
    if changed && matches!(name, "img" | "source") {
        attrs.retain(|key, value| {
            !value.is_empty()
                || !matches!(
                    *key,
                    "src"
                        | "srcset"
                        | "data-srcset"
                        | "data-src"
                        | "data-original"
                        | "data-lake-src"
                        | "data-original-src"
                        | "data-origin-src"
                )
        });
        if !attrs.contains_key("src") {
            if let Some(src) = [
                "data-src",
                "data-original",
                "data-lake-src",
                "data-original-src",
                "data-origin-src",
            ]
            .iter()
            .find_map(|k| attrs.get(*k))
            {
                attrs.insert("src", src.clone());
            } else if !attrs.contains_key("srcset") && !attrs.contains_key("data-srcset") {
                return Ok(Change::Replace(String::new()));
            }
        }
    }
    if let (Some(text), Some(alt)) = (plain, attrs.get("alt")) {
        if name == "img" && !alt.trim().is_empty() {
            text.push_str(alt);
        }
    }
    Ok(if changed {
        Change::Attributes
    } else {
        Change::Unchanged
    })
}

pub(super) fn scan(
    lake: &str,
    mut collect: impl FnMut(&str, Option<&str>) -> Result<(), String>,
) -> Result<(), String> {
    visit(
        lake,
        &mut |src, filename| {
            collect(src, filename)?;
            Ok(None)
        },
        &mut |_| None,
        None,
    )
}

pub(super) fn rewrite(
    lake: &str,
    mut resource: impl FnMut(&str, Option<&str>) -> Result<String, String>,
    mut link: impl FnMut(&str) -> Option<String>,
) -> Result<(String, String), String> {
    let mut output = String::with_capacity(lake.len());
    let mut plain = String::new();
    visit(
        lake,
        &mut |src, filename| resource(src, filename).map(Some),
        &mut link,
        Some((&mut output, &mut plain)),
    )?;
    plain.truncate(plain.trim_end_matches('\n').len());
    Ok((output, plain))
}

fn visit(
    lake: &str,
    resource: &mut Resource,
    link: &mut Link,
    mut render: Option<(&mut String, &mut String)>,
) -> Result<(), String> {
    let mut reader = Reader::from_str(lake);
    // Lake is an HTML fragment: <br>, <img> and <col> may lack closing tags.
    let config = reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;
    let mut copied = 0;
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|_| "无法解析文档正文")?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => {
                let name = tag.name().0;
                match name {
                    "br" | "p" | "li" | "div" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5"
                    | "h6" | "tr" | "td" | "th" | "pre" => {
                        if let Some((_, text)) = &mut render {
                            line(text);
                        }
                        continue;
                    }
                    "script" | "style" if !empty => {
                        reader
                            .read_to_end(tag.name())
                            .map_err(|_| "文档标签未闭合")?;
                        continue;
                    }
                    "card" | "a" | "img" | "source" | "meta" => {}
                    _ => continue,
                }
                let mut attrs = attributes(&tag)?;
                let block = name == "card" && attrs.get("type").is_some_and(|s| s == "block");
                if let Some((_, text)) = &mut render {
                    if block {
                        line(text);
                    }
                }
                let plain = render.as_mut().map(|(_, text)| &mut **text);
                let change = if name == "card" {
                    card(&mut attrs, resource, link, plain)?
                } else {
                    html_tag(name, &mut attrs, resource, link, plain)?
                };
                if name == "card" && matches!(change, Change::Replace(_)) && !empty {
                    reader
                        .read_to_end(tag.name())
                        .map_err(|_| "资源卡片未闭合")?;
                }
                let Some((output, text)) = &mut render else {
                    continue;
                };
                if block {
                    line(text);
                }
                match change {
                    Change::Unchanged => continue,
                    Change::Replace(anchor) => {
                        output.push_str(&lake[copied..start]);
                        output.push_str(&anchor);
                    }
                    Change::Attributes => {
                        output.push_str(&lake[copied..start]);
                        write!(output, "<{name}").unwrap();
                        for (key, value) in attrs {
                            write!(output, " {key}=\"{}\"", escape(value.as_ref())).unwrap();
                        }
                        output.push_str(if empty { "/>" } else { ">" });
                    }
                }
                copied = reader.buffer_position() as usize;
            }
            Event::Eof => break,
            other => {
                let Some((_, plain)) = &mut render else {
                    continue;
                };
                match other {
                    Event::Text(text) => plain.push_str(&text),
                    Event::CData(text) => plain.push_str(&text),
                    Event::GeneralRef(_) => {
                        let raw = &lake[start..reader.buffer_position() as usize];
                        plain.push_str(&unescape(raw).unwrap_or(raw.into()));
                    }
                    _ => {}
                }
            }
        }
    }
    if let Some((output, _)) = render {
        output.push_str(&lake[copied..]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scan_and_rewrite_visit_identical_media_in_order() {
        let image = encode(&json!({"src":"a", "link":"doc/3", "cover":{"url":"b"}}));
        let file = encode(&json!({"url":"c", "fileName":"文件.txt"}));
        let video = encode(&json!({"poster":"d"})).replace("poster", "po%73ter");
        let code = encode(&json!({"code":"<img src='ignored'>".repeat(8192)}));
        let lake = format!(
            r#"
            <p>文本 &amp; <a href="doc/3">链接</a></p>
            <card type="inline" name="image" value="{image}"/>
            <card name="localdoc" value="{file}"><img src="ignored"></card>
            <card name="video" value="{video}"/>
            <card name="codeblock" value="{code}"/>
            <meta name="cover" content="e"/>
            <img alt="ignore" src="f" data-src="g" srcset="a 1x, h 2x">
            <source data-srcset="i 3x"><script><img src="ignored"></script>
        "#
        );
        let mut scanned = Vec::new();
        scan(&lake, |url, name| {
            scanned.push((url.to_owned(), name.map(str::to_owned)));
            Ok(())
        })
        .unwrap();
        let mut rewritten = Vec::new();
        rewrite(
            &lake,
            |url, name| {
                rewritten.push((url.to_owned(), name.map(str::to_owned)));
                Ok(format!("local/{url}"))
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(scanned, rewritten);
        assert_eq!(scanned.len(), 10);
        assert_eq!(scanned[2], ("c".into(), Some("文件.txt".into())));
        assert_eq!(scan(&lake, |_, _| Err("中止".into())), Err("中止".into()));
    }

    #[test]
    fn imports_card_sources_without_replacing_matching_text_or_code() {
        let image = encode(&json!({
            "src": "images/a%20b.png", "title": "配图", "width": 640, "crop": [1, 2],
            "link": "doc/10", "status": "error", "errorMessage": "old"
        }));
        let code = encode(&json!({"code": "<img src='images/a%20b.png'>"}));
        let lake = format!(
            r#"<!doctype lake><p>images/a%20b.png<card type="inline" name="image" value="{image}"></card></p><card type="block" name="codeblock" value="{code}"></card>"#
        );
        let (out, plain) = rewrite(
            &lake,
            |src, name| {
                assert_eq!((src, name), ("images/a%20b.png", None));
                Ok("qimo://localhost/images/7".into())
            },
            |url| (url == "doc/10").then(|| "note/4".into()),
        )
        .unwrap();
        assert!(out.contains("%22src%22%3A%22qimo%3A%2F%2Flocalhost%2Fimages%2F7%22"));
        assert!(out.contains(&code));
        let encoded = out
            .split_once("value=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let card = decode(encoded).unwrap();
        assert_eq!(card["width"], 640);
        assert_eq!(card["crop"], json!([1, 2]));
        assert_eq!(card["link"], "note/4");
        assert_eq!(card["status"], "done");
        assert!(card.get("errorMessage").is_none());
        assert_eq!(plain, "images/a%20b.png配图\n<img src='images/a%20b.png'>");
    }

    #[test]
    fn attachment_becomes_an_escaped_clickable_filename() {
        let value = encode(&json!({"src":"f/1","name":"<方案>&.pdf"}));
        let lake =
            format!(r#"<card type="block" name="localdoc" value="{value}"></card><p>后文</p>"#);
        let (out, text) = rewrite(
            &lake,
            |src, name| {
                assert_eq!((src, name), ("f/1", Some("<方案>&.pdf")));
                Ok("files/7?a=1&b=2".into())
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(
            out,
            r#"<p><a href="files/7?a=1&amp;b=2"><span>&lt;方案&gt;&amp;.pdf</span></a></p><p>后文</p>"#
        );
        assert_eq!(text, "<方案>&.pdf\n后文");
    }

    #[test]
    fn rewrites_cover_lazy_images_and_internal_links_in_html_fragments() {
        let lake = r#"<meta name="cover" content="top"><p>A&amp;B<br><img src='p?x=1&amp;y=2' data-src='large' alt="图"></p><p><a href="doc/3">内链</a>&nbsp;<a href="other">外链</a></p>"#;
        let mut sources = vec![];
        let (out, text) = rewrite(
            lake,
            |src, name| {
                assert!(name.is_none());
                sources.push(src.to_string());
                Ok(format!("local/{}", sources.len()))
            },
            |s| (s == "doc/3").then(|| "note/1".to_owned()),
        )
        .unwrap();
        sources.sort();
        assert_eq!(sources, ["large", "p?x=1&y=2", "top"]);
        assert_eq!(out.matches("local/").count(), 3);
        assert!(out.contains(r#"<a href="note/1">内链</a>&nbsp;<a href="other">外链</a>"#));
        assert_eq!(text, "A&B\n图\n内链\u{a0}外链");
    }

    #[test]
    fn responsive_sources_preserve_descriptors_and_inline_data() {
        let mut seen = Vec::new();
        let (out, _) = rewrite(
            r#"<img srcset="a, data:image/png;base64,AA== 2x, c 3x"/>"#,
            |src, _| {
                seen.push(src.to_string());
                Ok(format!("local/{}", seen.len()))
            },
            |_| None,
        )
        .unwrap();
        assert_eq!(seen, ["a", "data:image/png;base64,AA==", "c"]);
        assert_eq!(out, r#"<img srcset="local/1, local/2 2x, local/3 3x"/>"#);
    }

    #[test]
    fn skips_invalid_media_cards_and_propagates_fatal_errors() {
        let (lake, text) = rewrite(
            r#"<p>前<card name="image" value="data:%7B"/>后<img src="missing"><img srcset="bad 1x, good 2x"/><card name="file" value='data:{"name":"附件.pdf"}'></card></p>"#,
            |src, _| Ok(if src == "good" {"local".into()} else {String::new()}),
            |_| None
        ).unwrap();
        assert_eq!(lake, r#"<p>前后<img srcset="local 2x"/>附件.pdf</p>"#);
        assert_eq!(text, "前后附件.pdf");
        assert_eq!(
            rewrite("<img src='a'>", |_, _| Err("中止".into()), |_| None),
            Err("中止".into())
        );
    }
}
