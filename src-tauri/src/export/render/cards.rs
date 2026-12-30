use super::{attr, markdown, number, BytesStart, DbResult, Renderer};
use crate::export::pdf;
use crate::lakebook::decode_card;
use quick_xml::escape::escape;
use serde_json::Value;
use std::fmt::Write;

fn local_image(src: &str) -> bool {
    src.starts_with("qimo://localhost/") || src.starts_with("data:image/")
}

fn field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|&key| value[key].as_str().filter(|s| !s.trim().is_empty()))
}

fn cover(value: &Value) -> Option<(&str, &Value)> {
    value
        .as_str()
        .or_else(|| value["src"].as_str().filter(|src| local_image(src)))
        .or_else(|| value["url"].as_str().filter(|url| local_image(url)))
        .or_else(|| field(value, &["src", "url"]))
        .map(|src| (src, value))
        .or_else(|| value.get("image").and_then(cover))
}

impl Renderer<'_, '_> {
    fn linked_text(
        &mut self,
        out: &mut String,
        src: &str,
        label: &str,
        file: bool,
    ) -> DbResult<()> {
        let url = self.link(src, file.then_some(label))?;
        if let Some(url) = url {
            self.open_link(out, &url);
            self.text(out, if label.is_empty() { src } else { label });
            self.close_link(out, &url);
        } else {
            self.text(out, label);
        }
        Ok(())
    }

    fn image(
        &mut self,
        out: &mut String,
        src: &str,
        alt: &str,
        width: Option<u32>,
        card: Option<&Value>,
    ) -> DbResult<()> {
        let Some(path) = (self.resolve)(src, (!alt.is_empty()).then_some(alt))? else {
            // Never embed an untrusted absolute path or external request.
            let label = if alt.is_empty() { "外部图片" } else { alt };
            return self.linked_text(out, src, label, false);
        };
        if self.pdf {
            let path = match card {
                Some(value) => pdf::image_url(path, value)?,
                None => path,
            };
            let caption = card
                .filter(|value| value["showTitle"] == true)
                .and_then(|value| field(value, &["title"]));
            if caption.is_some() {
                out.push_str("<span class=\"captioned\">");
            }
            write!(out, "<img src=\"{}\" alt=\"{}\"", escape(path), escape(alt))?;
            if let Some(w) = width.filter(|w| *w > 0) {
                write!(out, " width=\"{w}\"")?;
            }
            out.push('>');
            if let Some(text) = caption {
                write!(out, "<span>{}</span></span>", escape(text))?;
            }
        } else {
            out.push_str("![");
            markdown::text(out, alt);
            markdown::destination(out, &path);
        }
        Ok(())
    }

    pub(super) fn image_tag(
        &mut self,
        out: &mut String,
        tag: &BytesStart<'_>,
        name: &str,
    ) -> DbResult<()> {
        if name == "meta" {
            if matches!(
                attr(tag, "name").as_deref(),
                Some("cover" | "coverImage" | "cover-image")
            ) {
                if let Some(raw) = attr(tag, "content") {
                    if let Some((src, card)) = decode_card(&raw).as_ref().and_then(cover) {
                        self.image(out, src, "封面", None, Some(card))?;
                    } else {
                        self.image(out, &raw, "封面", None, None)?;
                    }
                }
            }
            return Ok(());
        }
        let alt = attr(tag, "alt").unwrap_or_default();
        let width = number(tag, "width");
        // A lazy placeholder may be remote even when the original is local.
        // Pick one original per displayed image, without exporting each preview.
        let mut fallback = None;
        for key in [
            "data-original",
            "data-original-src",
            "data-origin-src",
            "src",
            "data-lake-src",
            "data-src",
        ] {
            if let Some(src) = attr(tag, key).filter(|s| !s.is_empty()) {
                if local_image(&src) {
                    return self.image(out, &src, &alt, width, None);
                }
                fallback.get_or_insert(src);
            }
        }
        for key in ["srcset", "data-srcset"] {
            if let Some(set) = attr(tag, key) {
                if let Some(src) = set.split_whitespace().find(|s| local_image(s)) {
                    return self.image(out, src.trim_end_matches(','), &alt, width, None);
                }
            }
        }
        if let Some(src) = fallback {
            return self.image(out, &src, &alt, width, None);
        }
        self.text(out, &alt);
        Ok(())
    }

    pub(super) fn card(&mut self, out: &mut String, tag: &BytesStart<'_>) -> DbResult<()> {
        let name = attr(tag, "name").unwrap_or_default();
        let raw = attr(tag, "value").unwrap_or_default();
        let value = decode_card(&raw).unwrap_or_default();
        let block = attr(tag, "type").as_deref() == Some("block");
        let title = field(&value["detail"], &["title"])
            .or_else(|| {
                field(
                    &value,
                    &["title", "name", "fileName", "text", "label", "alt"],
                )
            })
            .unwrap_or("");
        let src = field(&value, &["src", "url"]);
        if block && !self.pdf {
            markdown::paragraph(out);
        }
        match name.as_ref() {
            "image" | "cover" => {
                let (src, card) = cover(&value).ok_or("无法解析图片卡片")?;
                let url = match field(&value, &["link"]) {
                    Some(link) => self.link(link, None)?,
                    None => None,
                };
                if let Some(url) = &url {
                    self.open_link(out, url);
                }
                let width = value["width"].as_u64().and_then(|n| u32::try_from(n).ok());
                self.image(out, src, title, width, Some(card))?;
                if let Some(url) = &url {
                    self.close_link(out, url);
                }
            }
            "file" | "attachment" | "localdoc" => {
                let name = field(&value, &["name", "fileName", "title"]).unwrap_or("附件");
                if let Some(link) =
                    src.filter(|link| !link.is_empty() && value["status"] != "error")
                {
                    self.linked_text(out, link, name, true)?;
                } else {
                    self.text(out, &format!("〔附件未上传：{name}〕"));
                }
            }
            "codeblock" => {
                let code = value["code"].as_str().ok_or("无法解析代码块")?;
                let language = field(&value, &["mode", "language"]).unwrap_or("");
                if self.pdf {
                    write!(out, "<pre><code>{}</code></pre>", escape(code))?;
                } else {
                    markdown::code(out, code, Some(language));
                }
            }
            "checkbox" => {
                self.checkbox(
                    out,
                    value == true || value["checked"] == true || value == "true",
                );
            }
            "hr" => self.rule(out),
            "math" | "formula" => {
                if let Some(source) = field(&value, &["code", "formula", "value", "latex", "text"])
                {
                    if self.pdf {
                        write!(out, "<code>{}</code>", escape(source))?;
                    } else {
                        let mark = if block { "$$" } else { "$" };
                        write!(out, "{mark}{source}{mark}")?;
                    }
                }
            }
            _ => {
                let mut illustrated = false;
                for key in ["cover", "coverUrl", "coverImage", "poster"] {
                    if let Some((src, card)) = cover(&value[key]) {
                        self.image(out, src, title, None, Some(card))?;
                        illustrated = true;
                    }
                }
                if let Some(link) = field(&value, &["link", "href", "url", "src"]) {
                    self.linked_text(out, link, title, false)?;
                } else if !title.is_empty() {
                    self.text(out, title);
                } else if let Some(text) =
                    field(&value, &["content", "value", "code"]).or_else(|| value.as_str())
                {
                    self.text(out, text);
                } else if !illustrated {
                    self.text(out, &format!("〔{name}〕"));
                }
            }
        }
        if block && !self.pdf {
            markdown::paragraph(out);
        }
        Ok(())
    }
}
