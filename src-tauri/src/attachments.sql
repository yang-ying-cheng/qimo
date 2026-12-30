-- Install only when a library receives its first attachment. Existing image
-- and document tables need no rewrite, even in very large libraries.
CREATE TABLE attachment (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256 TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL
);

-- Chunk IDs preserve append order without imposing SQLite's single-BLOB
-- size limit on the complete file.
CREATE TABLE attachment_chunk (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    attachment_id INTEGER NOT NULL REFERENCES attachment(id) ON DELETE CASCADE,
    data BLOB NOT NULL CHECK (length(data) BETWEEN 1 AND 1048576)
);
CREATE INDEX attachment_order ON attachment_chunk(attachment_id, id);

PRAGMA user_version = 3;
