// A bounded Bloom signature per document avoids a row per character for long notes.
// Tokens consist of Unicode characters and adjacent pairs with ASCII case folding.
// False positives are always checked against the actual text before returning a result.
mod index;
use super::{DbResult, Document, Entry, PAGE_SIZE};
pub(super) use index::Cache;
pub(crate) use index::Candidates;
use rusqlite::{params, Connection};
use std::fmt::Write;

// A small floor keeps common short-note templates from causing the same
// single-character false positive across thousands of near-identical notes.
const MIN_BYTES: usize = 128;
const MAX_BYTES: usize = 64 * 1024;
const SINGLE: u32 = 0x11_0000;
const INSERT_SIGNATURE: &str = "INSERT INTO document_search(document_id,signature) VALUES (?,?)";

fn tokens(text: &str) -> impl Iterator<Item = u64> + '_ {
    let mut previous = SINGLE;
    text.chars().flat_map(move |ch| {
        let current = ch.to_ascii_lowercase() as u32;
        let pair = ((previous as u64) << 21) | current as u64;
        let single = ((SINGLE as u64) << 21) | current as u64;
        let first = previous == SINGLE;
        previous = current;
        std::iter::once(single).chain((!first).then_some(pair))
    })
}

// SplitMix64's finalizer gives a uniform distribution for adjacent Unicode code points.
fn mix(mut token: u64) -> u64 {
    token = (token ^ (token >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    token = (token ^ (token >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    token ^ (token >> 31)
}

pub(crate) fn query_bits(text: &str) -> Vec<usize> {
    tokens(text).take(32).flat_map(bit_positions).collect()
}

pub(crate) fn query_tokens(text: &str) -> Vec<u64> {
    tokens(text).take(32).collect()
}

fn bit_positions(token: u64) -> [usize; 3] {
    let token = mix(token);
    [
        token as usize,
        (token >> 21) as usize,
        (token >> 42) as usize,
    ]
}

// Scale a 21-bit uniform value to any filter length. Avoid rounding every note to
// the next power of two, which otherwise causes many half-empty SQLite pages.
fn bit_index(position: usize, byte_len: usize) -> usize {
    ((position & 0x1f_ffff) * byte_len) >> 18
}

pub(crate) fn may_match(bytes: &[u8], bits: &[usize]) -> bool {
    !bytes.is_empty()
        && bits.iter().all(|pos| {
            let bit = bit_index(*pos, bytes.len());
            bytes[bit / 8] & (1 << (bit % 8)) != 0
        })
}

pub(crate) fn signature(text: &str) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }
    let size = text.len().div_ceil(2).clamp(MIN_BYTES, MAX_BYTES);
    let mut bytes = vec![0; size];
    for token in tokens(text) {
        for pos in bit_positions(token) {
            let bit = bit_index(pos, size);
            bytes[bit / 8] |= 1 << (bit % 8);
        }
    }
    bytes
}

pub(super) fn update_index(conn: &Connection, id: i64, bytes: &[u8]) -> DbResult<()> {
    conn.execute("DELETE FROM document_search WHERE document_id = ?", [id])?;
    insert_index(conn, id, bytes)
}

pub(super) fn insert_index(conn: &Connection, id: i64, bytes: &[u8]) -> DbResult<()> {
    if !bytes.is_empty() {
        conn.prepare_cached(INSERT_SIGNATURE)?
            .execute(params![id, bytes])?;
    }
    Ok(())
}

pub(super) fn rebuild(conn: &Connection) -> DbResult<()> {
    let mut stmt =
        conn.prepare("SELECT document_id, plain_text FROM document_body WHERE plain_text <> ''")?;
    let mut rows = stmt.query([])?;
    let mut insert = conn.prepare(INSERT_SIGNATURE)?;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        let bytes = signature(row.get_ref(1)?.as_str()?);
        insert.execute(params![id, bytes])?;
    }
    Ok(())
}

// Fold only one window at a time. ASCII folding preserves byte offsets.
// Overlap by the query length so a match spanning a window is never lost.
pub(crate) fn find_folded(text: &str, needle: &str, scratch: &mut String) -> Option<usize> {
    let window = (64 * 1024).max(needle.len().saturating_mul(2));
    let mut start = 0;
    while text.len() - start >= needle.len() {
        let end = text.floor_char_boundary((start + window).min(text.len()));
        scratch.clear();
        scratch.push_str(&text[start..end]);
        scratch.make_ascii_lowercase();
        if let Some(offset) = scratch.find(needle) {
            return Some(start + offset);
        }
        if end == text.len() {
            break;
        }
        start = text.floor_char_boundary(end - needle.len());
    }
    None
}

#[test]
fn folded_windows_preserve_first_match_and_utf8_boundaries() {
    let mut scratch = String::new();
    let text = format!(
        "{}SQ📝Lite{}sq📝lite",
        "笔".repeat(21844),
        "记".repeat(50000)
    );
    for needle in ["sq📝lite", "📝li", "记sq", "missing", "lite"] {
        assert_eq!(
            find_folded(&text, needle, &mut scratch),
            text.to_ascii_lowercase().find(needle)
        );
    }
    assert!(scratch.capacity() <= 128 * 1024);
    let query = "a".repeat(70000);
    let text = format!("{}{}", "字".repeat(40000), query.to_ascii_uppercase());
    assert_eq!(find_folded(&text, &query, &mut scratch), Some(120000));
}

pub(crate) fn snippet(text: &str, at: usize, length: usize) -> String {
    let begin = text[..at]
        .char_indices()
        .rev()
        .nth(23)
        .map_or(0, |(idx, _)| idx);
    let end = text[at + length..]
        .char_indices()
        .nth(48)
        .map_or(text.len(), |(idx, _)| at + length + idx);
    let mut result = String::new();
    if begin != 0 {
        result.push('…');
    }
    result.extend(
        text[begin..end]
            .chars()
            .map(|ch| if ch.is_whitespace() { ' ' } else { ch }),
    );
    if end < text.len() {
        result.push('…');
    }
    result
}

#[cfg(test)]
pub(super) fn search(conn: &Connection, query: &str, offset: usize) -> DbResult<Vec<Entry>> {
    query_page(conn, query, offset, || false)
}

#[cfg(test)]
pub(super) fn query_page(
    conn: &Connection,
    query: &str,
    offset: usize,
    cancelled: impl Fn() -> bool,
) -> DbResult<Vec<Entry>> {
    run_query(conn, query, offset, cancelled, None)
}

pub(super) fn cached_page(
    conn: &Connection,
    query: &str,
    offset: usize,
    cancelled: impl Fn() -> bool,
    cache: &Cache,
) -> DbResult<Vec<Entry>> {
    let tx = conn.unchecked_transaction()?;
    run_query(&tx, query, offset, cancelled, Some(cache))
}

fn ids_json(ids: &[i64]) -> String {
    let mut result = String::with_capacity(ids.len() * 8 + 2);
    result.push('[');
    for (index, id) in ids.iter().enumerate() {
        if index != 0 {
            result.push(',');
        }
        write!(result, "{id}").expect("writing to a string cannot fail");
    }
    result.push(']');
    result
}

fn run_query(
    conn: &Connection,
    query: &str,
    mut offset: usize,
    cancelled: impl Fn() -> bool,
    cache: Option<&Cache>,
) -> DbResult<Vec<Entry>> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() || cancelled() {
        return Ok(Vec::new());
    }

    let terms: Vec<_> = query_tokens(&needle);
    let filtered = match cache {
        Some(cache) => cache.candidates(conn, &terms)?,
        None => index::Candidates::default(),
    };
    let bits: Vec<usize> = terms.into_iter().flat_map(bit_positions).collect();
    let fold_case = needle.bytes().any(|ch| ch.is_ascii_lowercase());
    let mut folded = String::new();
    let mut check = conn.prepare(
        "SELECT b.plain_text FROM document_body b JOIN document d ON d.id = b.document_id
         WHERE b.document_id = ?1 AND d.deleted_at IS NULL
           AND (?2 OR instr(lower(d.title), ?3) = 0)",
    )?;
    // Title hits are emitted in the first pass only. The second pass excludes
    // all of them, including hits that fell on earlier pages.
    let mut body_hit = |id: i64, title_hit: bool, skip: usize| -> DbResult<Option<String>> {
        let mut rows = check.query(params![id, title_hit, needle])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let text = row.get_ref(0)?.as_str()?;
        let at = if fold_case {
            find_folded(text, &needle, &mut folded)
        } else {
            text.find(&needle)
        };
        Ok(at.map(|pos| {
            if skip == 0 {
                snippet(text, pos, needle.len())
            } else {
                String::new()
            }
        }))
    };

    let mut results = Vec::new();
    // Use the ranked index for common terms and primary-key probes for sparse ones.
    let scope = if filtered.titles.is_some() {
        "NOT INDEXED WHERE id IN (SELECT value FROM json_each(?3)) AND"
    } else {
        "WHERE"
    };
    let mut titles = conn.prepare_cached(&format!(
        "SELECT id FROM document {scope} deleted_at IS NULL AND instr(lower(title), ?1) > 0
         ORDER BY updated_at DESC, id DESC LIMIT ?2"
    ))?;
    let mut by_id = conn.prepare("SELECT signature FROM document_search WHERE document_id=?")?;
    let mut likely = |id: i64| -> DbResult<bool> {
        let mut rows = by_id.query([id])?;
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        Ok(may_match(row.get_ref(0)?.as_blob()?, &bits))
    };
    let limit = offset.saturating_add(PAGE_SIZE);
    let mut rows = match filtered.titles {
        Some(ids) => titles.query(params![needle, limit, ids_json(&ids)])?,
        None => titles.query(params![needle, limit])?,
    };
    while let Some(row) = rows.next()? {
        if cancelled() {
            return Ok(Vec::new());
        }
        if offset != 0 {
            offset -= 1;
            continue;
        }
        let doc = Document::get(conn, row.get(0)?)?;
        let excerpt = if likely(doc.id)? {
            body_hit(doc.id, true, 0)?.unwrap_or_default()
        } else {
            String::new()
        };
        results.push(Entry::new(conn, doc, excerpt)?);
        if results.len() == PAGE_SIZE {
            return Ok(results);
        }
    }

    let sparse = filtered.bodies.is_some();
    let mut candidates = conn.prepare(if sparse {
        "SELECT document_id FROM document_search
         WHERE document_id IN (SELECT value FROM json_each(?)) ORDER BY id DESC"
    } else {
        "SELECT document_id, signature FROM document_search ORDER BY id DESC"
    })?;
    let mut rows = match filtered.bodies {
        Some(ids) => candidates.query([ids_json(&ids)])?,
        None => candidates.query([])?,
    };
    while let Some(row) = rows.next()? {
        if cancelled() {
            return Ok(Vec::new());
        }
        let id = row.get::<_, i64>(0)?;
        // Recent edits and long notes bypass the in-memory text filter. Check
        // the stored signature before touching their potentially large body.
        let probable = if sparse {
            likely(id)?
        } else {
            may_match(row.get_ref(1)?.as_blob()?, &bits)
        };
        if !probable {
            continue;
        }
        let Some(excerpt) = body_hit(id, false, offset)? else {
            continue;
        };
        if offset != 0 {
            offset -= 1;
            continue;
        }
        let doc = Document::get(conn, id)?;
        results.push(Entry::new(conn, doc, excerpt)?);
        if results.len() == PAGE_SIZE {
            break;
        }
    }
    Ok(results)
}
