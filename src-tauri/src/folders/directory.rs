use super::{io_error, is_markdown, Result};
use hashlink::LruCache;
use serde::Serialize;
use std::{
    cmp::Ordering,
    fs::{self, Metadata},
    path::{Path, PathBuf},
};

const PAGE: usize = 500;
const MAX_ROWS: usize = 100_000;

#[derive(Clone, Serialize)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) directory: bool,
}

#[derive(Serialize)]
pub struct Page {
    pub(super) entries: Vec<Entry>,
    pub(super) total: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) positions: Option<Vec<Option<usize>>>,
}

pub(super) fn verify(path: &Path) -> Result<()> {
    if !path.is_absolute() || path.canonicalize().map_err(io_error)? != path {
        return Err("本地目录包含符号链接".into());
    }
    Ok(())
}

fn compare(entry: &Entry, directory: bool, name: &str) -> Ordering {
    directory
        .cmp(&entry.directory)
        .then_with(|| entry.name.as_str().cmp(name))
}

struct Listing {
    metadata: Metadata,
    rows: Vec<Entry>,
}

pub(crate) fn entries(path: &Path) -> Result<Vec<Entry>> {
    let mut rows = Vec::new();
    for entry in fs::read_dir(path).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() || (kind.is_file() && is_markdown(Path::new(&name))) {
            rows.push(Entry {
                name,
                directory: kind.is_dir(),
            });
        }
    }
    rows.sort_unstable_by(|a, b| compare(a, b.directory, &b.name));
    Ok(rows)
}

impl Listing {
    fn unchanged(&self, meta: &Metadata) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.ino() != self.metadata.ino() || meta.dev() != self.metadata.dev() {
                return false;
            }
        }
        meta.modified()
            .ok()
            .is_some_and(|time| Some(time) == self.metadata.modified().ok())
    }

    fn page(&self, offset: usize, locate: Option<Vec<String>>) -> Page {
        let total = self.rows.len();
        let start = offset.min(total);
        let positions = locate.map(|names| {
            names
                .iter()
                .map(|name| {
                    [true, false].into_iter().find_map(|dir| {
                        self.rows
                            .binary_search_by(|row| compare(row, dir, name))
                            .ok()
                    })
                })
                .collect()
        });
        Page {
            entries: self.rows[start..(start + PAGE).min(total)].to_vec(),
            total,
            positions,
        }
    }
}

// Small directories fit in a single IPC response. Retain sorted names only for
// larger ones, with a single exceptionally wide directory allowed to use the pool.
pub(super) struct DirectoryCache {
    cache: LruCache<PathBuf, Listing>,
    rows: usize,
}

impl Default for DirectoryCache {
    fn default() -> Self {
        Self {
            cache: LruCache::new(8),
            rows: 0,
        }
    }
}

impl DirectoryCache {
    pub(super) fn clear(&mut self) {
        self.cache.clear();
        self.rows = 0;
    }

    pub(super) fn page(
        &mut self,
        path: &Path,
        offset: usize,
        locate: Option<Vec<String>>,
    ) -> Result<Page> {
        verify(path)?;
        let metadata = fs::metadata(path).map_err(io_error)?;
        if let Some(listing) = self.cache.get(path) {
            if listing.unchanged(&metadata) {
                return Ok(listing.page(offset, locate));
            }
        }
        if let Some(stale) = self.cache.remove(path) {
            self.rows -= stale.rows.len();
        }
        let listing = Listing {
            metadata,
            rows: entries(path)?,
        };
        let result = listing.page(offset, locate);
        if result.total > PAGE {
            while self.rows + result.total > MAX_ROWS || self.cache.len() >= self.cache.capacity() {
                let Some((_, old)) = self.cache.remove_lru() else {
                    break;
                };
                self.rows -= old.rows.len();
            }
            self.rows += result.total;
            self.cache.insert(path.to_owned(), listing);
        }
        Ok(result)
    }
}
