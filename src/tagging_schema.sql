-- Folder DIT schema v2. Installed transactionally by tagging_sqlite.rs.
CREATE TABLE media (
    id INTEGER PRIMARY KEY,
    relative_path TEXT NOT NULL UNIQUE CHECK (length(relative_path) > 0),
    size_bytes INTEGER CHECK (size_bytes >= 0),
    first_chunk_sha256 TEXT CHECK (length(first_chunk_sha256) = 64 AND first_chunk_sha256 NOT GLOB '*[^0-9a-f]*'),
    CHECK ((size_bytes IS NULL AND first_chunk_sha256 IS NULL)
        OR (size_bytes IS NOT NULL AND first_chunk_sha256 IS NOT NULL))
);

CREATE INDEX media_first_chunk ON media(size_bytes, first_chunk_sha256);

CREATE TABLE tag_trees (
    code TEXT PRIMARY KEY NOT NULL CHECK (code IN ('C', 'S'))
);
INSERT INTO tag_trees (code) VALUES ('C'), ('S');

CREATE TABLE tag_rules (
    id INTEGER PRIMARY KEY,
    parent_id INTEGER,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    shortcut TEXT UNIQUE,
    sort_order INTEGER NOT NULL DEFAULT 0 CHECK (sort_order >= 0),
    ignore_short_media INTEGER CHECK (ignore_short_media IN (0, 1)),
    CHECK (parent_id IS NULL OR parent_id <> id),
    FOREIGN KEY (parent_id) REFERENCES tag_rules(id)
        ON DELETE NO ACTION DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX tag_rules_parent ON tag_rules(parent_id);

-- Only root tags receive explicit tree ownership. Descendants inherit it.
CREATE TABLE tag_tree_roots (
    tag_id INTEGER PRIMARY KEY REFERENCES tag_rules(id) ON DELETE CASCADE,
    tree_code TEXT NOT NULL REFERENCES tag_trees(code) ON DELETE RESTRICT
);
CREATE INDEX tag_tree_roots_tree ON tag_tree_roots(tree_code);

-- One selected endpoint per media/tree, validated transactionally by the app.
-- The selected endpoint may itself have children. Ancestors are derived.
-- No rows means unmarked; no separate empty media_marks record is required.
CREATE TABLE media_tag_assignments (
    media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tag_rules(id)
        ON DELETE NO ACTION DEFERRABLE INITIALLY DEFERRED,
    PRIMARY KEY (media_id, tag_id)
);
CREATE INDEX media_tag_assignments_tag ON media_tag_assignments(tag_id);

CREATE TABLE media_labels (
    media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    display_label TEXT NOT NULL CHECK (length(trim(display_label)) > 0)
);

-- Optional historical stem retained for files renamed by older app releases.
CREATE TABLE media_origins (
    media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    original_stem TEXT NOT NULL
);

CREATE TABLE manual_dates (
    media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
    date TEXT NOT NULL CHECK (
        length(date) = 8 AND date NOT GLOB '*[^0-9]*'
    )
);

-- Paths below are historical event snapshots, not copies of current media paths.
CREATE TABLE directory_operations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    media_id INTEGER REFERENCES media(id) ON DELETE SET NULL,
    old_path TEXT NOT NULL,
    new_path TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('planned', 'moved', 'failed')),
    error TEXT,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX directory_operations_media ON directory_operations(media_id);

-- Convenience view only: this does not duplicate stored tree membership.
CREATE VIEW tag_tree_membership AS
WITH RECURSIVE membership(tag_id, tree_code) AS (
    SELECT tag_id, tree_code FROM tag_tree_roots
    UNION
    SELECT child.id, membership.tree_code
    FROM tag_rules AS child
    JOIN membership ON child.parent_id = membership.tag_id
)
SELECT tag_id, tree_code FROM membership;
