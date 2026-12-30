//! A disposable, bit-sliced prefilter. Each u64 describes 64 documents.
//! Looking up a novel term touches only its columns, without retaining text,
//! answers, or changing the on-disk database. SQL remains the source of truth.
use super::{tokens, DbResult, SINGLE};
use rusqlite::Connection;
use std::{collections::BTreeSet, sync::Mutex};

const LANES: usize = u64::BITS as usize;
const TITLE: usize = 256;
const SINGLE_CHAR: usize = 3072;
const PAIR: usize = 2816;
const WIDTH: usize = TITLE + SINGLE_CHAR + PAIR;
const MAX_MEMORY: usize = 80 * 1024 * 1024;
const BLOCK_BYTES: usize = WIDTH * size_of::<u64>() + size_of::<Block>() + size_of::<OtherIds>();
const MAX_BLOCKS: usize = MAX_MEMORY / BLOCK_BYTES;
const MAX_FILTERED: usize = 2048;
const MAX_CHANGED: usize = 256;
const MAX_NOTE: usize = 128 * 1024;
const MAX_TEXT: usize = 512 * 1024 * 1024;

// In a sparse body, each group of 64 columns stores only its nonzero masks.
// Count the present columns before a bit to locate its original mask exactly.
#[derive(Clone, Copy, Default)]
struct Group {
    present: u64,
    start: usize,
}

type Groups = [Group; (WIDTH - TITLE) / LANES];
type OtherIds = [i64; LANES - 1];

struct Block {
    first_id: i64,
    other_ids: Option<Box<OtherIds>>,
    columns: Vec<u64>,
    groups: Option<Box<Groups>>,
    large: u64,
    salt: u64,
}

#[derive(Default)]
pub(in crate::store) struct Candidates {
    pub titles: Option<Vec<i64>>,
    pub bodies: Option<Vec<i64>>,
}

#[derive(Default)]
struct State {
    blocks: Option<Vec<Block>>,
    changed: BTreeSet<i64>,
    building: bool,
    over_budget: bool,
}

#[derive(Default)]
pub(in crate::store) struct Cache(Mutex<State>);

// The per-block salt prevents thousands of similar notes from sharing the same
// false positive. Keep separate columns for individual characters and pairs.
fn positions(token: u64, salt: u64, title: bool) -> [usize; 4] {
    let (start, width) = if title {
        (0, TITLE)
    } else if token >> 21 == u64::from(SINGLE) {
        (TITLE, SINGLE_CHAR)
    } else {
        (TITLE + SINGLE_CHAR, PAIR)
    };
    let hash = super::mix(token ^ salt);
    [0, 16, 32, 48].map(|shift| start + ((((hash >> shift) & 0xffff) as usize * width) >> 16))
}

impl Block {
    fn new(number: usize) -> Self {
        Self {
            first_id: 0,
            other_ids: None,
            columns: vec![0; TITLE],
            groups: None,
            large: 0,
            salt: super::mix(number as u64 + 1),
        }
    }

    fn insert(&mut self, lane: usize, id: i64, title: &str, text: Option<&str>) {
        // Rows arrive in ID order. Keep the hot filter metadata together,
        // allocating an explicit mapping only when a deletion leaves a gap.
        if lane == 0 {
            self.first_id = id;
        } else if self.first_id.checked_add(lane as i64) != Some(id) {
            let ids = self.other_ids.get_or_insert_with(|| {
                Box::new(std::array::from_fn(|i| {
                    self.first_id.saturating_add(i as i64 + 1)
                }))
            });
            ids[lane - 1] = id;
        }
        let bit = 1 << lane;
        self.record(title, bit, true);
        match text {
            None => self.large |= bit,
            Some("") => {}
            Some(text) => {
                if self.columns.len() == TITLE {
                    self.columns.resize(WIDTH, 0);
                }
                self.record(text, bit, false);
            }
        }
    }

    fn document_id(&self, lane: usize) -> i64 {
        match &self.other_ids {
            Some(ids) if lane != 0 => ids[lane - 1],
            _ => self.first_id + lane as i64,
        }
    }

    fn record(&mut self, text: &str, bit: u64, title: bool) {
        for token in tokens(text) {
            for pos in positions(token, self.salt, title) {
                self.columns[pos] |= bit;
            }
        }
    }

    fn compact(&mut self) {
        let body = &self.columns[TITLE..];
        // The dense path retains direct indexing. Avoid paying for a second
        // lookup unless dropping empty columns saves at least a third.
        if body.is_empty() || body.iter().filter(|&&mask| mask != 0).count() > body.len() * 2 / 3 {
            return;
        }
        let mut groups = Box::new([Group::default(); (WIDTH - TITLE) / LANES]);
        let mut write = TITLE;
        for (i, group) in groups.iter_mut().enumerate() {
            group.start = write;
            for bit in 0..LANES {
                let mask = self.columns[TITLE + i * LANES + bit];
                if mask != 0 {
                    group.present |= 1 << bit;
                    self.columns[write] = mask;
                    write += 1;
                }
            }
        }
        self.columns.truncate(write);
        self.columns.shrink_to_fit();
        self.groups = Some(groups);
    }

    fn hits(&self, query: &[u64], titles: bool) -> u64 {
        if titles {
            return self.intersect(query, true, |pos| self.columns[pos]);
        }
        if self.columns.len() == TITLE {
            return self.large;
        }
        let matches = if let Some(groups) = &self.groups {
            self.intersect(query, false, |pos| {
                let offset = pos - TITLE;
                let group = &groups[offset / LANES];
                let bit = 1 << (offset % LANES);
                if group.present & bit == 0 {
                    return 0;
                }
                let rank = (group.present & (bit - 1)).count_ones() as usize;
                self.columns[group.start + rank]
            })
        } else {
            self.intersect(query, false, |pos| self.columns[pos])
        };
        matches | self.large
    }

    #[inline]
    fn intersect(&self, query: &[u64], titles: bool, column: impl Fn(usize) -> u64) -> u64 {
        let mut hits = u64::MAX;
        for &token in query {
            for pos in positions(token, self.salt, titles) {
                hits &= column(pos);
            }
            if hits == 0 {
                break;
            }
        }
        hits
    }
}

fn build(conn: &Connection) -> DbResult<Option<Vec<Block>>> {
    let tx = conn.unchecked_transaction()?;
    let count = tx.query_row("SELECT count(*) FROM document", [], |row| {
        row.get::<_, usize>(0)
    })?;
    let blocks = count.div_ceil(LANES);
    if blocks > MAX_BLOCKS {
        return Ok(None);
    }
    let mut index = Vec::with_capacity(blocks);
    // Include the trash, so deleting/restoring a whole branch requires no
    // reindexing. Never pull a large note or an image into the builder.
    let mut stmt = tx.prepare(
        "SELECT d.id,d.title,
                CASE WHEN b.id IS NULL THEN ''
                     WHEN octet_length(b.plain_text)<=? THEN b.plain_text END
         FROM document d LEFT JOIN document_body b ON b.document_id=d.id
         ORDER BY d.id",
    )?;
    let mut rows = stmt.query([MAX_NOTE])?;
    let mut total = 0;
    let mut inserted = 0;
    while let Some(row) = rows.next()? {
        let id = row.get(0)?;
        let title = row.get_ref(1)?.as_str()?;
        let text = row.get_ref(2)?.as_str_or_null()?;
        total += title.len() + text.map_or(0, str::len);
        if total > MAX_TEXT {
            return Ok(None);
        }
        let lane = inserted % LANES;
        if lane == 0 {
            index.push(Block::new(index.len()));
        }
        let block = &mut index[inserted / LANES];
        block.insert(lane, id, title, text);
        inserted += 1;
        if lane + 1 == LANES || inserted == count {
            block.compact();
        }
    }
    Ok(Some(index))
}

impl State {
    fn ready_to_build(&self) -> bool {
        !self.building && !self.over_budget && self.blocks.is_none()
    }

    fn filter(&self, query: &[u64], titles: bool) -> Option<Vec<i64>> {
        let blocks = self.blocks.as_ref()?;
        let mut result: Vec<i64> = self.changed.iter().copied().collect();
        for block in blocks {
            let mut hits = block.hits(query, titles);
            if result.len() + hits.count_ones() as usize > MAX_FILTERED {
                // A common term is cheaper to stream in rank order in SQLite.
                return None;
            }
            while hits != 0 {
                let lane = hits.trailing_zeros() as usize;
                result.push(block.document_id(lane));
                hits &= hits - 1;
            }
        }
        Some(result)
    }
}

impl Cache {
    pub(in crate::store) fn clear(&self) {
        if let Ok(mut state) = self.0.lock() {
            *state = State::default();
        }
    }

    pub(in crate::store) fn needs_build(&self) -> bool {
        self.0.try_lock().is_ok_and(|state| state.ready_to_build())
    }

    pub(in crate::store) fn warm(&self, conn: &Connection) -> DbResult<()> {
        {
            let mut state = self.0.lock().map_err(|_| "检索索引暂不可用")?;
            if !state.ready_to_build() {
                return Ok(());
            }
            state.building = true;
            state.changed.clear();
        }
        let result = build(conn);
        let mut state = self.0.lock().map_err(|_| "检索索引暂不可用")?;
        state.building = false;
        let index = result?;
        state.over_budget = index.is_none();
        if state.changed.len() <= MAX_CHANGED {
            state.blocks = index;
        }
        Ok(())
    }

    // Keep edits as mandatory candidates. Ranking, duplicate suppression,
    // paths, snippets and trash state are always verified in the read snapshot.
    pub(in crate::store) fn edit<T: Copy + Into<Option<i64>>>(
        &self,
        work: impl FnOnce() -> DbResult<T>,
    ) -> DbResult<T> {
        // The optional filter must never make an otherwise valid save fail.
        let Ok(mut state) = self.0.lock() else {
            return work();
        };
        // Autosaving a private draft does not change any searchable text.
        let changed = work()?;
        let Some(id) = changed.into() else {
            return Ok(changed);
        };
        if (state.blocks.is_some() || state.building) && state.changed.len() <= MAX_CHANGED {
            state.changed.insert(id);
            if state.changed.len() > MAX_CHANGED {
                state.blocks = None;
            }
        }
        Ok(changed)
    }

    pub(in crate::store) fn candidates(
        &self,
        conn: &Connection,
        query: &[u64],
    ) -> DbResult<Candidates> {
        let Ok(state) = self.0.try_lock() else {
            return Ok(Candidates::default());
        };
        if state.blocks.is_none() {
            return Ok(Candidates::default());
        }
        // Pin the read transaction before releasing the edit lock. A title or
        // body committed afterwards will participate in the next search.
        conn.query_row("SELECT 1 FROM sqlite_schema LIMIT 1", [], |_| Ok(()))?;
        Ok(Candidates {
            titles: state.filter(query, true),
            bodies: state.filter(query, false),
        })
    }

    #[cfg(test)]
    pub(in crate::store) fn bytes(&self) -> usize {
        self.0.lock().unwrap().blocks.as_ref().map_or(0, |blocks| {
            let columns = blocks
                .iter()
                .map(|block| {
                    block.columns.capacity() * size_of::<u64>()
                        + block.groups.as_deref().map_or(0, std::mem::size_of_val)
                        + block.other_ids.as_deref().map_or(0, std::mem::size_of_val)
                })
                .sum::<usize>();
            blocks.capacity() * size_of::<Block>() + columns
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_ids_keep_gaps_after_purge() {
        let mut block = Block::new(0);
        let ids = [11, 12, 13, 19, 21, i64::MAX];
        for (lane, id) in ids.into_iter().enumerate() {
            block.insert(lane, id, "标题", Some(""));
            assert_eq!(block.other_ids.is_some(), lane >= 3);
        }
        for (lane, id) in ids.into_iter().enumerate() {
            assert_eq!(block.document_id(lane), id);
        }
    }

    #[test]
    fn title_only_blocks_keep_large_notes_as_candidates() {
        let mut block = Block::new(0);
        block.insert(0, 1, "目录", Some(""));
        block.insert(63, 2, "长文", None);
        block.compact();
        assert_eq!(block.columns.capacity(), TITLE);
        assert!(block.groups.is_none());
        let terms = tokens("目录").collect::<Vec<_>>();
        assert_eq!(block.hits(&terms, true) & 1, 1);
        assert_eq!(block.hits(&terms, false), 1 << 63);
    }

    #[test]
    fn compacted_masks_match_dense_masks_for_every_token() {
        let mut block = Block::new(1);
        for lane in 0..LANES {
            let text = format!("笔记 Rust {lane} 😀");
            block.insert(lane, lane as i64 + 1, "标题", Some(&text));
        }
        let masks = |block: &Block| {
            tokens("标题 笔记 Rust 0123456789 😀未知")
                .map(|token| (block.hits(&[token], true), block.hits(&[token], false)))
                .collect::<Vec<_>>()
        };
        let expected = masks(&block);
        block.compact();
        assert!(block.groups.is_some());
        assert!(block.columns.capacity() < WIDTH / 2);
        assert_eq!(masks(&block), expected);
    }
}
