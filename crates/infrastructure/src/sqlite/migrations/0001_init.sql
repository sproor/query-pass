CREATE TABLE connections (
    id TEXT PRIMARY KEY,
    position INTEGER NOT NULL,
    -- Everything the user entered, except the password.
    settings TEXT NOT NULL
) STRICT;

CREATE TABLE catalogs (
    connection_id TEXT PRIMARY KEY REFERENCES connections (id) ON DELETE CASCADE,
    content TEXT NOT NULL
) STRICT;

-- Masking rules and editor tabs.
CREATE TABLE settings (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    profile_id TEXT NOT NULL,
    profile_name TEXT NOT NULL,
    sql TEXT NOT NULL,
    outcome TEXT NOT NULL,
    error TEXT
) STRICT;
