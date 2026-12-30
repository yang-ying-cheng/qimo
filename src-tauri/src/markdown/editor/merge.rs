use super::{Range, Resources, Result};
use crate::lakebook::decode_card;
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use std::collections::HashMap;

struct Block<'a> {
    key: Option<String>,
    html: &'a str,
}

fn literal(html: &str) -> Option<String> {
    let mut reader = Reader::from_str(html);
    let Event::Start(tag) = reader.read_event().ok()? else {
        return None;
    };
    if tag.name().0 != "card" {
        return None;
    }
    let value = tag
        .html_attributes()
        .flatten()
        .find(|a| a.key.0 == "value")?;
    Some(decode_card(&value.value)?["code"].as_str()?.to_owned())
}

fn key(tag: &BytesStart<'_>) -> Option<String> {
    let attr = |name| {
        tag.html_attributes()
            .flatten()
            .find(|a| a.key.0 == name)
            .map(|a| a.value.into_owned())
    };
    match tag.name().0 {
        "card" => Some(decode_card(&attr("value")?)?["id"].as_str()?.to_owned()),
        "ol" | "ul" => attr("list").or_else(|| attr("id")),
        _ => attr("id").or_else(|| attr("data-lake-id")),
    }
}

fn blocks(lake: &str) -> Result<Vec<Block<'_>>> {
    let mut reader = Reader::from_str(lake);
    // Lake writes HTML void elements, e.g. <col width="375"> in tables.
    // read_to_end still requires the matching outer block to close.
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_dangling_amp = true;
    let mut result: Vec<Block<'_>> = Vec::new();
    let mut from = 0;
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event().map_err(|_| "富文本标记不完整")?;
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Eof => break,
            Event::Text(t) if t.trim().is_empty() => continue,
            Event::Start(tag) | Event::Empty(tag) => {
                let key = key(&tag);
                if !empty {
                    reader
                        .read_to_end(tag.name())
                        .map_err(|_| "富文本段落未闭合")?;
                }
                let end = reader.buffer_position() as usize;
                if let Some(last) = result.last_mut() {
                    if matches!(tag.name().0, "ul" | "ol") && key.is_some() && last.key == key {
                        last.html = &lake[from..end];
                        continue;
                    }
                }
                from = start;
                result.push(Block {
                    key,
                    html: &lake[start..end],
                });
            }
            _ => return Err("无法确认段落边界，已保留原文件".into()),
        }
    }
    Ok(result)
}

// Lake renders both soft and hard breaks as <br>. Align lines before
// applying edits so repeated text in another line can never win a match.
fn patch(raw: &str, before: &str, after: &str) -> String {
    if before == after {
        return raw.to_owned();
    }
    if raw == before || before.is_empty() || after.is_empty() {
        return after.to_owned();
    }

    // A setext underline belongs to the heading, not to an editable line.
    if let Some((title, marker)) = raw.rsplit_once('\n') {
        let prefix = match marker.trim().as_bytes() {
            [b'=', rest @ ..] if rest.iter().all(|&b| b == b'=') => "# ",
            [b'-', rest @ ..] if rest.iter().all(|&b| b == b'-') => "## ",
            _ => "",
        };
        if !prefix.is_empty() && before.starts_with(prefix) && after.starts_with(prefix) {
            let mut text = patch_lines(title, &before[prefix.len()..], &after[prefix.len()..]);
            text.push_str(&raw[title.len()..]);
            return text;
        }
    }
    patch_lines(raw, before, after)
}

fn patch_lines(raw: &str, mut old: &str, mut new: &str) -> String {
    let mut source = raw;
    if source.split('\n').count() != old.split('\n').count() {
        return new.to_owned();
    }

    // Keep unchanged lines on both sides even if the edit added a line
    // inside a fenced block, or removed a line from a paragraph.
    let mut prefix = "";
    let mut suffix = "";
    while let (Some((_, s)), Some((a, b)), Some((c, d))) = (
        source.split_once('\n'),
        old.split_once('\n'),
        new.split_once('\n'),
    ) {
        if a != c {
            break;
        }
        prefix = &raw[..raw.len() - s.len()];
        (source, old, new) = (s, b, d);
    }
    while let (Some((s, _)), Some((a, b)), Some((c, d))) = (
        source.rsplit_once('\n'),
        old.rsplit_once('\n'),
        new.rsplit_once('\n'),
    ) {
        if b != d {
            break;
        }
        suffix = &raw[prefix.len() + s.len()..];
        (source, old, new) = (s, a, c);
    }

    let mut out = String::with_capacity(raw.len());
    out.push_str(prefix);
    let mut source = source.split('\n');
    let mut old = old.split('\n');
    let mut new = new.split('\n').peekable();
    while let Some(mut edited) = new.next() {
        let more = new.peek().is_some();
        if let (Some(line), Some(mut original)) = (source.next(), old.next()) {
            if (more || !suffix.is_empty())
                && !line.ends_with("  ")
                && original.ends_with("  ")
                && edited.ends_with("  ")
            {
                original = &original[..original.len() - 2];
                edited = &edited[..edited.len() - 2];
            }
            patch_line(&mut out, line, original, edited);
        } else {
            out.push_str(edited);
        }
        if more {
            out.push('\n');
        }
    }
    out.push_str(suffix);
    out
}

fn patch_line(out: &mut String, raw: &str, before: &str, after: &str) {
    if before == after {
        out.push_str(raw);
        return;
    }
    if raw == before || before.is_empty() || after.is_empty() {
        out.push_str(after);
        return;
    }
    let start: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let common: usize = before[start..]
        .chars()
        .rev()
        .zip(after[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    let end = before.len() - common;
    let removed = &before[start..end];

    // Preserve noncanonical markup only when an entire side of the edit
    // agrees with the source. Never search for the nearest occurrence.
    let matches = |source: &str, rendered: &str| {
        source
            .bytes()
            .zip(rendered.bytes())
            .all(|(a, b)| a == b || (a == b'_' && b == b'*'))
    };
    let left = raw
        .get(..end)
        .filter(|s| end > 0 && s.ends_with(removed) && matches(s, &before[..end]))
        .map(|_| start);
    let right = raw.len().checked_sub(before.len() - start).filter(|&i| {
        start < before.len()
            && raw
                .get(i..)
                .is_some_and(|s| s.starts_with(removed) && matches(s, &before[start..]))
    });
    let pos = match (left, right) {
        (Some(l), Some(r)) if l != r => None,
        _ => left.or(right),
    };
    if let Some(i) = pos {
        out.push_str(&raw[..i]);
        out.push_str(&after[start..after.len() - common]);
        out.push_str(&raw[i + removed.len()..]);
    } else {
        out.push_str(after);
    }
}

pub(super) fn apply(
    text: &str,
    ranges: &[Range<usize>],
    resources: &Resources<'_>,
    baseline: &str,
    lake: &str,
) -> Result<String> {
    if baseline == lake {
        return Ok(text.to_owned());
    }
    let old = blocks(baseline)?;
    let current = blocks(lake)?;
    let mut out = String::with_capacity(text.len());
    if ranges.is_empty() {
        out.push_str(text);
        for block in current {
            let value = resources.render(block.html)?;
            if !value.is_empty() {
                separate(&mut out);
                out.push_str(value.trim_end_matches('\n'));
            }
        }
        return Ok(out);
    }
    if ranges.len() != old.len() {
        return Err("编辑器拆分了原文结构，无法安全回写，请保留原文件并使用源码模式".into());
    }
    let mut ids: HashMap<_, _> = old
        .iter()
        .enumerate()
        .filter_map(|(i, block)| Some((block.key.as_deref()?, i)))
        .collect();
    let mut previous = None;
    let mut used = vec![false; ranges.len()];
    out.push_str(&text[..ranges[0].start]);
    for (position, block) in current.iter().enumerate() {
        let index = block
            .key
            .as_deref()
            .and_then(|id| ids.remove(id))
            .or_else(|| {
                (old.len() == current.len() && old[position].key.is_none()).then_some(position)
            });
        if position > 0 {
            if let (Some(prev), Some(i)) = (previous, index) {
                if prev + 1 == i {
                    out.push_str(&text[ranges[i - 1].end..ranges[i].start]);
                    used[i] = true;
                } else {
                    separate(&mut out);
                }
            } else {
                separate(&mut out);
            }
        }
        if let Some(i) = index {
            let raw = &text[ranges[i].clone()];
            if block.html == old[i].html {
                out.push_str(raw);
            } else if block
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("qm-source-"))
            {
                out.push_str(&literal(block.html).ok_or("无法还原嵌套的 Markdown 结构")?);
            } else {
                let before = resources.render(old[i].html)?;
                let after = resources.render(block.html)?;
                out.push_str(&patch(
                    raw,
                    before.trim_end_matches('\n'),
                    after.trim_end_matches('\n'),
                ));
            }
        } else {
            out.push_str(resources.render(block.html)?.trim_end_matches('\n'));
        }
        previous = index;
    }
    // Definitions live between blocks, independent of either neighbour. Keep
    // them even when one neighbour is moved or removed.
    for i in 1..ranges.len() {
        if !used[i] {
            let gap = &text[ranges[i - 1].end..ranges[i].start];
            if !gap.trim().is_empty() {
                separate(&mut out);
                out.push_str(gap.trim_matches('\n'));
            }
        }
    }
    out.push_str(&text[ranges.last().unwrap().end..]);
    Ok(out)
}

fn separate(out: &mut String) {
    if !out.is_empty() && !out.ends_with("\n\n") {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
}
