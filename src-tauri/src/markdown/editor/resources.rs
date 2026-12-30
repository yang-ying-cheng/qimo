//! Keep a source token per occurrence. Two images may point to the same file
//! with different escaping, labels, titles or reference definitions.
use crate::{export::render::render, lakebook::encode_card};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use pulldown_cmark::{Event, Options, Parser, Tag};
use quick_xml::escape::escape;
use serde_json::json;
use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf},
};

const MARKER: &str = "https://qimo.invalid/markdown/";
const NEW_WIKI: &str = "https://qimo.invalid/new-wiki/";
const FILE: &str = "qimo-file://localhost/";
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

enum Source<'a> {
    Image {
        raw: &'a str,
        url: Option<String>,
        remote: Option<String>,
    },
    Link {
        raw: &'a str,
        src: String,
    },
}

pub(super) struct Resources<'a> {
    id: &'a str,
    root: &'a str,
    path: &'a str,
    prefix: String,
    sources: Vec<Source<'a>>,
}

impl<'a> Resources<'a> {
    pub(super) fn new(id: &'a str, root: &'a str, path: &'a str) -> Self {
        Self {
            id,
            root,
            path,
            prefix: format!("{FILE}{id}/"),
            sources: Vec::new(),
        }
    }

    // Normalize lexically. The native image handler checks permissions, file
    // type and symlinks on demand; opening a note does no per-image file I/O.
    fn local(&self, src: &str) -> Option<String> {
        let src = src.trim().split(['?', '#']).next()?;
        if src.is_empty() || src.starts_with("//") || src.contains('\\') {
            return None;
        }
        let path = if src.split('/').next()?.contains(':') {
            if !src.starts_with("file:") {
                return None;
            }
            tauri::Url::parse(src).ok()?.to_file_path().ok()?
        } else {
            PathBuf::from(percent_decode_str(src).decode_utf8().ok()?.as_ref())
        };
        let joined = if path.is_absolute() {
            path.strip_prefix(self.root).ok()?.to_path_buf()
        } else {
            Path::new(self.path).parent()?.join(path)
        };
        let mut file = PathBuf::new();
        for component in joined.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir if file.pop() => {}
                Component::Normal(name) if !name.as_encoded_bytes().starts_with(b".") => {
                    file.push(name)
                }
                _ => return None,
            }
        }
        file.file_name()?;
        Some(format!(
            "{}{}?md={}",
            self.prefix,
            utf8_percent_encode(file.to_str()?, PATH),
            self.sources.len()
        ))
    }

    pub(super) fn image(&mut self, src: &str, alt: &str, raw: &'a str) -> String {
        let url = self.local(src);
        let html = if let Some(src) = &url {
            let value = encode_card(&json!({"src":src, "status":"done", "title":alt}));
            format!(r#"<card type="inline" name="image" value="{value}"></card>"#)
        } else {
            let label = if alt.is_empty() { "图片" } else { alt };
            format!(
                r#"<a href="{MARKER}{}">〔{}〕</a>"#,
                self.sources.len(),
                escape(label)
            )
        };
        let remote = src.starts_with("http://") || src.starts_with("https://");
        self.sources.push(Source::Image {
            raw,
            url,
            remote: remote.then(|| src.to_owned()),
        });
        html
    }

    pub(super) fn link(&mut self, src: &str, raw: &'a str) -> String {
        let url = format!("{MARKER}{}", self.sources.len());
        self.sources.push(Source::Link {
            raw,
            src: src.to_owned(),
        });
        url
    }

    pub(super) fn into_links(self) -> std::collections::HashMap<String, String> {
        self.sources
            .into_iter()
            .enumerate()
            .filter_map(|(i, item)| match item {
                Source::Link { src, .. }
                | Source::Image {
                    remote: Some(src), ..
                } => Some((format!("{MARKER}{i}"), src)),
                _ => None,
            })
            .collect()
    }

    // New inserts and replacements carry no source token. A paste may also
    // come from another note in this folder, so compute a real relative path.
    fn relative(&self, path: &str) -> Option<String> {
        let path = percent_decode_str(path).decode_utf8().ok()?;
        if path
            .split('/')
            .any(|s| s.is_empty() || s.starts_with('.') || s.contains(['\0', '\\']))
        {
            return None;
        }
        let mut parent = Path::new(self.path).parent()?;
        let file = Path::new(path.as_ref());
        let mut relative = String::new();
        while !file.starts_with(parent) {
            parent = parent.parent()?;
            relative.push_str("../");
        }
        let suffix = file.strip_prefix(parent).ok()?.to_str()?;
        relative.push_str(&utf8_percent_encode(suffix, PATH).to_string());
        Some(relative)
    }

    fn resolve(&self, src: &str) -> crate::store::DbResult<Option<String>> {
        if let Some(path) = src.strip_prefix(&self.prefix) {
            let (path, query) = path.split_once('?').unwrap_or((path, ""));
            if let Some(index) = query
                .strip_prefix("md=")
                .and_then(|s| s.parse::<usize>().ok())
            {
                if let Some(Source::Image { url: Some(url), .. }) = self.sources.get(index) {
                    if url == src {
                        return Ok(Some(format!("{MARKER}{index}")));
                    }
                }
            }
            return Ok(Some(self.relative(path).ok_or("本地图片路径无效")?));
        }
        if let Some(index) = src.strip_prefix(MARKER) {
            if index
                .parse::<usize>()
                .ok()
                .is_some_and(|i| i < self.sources.len())
            {
                return Ok(Some(src.to_owned()));
            }
        }
        if src.starts_with("https://qimo.invalid/") || src.starts_with("qimo://") {
            if let Some(dest) = crate::references::markdown_destination(self.id, self.path, src) {
                return Ok(Some(
                    if src
                        .split('#')
                        .next()
                        .is_some_and(|s| s.ends_with("?wiki=1"))
                    {
                        format!("{NEW_WIKI}{dest}")
                    } else {
                        dest
                    },
                ));
            }
        }
        if src.starts_with("qimo-file:")
            || src.starts_with("qimo:")
            || src.starts_with("https://qimo.invalid/")
        {
            return Err("本地引用无效，请检查图片或链接".into());
        }
        Ok(None)
    }

    pub(super) fn render(&self, lake: &str) -> Result<String, String> {
        let markdown =
            render(lake, false, |src, _| self.resolve(src)).map_err(|e| e.to_string())?;
        if !markdown.contains(MARKER) && !markdown.contains(NEW_WIKI) {
            return Ok(markdown);
        }

        // Read actual Markdown ranges rather than finding the preceding '[':
        // alt text can contain escaped brackets, and a link can wrap an image.
        let mut edits: Vec<(_, Cow<'_, str>)> = Vec::new();
        for (event, span) in Parser::new_ext(&markdown, Options::ENABLE_TABLES).into_offset_iter() {
            let Event::Start(Tag::Image { dest_url, .. } | Tag::Link { dest_url, .. }) = event
            else {
                continue;
            };
            if let Some(url) = dest_url.strip_prefix(NEW_WIKI) {
                let raw = &markdown[span.clone()];
                let label = raw
                    .get(1..raw.len().saturating_sub(dest_url.len() + 3))
                    .ok_or("无法识别文档链接")?;
                edits.push((span, format!("[[{url}|{label}]]").into()));
                continue;
            }
            let Some(index) = dest_url.strip_prefix(MARKER) else {
                continue;
            };
            let token = index
                .parse::<usize>()
                .ok()
                .and_then(|i| self.sources.get(i))
                .ok_or("本地引用已失效")?;
            match token {
                Source::Image { raw, .. } => edits.push((span, (*raw).into())),
                Source::Link { raw, src } => {
                    let label = markdown[span.clone()]
                        .strip_suffix(')')
                        .and_then(|s| s.strip_suffix(dest_url.as_ref()))
                        .and_then(|s| s.strip_suffix('('))
                        .filter(|s| s.starts_with('[') && s.ends_with(']'))
                        .ok_or("无法识别本地链接")?;
                    let end = span.start + label.len();
                    if let Some(wiki) = raw.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
                        let (url, old) = wiki.split_once('|').unwrap_or((wiki, wiki));
                        let text = &label[1..label.len() - 1];
                        if text == old {
                            edits.push((span, (*raw).into()));
                        } else {
                            edits.push((span, format!("[[{url}|{text}]]").into()));
                        }
                    } else if let Some(close) = label_end(raw) {
                        let suffix = &raw[close..];
                        if matches!(suffix, "" | "[]") && label != &raw[..close] {
                            // A shortcut reference needs its old key after the label changes.
                            edits.push((end..span.end, (&raw[..close]).into()));
                        } else {
                            edits.push((end..span.end, suffix.into()));
                        }
                    } else if raw.starts_with('<')
                        && &label[1..label.len() - 1] == raw.trim_matches(['<', '>'])
                    {
                        edits.push((span, (*raw).into()));
                    } else {
                        edits.push((end + 1..span.end - 1, src.as_str().into()));
                    }
                }
            }
        }
        edits.sort_unstable_by_key(|(range, _)| range.start);
        let mut output = String::with_capacity(markdown.len());
        let mut pos = 0;
        for (range, value) in edits {
            if range.start < pos {
                return Err("图片或链接嵌套无效".into());
            }
            output.push_str(&markdown[pos..range.start]);
            output.push_str(&value);
            pos = range.end;
        }
        output.push_str(&markdown[pos..]);
        if output.contains(MARKER) || output.contains(NEW_WIKI) {
            return Err("无法还原图片或链接，请切换到源码模式".into());
        }
        Ok(output)
    }
}

fn label_end(raw: &str) -> Option<usize> {
    let mut chars = raw.strip_prefix('[')?.char_indices();
    let mut depth = 0;
    while let Some((index, ch)) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '[' => depth += 1,
            ']' if depth == 0 => return Some(index + 2),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wiki_and_standard_document_links_round_trip() {
        let mut resources = Resources::new("folder", "/root", "a/source.md");
        let wiki = resources.link("qimo://wiki/b#节", "[[b#节|别名]]");
        let edited = format!(
            r#"<p>前面 <a href="{wiki}">别名</a> <a href="https://qimo.invalid/files/folder/other.md">标准</a> <a href="https://qimo.invalid/documents/42?wiki=1#test">知识库</a></p>"#
        );
        assert_eq!(
            resources.render(&edited).unwrap(),
            "前面 [[b#节|别名]] [标准](../other.md) [[qimo://documents/42#test|知识库]]\n"
        );
    }

    #[test]
    fn local_images_keep_each_original_syntax_and_link_labels_remain_editable() {
        let mut r = Resources::new("id", "/notes", "子目录/note.md");
        let raw = r#"![原图](../图%20片.png "标题")"#;
        let html = r#"<img width="80" src='../图%20片.png'>"#;
        let a = r.image("../图%20片.png", "原图", raw);
        let b = r.image("../图%20片.png", "", html);
        assert_ne!(a, b);
        assert!(a.contains("qimo-file") && a.contains("%3Fmd%3D0"));
        let link = r.link("../other.md", r#"[旧文字](../other.md "标题")"#);
        let lake = format!(r#"<p>改后{b} {a} <a href="{link}">新文字</a></p>"#);
        assert_eq!(
            r.render(&lake).unwrap(),
            format!("改后{html} {raw} [新文字](../other.md \"标题\")\n")
        );
    }

    #[test]
    fn unsafe_targets_never_load_and_raw_images_survive() {
        let mut r = Resources::new("id", "/notes", "note.md");
        for src in [
            "https://remote/image.png",
            "//remote/image",
            "data:image/png;base64,abc",
            "../outside.png",
            "/notes2/other.jpg",
            "%2E%2E/out.png",
        ] {
            let html = r.image(src, "<script>", "![图][source]");
            assert!(!html.contains(src) && !html.contains("<script>"));
            assert!(html.contains(MARKER));
            assert_eq!(r.render(&html).unwrap(), "![图][source]\n");
        }
    }

    #[test]
    fn inserts_use_relative_paths_and_foreign_roots_fail_closed() {
        let r = Resources::new("id", "/notes", "文档/note.md");
        for (path, expected) in [
            ("%E6%96%87%E6%A1%A3/assets/photo.png", "assets/photo.png"),
            (
                "elsewhere/a%23b%20%281%29.jpg",
                "../elsewhere/a%23b%20%281%29.jpg",
            ),
        ] {
            let image = format!(r#"<img src="{FILE}id/{path}" alt="图">"#);
            assert_eq!(r.render(&image).unwrap(), format!("![图]({expected})\n"));
        }
        for path in ["else/photo.png", "id/%2e%2e/photo.png"] {
            assert!(r.render(&format!(r#"<img src="{FILE}{path}">"#)).is_err());
        }
    }

    #[test]
    fn nested_images_and_reference_labels() {
        let mut r = Resources::new("id", "/notes", "note.md");
        let link = r.link("page.md", "[![img](a.png)](page.md)");
        let img = r.image("a.png", "img", "![img](a.png)");
        let reference = r.link("b.md", "[旧名][]");
        let lake = format!(r#"<a href="{link}">{img}</a> <a href="{reference}">新名</a>"#);
        assert_eq!(
            r.render(&lake).unwrap(),
            "[![img](a.png)](page.md) [新名][旧名]\n"
        );
    }
}
