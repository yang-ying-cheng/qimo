//! Parse once and plan one restrictive positive predicate. Bloom filters and
//! phonetic keys only select candidates. Every returned body hit is verified.
use super::*;
use crate::store::search::{find_folded, may_match, query_bits, snippet};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Filter {
    pub(super) purpose: String,
    field: String,
    scope: String,
    sort: String,
    base_id: Option<i64>,
    folder_id: Option<String>,
    directory: Option<String>,
    since: Option<i64>,
    all: bool,
    recent: Vec<Recent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recent {
    folder_id: String,
    path: String,
    last_opened_at: i64,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hit {
    #[serde(flatten)]
    note: NoteRef,
    base_id: Option<i64>,
    title: String,
    location: String,
    updated_at: i64,
    draft: bool,
    snippet: String,
    term: String,
    image: Option<String>,
    matched: String,
}

// Selecting all must not keep large snippets, paths, score maps or a
// second copy of every note ID alive until the IPC response is serialized.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    #[serde(flatten)]
    note: NoteRef,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    base_id: Option<i64>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Results {
    Page(Vec<Hit>),
    All(Vec<Selection>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Field {
    Any,
    Title,
    Content,
    File,
    Ocr,
    Path,
    Kind,
}
fn field(name: &str) -> Option<Field> {
    Some(match name {
        "title" => Field::Title,
        "content" => Field::Content,
        "file" => Field::File,
        "ocr" => Field::Ocr,
        "path" => Field::Path,
        "type" => Field::Kind,
        _ => return None,
    })
}
struct Term {
    field: Field,
    value: String,
    negative: bool,
    bits: Vec<usize>,
}
impl Term {
    fn initials(&self) -> bool {
        matches!(self.field, Field::Any | Field::Title)
            && self.value.len() > 1
            && self.value.bytes().any(|c| c.is_ascii_alphabetic())
            && self.value.bytes().all(|c| c.is_ascii_alphanumeric())
    }
    fn body(&self) -> bool {
        matches!(self.field, Field::Content | Field::Any)
    }
    fn locate(&self, text: &str) -> Option<usize> {
        if self.value.bytes().any(|c| c.is_ascii_lowercase()) {
            find_folded(text, &self.value, &mut String::new())
        } else {
            text.find(&self.value)
        }
    }
}
#[derive(Default)]
struct Plan {
    terms: Vec<Term>,
    since: i64,
    before: i64,
}
impl Plan {
    fn parse(conn: &Connection, text: &str, filter: &Filter) -> DbResult<Self> {
        let mut terms = Vec::new();
        let mut since = filter.since.unwrap_or_default();
        let mut before = i64::MAX;
        let mut quoted = false;
        let mut word = String::new();
        for ch in text.chars().chain([' ']) {
            if matches!(ch, '"' | '“' | '”') {
                quoted = !quoted;
                continue;
            }
            if quoted || !ch.is_whitespace() {
                word.push(ch);
                continue;
            }
            if !word.is_empty() {
                terms.push(std::mem::take(&mut word))
            }
        }
        if !word.trim().is_empty() {
            terms.push(word.trim().to_owned())
        }
        let mut parsed = Vec::new();
        for word in terms {
            let negative = word.starts_with('-') && word.len() > 1;
            let value = if negative { &word[1..] } else { &word };
            let mut kind = field(&filter.field).unwrap_or(Field::Any);
            let mut needle = value;
            if let Some((name, suffix)) = value.split_once(':') {
                if matches!(name, "after" | "before") && !negative {
                    let date: Option<i64> =
                        conn.query_row("SELECT unixepoch(?, 'utc')*1000", [suffix], |r| r.get(0))?;
                    let date = date.ok_or("日期格式应为 2026-01-01")?;
                    if name == "after" {
                        since = since.max(date)
                    } else {
                        before = before.min(date)
                    }
                    continue;
                }
                if let Some(explicit) = field(name) {
                    kind = explicit;
                    needle = suffix;
                }
            }
            if !needle.is_empty() {
                let value = needle.to_ascii_lowercase();
                parsed.push(Term {
                    field: kind,
                    negative,
                    bits: query_bits(&value),
                    value,
                });
            }
        }
        Ok(Self {
            terms: parsed,
            since,
            before,
        })
    }
    fn seed(&self) -> Option<&Term> {
        self.terms
            .iter()
            .filter(|t| {
                !t.negative
                    && matches!(
                        t.field,
                        Field::Any | Field::Title | Field::Content | Field::File | Field::Ocr
                    )
            })
            // The cache indexes characters and pairs. Byte length overweights
            // a common CJK prefix relative to a more selective numeric token.
            .max_by_key(|t| t.value.chars().count())
    }
}

type Rank = (u8, i64, i64);
#[derive(Default)]
struct Found {
    score: u8,
    snippet: String,
    term: String,
    image: Option<String>,
    matched: String,
}
struct Candidate<'a> {
    title: &'a str,
    location: &'a str,
    initials: &'a str,
    files: &'a str,
    pictures: &'a [(String, String)],
    md: bool,
    draft: bool,
}

struct Review<'a> {
    plan: &'a Plan,
    filter: &'a Filter,
    limit: usize,
    selected: Vec<Selection>,
    drafts: HashSet<i64>,
    ranked: BTreeMap<Rank, Hit>,
    latest: HashMap<NoteRef, Rank>,
    sequence: i64,
    ocr: HashMap<(String, String), Vec<(String, String)>>,
    recent: HashMap<(&'a str, &'a str), i64>,
    cancelled: &'a dyn Fn() -> bool,
}
impl Review<'_> {
    fn score(&self, score: u8, stamp: i64, opened: i64) -> (u8, i64) {
        match self.filter.sort.as_str() {
            "updated" => (0, stamp),
            "recent" => (0, opened),
            _ => (score, stamp),
        }
    }
    fn accepts(&self, score: u8, stamp: i64, opened: i64) -> bool {
        self.ranked.len() < self.limit
            || self
                .ranked
                .first_key_value()
                .is_some_and(|((old, time, _), _)| (*old, *time) < self.score(score, stamp, opened))
    }
    fn add(&mut self, hit: Hit, opened: i64, score: u8) {
        if self.filter.all {
            if let NoteRef::Document { id } = hit.note {
                if hit.draft {
                    self.drafts.insert(id);
                } else if self.drafts.contains(&id) {
                    return;
                }
            }
            self.selected.push(Selection {
                note: hit.note,
                title: hit.title,
                base_id: hit.base_id,
            });
            return;
        }
        let (score, time) = self.score(score, hit.updated_at, opened);
        self.sequence -= 1;
        let rank = (score, time, self.sequence);
        if let Some(old) = self.latest.get(&hit.note) {
            if *old >= rank {
                return;
            }
            self.ranked.remove(old);
        }
        self.latest.insert(hit.note.clone(), rank);
        self.ranked.insert(rank, hit);
        if self.ranked.len() > self.limit {
            if let Some((_, last)) = self.ranked.pop_first() {
                self.latest.remove(&last.note);
            }
        }
    }

    fn matches(
        &self,
        candidate: Candidate<'_>,
        mut load: impl FnMut() -> DbResult<String>,
    ) -> DbResult<Option<Found>> {
        let Candidate {
            title,
            location,
            initials,
            files,
            pictures,
            md,
            draft,
        } = candidate;
        let mut found = Found::default();
        let mut body = None;
        for term in &self.plan.terms {
            let mut score = 0;
            let mut excerpt = None;
            let mut name = "";
            let mut image = None;
            if matches!(term.field, Field::Title | Field::Any) {
                if let Some(index) = term.locate(title) {
                    score = if title.len() == term.value.len() {
                        8
                    } else if index == 0 {
                        7
                    } else {
                        6
                    };
                    name = "标题";
                } else if term.initials() && initials.contains(&term.value) {
                    score = 5;
                    name = "拼音首字母";
                }
            }
            if term.field == Field::Path && term.locate(location).is_some() {
                score = 4;
                name = "路径";
            }
            if term.field == Field::Kind {
                let ok = match term.value.as_str() {
                    "md" | "markdown" | "folder" => md,
                    "book" | "doc" | "lake" => !md,
                    "draft" => draft,
                    _ => false,
                };
                if ok {
                    score = 1
                }
            }
            if score == 0 && matches!(term.field, Field::File | Field::Any) {
                if let Some(at) = term.locate(files) {
                    score = 3;
                    name = "附件";
                    excerpt = Some(snippet(files, at, term.value.len()));
                }
            }
            if score == 0 && matches!(term.field, Field::Ocr | Field::Any) {
                for (asset, text) in pictures {
                    if let Some(at) = term.locate(text) {
                        score = 2;
                        name = "图片文字";
                        image = Some(asset.clone());
                        excerpt = Some(snippet(text, at, term.value.len()));
                        break;
                    }
                }
            }
            if score == 0 && term.body() {
                if body.is_none() {
                    body = Some(load()?)
                }
                let text = body.as_deref().unwrap_or_default();
                if let Some(at) = term.locate(text) {
                    score = 4;
                    name = "正文";
                    if !self.filter.all {
                        excerpt = Some(snippet(text, at, term.value.len()))
                    }
                }
            }
            if (score == 0) != term.negative {
                return Ok(None);
            }
            if term.negative {
                continue;
            }
            found.score = found.score.max(score);
            if found.term.is_empty() || excerpt.is_some() && found.snippet.is_empty() {
                found.image = image;
                found.matched = name.into();
                if term.field != Field::Kind {
                    found.term = term.value.clone()
                }
                found.snippet = excerpt.unwrap_or_default();
            }
        }
        Ok(Some(found))
    }

    fn files(&mut self, cache: &Connection, root: &Folder, indexed: bool) -> DbResult<()> {
        let cancelled = self.cancelled;
        let field_path = self.plan.terms.iter().any(|t| t.field == Field::Path);
        let seed = self.plan.seed();
        let mut letters = catalog::Initials::default();
        let mut consider = |path: &str,
                            title: &str,
                            stamp: i64,
                            initials: &str,
                            files: &str,
                            signature: Option<&[u8]>|
         -> DbResult<()> {
            if stamp < self.plan.since || stamp >= self.plan.before {
                return Ok(());
            }
            if let Some(dir) = &self.filter.directory {
                if !dir.is_empty()
                    && !path
                        .strip_prefix(dir)
                        .is_some_and(|rest| rest.starts_with('/'))
                {
                    return Ok(());
                }
            }
            let opened = self
                .recent
                .get(&(root.id.as_str(), path))
                .copied()
                .unwrap_or_default();
            if !self.accepts(8, stamp, opened) {
                return Ok(());
            }
            let pictures = if self.ocr.is_empty() {
                None
            } else {
                self.ocr.get(&(root.id.clone(), path.to_owned()))
            };
            let mut contents = None;
            let mut extracted = None;
            let mut phonetic = None;
            if let Some(term) = seed {
                let title_hit = matches!(term.field, Field::Any | Field::Title)
                    && (term.locate(title).is_some()
                        || term.initials() && initials.contains(&term.value));
                if !title_hit && signature.is_some() {
                    if !self.accepts(4, stamp, opened) {
                        return Ok(());
                    }
                    if !(term.body() && may_match(signature.unwrap_or_default(), &term.bits)
                        || matches!(term.field, Field::Any | Field::File)
                            && term.locate(files).is_some()
                        || pictures.is_some())
                    {
                        return Ok(());
                    }
                }
            }
            let full = root.path.join(path);
            if signature.is_none() {
                if self.plan.terms.iter().any(Term::initials) {
                    phonetic = Some(letters.get(title))
                }
                if self
                    .plan
                    .terms
                    .iter()
                    .any(|t| matches!(t.field, Field::File | Field::Any))
                {
                    if let Ok(text) = read_file(&full) {
                        extracted = Some(media::markdown(path, &text).files);
                        contents = Some(text);
                    }
                }
            }
            let location = if field_path {
                format!("{}/{}", root.name, path)
            } else {
                String::new()
            };
            let matched = self.matches(
                Candidate {
                    title,
                    location: &location,
                    initials: phonetic.as_deref().unwrap_or(initials),
                    files: extracted.as_deref().unwrap_or(files),
                    pictures: pictures.map_or(&[], Vec::as_slice),
                    md: true,
                    draft: false,
                },
                || {
                    Ok(contents
                        .take()
                        .unwrap_or_else(|| read_file(&full).unwrap_or_default()))
                },
            )?;
            if let Some(found) = matched {
                if !self.accepts(found.score, stamp, opened) || folders::open_file(&full).is_err() {
                    return Ok(());
                }
                self.add(
                    Hit {
                        note: NoteRef::File {
                            folder_id: root.id.clone(),
                            path: path.to_owned(),
                        },
                        base_id: None,
                        title: title.into(),
                        location: if self.filter.all {
                            String::new()
                        } else {
                            format!("{}/{}", root.name, path)
                        },
                        draft: false,
                        updated_at: stamp,
                        term: found.term,
                        image: found.image,
                        snippet: found.snippet,
                        matched: found.matched,
                    },
                    opened,
                    found.score,
                );
            }
            Ok(())
        };
        let mut stmt = cache.prepare(
            "SELECT path,title,stamp,initials,files,signature FROM catalog WHERE source=? ORDER BY stamp DESC,id DESC",
        )?;
        if indexed && stmt.exists([&root.id])? {
            let mut rows = stmt.query([&root.id])?;
            while let Some(r) = rows.next()? {
                if cancelled() {
                    break;
                }
                consider(
                    r.get_ref(0)?.as_str()?,
                    r.get_ref(1)?.as_str()?,
                    r.get::<_, i64>(2)? / 1_000_000,
                    r.get_ref(3)?.as_str()?,
                    r.get_ref(4)?.as_str()?,
                    Some(r.get_ref(5)?.as_blob()?),
                )?;
            }
        } else {
            let _ = walk(&root.path, |path, file| {
                if cancelled() {
                    return Err("已取消".into());
                }
                let stamp = file
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_millis() as i64);
                consider(
                    path,
                    file.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default(),
                    stamp,
                    "",
                    "",
                    None,
                )
                .map_err(|e| e.to_string())
            });
        }
        Ok(())
    }
}

fn location(conn: &Connection, id: i64) -> DbResult<String> {
    let mut stmt=conn.prepare_cached("WITH RECURSIVE parents(id,title,parent,depth) AS (
        SELECT id,title,parent_id,0 FROM document WHERE id=? UNION ALL
        SELECT d.id,d.title,d.parent_id,p.depth+1 FROM document d JOIN parents p ON d.id=p.parent WHERE p.depth<512
    ) SELECT title FROM parents ORDER BY depth DESC")?;
    let mut path = conn
        .prepare_cached(
            "SELECT name FROM knowledge_base b JOIN document d ON d.base_id=b.id WHERE d.id=?",
        )?
        .query_row([id], |r| r.get::<_, String>(0))?;
    let mut rows = stmt.query([id])?;
    while let Some(row) = rows.next()? {
        path.push('/');
        path.push_str(row.get_ref(0)?.as_str()?);
    }
    Ok(path)
}

impl Review<'_> {
    fn documents(
        &mut self,
        db: &Database,
        cache: &Connection,
        conn: &Connection,
        draft: bool,
    ) -> DbResult<()> {
        let seed = self.plan.seed();
        let mut extra = HashMap::new();
        let mut initial = catalog::Initials::default();
        let needs_files = self
            .plan
            .terms
            .iter()
            .any(|t| matches!(t.field, Field::File | Field::Any));
        let needs_initials = self.plan.terms.iter().any(Term::initials);
        let path_filter = self.plan.terms.iter().any(|t| t.field == Field::Path)
            || self.filter.directory.is_some();
        let mut sparse = None;
        if let Some(term) = seed.filter(|_| !draft) {
            let mut ids = HashSet::new();
            let mut bounded = true;
            let cached = db.search_ids(conn, &term.value)?;
            for (titles, index) in [(true, cached.titles), (false, cached.bodies)] {
                if (titles && !matches!(term.field, Field::Any | Field::Title))
                    || (!titles && !term.body())
                {
                    continue;
                }
                if let Some(matches) = index {
                    ids.extend(matches)
                } else {
                    bounded = false
                }
            }
            if matches!(term.field, Field::Any | Field::Ocr) {
                ids.extend(
                    self.ocr
                        .keys()
                        .filter(|(source, _)| source.is_empty())
                        .filter_map(|(_, key)| key.parse::<i64>().ok()),
                );
            }
            let file = matches!(term.field, Field::Any | Field::File);
            // A partial index keeps ordinary content queries off the full
            // catalog when no attachment names are present.
            let letters = "SELECT path,initials,files FROM catalog INDEXED BY letters
                WHERE source='' AND initials<>'' AND instr(initials,?)";
            let attachments = "SELECT path,initials,files FROM catalog INDEXED BY attachments
                WHERE source='' AND files<>'' AND instr(lower(files),?)";
            for (needed, sql) in [(term.initials(), letters), (file, attachments)] {
                if !needed {
                    continue;
                }
                let mut stmt = cache.prepare(sql)?;
                let mut rows = stmt.query([&term.value])?;
                while let Some(row) = rows.next()? {
                    if (self.cancelled)() {
                        return Ok(());
                    }
                    if let Ok(id) = row.get_ref(0)?.as_str()?.parse::<i64>() {
                        ids.insert(id);
                        extra.insert(id, (row.get::<_, String>(1)?, row.get::<_, String>(2)?));
                    }
                }
            }
            if bounded {
                sparse = Some(ids)
            }
        }
        let mut sql = if draft {
            "SELECT d.id,d.base_id,b.title,d.updated_at,d.last_opened_at FROM document_draft b JOIN document d ON d.id=b.document_id WHERE d.deleted_at IS NULL".to_owned()
        } else {
            "SELECT d.id,d.base_id,d.title,d.updated_at,d.last_opened_at FROM document d WHERE d.deleted_at IS NULL".to_owned()
        };
        let mut args = Vec::<rusqlite::types::Value>::new();
        if let Some(base) = self.filter.base_id {
            sql.push_str(" AND d.base_id=?");
            args.push(base.into());
        }
        if let Some(ids) = sparse {
            if ids.is_empty() {
                return Ok(());
            }
            sql.push_str(" AND d.id IN (SELECT value FROM json_each(?))");
            args.push(serde_json::to_string(&ids)?.into());
        }
        if !draft && !sql.contains("json_each") && self.filter.sort != "recent" {
            sql.push_str(" ORDER BY d.updated_at DESC,d.id DESC")
        }
        let mut candidates = conn.prepare(&sql)?;
        let mut rows = candidates.query(rusqlite::params_from_iter(args))?;
        let mut signature =
            conn.prepare_cached("SELECT signature FROM document_search WHERE document_id=?")?;
        let mut aliases = cache
            .prepare_cached("SELECT initials,files FROM catalog WHERE source='' AND path=?")?;
        let installed = store::publication::installed(conn)?;
        while let Some(r) = rows.next()? {
            if (self.cancelled)() {
                break;
            }
            let id = r.get::<_, i64>(0)?;
            let title = r.get_ref(2)?.as_str()?;
            let stamp = r.get(3)?;
            let opened = r.get::<_, Option<i64>>(4)?.unwrap_or_default();
            if stamp < self.plan.since
                || stamp >= self.plan.before
                || !self.accepts(8, stamp, opened)
            {
                continue;
            }
            if let Some(term) = seed {
                if !self.accepts(4, stamp, opened)
                    && term.locate(title).is_none()
                    && !term.initials()
                {
                    continue;
                }
            }
            let mut path = String::new();
            if path_filter {
                path = location(conn, id)?;
                if self
                    .filter
                    .directory
                    .as_ref()
                    .is_some_and(|dir| !path.strip_prefix(dir).is_some_and(|s| s.starts_with('/')))
                {
                    continue;
                }
            }
            let mut meta = extra.remove(&id).unwrap_or_default();
            if draft {
                if needs_initials {
                    meta.0 = initial.get(title)
                }
                if needs_files {
                    let lake = conn
                        .prepare_cached(
                            "SELECT content_lake FROM document_draft WHERE document_id=?",
                        )?
                        .query_row([id], |row| row.get::<_, String>(0))?;
                    meta.1 = media::lake(conn, &lake)?.files;
                }
            } else if self.plan.terms.len() > 1 && (needs_initials || needs_files) {
                if let Some(pair) = aliases
                    .query_row([id.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?
                {
                    meta = pair
                }
            }
            let pictures = if self.ocr.is_empty() || draft {
                None
            } else {
                self.ocr.get(&(String::new(), id.to_string()))
            };
            let found = self.matches(
                Candidate {
                    title,
                    location: &path,
                    initials: &meta.0,
                    files: &meta.1,
                    pictures: pictures.map_or(&[], Vec::as_slice),
                    md: false,
                    draft,
                },
                || {
                    if !draft {
                        if let Some(term) = seed.filter(|t| {
                            t.body()
                                && !t.negative
                                && t.locate(title).is_none()
                                && meta.0.is_empty()
                                && meta.1.is_empty()
                                && pictures.is_none()
                        }) {
                            let likely = signature
                                .query_row([id], |row| {
                                    Ok(may_match(
                                        row.get_ref(0)?.as_blob().unwrap_or_default(),
                                        &term.bits,
                                    ))
                                })
                                .optional()?
                                .unwrap_or(false);
                            if !likely {
                                return Ok(String::new());
                            }
                        }
                    }
                    Ok(book_text(conn, id, draft)?.unwrap_or_default())
                },
            )?;
            if let Some(found) = found {
                if !self.accepts(found.score, stamp, opened) {
                    continue;
                }
                if !draft && installed && !store::publication::is_published(conn, id)? {
                    continue;
                }
                if !self.filter.all && path.is_empty() {
                    path = location(conn, id)?
                }
                self.add(
                    Hit {
                        note: NoteRef::Document { id },
                        base_id: Some(r.get(1)?),
                        title: title.into(),
                        location: path,
                        draft,
                        updated_at: stamp,
                        term: found.term,
                        image: found.image,
                        snippet: found.snippet,
                        matched: found.matched,
                    },
                    opened,
                    found.score,
                );
            }
        }
        Ok(())
    }

    fn pictures(&mut self, cache: &Connection) -> DbResult<()> {
        for term in self
            .plan
            .terms
            .iter()
            .filter(|t| matches!(t.field, Field::Any | Field::Ocr))
        {
            let mut stmt = cache.prepare(
                "SELECT p.source,p.path,p.asset,r.content FROM recognized r
                 JOIN picture p ON p.digest=r.digest WHERE instr(lower(r.content),?)>0",
            )?;
            let mut rows = stmt.query([&term.value])?;
            while let Some(row) = rows.next()? {
                if (self.cancelled)() {
                    return Ok(());
                }
                let text = row.get_ref(3)?.as_str()?;
                let Some(at) = term.locate(text) else {
                    continue;
                };
                self.ocr
                    .entry((row.get(0)?, row.get(1)?))
                    .or_default()
                    .push((
                        row.get(2)?,
                        if self.filter.all {
                            term.value.clone()
                        } else {
                            snippet(text, at, term.value.len())
                        },
                    ));
            }
        }
        Ok(())
    }
}

pub(super) fn search(
    db: &Database,
    state: &Discovery,
    roots: &[Folder],
    text: &str,
    offset: usize,
    filter: &Filter,
    cancelled: &dyn Fn() -> bool,
) -> DbResult<Results> {
    let cache = catalog::open(&state.path)?;
    let preferences = state.preferences();
    let plan = Plan::parse(&cache, text, filter)?;
    let mut review = Review {
        plan: &plan,
        filter,
        cancelled,
        limit: if filter.all {
            usize::MAX
        } else {
            offset.saturating_add(30)
        },
        selected: Vec::new(),
        drafts: HashSet::new(),
        ranked: BTreeMap::new(),
        latest: HashMap::new(),
        sequence: 0,
        ocr: HashMap::new(),
        recent: filter
            .recent
            .iter()
            .map(|r| ((r.folder_id.as_str(), r.path.as_str()), r.last_opened_at))
            .collect(),
    };
    if preferences.ocr {
        review.pictures(&cache)?;
    }
    if filter.folder_id.is_none() && filter.scope != "folders" && !cancelled() {
        db.read_blocking(|conn| {
            let tx = conn.unchecked_transaction()?;
            if store::publication::installed(&tx)? {
                review.documents(db, &cache, &tx, true)?
            }
            review.documents(db, &cache, &tx, false)
        })?;
        db.schedule_search_cache();
    }
    if filter.base_id.is_none() && filter.scope != "books" {
        for root in roots {
            if cancelled() {
                return Ok(Results::Page(Vec::new()));
            }
            if filter.folder_id.as_ref().is_some_and(|id| id != &root.id) {
                continue;
            }
            review.files(&cache, root, preferences.folders)?;
        }
    }
    if filter.all {
        Ok(Results::All(review.selected))
    } else {
        Ok(Results::Page(
            review.ranked.into_values().rev().skip(offset).collect(),
        ))
    }
}

#[cfg(test)]
#[test]
fn mixed_terms_use_the_most_selective_character_count() -> DbResult<()> {
    let db = Connection::open_in_memory()?;
    let filter = Filter::default();
    let plan = Plan::parse(&db, "备忘录 91431", &filter)?;
    let seed = plan.seed().unwrap();
    assert_eq!(seed.value, "91431");
    assert!(!seed.initials());
    Ok(())
}
