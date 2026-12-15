use rusqlite::{Connection, params};
use std::{fs, path::Path};

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Language {
    Chinese,
    English,
    Japanese,
    Korean,
    French,
    German,
    Spanish,
    Russian,
}

impl Language {
    pub const ALL: [Self; 8] = [
        Self::Chinese,
        Self::English,
        Self::Japanese,
        Self::Korean,
        Self::French,
        Self::German,
        Self::Spanish,
        Self::Russian,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Chinese => "Chinese",
            Self::English => "English",
            Self::Japanese => "Japanese",
            Self::Korean => "Korean",
            Self::French => "French",
            Self::German => "German",
            Self::Spanish => "Spanish",
            Self::Russian => "Russian",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chinese => crate::i18n::tr("中文", "Chinese"),
            Self::English => crate::i18n::tr("英文", "English"),
            Self::Japanese => crate::i18n::tr("日文", "Japanese"),
            Self::Korean => crate::i18n::tr("韩文", "Korean"),
            Self::French => crate::i18n::tr("法文", "French"),
            Self::German => crate::i18n::tr("德文", "German"),
            Self::Spanish => crate::i18n::tr("西班牙文", "Spanish"),
            Self::Russian => crate::i18n::tr("俄文", "Russian"),
        }
    }
}

pub fn detect(text: &str) -> Option<Language> {
    let mut hangul = false;
    let (mut han, mut letters, mut ascii) = (0_usize, 0_usize, 0_usize);
    for character in text.chars() {
        match character as u32 {
            0x3041..=0x3096 | 0x30a1..=0x30fa | 0xff66..=0xff9d => return Some(Language::Japanese),
            0x1100..=0x11ff | 0x3131..=0x318e | 0xac00..=0xd7a3 => hangul = true,
            0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => han += 1,
            _ if character.is_alphabetic() => {
                letters += 1;
                ascii += usize::from(character.is_ascii());
            }
            _ => {}
        }
    }
    if hangul {
        Some(Language::Korean)
    } else if han > 0 && han >= letters / 4 {
        Some(Language::Chinese)
    } else if letters > 0 && ascii >= (letters + han).div_ceil(2) {
        Some(Language::English)
    } else {
        None
    }
}

pub fn target(text: &str, manual: Option<Language>) -> Language {
    manual.unwrap_or_else(|| {
        if detect(text) == Some(Language::Chinese) {
            Language::English
        } else {
            Language::Chinese
        }
    })
}

#[derive(Clone)]
pub struct Entry {
    pub source: String,
    pub target: String,
    pub result: String,
}

// Preserve the translation window's existing retention count.
const HISTORY_ENTRIES: i64 = 200;

fn open(data: &Path) -> crate::storage::Result<Connection> {
    fs::create_dir_all(data)?;
    let db = Connection::open(data.join("translation.sqlite3"))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS translation_history (
            id INTEGER PRIMARY KEY, source TEXT NOT NULL, target TEXT NOT NULL,
            result TEXT NOT NULL, UNIQUE(source, target)
        );
        CREATE TABLE IF NOT EXISTS translation_settings (
            id INTEGER PRIMARY KEY, remember INTEGER NOT NULL
        );
        INSERT OR IGNORE INTO translation_settings VALUES (1, false);",
    )?;
    Ok(db)
}

pub fn history(data: &Path) -> crate::storage::Result<(bool, Vec<Entry>)> {
    let db = open(data)?;
    let enabled = db.query_row(
        "SELECT remember FROM translation_settings WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    let mut query =
        db.prepare("SELECT source, target, result FROM translation_history ORDER BY id DESC")?;
    let entries = query
        .query_map([], |row| {
            Ok(Entry {
                source: row.get(0)?,
                target: row.get(1)?,
                result: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((enabled, entries))
}

pub fn set_remember(data: &Path, remember: bool) -> crate::storage::Result<()> {
    open(data)?.execute(
        "UPDATE translation_settings SET remember=?1 WHERE id=1",
        [remember],
    )?;
    Ok(())
}

pub fn remember(data: &Path, entry: &Entry) -> crate::storage::Result<()> {
    let mut db = open(data)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let written = tx.execute(
        "INSERT OR REPLACE INTO translation_history(source, target, result)
        SELECT ?1, ?2, ?3 WHERE (SELECT remember FROM translation_settings WHERE id=1)",
        params![entry.source, entry.target, entry.result],
    )?;
    if written != 0 {
        tx.execute(
            "DELETE FROM translation_history WHERE id IN
            (SELECT id FROM translation_history ORDER BY id DESC LIMIT -1 OFFSET ?1)",
            [HISTORY_ENTRIES],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn remove(data: &Path, entry: Option<&Entry>) -> crate::storage::Result<()> {
    let db = open(data)?;
    if let Some(entry) = entry {
        db.execute(
            "DELETE FROM translation_history WHERE source=?1 AND target=?2",
            params![entry.source, entry.target],
        )?;
    } else {
        db.execute("DELETE FROM translation_history", [])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translation_auto_direction_respects_source_and_manual_target() {
        assert_eq!(target("窗格应用", None).name(), "English");
        assert_eq!(target("native application", None).name(), "Chinese");
        assert_eq!(detect("ウィンドウ").map(Language::name), Some("Japanese"));
        assert_eq!(detect("응용 프로그램").map(Language::name), Some("Korean"));
        assert_eq!(target("窗格应用", Some(Language::French)).name(), "French");
    }

    #[test]
    fn translation_history_is_opt_in_and_separate_from_dictionary() {
        let data = tempfile::tempdir().unwrap();
        let data = data.path();
        let mut entry = Entry {
            source: "pane".into(),
            target: "Chinese".into(),
            result: "窗格".into(),
        };
        remember(data, &entry).unwrap();
        assert!(history(data).unwrap().1.is_empty());
        set_remember(data, true).unwrap();
        remember(data, &entry).unwrap();
        entry.result = "窗格应用".into();
        remember(data, &entry).unwrap();
        crate::dictionary::remember(data, "pane").unwrap();
        let (enabled, entries) = history(data).unwrap();
        assert!(enabled);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].result, entry.result);
        remove(data, Some(&entry)).unwrap();
        assert!(history(data).unwrap().1.is_empty());
        assert_eq!(crate::dictionary::history(data).unwrap(), ["pane"]);
    }
}
