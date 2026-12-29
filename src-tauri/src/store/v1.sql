CREATE TABLE IF NOT EXISTS knowledge_base (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS document (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    base_id INTEGER NOT NULL REFERENCES knowledge_base(id),
    parent_id INTEGER REFERENCES document(id) ON DELETE SET NULL,
    title TEXT NOT NULL DEFAULT '未命名文档',
    sort_order INTEGER NOT NULL DEFAULT 0,
    content_lake TEXT NOT NULL DEFAULT '',
    plain_text TEXT NOT NULL DEFAULT '',
    updated_at INTEGER NOT NULL DEFAULT (CAST(unixepoch('subsec') * 1000 AS INTEGER)),
    last_opened_at INTEGER,
    deleted_at INTEGER,
    trash_root_id INTEGER
);

CREATE INDEX IF NOT EXISTS document_tree ON document(base_id, parent_id, sort_order);
CREATE INDEX IF NOT EXISTS document_trash ON document(trash_root_id);

CREATE TABLE IF NOT EXISTS image (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256 BLOB NOT NULL UNIQUE,
    mime_type TEXT NOT NULL,
    data BLOB NOT NULL
);

PRAGMA application_id = 0x51494d4f;
PRAGMA user_version = 1;
