CREATE TABLE space (
    id TEXT PRIMARY KEY CHECK (id = 'pane'),
    wrapped_key TEXT NOT NULL,
    compacted_through INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE pairing (
    code_hash TEXT PRIMARY KEY,
    expires_at INTEGER NOT NULL,
    consumed_at INTEGER
);

CREATE TABLE device (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    paired_at INTEGER NOT NULL,
    revoked_at INTEGER
);

CREATE TABLE change_log (
    version INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK (kind IN ('setting', 'note')),
    entity TEXT NOT NULL,
    field TEXT NOT NULL,
    cipher BLOB,
    base INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX change_log_created ON change_log (created_at);

CREATE TABLE record (
    kind TEXT NOT NULL,
    entity TEXT NOT NULL,
    field TEXT NOT NULL,
    cipher BLOB,
    version INTEGER NOT NULL UNIQUE,
    base INTEGER NOT NULL,
    operation_id TEXT NOT NULL,
    PRIMARY KEY (kind, entity, field)
);

-- A delete replaces the content record and remembers which revision it deleted.
-- Metadata stays hidden with that record and is available if a concurrent edit wins.
CREATE TRIGGER apply_change AFTER INSERT ON change_log
BEGIN
    INSERT INTO record (kind, entity, field, cipher, version, base, operation_id)
    VALUES (NEW.kind, NEW.entity, NEW.field, NEW.cipher, NEW.version, NEW.base, NEW.operation_id)
    ON CONFLICT (kind, entity, field) DO UPDATE SET
        cipher = excluded.cipher, version = excluded.version, base = excluded.base,
        operation_id = excluded.operation_id;
END;

CREATE TABLE clipboard (
    id TEXT PRIMARY KEY,
    cipher BLOB NOT NULL,
    object_id TEXT UNIQUE,
    device_id TEXT NOT NULL,
    copied_at INTEGER NOT NULL,
    operation_id TEXT NOT NULL
);
CREATE INDEX clipboard_order ON clipboard (copied_at DESC, operation_id DESC);

CREATE TABLE clipboard_operation (
    id TEXT PRIMARY KEY,
    entry_id TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX clipboard_operation_created ON clipboard_operation (created_at);

CREATE TABLE image_upload (
    id TEXT PRIMARY KEY,
    device_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    original INTEGER NOT NULL DEFAULT 0,
    thumbnail INTEGER NOT NULL DEFAULT 0,
    retired INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX image_upload_cleanup ON image_upload (retired, created_at);

CREATE TRIGGER retire_clipboard_image AFTER DELETE ON clipboard
WHEN OLD.object_id IS NOT NULL
BEGIN
    UPDATE image_upload SET retired = 1 WHERE id = OLD.object_id;
END;
