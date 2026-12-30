use super::{Action, DbResult, Request};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
use quick_xml::{escape::escape, events::Event as Xml, Reader};
use regex::{Captures, Regex, RegexBuilder};
use std::ops::Range;

pub(super) struct Matcher {
    pattern: Option<Regex>,
    value: String,
    regex: bool,
    code: bool,
}

impl Matcher {
    pub(super) fn new(req: &Request) -> DbResult<Self> {
        let opts = &req.options;
        let pattern = if !matches!(req.action, Action::Replace | Action::Rename) {
            None
        } else if opts.find.is_empty() {
            if req.action == Action::Replace {
                return Err("请填写查找内容".into());
            }
            None
        } else {
            let source = if opts.regex {
                opts.find.clone()
            } else {
                regex::escape(&opts.find)
            };
            let pattern = RegexBuilder::new(&source)
                .case_insensitive(!opts.sensitive)
                .build()?;
            if pattern.is_match("") {
                return Err("正则表达式不能匹配空文本".into());
            }
            Some(pattern)
        };
        Ok(Self {
            pattern,
            value: opts.replacement.clone(),
            regex: opts.regex,
            code: opts.code,
        })
    }

    fn replace(&self, s: &str, quote: fn(&str) -> String) -> String {
        let Some(pattern) = &self.pattern else {
            return s.into();
        };
        pattern
            .replace_all(s, |caps: &Captures| {
                if !self.regex {
                    return quote(&self.value);
                }
                let mut replacement = String::new();
                caps.expand(&self.value, &mut replacement);
                quote(&replacement)
            })
            .into_owned()
    }

    pub(super) fn rename(&self, req: &Request, index: usize, title: &str) -> DbResult<String> {
        let opts = &req.options;
        let number = if opts.number > 0 {
            let n = opts.start.checked_add(index).ok_or("编号过大")?;
            format!("{n:0width$}", width = opts.number.min(10))
        } else {
            String::new()
        };
        let stem = if opts.name.is_empty() {
            self.replace(title, str::to_owned)
        } else {
            opts.name.clone()
        };
        let name = format!("{}{number}{stem}{}", opts.prefix, opts.suffix);
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.contains(['\r', '\n', '\0']) {
            return Err("请输入有效的名称".into());
        }
        Ok(trimmed.to_owned())
    }

    pub(super) fn markdown(&self, source: &str) -> String {
        let mut output = String::new();
        let mut last = 0;
        let mut protected = 0usize;
        let mut code = false;
        let mut apply = |range: Range<usize>, verbatim: bool| {
            if range.start < last {
                return;
            }
            let value = &source[range.clone()];
            if !self.pattern.as_ref().is_some_and(|p| p.is_match(value)) {
                return;
            }
            output.push_str(&source[last..range.start]);
            output.push_str(&self.replace(
                value,
                if verbatim {
                    str::to_owned
                } else {
                    markdown_escape
                },
            ));
            last = range.end;
        };
        let mut auto = false;
        for (event, range) in parse(source).into_offset_iter() {
            match event {
                Event::Start(Tag::MetadataBlock(_) | Tag::Image { .. }) => protected += 1,
                Event::End(TagEnd::MetadataBlock(_) | TagEnd::Image) => {
                    protected = protected.saturating_sub(1)
                }
                Event::Start(Tag::Link { link_type, .. }) => {
                    auto = matches!(link_type, LinkType::Autolink | LinkType::Email)
                }
                Event::End(TagEnd::Link) => auto = false,
                Event::Start(Tag::CodeBlock(_)) => code = true,
                Event::End(TagEnd::CodeBlock) => code = false,
                Event::Text(value) if protected == 0 && !auto && (!code || self.code) => {
                    // Escapes, entities and normalized spans must stay byte-for-byte intact.
                    if &source[range.clone()] == value.as_ref() {
                        apply(range, code);
                    }
                }
                Event::Code(_) if self.code && protected == 0 => {
                    let raw = &source[range.clone()];
                    let width = raw.len() - raw.trim_start_matches(char::from(96)).len();
                    if width * 2 <= raw.len() {
                        apply(range.start + width..range.end - width, true)
                    }
                }
                _ => {}
            }
        }
        output.push_str(&source[last..]);
        output
    }

    // Work directly on byte ranges; reserializing Lake would normalize attributes,
    // encoded cards, anchors, and internal document IDs.
    pub(super) fn lake(&self, source: &str) -> DbResult<(String, String)> {
        let mut reader = Reader::from_str(source);
        let config = reader.config_mut();
        config.check_end_names = false;
        config.allow_unmatched_ends = true;
        config.allow_dangling_amp = true;
        let mut output = String::new();
        let mut plain = String::new();
        let mut last = 0;
        let mut skip = 0usize;
        let protected = |name: &str| {
            matches!(name, "card" | "script" | "style" | "meta")
                || (!self.code && matches!(name, "pre" | "code"))
        };
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event()?;
            let end = reader.buffer_position() as usize;
            match event {
                Xml::Start(tag) if protected(tag.name().0) && tag.name().0 != "meta" => skip += 1,
                Xml::End(tag) => {
                    if protected(tag.name().0) && tag.name().0 != "meta" {
                        skip = skip.saturating_sub(1);
                    }
                    if matches!(
                        tag.name().0,
                        "p" | "div"
                            | "li"
                            | "td"
                            | "tr"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "pre"
                    ) {
                        plain.push('\n')
                    }
                }
                Xml::Text(_) | Xml::GeneralRef(_) => {
                    let raw = &source[start..end];
                    let replaced = if skip == 0 && matches!(event, Xml::Text(_)) {
                        self.replace(raw, |s| escape(s).into_owned())
                    } else {
                        raw.to_owned()
                    };
                    if raw != replaced {
                        output.push_str(&source[last..start]);
                        output.push_str(&replaced);
                        last = end;
                    }
                    plain.push_str(
                        &quick_xml::escape::unescape(&replaced).unwrap_or(replaced.as_str().into()),
                    );
                }
                Xml::Eof => break,
                _ => {}
            }
        }
        output.push_str(&source[last..]);
        Ok((output, plain))
    }
}

fn markdown_escape(s: &str) -> String {
    let mut output = String::new();
    for ch in s.chars() {
        if ch.is_ascii_punctuation() {
            output.push('\\');
        }
        output.push(ch);
    }
    output
}

fn parse(source: &str) -> Parser<'_> {
    Parser::new_ext(
        source,
        Options::ENABLE_TABLES
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
            | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_MATH,
    )
}

pub(super) fn preview(title: &str, next_title: &str, before: &str, after: &str) -> String {
    if next_title != title {
        return format!("{title} → {next_title}");
    }
    let pos = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .count()
        .saturating_sub(12);
    let snippet = |s: &str| {
        s.chars()
            .skip(pos)
            .take(42)
            .collect::<String>()
            .replace('\n', " ")
    };
    format!("{title} · {} → {}", snippet(before), snippet(after))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn matcher() -> Matcher {
        Matcher {
            pattern: Some(Regex::new("foo").unwrap()),
            value: "bar".into(),
            regex: false,
            code: false,
        }
    }

    #[test]
    fn markdown_keeps_paths_metadata_code_and_html() {
        let source =
            "---\ntitle: foo\n---\n**foo** [foo](foo.md) ![foo](foo.png)\n\n~~~\nfoo\n~~~\n";
        assert_eq!(
            matcher().markdown(source),
            source.replace("**foo** [foo]", "**bar** [bar]")
        );
    }

    #[test]
    fn lake_preserves_cards_ids_and_code() {
        let source = "<p id=\"foo\">foo&amp;foo<code>foo</code><card value=\"foo\"/></p>";
        assert_eq!(
            matcher().lake(source).unwrap().0,
            source.replace(">foo&amp;foo", ">bar&amp;bar")
        );
    }
}
