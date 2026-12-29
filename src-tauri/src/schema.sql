CREATE TABLE IF NOT EXISTS knowledge_base (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS document (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    base_id INTEGER NOT NULL REFERENCES knowledge_base(id),
    parent_id INTEGER REFERENCES document(id) ON DELETE SET NULL,
    title TEXT NOT NULL DEFAULT '未命名文档',
    sort_order INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec') * 1000 AS INTEGER)),
    last_opened_at INTEGER,
    deleted_at INTEGER,
    trash_root_id INTEGER,
    trash_parent_id INTEGER
);

-- Keep directory visits, ordering and renaming off the pages containing the Lake document.
CREATE TABLE IF NOT EXISTS document_body (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    document_id INTEGER NOT NULL UNIQUE REFERENCES document(id) ON DELETE CASCADE,
    content_lake TEXT NOT NULL,
    plain_text TEXT NOT NULL
);

-- Search prefilter only. Every candidate must be confirmed against plain_text.
CREATE TABLE IF NOT EXISTS document_search (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    document_id INTEGER NOT NULL UNIQUE REFERENCES document(id) ON DELETE CASCADE,
    signature BLOB NOT NULL
);

CREATE INDEX IF NOT EXISTS document_tree ON document(base_id, parent_id, sort_order, id)
    WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS document_parent ON document(parent_id);
CREATE INDEX IF NOT EXISTS document_title ON document(updated_at DESC, id DESC, title)
    WHERE deleted_at IS NULL;
CREATE INDEX IF NOT EXISTS document_recent ON document(last_opened_at DESC, id DESC)
    WHERE deleted_at IS NULL AND last_opened_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS document_book_recent ON document(base_id, last_opened_at DESC, id DESC)
    WHERE deleted_at IS NULL AND last_opened_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS document_trash ON document(trash_root_id);
CREATE INDEX IF NOT EXISTS trash_roots ON document(deleted_at DESC, id DESC)
    WHERE deleted_at IS NOT NULL AND trash_root_id = id;

CREATE TABLE IF NOT EXISTS image (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256 BLOB NOT NULL UNIQUE,
    mime_type TEXT NOT NULL,
    data BLOB NOT NULL
);

PRAGMA application_id = 0x51494d4f;
PRAGMA user_version = 2;
