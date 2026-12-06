use crate::{clipboard, plugins, storage, sync::SyncStore};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

const PLUGIN_SYNC_SNAPSHOT: &str = "plugin-sync-settings.json";
const RESTORE_PREFIX: &str = ".restore-backup-";
const RESTORE_JOURNAL: &str = ".backup-restore.json";
const RESTORE_ORIGINALS: &str = ".backup-restore-originals";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferScope {
    pub settings: bool,
    pub launcher: bool,
    pub clipboard: bool,
    pub notes: bool,
    pub screenshots_ocr: bool,
    pub gestures: bool,
    pub ai_config: bool,
    pub plugins: bool,
    pub desktop_cards: bool,
}

impl TransferScope {
    pub fn all() -> Self {
        Self {
            settings: true,
            launcher: true,
            clipboard: true,
            notes: true,
            screenshots_ocr: true,
            gestures: true,
            ai_config: true,
            plugins: true,
            desktop_cards: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct BackupEntry {
    relative_path: String,
    sha256: String,
    data_b64: String,
}

#[derive(Serialize, Deserialize)]
struct BackupArchive {
    format_version: u32,
    created_at: String,
    scope: TransferScope,
    entries: Vec<BackupEntry>,
}

#[derive(Clone, Debug)]
pub struct TransferSummary {
    pub files: usize,
    pub bytes: usize,
}

pub fn export_backup(
    data_dir: &Path,
    destination: &Path,
    scope: TransferScope,
) -> clipboard::Result<TransferSummary> {
    let mut paths = Vec::new();
    if scope.settings {
        push_if_exists(data_dir, "host-settings.json", &mut paths);
        push_if_exists(data_dir, "folder-jump.json", &mut paths);
        push_if_exists(data_dir, "super-panel.json", &mut paths);
    }
    if scope.launcher {
        push_if_exists(data_dir, "launcher-state.json", &mut paths);
        push_if_exists(data_dir, "launcher-portable.json", &mut paths);
    }
    if scope.clipboard {
        push_if_exists(data_dir, "clipboard.sqlite3", &mut paths);
        collect_dir(data_dir, Path::new("clipboard-images"), &mut paths)?;
    }
    if scope.notes {
        push_if_exists(data_dir, "notes.sqlite3", &mut paths);
        push_if_exists(data_dir, "note-capsules.json", &mut paths);
        collect_dir(data_dir, Path::new("note-attachments"), &mut paths)?;
    }
    if scope.screenshots_ocr {
        push_if_exists(data_dir, "screenshots.sqlite3", &mut paths);
        push_if_exists(data_dir, "ocr-history.sqlite3", &mut paths);
        collect_dir(data_dir, Path::new("screenshots"), &mut paths)?;
    }
    if scope.gestures {
        push_if_exists(data_dir, "gestures.json", &mut paths);
    }
    if scope.ai_config {
        push_if_exists(data_dir, "ai.json", &mut paths);
        push_if_exists(data_dir, "translation-history.sqlite3", &mut paths);
        push_if_exists(data_dir, "dictionary-history.sqlite3", &mut paths);
    }
    if scope.plugins {
        collect_dir(data_dir, Path::new("plugins"), &mut paths)?;
    }
    if scope.desktop_cards {
        push_if_exists(data_dir, "desktop-cards.json", &mut paths);
        push_if_exists(data_dir, "card-workspace.json", &mut paths);
    }

    let mut entries = Vec::with_capacity(paths.len());
    let mut total_bytes = 0usize;
    let mut append = |relative_path: String, bytes: Vec<u8>| {
        total_bytes += bytes.len();
        entries.push(BackupEntry {
            relative_path,
            sha256: sha256_hex(&bytes),
            data_b64: STANDARD.encode(&bytes),
        });
    };
    for rel in paths {
        let bytes = fs::read(data_dir.join(&rel))?;
        append(rel.to_string_lossy().replace('\\', "/"), bytes);
    }
    if scope.plugins && data_dir.join("sync.sqlite3").try_exists()? {
        let store = SyncStore::open(data_dir)?;
        let mut settings = BTreeMap::new();
        for plugin in plugins::list(data_dir)? {
            for field in plugin.sync_fields() {
                if let Some(payload) = store.read_plugin_setting(&field)? {
                    settings.insert(field, serde_json::from_str::<serde_json::Value>(&payload)?);
                }
            }
        }
        if !settings.is_empty() {
            append(PLUGIN_SYNC_SNAPSHOT.into(), serde_json::to_vec(&settings)?);
        }
    }
    let archive = BackupArchive {
        format_version: 1,
        created_at: chrono::Utc::now().to_rfc3339(),
        scope,
        entries,
    };
    let json = serde_json::to_vec(&archive)?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json)?;
    let compressed = encoder.finish()?;
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    storage::write_atomic(destination, &compressed)?;
    Ok(TransferSummary {
        files: archive.entries.len(),
        bytes: total_bytes,
    })
}

pub struct PreparedBackup {
    files: Vec<(PathBuf, Vec<u8>)>,
    plugin_sync_settings: Option<BTreeMap<String, serde_json::Value>>,
    summary: TransferSummary,
}

pub fn prepare_import(archive_path: &Path) -> clipboard::Result<PreparedBackup> {
    let raw = fs::read(archive_path)?;
    let mut decoder = GzDecoder::new(&raw[..]);
    let mut json_bytes = Vec::new();
    decoder.read_to_end(&mut json_bytes)?;
    let archive: BackupArchive = serde_json::from_slice(&json_bytes)?;
    if archive.format_version != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Unsupported backup format version {}",
                archive.format_version
            ),
        )
        .into());
    }
    // Validate every path and SHA-256 checksum BEFORE modifying anything on disk.
    let mut decoded = Vec::with_capacity(archive.entries.len());
    let mut total_bytes = 0usize;
    let mut plugin_sync_settings = None;
    for entry in &archive.entries {
        let rel = safe_relative(&entry.relative_path)?;
        if rel.components().next().is_some_and(|part| {
            let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
            matches!(name.as_str(), RESTORE_JOURNAL | RESTORE_ORIGINALS)
                || name.starts_with(RESTORE_PREFIX)
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Backup entry overlaps restore state",
            )
            .into());
        }
        let bytes = STANDARD.decode(&entry.data_b64)?;
        if sha256_hex(&bytes) != entry.sha256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Integrity check failed for {}", entry.relative_path),
            )
            .into());
        }
        total_bytes += bytes.len();
        if rel == Path::new(PLUGIN_SYNC_SNAPSHOT) {
            let settings: BTreeMap<String, serde_json::Value> = serde_json::from_slice(&bytes)?;
            // The setting field is a SHA-256 digest with each nibble encoded as a letter.
            if !archive.scope.plugins
                || plugin_sync_settings.is_some()
                || settings.keys().any(|field| {
                    field.len() != 64 || !field.bytes().all(|byte| (b'a'..=b'p').contains(&byte))
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Invalid plugin sync snapshot",
                )
                .into());
            }
            plugin_sync_settings = Some(settings);
        } else {
            decoded.push((rel, bytes));
        }
    }
    Ok(PreparedBackup {
        files: decoded,
        plugin_sync_settings,
        summary: TransferSummary {
            files: archive.entries.len(),
            bytes: total_bytes,
        },
    })
}

pub fn stage_import(data_dir: &Path, archive_path: &Path) -> clipboard::Result<tempfile::TempPath> {
    let mut staged = tempfile::Builder::new()
        .prefix(RESTORE_PREFIX)
        .tempfile_in(data_dir)?;
    io::copy(&mut fs::File::open(archive_path)?, staged.as_file_mut())?;
    prepare_import(staged.path())?;
    staged.as_file().sync_all()?;
    Ok(staged.into_temp_path())
}

pub fn apply_staged_import(data_dir: &Path, path: &Path) -> clipboard::Result<TransferSummary> {
    if !path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(RESTORE_PREFIX))
        || path.parent().map(Path::canonicalize).transpose()? != Some(data_dir.canonicalize()?)
    {
        return Err(
            io::Error::new(io::ErrorKind::InvalidInput, "Invalid staged backup path").into(),
        );
    }
    let result = prepare_import(path).and_then(|backup| backup.apply(data_dir));
    if let Err(error) = fs::remove_file(path) {
        return Err(io::Error::other(match result {
            Ok(_) => format!(
                "Backup restored; could not remove staged file {}: {error}",
                path.display()
            ),
            Err(restore_error) => format!(
                "{restore_error}. Could not remove staged file {}: {error}",
                path.display()
            ),
        })
        .into());
    }
    result
}

impl PreparedBackup {
    pub fn apply(self, data_dir: &Path) -> clipboard::Result<TransferSummary> {
        fs::create_dir_all(data_dir)?;
        let mut journal = RestoreJournal::begin(data_dir, &self.files)?;
        for (written, (relative, bytes)) in self.files.iter().enumerate() {
            if let Err(error) = write_restored_file(&data_dir.join(relative), bytes) {
                if let Err(recovery_error) = journal.rollback(data_dir, written) {
                    return Err(io::Error::other(format!(
                        "{error}. Backup rollback is pending: {recovery_error}"
                    ))
                    .into());
                }
                return Err(error.into());
            }
        }
        // Once every file is in place, committing the plugin transaction is idempotent.
        // Recovery repeats only that transaction if the process stops during this phase.
        journal.plugin_settings = Some(self.plugin_sync_settings.unwrap_or_default());
        journal.persist(data_dir)?;
        journal.finish(data_dir)?;
        Ok(self.summary)
    }
}

#[derive(Serialize, Deserialize)]
struct RestoreJournal {
    originals: Vec<(PathBuf, bool)>,
    plugin_settings: Option<BTreeMap<String, serde_json::Value>>,
}

impl RestoreJournal {
    fn begin(data_dir: &Path, files: &[(PathBuf, Vec<u8>)]) -> clipboard::Result<Self> {
        if data_dir.join(RESTORE_JOURNAL).try_exists()? {
            return Err(io::Error::other("A backup restore is pending").into());
        }
        let copies = data_dir.join(RESTORE_ORIGINALS);
        remove_originals(&copies)?;
        fs::create_dir(&copies)?;
        let mut originals = Vec::with_capacity(files.len());
        for (index, (relative, _)) in files.iter().enumerate() {
            let source = match fs::File::open(data_dir.join(relative)) {
                Ok(source) => Some(source),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            let existed = source.is_some();
            if let Some(mut source) = source {
                let mut copy = fs::File::create(copies.join(index.to_string()))?;
                io::copy(&mut source, &mut copy)?;
                copy.sync_all()?;
            }
            originals.push((relative.clone(), existed));
        }
        let journal = Self {
            originals,
            plugin_settings: None,
        };
        journal.persist(data_dir)?;
        Ok(journal)
    }

    fn persist(&self, data_dir: &Path) -> clipboard::Result<()> {
        storage::write_atomic(&data_dir.join(RESTORE_JOURNAL), &serde_json::to_vec(self)?)?;
        Ok(())
    }

    fn rollback(&self, data_dir: &Path, written: usize) -> clipboard::Result<()> {
        let copies = data_dir.join(RESTORE_ORIGINALS);
        for (index, (relative, existed)) in self.originals.iter().take(written).enumerate().rev() {
            let target = data_dir.join(safe_relative(&relative.to_string_lossy())?);
            if *existed {
                let original = fs::read(copies.join(index.to_string()))?;
                let unchanged = fs::read(&target).is_ok_and(|current| current == original);
                if !unchanged {
                    write_restored_file(&target, &original)?;
                }
            } else {
                match fs::remove_file(&target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
        self.finish(data_dir)
    }

    fn finish(&self, data_dir: &Path) -> clipboard::Result<()> {
        if let Some(settings) = &self.plugin_settings
            && !settings.is_empty()
        {
            SyncStore::open(data_dir)?.restore_plugin_settings(settings.clone())?;
        }
        // Commit by removing the journal before deleting recovery copies.
        fs::remove_file(data_dir.join(RESTORE_JOURNAL))?;
        remove_originals(&data_dir.join(RESTORE_ORIGINALS))?;
        Ok(())
    }
}

fn write_restored_file(target: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    storage::write_atomic(target, bytes).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("Could not replace {}: {error}", target.display()),
        )
    })
}

fn remove_originals(directory: &Path) -> io::Result<()> {
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn recover_interrupted_import(data_dir: &Path) -> clipboard::Result<Option<String>> {
    let bytes = match fs::read(data_dir.join(RESTORE_JOURNAL)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            remove_originals(&data_dir.join(RESTORE_ORIGINALS))?;
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let journal: RestoreJournal = serde_json::from_slice(&bytes)?;
    if journal.plugin_settings.is_some() {
        journal.finish(data_dir)?;
        Ok(Some("Completed the interrupted backup restore".into()))
    } else {
        journal.rollback(data_dir, journal.originals.len())?;
        Ok(Some("Rolled back the interrupted backup restore".into()))
    }
}

pub fn import_recovery_pending(data_dir: &Path) -> io::Result<bool> {
    data_dir.join(RESTORE_JOURNAL).try_exists()
}

fn push_if_exists(root: &Path, rel: &str, out: &mut Vec<PathBuf>) {
    let path = PathBuf::from(rel);
    if root.join(&path).is_file() {
        out.push(path);
    }
}

fn collect_dir(root: &Path, rel_dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    let full = root.join(rel_dir);
    if !full.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&full)? {
        let entry = entry?;
        let rel = rel_dir.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            collect_dir(root, &rel, out)?;
        } else if ty.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

fn safe_relative(raw: &str) -> io::Result<PathBuf> {
    let mut out = PathBuf::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => out.push(part),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Unsafe path in backup archive: {raw}"),
                ));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Empty backup path",
        ));
    }
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERRUPTED_RESTORE_DIR: &str = "SPARK233_TEST_INTERRUPTED_RESTORE_DIR";
    const INTERRUPTED_RESTORE_PHASE: &str = "SPARK233_TEST_INTERRUPTED_RESTORE_PHASE";

    #[test]
    #[ignore = "subprocess fixture for forced termination at a restore checkpoint"]
    fn restore_interruption_fixture() {
        let directory = PathBuf::from(std::env::var_os(INTERRUPTED_RESTORE_DIR).unwrap());
        let phase = std::env::var(INTERRUPTED_RESTORE_PHASE).unwrap();
        let files = vec![
            ("host-settings.json".into(), br#"{"theme":"dark"}"#.to_vec()),
            ("folder-jump.json".into(), b"{}".to_vec()),
        ];
        let mut journal = RestoreJournal::begin(&directory, &files).unwrap();
        for (relative, bytes) in files {
            write_restored_file(&directory.join(relative), &bytes).unwrap();
        }
        if phase == "plugin" {
            journal.plugin_settings = Some(BTreeMap::from([(
                "a".repeat(64),
                serde_json::json!("restored"),
            )]));
            journal.persist(&directory).unwrap();
        }
        println!("restore checkpoint reached");
        io::stdout().flush().unwrap();
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn forced_exit_recovers_files_and_plugin_commit_on_next_start() {
        use std::{
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };
        for phase in ["files", "plugin"] {
            let data = tempfile::tempdir().unwrap();
            let host = data.path().join("host-settings.json");
            let added = data.path().join("folder-jump.json");
            fs::write(&host, br#"{"theme":"light"}"#).unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "data_transfer::tests::restore_interruption_fixture",
                    "--nocapture",
                ])
                .env(INTERRUPTED_RESTORE_DIR, data.path())
                .env(INTERRUPTED_RESTORE_PHASE, phase)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let prepared = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .map_while(Result::ok)
                .any(|line| line.contains("restore checkpoint reached"));
            if prepared {
                child.kill().unwrap();
            }
            assert!(!child.wait().unwrap().success());
            assert!(
                prepared,
                "restore worker never reached the {phase} checkpoint"
            );
            assert_eq!(fs::read(&host).unwrap(), br#"{"theme":"dark"}"#);
            assert!(added.is_file());
            assert!(import_recovery_pending(data.path()).unwrap());

            assert!(recover_interrupted_import(data.path()).unwrap().is_some());
            assert!(recover_interrupted_import(data.path()).unwrap().is_none());
            assert!(!data.path().join(RESTORE_ORIGINALS).exists());
            if phase == "files" {
                assert_eq!(fs::read(&host).unwrap(), br#"{"theme":"light"}"#);
                assert!(!added.exists());
            } else {
                assert_eq!(fs::read(&host).unwrap(), br#"{"theme":"dark"}"#);
                assert!(added.is_file());
                let store = SyncStore::open(data.path()).unwrap();
                assert_eq!(
                    store
                        .read_plugin_setting(&"a".repeat(64))
                        .unwrap()
                        .as_deref(),
                    Some("\"restored\"")
                );
            }
        }
    }

    #[test]
    fn restore_rolls_back_earlier_files_when_a_destination_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let host = "host-settings.json";
        let folders = "folder-jump.json";
        fs::write(source.path().join(host), br#"{"theme":"dark"}"#).unwrap();
        fs::write(source.path().join(folders), b"{}").unwrap();
        let archive = source.path().join("backup.gz");
        export_backup(source.path(), &archive, TransferScope::all()).unwrap();
        fs::write(destination.path().join(host), br#"{"theme":"light"}"#).unwrap();
        let target = destination.path().join(folders);
        fs::write(&target, br#"{"enabled":true}"#).unwrap();

        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&target)
            .unwrap();
        let error = prepare_import(&archive)
            .unwrap()
            .apply(destination.path())
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            fs::read(destination.path().join(host)).unwrap(),
            br#"{"theme":"light"}"#
        );
        assert_eq!(fs::read(&target).unwrap(), br#"{"enabled":true}"#);
        drop(locked);
    }

    #[test]
    fn exports_and_restores_full_and_partial_backups_with_checksums() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(
            src.path().join("host-settings.json"),
            b"{\"theme\":\"dark\"}",
        )
        .unwrap();
        let workspace = br#"{"screenshot:fixture":{"x":40.0,"y":72.0,"folded":false}}"#;
        fs::write(src.path().join("card-workspace.json"), workspace).unwrap();
        let revision = src.path().join("screenshots/fixture/original");
        fs::create_dir_all(&revision).unwrap();
        let pixels = image::RgbaImage::from_pixel(2, 3, image::Rgba([25, 50, 100, 255]));
        pixels.save(revision.join("image.png")).unwrap();
        assert!(crate::screenshots::history(src.path()).unwrap().is_empty());
        let screenshots =
            rusqlite::Connection::open(src.path().join("screenshots.sqlite3")).unwrap();
        screenshots
            .execute_batch(
                "INSERT INTO screenshots(id, width, height) VALUES ('fixture', 2, 3);
             INSERT INTO pinned_images(id, revision, pinned, x, y, width, height)
             VALUES ('fixture', 'original', 1, 40, 72, 320, 160);",
            )
            .unwrap();
        drop(screenshots);
        let plugin_dir = src.path().join("plugins/demo");
        fs::create_dir_all(&plugin_dir).unwrap();
        let manifest = serde_json::json!({
            "id":"demo", "name":"Backup fixture", "version":"1.0.0",
            "host":">=0.1.0", "entry":"fixture.exe", "runtime":"stdio",
            "extensions":{}, "permissions":["config.read","config.write","sync.settings"],
            "syncSettings":["mode"]
        });
        fs::write(
            plugin_dir.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(plugin_dir.join("fixture.exe"), b"fixture").unwrap();
        let plugin = plugins::list(src.path()).unwrap().remove(0);
        plugin
            .config(src.path(), "mode", Some(&serde_json::json!("compact")))
            .unwrap();
        plugin
            .config(src.path(), "local", Some(&serde_json::json!("device only")))
            .unwrap();
        let plugin_field = plugin.sync_fields().next().unwrap();
        SyncStore::open(src.path())
            .unwrap()
            .enqueue_record(
                "setting",
                "host",
                "general",
                Some("{\"theme\":\"dark\"}"),
                false,
            )
            .unwrap();
        fs::write(
            src.path().join("sync-credentials.bin"),
            b"excluded credential fixture",
        )
        .unwrap();
        let archive = src.path().join("backup.pane-backup.gz");
        export_backup(src.path(), &archive, TransferScope::all()).unwrap();
        SyncStore::open(dst.path())
            .unwrap()
            .enqueue_record(
                "setting",
                plugins::SYNC_ENTITY,
                &plugin_field,
                Some("\"stale\""),
                false,
            )
            .unwrap();
        prepare_import(&archive).unwrap().apply(dst.path()).unwrap();
        assert_eq!(
            fs::read_to_string(dst.path().join("host-settings.json")).unwrap(),
            "{\"theme\":\"dark\"}"
        );
        assert_eq!(
            fs::read(dst.path().join("card-workspace.json")).unwrap(),
            workspace
        );
        let restored_image = crate::screenshots::history(dst.path()).unwrap().remove(0);
        assert_eq!(restored_image.id, "fixture");
        assert!(restored_image.editable);
        assert_eq!(image::open(restored_image.path).unwrap().to_rgba8(), pixels);
        let restored_pins = crate::screenshots::pinned(dst.path()).unwrap();
        let (pinned_image, bounds) = &restored_pins[0];
        assert_eq!(pinned_image.id, "fixture");
        let bounds = bounds.unwrap();
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (40, 72, 320, 160)
        );
        let restored = plugins::list(dst.path()).unwrap().remove(0);
        assert_eq!(
            restored.config(dst.path(), "mode", None).unwrap(),
            "compact"
        );
        assert_eq!(
            restored.config(dst.path(), "local", None).unwrap(),
            "device only"
        );
        let store = SyncStore::open(dst.path()).unwrap();
        assert!(store.pending_records().unwrap().is_empty());
        assert!(
            store
                .read_record("setting", "host", "general")
                .unwrap()
                .is_none()
        );
        assert!(!dst.path().join("sync-credentials.bin").exists());
        let partial_scope = TransferScope {
            plugins: false,
            desktop_cards: false,
            screenshots_ocr: false,
            ..TransferScope::all()
        };
        export_backup(src.path(), &archive, partial_scope).unwrap();
        let partial = tempfile::tempdir().unwrap();
        prepare_import(&archive)
            .unwrap()
            .apply(partial.path())
            .unwrap();
        assert!(!partial.path().join("plugins").exists());
        assert!(!partial.path().join("sync.sqlite3").exists());
        assert!(!partial.path().join("card-workspace.json").exists());
        assert!(!partial.path().join("screenshots.sqlite3").exists());
        assert!(!partial.path().join("screenshots").exists());
    }
}
