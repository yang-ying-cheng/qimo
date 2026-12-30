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

// A text edit may share a block with noncanonical syntax, for instance
// "__strong__", a setext heading or a tilde fence. Apply only the changed run
// when the surrounding text identifies its location in the source.
fn patch(raw: &str, before: &str, after: &str) -> String {
    if before == after {
        return raw.to_owned();
    }
    if raw == before || before.is_empty() || after.is_empty() {
        return after.to_owned();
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
    let added = &after[start..after.len() - common];
    let mut result = raw.to_owned();
    let index = if end > 0 && raw.starts_with(&before[..end]) {
        start
    } else if start < before.len() && raw.ends_with(&before[start..]) {
        raw.len() - before[start..].len()
    } else {
        // Prefer the closest matching context, never guess between duplicates.
        let context = |(a, b): &(char, char)| a == b || (*a == '_' && *b == '*');
        let mut best = None;
        let mut score = 0;
        for (i, _) in raw.match_indices(removed) {
            let left = raw[..i]
                .chars()
                .rev()
                .zip(before[..start].chars().rev())
                .take(24)
                .take_while(context)
                .count();
            let right = raw[i + removed.len()..]
                .chars()
                .zip(before[end..].chars())
                .take(24)
                .take_while(context)
                .count();
            let n = left + right;
            if n > score {
                score = n;
                best = Some(i);
            } else if n == score {
                best = None;
            }
        }
        // Structural edits such as converting a list to a quote require a new
        // serialization of this block only.
        let Some(i) = best else {
            return after.to_owned();
        };
        i
    };
    result.replace_range(index..index + removed.len(), added);
    result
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
