pub(crate) mod service;

use crate::screenshots::PinBounds;
use rusqlite::{Connection, OptionalExtension, params};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Attachment {
    pub id: i64,
    pub path: PathBuf,
}

#[derive(Clone)]
pub struct Note {
    pub id: i64,
    pub draft: Draft,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub body: String,
    pub category: String,
}

pub struct Version {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub saved: String,
}

#[derive(Clone)]
pub struct Reminder {
    pub note: i64,
    pub title: String,
    pub due: i64,
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let db = Connection::open(path)?;
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS notes (
            id INTEGER PRIMARY KEY,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            updated INTEGER NOT NULL,
            deleted INTEGER NOT NULL DEFAULT 0,
            category TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS note_versions (
            id INTEGER PRIMARY KEY,
            note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            saved INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS note_cards (
            note_id INTEGER PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
            x INTEGER NOT NULL, y INTEGER NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS note_reminders (
            note_id INTEGER PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
            due INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS note_sync_map (
            note_id INTEGER PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,
            sync_id TEXT NOT NULL UNIQUE
         );
         CREATE TABLE IF NOT EXISTS note_attachments (
            id INTEGER PRIMARY KEY,
            note_id INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
            path TEXT NOT NULL,
            created_at INTEGER NOT NULL
         );",
    )?;
    if !db.column_exists(None, "notes", "category")? {
        db.execute(
            "ALTER TABLE notes ADD COLUMN category TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    Ok(db)
}

pub fn list(db: &Connection, deleted: bool) -> rusqlite::Result<Vec<Note>> {
    let mut statement = db.prepare(
        "SELECT id, title, body, category FROM notes WHERE deleted = ?1 ORDER BY updated DESC, id DESC",
    )?;
    statement.query_map([deleted], read_note)?.collect()
}

fn read_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        draft: Draft {
            title: row.get(1)?,
            body: row.get(2)?,
            category: row.get(3)?,
        },
    })
}

pub fn save(
    db: &mut Connection,
    id: Option<i64>,
    draft: &Draft,
    checkpoint: bool,
) -> rusqlite::Result<i64> {
    let tx = db.transaction()?;
    let Draft {
        title,
        body,
        category,
    } = draft;
    let id = match id {
        Some(id) => {
            let current = tx
                .query_row(
                    "SELECT title, body FROM notes WHERE id = ?1 AND deleted = 0",
                    [id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?
                .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            if current.0 != *title || current.1 != *body {
                if checkpoint && current.1 != *body {
                    record_version(&tx, id, &current.0, &current.1)?;
                }
                tx.execute(
                    "UPDATE notes SET title = ?2, body = ?3, updated = unixepoch() WHERE id = ?1",
                    params![id, title, body],
                )?;
            }
            tx.execute(
                "UPDATE notes SET category = ?2 WHERE id = ?1 AND category <> ?2",
                params![id, category],
            )?;
            id
        }
        None => tx.query_row(
            "INSERT INTO notes (title, body, updated, category) VALUES (?1, ?2, unixepoch(), ?3) RETURNING id",
            params![title, body, category],
            |row| row.get(0),
        )?,
    };
    tx.commit()?;
    Ok(id)
}

pub fn versions(db: &Connection, id: i64) -> rusqlite::Result<Vec<Version>> {
    let mut statement = db.prepare(
        "SELECT id, title, body, datetime(saved, 'unixepoch', 'localtime')
           FROM note_versions WHERE note_id = ?1 ORDER BY id DESC",
    )?;
    statement
        .query_map([id], |row| {
            Ok(Version {
                id: row.get(0)?,
                title: row.get(1)?,
                body: row.get(2)?,
                saved: row.get(3)?,
            })
        })?
        .collect()
}

pub fn save_body(
    db: &mut Connection,
    id: i64,
    new_title: Option<&str>,
    body: &str,
    checkpoint: bool,
) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    let (title, previous): (String, String) = tx.query_row(
        "SELECT title,body FROM notes WHERE id=?1 AND deleted=0",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if previous != body || new_title.is_some_and(|t| t != title) {
        if checkpoint {
            record_version(&tx, id, &title, &previous)?;
        }
        tx.execute(
            "UPDATE notes SET body=?1,title=coalesce(?3,title),updated=unixepoch() WHERE id=?2",
            params![body, id, new_title],
        )?;
    }
    tx.commit()
}

pub(crate) fn create_card(
    db: &mut Connection,
    title: &str,
    body: &str,
    bounds: PinBounds,
    directory: &Path,
    image: Option<&[u8]>,
) -> crate::clipboard::Result<i64> {
    let tx = db.transaction()?;
    let id = tx.query_row(
        "INSERT INTO notes (title, body, updated) VALUES (?2, ?1, unixepoch()) RETURNING id",
        [body, title],
        |row| row.get(0),
    )?;
    set_card(&tx, id, Some(bounds))?;
    if let Some(bytes) = image {
        add_attachment_bytes(directory, &tx, id, "png", bytes)?;
    }
    tx.commit()?;
    Ok(id)
}

pub fn save_metadata(db: &Connection, id: i64, draft: &Draft) -> rusqlite::Result<()> {
    if db.execute(
        "UPDATE notes SET updated=CASE WHEN title<>?2 THEN unixepoch() ELSE updated END,
         title=?2,category=?3 WHERE id=?1 AND deleted=0",
        params![id, draft.title, draft.category],
    )? == 0
    {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

pub fn cards(db: &Connection) -> rusqlite::Result<Vec<(Note, PinBounds)>> {
    db.prepare(
        "SELECT n.id,n.title,n.body,n.category,c.x,c.y,c.width,c.height
        FROM note_cards c JOIN notes n ON c.note_id=n.id WHERE n.deleted=0 ORDER BY n.id",
    )?
    .query_map([], |row| {
        Ok((
            read_note(row)?,
            PinBounds {
                x: row.get(4)?,
                y: row.get(5)?,
                width: row.get(6)?,
                height: row.get(7)?,
            },
        ))
    })?
    .collect()
}

pub fn set_card(db: &Connection, id: i64, bounds: Option<PinBounds>) -> rusqlite::Result<()> {
    if let Some(bounds) = bounds {
        db.execute("INSERT INTO note_cards(note_id,x,y,width,height) VALUES(?1,?2,?3,?4,?5)
            ON CONFLICT(note_id) DO UPDATE SET x=excluded.x,y=excluded.y,width=excluded.width,height=excluded.height",
            params![id,bounds.x,bounds.y,bounds.width,bounds.height])?;
    } else {
        db.execute("DELETE FROM note_cards WHERE note_id=?1", [id])?;
    }
    Ok(())
}

#[cfg(test)]
mod card_tests {
    use super::*;

    #[test]
    fn desktop_edits_and_manager_metadata_survive_reopening() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.sqlite3");
        let mut connection = open(&path).unwrap();
        let original = Draft {
            title: "Draft".into(),
            body: "First".into(),
            category: "Home".into(),
        };
        let note = save(&mut connection, None, &original, false).unwrap();
        set_card(
            &connection,
            note,
            Some(PinBounds {
                x: -240,
                y: 28,
                width: 300,
                height: 180,
            }),
        )
        .unwrap();
        save_body(&mut connection, note, None, "Second", true).unwrap();
        let metadata = Draft {
            title: "Updated title".into(),
            category: "Work".into(),
            ..original
        };
        save_metadata(&connection, note, &metadata).unwrap();
        drop(connection);
        let connection = open(&path).unwrap();
        let pinned = cards(&connection).unwrap();
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].0.draft.body, "Second");
        assert_eq!(pinned[0].0.draft.title, "Updated title");
        assert_eq!(pinned[0].0.draft.category, "Work");
        assert_eq!(pinned[0].1.x, -240);
        assert_eq!(versions(&connection, note).unwrap()[0].body, "First");
        set_card(&connection, note, None).unwrap();
        assert!(cards(&connection).unwrap().is_empty());
        assert_eq!(list(&connection, false).unwrap()[0].draft.body, "Second");
    }
}

pub fn restore(
    db: &mut Connection,
    id: i64,
    version: i64,
    expected: &Draft,
) -> crate::clipboard::Result<()> {
    let tx = db.transaction()?;
    let current = tx.query_row(
        "SELECT title, body FROM notes WHERE id = ?1 AND deleted = 0",
        [id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    if current.0 != expected.title || current.1 != expected.body {
        return Err(std::io::Error::other(
            "The note changed. Reopen its history before restoring.",
        )
        .into());
    }
    let (title, body): (String, String) = tx.query_row(
        "SELECT title, body FROM note_versions WHERE id = ?1 AND note_id = ?2",
        params![version, id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if current != (title.clone(), body.clone()) {
        record_version(&tx, id, &current.0, &current.1)?;
        tx.execute(
            "UPDATE notes SET title = ?2, body = ?3, updated = unixepoch() WHERE id = ?1",
            params![id, title, body],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn record_version(db: &Connection, id: i64, title: &str, body: &str) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO note_versions (note_id, title, body, saved) VALUES (?1, ?2, ?3, unixepoch())",
        params![id, title, body],
    )?;
    // Match the 30 versions per note retained by the existing Pane notes design.
    db.execute(
        "DELETE FROM note_versions WHERE note_id = ?1 AND id IN
            (SELECT id FROM note_versions WHERE note_id = ?1 ORDER BY id DESC LIMIT -1 OFFSET 30)",
        [id],
    )?;
    Ok(())
}

pub fn set_deleted(db: &Connection, id: i64, deleted: bool) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "UPDATE notes SET deleted = ?2, updated = unixepoch() WHERE id = ?1",
        params![id, deleted],
    )?;
    if deleted {
        tx.execute("DELETE FROM note_reminders WHERE note_id=?1", [id])?;
        tx.execute("DELETE FROM note_cards WHERE note_id=?1", [id])?;
    }
    tx.commit()
}

pub fn reminder(db: &Connection, note: i64) -> rusqlite::Result<Option<i64>> {
    db.query_row(
        "SELECT due FROM note_reminders WHERE note_id=?1",
        [note],
        |row| row.get(0),
    )
    .optional()
}

pub fn set_reminder(db: &Connection, note: i64, due: Option<i64>) -> rusqlite::Result<()> {
    if let Some(due) = due {
        if db.execute(
            "INSERT INTO note_reminders(note_id,due)
            SELECT id,?2 FROM notes WHERE id=?1 AND deleted=0
            ON CONFLICT(note_id) DO UPDATE SET due=excluded.due",
            params![note, due],
        )? == 0
        {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
    } else {
        db.execute("DELETE FROM note_reminders WHERE note_id=?1", [note])?;
    }
    Ok(())
}

pub fn next_reminder(db: &Connection) -> rusqlite::Result<Option<Reminder>> {
    db.query_row(
        "SELECT n.id,n.title,r.due FROM note_reminders r JOIN notes n ON n.id=r.note_id
        WHERE n.deleted=0 ORDER BY r.due,n.id LIMIT 1",
        [],
        |row| {
            Ok(Reminder {
                note: row.get(0)?,
                title: row.get(1)?,
                due: row.get(2)?,
            })
        },
    )
    .optional()
}

pub fn acknowledge_reminder(db: &Connection, note: i64, due: i64) -> rusqlite::Result<()> {
    db.execute(
        "DELETE FROM note_reminders WHERE note_id=?1 AND due=?2",
        params![note, due],
    )?;
    Ok(())
}

#[cfg(test)]
mod reminder_tests {
    use super::*;

    #[test]
    fn stale_acknowledgement_cannot_clear_a_rescheduled_reminder() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notes.sqlite3");
        let mut db = open(&path).unwrap();
        let id = save(
            &mut db,
            None,
            &Draft {
                title: "Reminder".into(),
                ..Draft::default()
            },
            false,
        )
        .unwrap();
        set_reminder(&db, id, Some(100)).unwrap();
        drop(db);
        let db = open(&path).unwrap();
        assert_eq!(next_reminder(&db).unwrap().unwrap().due, 100);
        set_reminder(&db, id, Some(200)).unwrap();
        acknowledge_reminder(&db, id, 100).unwrap();
        assert_eq!(reminder(&db, id).unwrap(), Some(200));
        assert!(versions(&db, id).unwrap().is_empty());
        set_deleted(&db, id, true).unwrap();
        set_deleted(&db, id, false).unwrap();
        assert!(next_reminder(&db).unwrap().is_none());
        assert!(reminder(&db, id).unwrap().is_none());
    }
}

pub fn replace_category(db: &Connection, from: &str, to: &str) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE notes SET category = ?2 WHERE category = ?1",
        params![from, to],
    )?;
    Ok(())
}

pub fn import_txt(db: &mut Connection, path: &Path) -> crate::clipboard::Result<i64> {
    if !is_txt(path) {
        return Err(io::Error::other("Select a .txt file").into());
    }
    let body = std::fs::read_to_string(path)?;
    let body = body.strip_prefix('\u{feff}').unwrap_or(&body);
    if body.contains('\0') {
        return Err(io::Error::other("The file contains NUL bytes").into());
    }
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    let title = path
        .file_stem()
        .ok_or_else(|| io::Error::other("The file has no name"))?
        .to_string_lossy();
    Ok(save(
        db,
        None,
        &Draft {
            title: title.into_owned(),
            body,
            category: String::new(),
        },
        false,
    )?)
}

pub fn export_txt(path: &Path, body: &str) -> crate::clipboard::Result<()> {
    if !is_txt(path) {
        return Err(io::Error::other("Use a .txt file name").into());
    }
    crate::storage::write_atomic(path, body.as_bytes())?;
    Ok(())
}

fn is_txt(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
}

pub fn suggested_file_name(title: &str, body: &str) -> String {
    let stem = if title.trim().is_empty() {
        body.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("")
    } else {
        title.trim()
    };
    // Follow Pane's existing 80 UTF-16 unit limit for suggested names so the
    // dialog can use the suggestion without carrying a whole paragraph.
    let mut name = String::new();
    let mut units = 0;
    for character in stem
        .chars()
        .filter(|c| !c.is_control() && !r#"<>:"/\|?*"#.contains(*c))
    {
        units += character.len_utf16();
        if units > 80 {
            break;
        }
        name.push(character);
    }
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() {
        return "Untitled.txt".to_owned();
    }
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2"
                    | "3"
                    | "4"
                    | "5"
                    | "6"
                    | "7"
                    | "8"
                    | "9"
                    | "\u{b9}"
                    | "\u{b2}"
                    | "\u{b3}"
            )
        })
    });
    format!("{}{name}.txt", if reserved { "_" } else { "" })
}

pub fn ensure_sync_id(db: &Connection, note_id: i64) -> rusqlite::Result<String> {
    if let Some(existing) = db
        .query_row(
            "SELECT sync_id FROM note_sync_map WHERE note_id = ?1",
            [note_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(existing);
    }
    let sync_id = uuid::Uuid::new_v4().to_string();
    db.execute(
        "INSERT OR IGNORE INTO note_sync_map (note_id, sync_id) VALUES (?1, ?2)",
        params![note_id, sync_id],
    )?;
    db.query_row(
        "SELECT sync_id FROM note_sync_map WHERE note_id = ?1",
        [note_id],
        |row| row.get(0),
    )
}

pub fn apply_sync_record(
    db: &mut Connection,
    sync_id: &str,
    field: &str,
    payload_json: Option<&str>,
) -> crate::clipboard::Result<()> {
    let tx = db.transaction()?;
    let existing_id: Option<i64> = tx
        .query_row(
            "SELECT note_id FROM note_sync_map WHERE sync_id = ?1",
            [sync_id],
            |row| row.get(0),
        )
        .optional()?;
    match field {
        "content" => match payload_json {
            None => {
                if let Some(id) = existing_id {
                    tx.execute("DELETE FROM notes WHERE id = ?1", [id])?;
                }
            }
            Some(raw) => {
                let val: serde_json::Value = serde_json::from_str(raw)?;
                let title = val["title"].as_str().unwrap_or("Synced Note");
                let body = val["body"].as_str().unwrap_or("");
                let category = val["category"].as_str().unwrap_or("");
                if let Some(id) = existing_id {
                    tx.execute(
                        "UPDATE notes SET title = ?2, body = ?3, updated = unixepoch(), deleted = 0 WHERE id = ?1",
                        params![id, title, body],
                    )?;
                    if !category.is_empty() {
                        tx.execute(
                            "UPDATE notes SET category = ?2 WHERE id = ?1",
                            params![id, category],
                        )?;
                    }
                } else {
                    let id: i64 = tx.query_row(
                        "INSERT INTO notes (title, body, updated, category) VALUES (?1, ?2, unixepoch(), ?3) RETURNING id",
                        params![title, body, category],
                        |row| row.get(0),
                    )?;
                    tx.execute(
                        "INSERT INTO note_sync_map (note_id, sync_id) VALUES (?1, ?2)",
                        params![id, sync_id],
                    )?;
                }
            }
        },
        "category" => {
            if let (Some(id), Some(raw)) = (existing_id, payload_json) {
                let val: serde_json::Value = serde_json::from_str(raw)?;
                if let Some(cat) = val["category"].as_str().or_else(|| val.as_str()) {
                    tx.execute(
                        "UPDATE notes SET category = ?2 WHERE id = ?1",
                        params![id, cat],
                    )?;
                }
            }
        }
        "recycled" => {
            if let (Some(id), Some(raw)) = (existing_id, payload_json) {
                let val: serde_json::Value = serde_json::from_str(raw)?;
                let recycled = val["recycled"]
                    .as_bool()
                    .or_else(|| val.as_bool())
                    .unwrap_or(false);
                tx.execute(
                    "UPDATE notes SET deleted = ?2 WHERE id = ?1",
                    params![id, i32::from(recycled)],
                )?;
            }
        }
        _ => {}
    }
    tx.commit()?;
    Ok(())
}

pub fn add_attachment(
    data_dir: &Path,
    db: &Connection,
    note_id: i64,
    source: &Path,
) -> crate::clipboard::Result<Attachment> {
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("png");
    let bytes = std::fs::read(source)?;
    add_attachment_bytes(data_dir, db, note_id, ext, &bytes)
}

pub fn add_attachment_bytes(
    data_dir: &Path,
    db: &Connection,
    note_id: i64,
    ext: &str,
    bytes: &[u8],
) -> crate::clipboard::Result<Attachment> {
    let dir = data_dir.join("note-attachments");
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(format!("{}.{ext}", uuid::Uuid::new_v4()));
    crate::storage::write_atomic(&target, bytes)?;
    let stored = target.to_string_lossy().into_owned();
    let id: i64 = db.query_row(
        "INSERT INTO note_attachments (note_id, path, created_at) VALUES (?1, ?2, unixepoch()) RETURNING id",
        params![note_id, stored],
        |row| row.get(0),
    )?;
    Ok(Attachment { id, path: target })
}

pub fn is_image_attachment(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
        )
    })
}

pub fn attachments(db: &Connection, note_id: i64) -> rusqlite::Result<Vec<Attachment>> {
    let mut stmt =
        db.prepare("SELECT id, path FROM note_attachments WHERE note_id = ?1 ORDER BY id ASC")?;
    stmt.query_map([note_id], |row| {
        Ok(Attachment {
            id: row.get(0)?,
            path: PathBuf::from(row.get::<_, String>(1)?),
        })
    })?
    .collect()
}

pub fn remove_attachment(db: &Connection, attachment_id: i64) -> crate::clipboard::Result<()> {
    let path: Option<String> = db
        .query_row(
            "SELECT path FROM note_attachments WHERE id = ?1",
            [attachment_id],
            |row| row.get(0),
        )
        .optional()?;
    db.execute(
        "DELETE FROM note_attachments WHERE id = ?1",
        [attachment_id],
    )?;
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

#[cfg(test)]
mod attachment_sync_tests {
    use super::*;

    #[test]
    fn image_only_card_commits_with_its_attachment_or_rolls_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = open(&dir.path().join("notes.sqlite3")).unwrap();
        let bounds = PinBounds { x: 10, y: 20, width: 300, height: 200 };
        let invalid = dir.path().join("notes.sqlite3");
        assert!(create_card(&mut db, "", "", bounds, &invalid, Some(b"image")).is_err());
        assert!(list(&db, false).unwrap().is_empty());
        assert!(cards(&db).unwrap().is_empty());
        let id = create_card(&mut db, "", "", bounds, dir.path(), Some(b"image")).unwrap();
        assert_eq!(cards(&db).unwrap()[0].0.id, id);
        let items = attachments(&db, id).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(std::fs::read(&items[0].path).unwrap(), b"image");
    }

    #[test]
    fn attachments_and_sync_mapping_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = open(&dir.path().join("notes.sqlite3")).unwrap();
        let note_id = save(
            &mut db,
            None,
            &Draft {
                title: "Spec".to_owned(),
                body: "# Heading\n- item".to_owned(),
                category: "Work".to_owned(),
            },
            true,
        )
        .unwrap();

        let src_img = dir.path().join("sample.png");
        std::fs::write(&src_img, b"\x89PNG\r\n\x1a\nfixture").unwrap();
        let att = add_attachment(dir.path(), &db, note_id, &src_img).unwrap();
        assert!(att.path.exists());
        assert_eq!(attachments(&db, note_id).unwrap().len(), 1);
        remove_attachment(&db, att.id).unwrap();
        assert!(attachments(&db, note_id).unwrap().is_empty());
        assert!(!att.path.exists());

        let sync_id = ensure_sync_id(&db, note_id).unwrap();
        assert_eq!(sync_id, ensure_sync_id(&db, note_id).unwrap());

        apply_sync_record(
            &mut db,
            "remote-sync-1",
            "content",
            Some(r#"{"title":"Remote","body":"From cloud","category":"Sync"}"#),
        )
        .unwrap();
        let active = list(&db, false).unwrap();
        assert!(
            active
                .iter()
                .any(|n| n.draft.title == "Remote" && n.draft.body == "From cloud")
        );

        apply_sync_record(&mut db, "remote-sync-1", "recycled", Some("true")).unwrap();
        assert!(
            !list(&db, false)
                .unwrap()
                .iter()
                .any(|n| n.draft.title == "Remote")
        );
        assert!(
            list(&db, true)
                .unwrap()
                .iter()
                .any(|n| n.draft.title == "Remote")
        );

        apply_sync_record(&mut db, "remote-sync-1", "content", None).unwrap();
        assert!(
            !list(&db, true)
                .unwrap()
                .iter()
                .any(|n| n.draft.title == "Remote")
        );
    }
}
