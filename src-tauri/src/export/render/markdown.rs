use super::{number, BytesStart, DbResult, Renderer, Scope};
use std::fmt::Write;

pub(super) fn text(out: &mut String, text: &str) {
    // The editor stores literal text. A pasted Markdown example must remain
    // text, especially when it contains an image URL or an HTML element.
    for ch in text.chars() {
        match ch {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\\' | '*' | '_' | '[' | ']' | '~' | '`' | '$' => {
                out.push('\\');
                out.push(ch);
            }
            '#' | '-' | '+' | '=' if out.is_empty() || out.ends_with('\n') => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
}

pub(super) fn destination(out: &mut String, url: &str) {
    out.push_str("](");
    for ch in url.chars() {
        match ch {
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            ' ' => out.push_str("%20"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            '|' => out.push_str("%7C"),
            _ if ch.is_control() => continue,
            _ => out.push(ch),
        }
    }
    out.push(')');
}

pub(super) fn line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

pub(super) fn paragraph(out: &mut String) {
    line(out);
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
}

pub(super) fn code(out: &mut String, source: &str, language: Option<&str>) {
    let mut longest = 0;
    let mut run = 0;
    for b in source.bytes() {
        run = if b == b'`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let ticks = "`".repeat((longest + 1).max(if language.is_some() { 3 } else { 1 }));
    if let Some(language) = language {
        paragraph(out);
        out.push_str(&ticks);
        if language
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-._#".contains(c))
        {
            out.push_str(language);
        }
        out.push('\n');
        out.push_str(source);
        line(out);
        out.push_str(&ticks);
        paragraph(out);
    } else {
        let pad = if source.starts_with([' ', '`']) || source.ends_with([' ', '`']) {
            " "
        } else {
            ""
        };
        write!(out, "{ticks}{pad}{source}{pad}{ticks}").unwrap();
    }
}

impl Renderer<'_, '_> {
    pub(super) fn markdown(
        &mut self,
        out: &mut String,
        name: &str,
        tag: &BytesStart<'_>,
        mut scope: Scope,
        parent: &mut Scope,
        empty: bool,
    ) -> DbResult<()> {
        match name {
            "pre" | "code" => {
                scope.verbatim = true;
                let mut content = String::new();
                self.children(&mut content, name, scope)?;
                code(out, &content, (name == "pre").then_some(""));
            }
            "ol" | "ul" => {
                // Lake writes adjacent lists with an explicit indent level,
                // while imported Markdown can still have ordinary nested lists.
                scope.list_indent = number(tag, "data-lake-indent").unwrap_or(0).min(32);
                scope.list_number = (name == "ol").then(|| number(tag, "start").unwrap_or(1));
                line(out);
                self.children(out, name, scope)?;
                line(out);
            }
            "li" => {
                let mut content = String::new();
                self.children(&mut content, name, scope)?;
                let indent = "    ".repeat(parent.list_indent as usize);
                line(out);
                out.push_str(&indent);
                if let Some(n) = &mut parent.list_number {
                    write!(out, "{n}. ")?;
                    *n = n.saturating_add(1);
                } else {
                    out.push_str("- ");
                }
                let mut lines = content.trim().lines();
                let first = lines.next().unwrap_or_default();
                if let Some(task) = first.strip_prefix("☑ ") {
                    write!(out, "[x] {task}")?;
                } else if let Some(task) = first.strip_prefix("☐ ") {
                    write!(out, "[ ] {task}")?;
                } else {
                    out.push_str(first);
                }
                for part in lines {
                    write!(out, "\n{indent}    {part}")?;
                }
                line(out);
            }
            "blockquote" => {
                let mut content = String::new();
                self.children(&mut content, name, scope)?;
                paragraph(out);
                for part in content.trim().lines() {
                    writeln!(out, "> {part}")?;
                }
                paragraph(out);
            }
            "table" => {
                let was_first = std::mem::replace(&mut self.first_row, true);
                paragraph(out);
                self.children(out, name, scope)?;
                paragraph(out);
                self.first_row = was_first;
            }
            "tr" => {
                out.push('|');
                let columns = self.children(out, name, scope)?;
                line(out);
                if self.first_row {
                    out.push('|');
                    out.push_str(&" --- |".repeat(columns));
                    out.push('\n');
                    self.first_row = false;
                }
            }
            "td" | "th" => {
                let mut cell = String::new();
                if !empty {
                    self.children(&mut cell, name, scope)?;
                }
                out.push(' ');
                for (index, part) in cell.trim().lines().enumerate() {
                    if index > 0 {
                        out.push_str("<br>");
                    }
                    let part = part.trim_end();
                    if part.contains('|') {
                        out.push_str(&part.replace('|', "\\|"));
                    } else {
                        out.push_str(part);
                    }
                }
                let count = number(tag, "colspan").unwrap_or(1).clamp(1, 128) as usize;
                parent.columns += count;
                for _ in 0..count {
                    out.push_str(" |");
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                paragraph(out);
                out.push_str(&"#".repeat((name.as_bytes()[1] - b'0') as usize));
                out.push(' ');
                self.children(out, name, scope)?;
                paragraph(out);
            }
            "p" | "div" | "article" | "section" | "details" | "summary" | "figure"
            | "figcaption" => {
                paragraph(out);
                self.children(out, name, scope)?;
                paragraph(out);
            }
            _ => {
                let (left, right) = match name {
                    "strong" | "b" => ("**", "**"),
                    "em" | "i" => ("*", "*"),
                    "s" | "del" | "strike" => ("~~", "~~"),
                    "mark" => ("==", "=="),
                    "sub" => ("<sub>", "</sub>"),
                    "sup" => ("<sup>", "</sup>"),
                    "u" => ("<u>", "</u>"),
                    _ => ("", ""),
                };
                out.push_str(left);
                self.children(out, name, scope)?;
                out.push_str(right);
            }
        }
        Ok(())
    }
}
