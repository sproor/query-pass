CREATE TABLE activity (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    agent TEXT NOT NULL,
    environment TEXT NOT NULL,
    question TEXT NOT NULL,
    -- Everything below is empty until the entry is completed.
    took_ms INTEGER,
    outcome TEXT,
    connection TEXT,
    rows INTEGER,
    is_unmasked INTEGER,
    note TEXT,
    -- Exactly what the agent got.
    answer TEXT
) STRICT;

CREATE INDEX activity_by_time ON activity (at);

-- Empty for entries from before this version.
ALTER TABLE history ADD COLUMN environment TEXT;
