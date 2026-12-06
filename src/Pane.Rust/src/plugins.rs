use crate::{clipboard, storage};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(crate) mod session;

static SESSIONS: OnceLock<Mutex<HashMap<PathBuf, session::Session>>> = OnceLock::new();

fn sessions() -> &'static Mutex<HashMap<PathBuf, session::Session>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

const PROTOCOL: u32 = 1;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub host: String,
    pub entry: PathBuf,
    pub runtime: Runtime,
    pub extensions: Extensions,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub hotkeys: Vec<PluginHotkey>,
    #[serde(default)]
    pub sync_settings: Vec<String>,
}

pub(crate) const SYNC_ENTITY: &str = "plugin";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PluginHotkey {
    pub key: String,
    pub panel: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Runtime {
    Stdio,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Extensions {
    pub launcher: Vec<String>,
    pub super_panel: bool,
    pub super_panel_kinds: Vec<SuperSelectionKind>,
    pub panels: Vec<String>,
    pub tray_panels: Vec<String>,
    pub tab_panels: BTreeMap<String, String>,
    pub settings: Option<String>,
    pub cards: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SuperSelectionKind {
    Text,
    Files,
    Image,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SuperSelection<'a> {
    Text { text: &'a str },
    Files { paths: &'a [PathBuf] },
    Image { path: &'a Path },
}

impl SuperSelection<'_> {
    fn kind(&self) -> SuperSelectionKind {
        match self {
            Self::Text { .. } => SuperSelectionKind::Text,
            Self::Files { .. } => SuperSelectionKind::Files,
            Self::Image { .. } => SuperSelectionKind::Image,
        }
    }
}

#[derive(Clone)]
pub struct Plugin {
    pub manifest: Manifest,
    directory: PathBuf,
    granted: bool,
    digest: Vec<u8>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Hit {
    pub id: String,
    pub title: String,
    pub detail: Option<String>,
    pub icon: Option<PathBuf>,
    pub preview: Option<String>,
    #[serde(default)]
    pub actions: Vec<HitAction>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HitAction {
    pub id: String,
    pub label: String,
    pub attachment: Option<AttachmentKind>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttachmentKind {
    Text,
    Files,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LauncherAttachment {
    Text { text: String },
    Files { paths: Vec<PathBuf> },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Effect {
    Message { text: String },
    Copy { text: String },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SuperEffect {
    Message { text: String },
    Copy { text: String },
    ReplaceSelection { text: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewKind {
    Panel,
    Settings,
    Card,
}

#[derive(Debug, Deserialize)]
pub struct ViewDocument {
    pub title: String,
    pub blocks: Vec<ViewBlock>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ViewBlock {
    Text { text: String },
    Action { id: String, label: String },
}

#[derive(Debug, Deserialize)]
pub struct ViewUpdate {
    pub document: Option<ViewDocument>,
    pub effect: Option<Effect>,
}

impl Plugin {
    pub(crate) fn check_authorized(&self, permission: &str) -> clipboard::Result<()> {
        let checked = read_plugin(&self.directory)?;
        if !checked.granted || checked.digest != self.digest || !checked.permits(permission) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Plugin permission is not authorized",
            )
            .into());
        }
        Ok(())
    }

    pub(crate) fn start_session(
        &self,
    ) -> clipboard::Result<(session::Session, async_channel::Receiver<session::Event>)> {
        let checked = read_plugin(&self.directory)?;
        if !checked.granted || checked.digest != self.digest {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Plugin is not authorized",
            )
            .into());
        }
        let mut active = sessions().lock().unwrap();
        if active.contains_key(&self.directory) {
            return Err(io::Error::other("Plugin session is already running").into());
        }
        let (events, incoming) = async_channel::unbounded();
        let session = session::Session::start(
            &entry(&self.directory, &self.manifest.entry)?,
            &self.directory,
            &self.manifest.id,
            &self.manifest.permissions,
            events,
        )?;
        active.insert(self.directory.clone(), session.clone());
        Ok((session, incoming))
    }

    pub(crate) fn session_is_current(&self, candidate: &session::Session) -> bool {
        sessions()
            .lock()
            .unwrap()
            .get(&self.directory)
            .is_some_and(|current| current.same(candidate))
    }

    pub(crate) fn forget_session(&self, candidate: &session::Session) -> bool {
        let mut active = sessions().lock().unwrap();
        if active
            .get(&self.directory)
            .is_some_and(|current| current.same(candidate))
        {
            active.remove(&self.directory);
            true
        } else {
            false
        }
    }

    pub(crate) fn stop_session(&self) -> clipboard::Result<()> {
        let session = sessions().lock().unwrap().remove(&self.directory);
        if let Some(session) = session {
            futures_lite::future::block_on(session.stop()).map_err(io::Error::other)?;
        }
        Ok(())
    }

    pub(crate) fn take_session(&self) -> Option<session::Session> {
        sessions().lock().unwrap().remove(&self.directory)
    }
    pub fn enabled(&self) -> bool {
        self.granted
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub(crate) fn sync_fields(&self) -> impl Iterator<Item = String> + '_ {
        self.manifest
            .sync_settings
            .iter()
            .filter(|_| self.permits("sync.settings") && self.permits("config.write"))
            .map(|key| self.sync_field(key))
    }

    fn sync_field(&self, key: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(self.manifest.id.as_bytes());
        hash.update([0]);
        hash.update(key.as_bytes());
        // The sync Worker accepts only ASCII letters for setting fields.
        hash.finalize()
            .into_iter()
            .flat_map(|byte| {
                [
                    char::from(b'a' + (byte >> 4)),
                    char::from(b'a' + (byte & 15)),
                ]
            })
            .collect()
    }

    pub(crate) fn config(
        &self,
        data: &Path,
        key: &str,
        value: Option<&Value>,
    ) -> clipboard::Result<Value> {
        if self.permits("sync.settings")
            && self.manifest.sync_settings.iter().any(|item| item == key)
        {
            let field = self.sync_field(key);
            let mut store = crate::sync::SyncStore::open(data)?;
            if let Some(value) = value {
                let payload = serde_json::to_string(value)?;
                store.enqueue_record("setting", SYNC_ENTITY, &field, Some(&payload), false)?;
                return Ok(Value::Bool(true));
            }
            if let Some(payload) = store.read_plugin_setting(&field)? {
                return Ok(serde_json::from_str(&payload)?);
            }
        }

        let path = self.directory.join("host-config.json");
        let mut all = match path.symlink_metadata() {
            Ok(metadata) if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 => {
                return Err(
                    io::Error::other("Plugin configuration cannot be a symbolic link").into(),
                );
            }
            Ok(_) => serde_json::from_slice::<serde_json::Map<String, Value>>(&fs::read(&path)?)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => serde_json::Map::new(),
            Err(error) => return Err(error.into()),
        };
        if let Some(value) = value {
            all.insert(key.to_owned(), value.clone());
            storage::write_atomic(&path, &serde_json::to_vec(&all)?)?;
            Ok(Value::Bool(true))
        } else {
            Ok(all.remove(key).unwrap_or(Value::Null))
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        self.granted
            && self.manifest.extensions.launcher.iter().any(|prefix| {
                query == prefix
                    || query
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
            })
    }

    pub async fn search(&self, query: &str) -> clipboard::Result<Vec<Hit>> {
        let mut hits: Vec<Hit> = self
            .call("launcher/search", json!({ "query": query }))
            .await?;
        for hit in &mut hits {
            if let Some(icon) = &mut hit.icon {
                if icon
                    .components()
                    .any(|component| !matches!(component, Component::Normal(_)))
                {
                    return Err(
                        io::Error::other("Plugin result icons must use relative paths").into(),
                    );
                }
                let path = self.directory.join(&*icon).canonicalize()?;
                if !path.starts_with(&self.directory) || !path.is_file() {
                    return Err(io::Error::other(
                        "Plugin result icon must be inside its directory",
                    )
                    .into());
                }
                *icon = path;
            }
        }
        Ok(hits)
    }

    pub async fn execute(
        &self,
        id: &str,
        action: Option<&str>,
        attachment: Option<LauncherAttachment>,
    ) -> clipboard::Result<Effect> {
        let mut params = json!({ "id": id });
        if let Some(action) = action {
            params["action"] = json!(action);
        }
        if let Some(attachment) = attachment {
            self.check_authorized("attachments.read")?;
            params["attachment"] = serde_json::to_value(attachment)?;
        }
        let effect = self.call("launcher/action", params).await?;
        self.check_effect(&effect)?;
        Ok(effect)
    }

    pub fn offers_super_actions(&self, kind: SuperSelectionKind) -> bool {
        let extensions = &self.manifest.extensions;
        self.granted
            && extensions.super_panel
            && self.permits("selection.read")
            && if extensions.super_panel_kinds.is_empty() {
                kind == SuperSelectionKind::Text
            } else {
                extensions.super_panel_kinds.contains(&kind)
            }
    }

    pub async fn super_actions(&self, kind: SuperSelectionKind) -> clipboard::Result<Vec<Hit>> {
        self.check_super_access(kind)?;
        self.call("super/actions", json!({"kind": kind})).await
    }

    pub async fn super_action(
        &self,
        id: &str,
        selection: SuperSelection<'_>,
        progress: Option<async_channel::Sender<String>>,
    ) -> clipboard::Result<SuperEffect> {
        let kind = selection.kind();
        self.check_super_access(kind)?;
        let selection = serde_json::to_value(selection)?;
        let effect = self
            .call_with_progress(
                "super/action",
                json!({"id": id, "selection": selection}),
                progress,
            )
            .await?;
        match &effect {
            SuperEffect::Copy { .. } => self.check_authorized("clipboard.write")?,
            SuperEffect::ReplaceSelection { .. } => {
                if kind != SuperSelectionKind::Text {
                    return Err(io::Error::other("Only text selections can be replaced").into());
                }
                self.check_authorized("selection.write")?;
            }
            SuperEffect::Message { .. } => {}
        }
        Ok(effect)
    }

    fn check_super_access(&self, kind: SuperSelectionKind) -> io::Result<()> {
        if self.offers_super_actions(kind) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The plugin is not authorized for this selection type",
            ))
        }
    }

    pub fn allows_view(&self, kind: ViewKind, view: &str) -> bool {
        self.granted
            && match kind {
                ViewKind::Panel => self.manifest.extensions.panels.iter().any(|id| id == view),
                ViewKind::Settings => self.manifest.extensions.settings.as_deref() == Some(view),
                ViewKind::Card => {
                    self.permits("desktop.card")
                        && self.manifest.extensions.cards.iter().any(|id| id == view)
                }
            }
    }

    pub async fn view(&self, kind: ViewKind, view: &str) -> clipboard::Result<ViewDocument> {
        self.check_view(kind, view)?;
        self.call("view/open", json!({"kind": kind, "view": view}))
            .await
    }

    pub async fn view_action(
        &self,
        kind: ViewKind,
        view: &str,
        id: &str,
    ) -> clipboard::Result<ViewUpdate> {
        self.check_view(kind, view)?;
        let update: ViewUpdate = self
            .call("view/action", json!({"kind": kind, "view": view, "id": id}))
            .await?;
        if let Some(effect) = &update.effect {
            self.check_effect(effect)?;
        }
        Ok(update)
    }

    fn check_view(&self, kind: ViewKind, view: &str) -> io::Result<()> {
        if self.allows_view(kind, view) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "This plugin view has not been registered and enabled",
            ))
        }
    }

    fn permits(&self, permission: &str) -> bool {
        self.manifest
            .permissions
            .iter()
            .any(|item| item == permission)
    }

    fn check_effect(&self, effect: &Effect) -> io::Result<()> {
        if matches!(effect, Effect::Copy { .. }) && !self.permits("clipboard.write") {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The plugin has no clipboard.write permission",
            ));
        }
        Ok(())
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, params: Value) -> clipboard::Result<T> {
        self.call_with_progress(method, params, None).await
    }

    async fn call_with_progress<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        progress: Option<async_channel::Sender<String>>,
    ) -> clipboard::Result<T> {
        let checked = read_plugin(&self.directory)?;
        if !checked.granted || checked.digest != self.digest {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The plugin must be enabled again after its manifest changes",
            )
            .into());
        }
        let session = sessions()
            .lock()
            .unwrap()
            .get(&self.directory)
            .cloned()
            .ok_or_else(|| io::Error::other("Plugin session is not running"))?;
        let result = session
            .call(method, params, progress)
            .await
            .map_err(io::Error::other)?;
        let checked = read_plugin(&self.directory)?;
        if !checked.granted || checked.digest != self.digest || !self.session_is_current(&session) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Plugin session is no longer authorized",
            )
            .into());
        }
        Ok(serde_json::from_value(result)?)
    }
}

pub fn list(data: &Path) -> clipboard::Result<Vec<Plugin>> {
    let root = data.join("plugins");
    let items = match fs::read_dir(&root) {
        Ok(items) => items,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut installed = Vec::new();
    for item in items {
        let item = item?;
        if item.file_type()?.is_dir() && item.path().join("manifest.json").try_exists()? {
            let plugin = read_plugin(&item.path())?;
            if item.file_name() == plugin.manifest.id.as_str() {
                installed.push(plugin);
            }
        }
    }
    installed.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    Ok(installed)
}

pub fn install(data: &Path, source: &Path) -> clipboard::Result<()> {
    let root = data.join("plugins");
    fs::create_dir_all(&root)?;
    let root = root.canonicalize()?;
    let source = source.canonicalize()?;
    if root.starts_with(&source) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a plugin outside Pane's plugin directory",
        )
        .into());
    }
    let preview = read_plugin(&source)?;
    let folder = root.join(&preview.manifest.id);
    if folder.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "That plugin is already installed",
        )
        .into());
    }
    let staged = tempfile::tempdir_in(root)?;
    copy_plugin_directory(&source, staged.path())?;
    let copied = read_plugin(staged.path())?;
    if copied.digest != preview.digest {
        return Err(io::Error::other("The plugin manifest changed during installation").into());
    }
    fs::rename(staged.path(), folder)?;
    Ok(())
}

fn safe_zip_rel_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.starts_with('/') || name.starts_with('\\') || name.contains(':') {
        return None;
    }
    let mut out = PathBuf::new();
    for segment in name.split(['/', '\\']) {
        match segment {
            "" | "." => {}
            ".." => return None,
            part => out.push(part),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn extract_zip_safe(archive_path: &Path, dest_root: &Path) -> clipboard::Result<()> {
    use flate2::read::DeflateDecoder;
    use std::io::Read;

    let bytes = fs::read(archive_path)?;
    // Locate End of Central Directory (PK\x05\x06)
    let eocd = bytes
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Not a valid ZIP archive"))?;
    if eocd + 22 > bytes.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated ZIP archive").into());
    }
    let entries = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let mut cd = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;

    for _ in 0..entries {
        if cd + 46 > bytes.len() || &bytes[cd..cd + 4] != b"PK\x01\x02" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Corrupt ZIP central directory",
            )
            .into());
        }
        let method = u16::from_le_bytes([bytes[cd + 10], bytes[cd + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[cd + 20],
            bytes[cd + 21],
            bytes[cd + 22],
            bytes[cd + 23],
        ]) as usize;
        let name_len = u16::from_le_bytes([bytes[cd + 28], bytes[cd + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[cd + 30], bytes[cd + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[cd + 32], bytes[cd + 33]]) as usize;
        let local_off = u32::from_le_bytes([
            bytes[cd + 42],
            bytes[cd + 43],
            bytes[cd + 44],
            bytes[cd + 45],
        ]) as usize;
        let name_end = cd + 46 + name_len;
        if name_end > bytes.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated ZIP entry").into());
        }
        let raw_name = std::str::from_utf8(&bytes[cd + 46..name_end])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Non-UTF8 ZIP path"))?;
        cd = name_end + extra_len + comment_len;

        let is_dir = raw_name.ends_with('/') || raw_name.ends_with('\\');
        let Some(rel) = safe_zip_rel_path(raw_name) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Plugin archive contains an unsafe path",
            )
            .into());
        };
        let target = dest_root.join(rel);
        if is_dir {
            fs::create_dir_all(&target)?;
            continue;
        }
        if local_off + 30 > bytes.len() || &bytes[local_off..local_off + 4] != b"PK\x03\x04" {
            return Err(
                io::Error::new(io::ErrorKind::InvalidData, "Corrupt ZIP local header").into(),
            );
        }
        let l_name_len =
            u16::from_le_bytes([bytes[local_off + 26], bytes[local_off + 27]]) as usize;
        let l_extra_len =
            u16::from_le_bytes([bytes[local_off + 28], bytes[local_off + 29]]) as usize;
        let data_start = local_off + 30 + l_name_len + l_extra_len;
        let data_end = data_start + comp_size;
        if data_end > bytes.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated ZIP payload").into());
        }
        let slice = &bytes[data_start..data_end];
        let content = match method {
            0 => slice.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(slice);
                let mut out = Vec::new();
                dec.read_to_end(&mut out)?;
                out
            }
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("Unsupported ZIP compression method {other}"),
                )
                .into());
            }
        };
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, content)?;
    }
    Ok(())
}

pub fn install_zip(data: &Path, archive_path: &Path) -> clipboard::Result<()> {
    let staging = tempfile::tempdir()?;
    extract_zip_safe(archive_path, staging.path())?;
    let root = if staging.path().join("manifest.json").try_exists()? {
        staging.path().to_path_buf()
    } else {
        let mut candidates = Vec::new();
        for item in fs::read_dir(staging.path())? {
            let item = item?;
            if item.file_type()?.is_dir() && item.path().join("manifest.json").try_exists()? {
                candidates.push(item.path());
            }
        }
        if candidates.len() == 1 {
            candidates.remove(0)
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Plugin archive must contain manifest.json at root or in a single top-level folder",
            )
            .into());
        }
    };
    install(data, &root)
}

pub fn enable(plugin: &Plugin, enabled: bool) -> clipboard::Result<()> {
    let enabled_flag = plugin.directory.join(".pane-enabled");
    if enabled {
        let current = read_plugin(&plugin.directory)?;
        if current.digest != plugin.digest {
            return Err(io::Error::other(
                "The plugin manifest changed. Review the new permissions before enabling it",
            )
            .into());
        }
        storage::write_atomic(&enabled_flag, &current.digest)?;
    } else if enabled_flag.try_exists()? {
        plugin.stop_session()?;
        fs::remove_file(enabled_flag)?;
    }
    Ok(())
}

pub fn uninstall(plugin: &Plugin) -> clipboard::Result<()> {
    plugin.stop_session()?;
    fs::remove_dir_all(&plugin.directory)?;
    Ok(())
}

fn read_plugin(directory: &Path) -> clipboard::Result<Plugin> {
    let bytes = fs::read(directory.join("manifest.json"))?;
    let manifest: Manifest = serde_json::from_slice(&bytes)?;
    if manifest.id.is_empty()
        || !manifest
            .id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
        || manifest.name.trim().is_empty()
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid plugin ID or name").into());
    }
    semver::Version::parse(&manifest.version)?;
    let requirement = semver::VersionReq::parse(&manifest.host)?;
    if !requirement.matches(&semver::Version::parse(env!("CARGO_PKG_VERSION"))?) {
        return Err(
            io::Error::other(format!("{} requires Pane {}", manifest.name, manifest.host)).into(),
        );
    }
    entry(directory, &manifest.entry)?;
    if !manifest.sync_settings.is_empty()
        && (!manifest
            .permissions
            .iter()
            .any(|permission| permission == "sync.settings")
            || manifest
                .sync_settings
                .iter()
                .any(|key| key.trim().is_empty()))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Plugin sync settings require sync.settings permission and non-empty keys",
        )
        .into());
    }
    if !manifest.hotkeys.is_empty()
        && !manifest
            .permissions
            .iter()
            .any(|permission| permission == "hotkey.register")
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Plugin hotkeys require the hotkey.register permission",
        )
        .into());
    }
    for binding in &manifest.hotkeys {
        if crate::settings::HotkeySpec::parse(&binding.key).is_none()
            || !manifest.extensions.panels.contains(&binding.panel)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Plugin hotkey must name a valid key and declared panel",
            )
            .into());
        }
    }
    let extensions = &manifest.extensions;
    if extensions
        .tray_panels
        .iter()
        .chain(extensions.tab_panels.values())
        .any(|panel| !extensions.panels.contains(panel))
        || extensions
            .tab_panels
            .keys()
            .any(|query| query.is_empty() || query.trim() != query)
        || extensions
            .settings
            .as_deref()
            .is_some_and(|id| id.trim().is_empty())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Plugin tray and Tab entries must name declared panels. Tab queries and settings names must be non-empty.",
        )
        .into());
    }
    let digest = Sha256::digest(bytes).to_vec();
    let granted = match fs::read(directory.join(".pane-enabled")) {
        Ok(saved) => saved == digest,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    Ok(Plugin {
        manifest,
        directory: fs::canonicalize(directory)?,
        digest,
        granted,
    })
}

fn entry(directory: &Path, program: &Path) -> io::Result<PathBuf> {
    if program
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
        || !program
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Plugin entry must be a relative .exe path",
        ));
    }
    let directory = fs::canonicalize(directory)?;
    let path = fs::canonicalize(directory.join(program))?;
    if !path.starts_with(&directory) || !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Plugin executable must be inside its directory",
        ));
    }
    Ok(path)
}

fn copy_plugin_directory(source: &Path, destination: &Path) -> io::Result<()> {
    for item in fs::read_dir(source)? {
        let item = item?;
        let path = item.path();
        let name = item.file_name();
        if name.eq_ignore_ascii_case(".pane-enabled") {
            continue;
        }
        if path.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Plugin packages cannot contain symbolic links or junctions",
            ));
        }
        let output = destination.join(name);
        if item.file_type()?.is_dir() {
            fs::create_dir(&output)?;
            copy_plugin_directory(&path, &output)?;
        } else {
            fs::copy(&path, &output)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let nb = name.as_bytes();
            let len = data.len() as u32;
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(data);

            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(nb);
        }
        let cd_off = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn install_zip_extracts_valid_plugin_and_rejects_traversal() {
        let work = tempfile::tempdir().unwrap();
        let data = work.path().join("data");
        let ok_zip = work.path().join("sample.zip");
        let manifest = br#"{
            "id": "demo-zip",
            "name": "Demo Zip",
            "version": "1.0.0",
            "host": ">=0.1.0",
            "entry": "plugin.exe",
            "runtime": "stdio",
            "extensions": { "launcher": ["demo"] },
            "permissions": []
        }"#;
        fs::write(
            &ok_zip,
            make_stored_zip(&[
                ("sample/manifest.json", manifest),
                ("sample/plugin.exe", b"stub-exe"),
            ]),
        )
        .unwrap();
        install_zip(&data, &ok_zip).unwrap();
        let installed = list(&data).unwrap();
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].manifest.id, "demo-zip");
        assert!(!installed[0].enabled());

        let bad_zip = work.path().join("traversal.zip");
        fs::write(&bad_zip, make_stored_zip(&[("../escape.txt", b"nope")])).unwrap();
        assert!(install_zip(&data, &bad_zip).is_err());
    }

    #[test]
    #[ignore = "requires the built reference plugin executable and manifest"]
    fn reference_process_requires_enable_and_enforces_host_permissions() {
        let fixture =
            std::env::var_os("PANE_TEST_REFERENCE_PLUGIN").expect("PANE_TEST_REFERENCE_PLUGIN");
        let source = Path::new(&fixture);
        let data = tempfile::tempdir().unwrap();
        install(data.path(), source).unwrap();
        let plugin = list(data.path()).unwrap().pop().unwrap();
        assert!(!plugin.enabled());
        assert!(futures_lite::future::block_on(plugin.search("echo Pane")).is_err());
        enable(&plugin, true).unwrap();
        let enabled = list(data.path()).unwrap().pop().unwrap();
        let (_session, _events) = enabled.start_session().unwrap();
        assert!(enabled.check_authorized("hotkey.register").is_ok());
        assert!(enabled.matches("echo Pane"));
        assert!(!enabled.matches("echoes"));
        let hits = futures_lite::future::block_on(enabled.search("echo Pane")).unwrap();
        assert_eq!(hits[0].title, "Pane");
        let effect =
            futures_lite::future::block_on(enabled.execute(&hits[0].id, None, None)).unwrap();
        assert!(matches!(effect, Effect::Copy { text } if text == "Pane"));
        assert_eq!(hits[0].preview.as_deref(), Some("Preview for Pane"));
        let effect = futures_lite::future::block_on(enabled.execute(
            &hits[0].id,
            Some("text"),
            Some(LauncherAttachment::Text {
                text: "two lines\nnot the query".into(),
            }),
        ))
        .unwrap();
        assert!(
            matches!(effect, Effect::Message { text } if text == "Text: two lines\nnot the query")
        );
        let file_paths = vec![
            PathBuf::from(r"C:\Fixture\Second file.txt"),
            PathBuf::from(r"C:\Fixture\First file.txt"),
        ];
        let effect = futures_lite::future::block_on(enabled.execute(
            &hits[0].id,
            Some("files"),
            Some(LauncherAttachment::Files { paths: file_paths }),
        ))
        .unwrap();
        assert!(
            matches!(effect, Effect::Message { text } if text == r"Files: C:\Fixture\Second file.txt | C:\Fixture\First file.txt")
        );
        let choices =
            futures_lite::future::block_on(enabled.super_actions(SuperSelectionKind::Text))
                .unwrap();
        let selection = "Line 1\r\nLine 2";
        let effect = futures_lite::future::block_on(enabled.super_action(
            &choices[0].id,
            SuperSelection::Text { text: selection },
            None,
        ))
        .unwrap();
        assert!(matches!(effect, SuperEffect::Copy { text } if text == selection));
        let (progress, received) = async_channel::unbounded();
        let effect = futures_lite::future::block_on(enabled.super_action(
            &choices[1].id,
            SuperSelection::Text { text: selection },
            Some(progress),
        ))
        .unwrap();
        assert_eq!(received.recv_blocking().unwrap(), "Rewritten: ");
        assert!(received.recv_blocking().is_err());
        assert!(
            matches!(effect, SuperEffect::ReplaceSelection { text } if text == format!("Rewritten: {selection}"))
        );
        let first = r"C:\Fixture\First.txt";
        let second = r"C:\Fixture\Second image.png";
        let paths = [PathBuf::from(first), PathBuf::from(second)];
        let choices =
            futures_lite::future::block_on(enabled.super_actions(SuperSelectionKind::Files))
                .unwrap();
        let effect = futures_lite::future::block_on(enabled.super_action(
            &choices[0].id,
            SuperSelection::Files { paths: &paths },
            None,
        ))
        .unwrap();
        assert!(
            matches!(effect, SuperEffect::Message { text } if text == format!("Selected paths:\n{first}\n{second}"))
        );
        let choices =
            futures_lite::future::block_on(enabled.super_actions(SuperSelectionKind::Image))
                .unwrap();
        let effect = futures_lite::future::block_on(enabled.super_action(
            &choices[0].id,
            SuperSelection::Image { path: &paths[1] },
            None,
        ))
        .unwrap();
        assert!(
            matches!(effect, SuperEffect::Message { text } if text == format!("Image path: {second}"))
        );
        let error = futures_lite::future::block_on(enabled.super_action(
            "stream-rewrite",
            SuperSelection::Files { paths: &paths },
            None,
        ))
        .unwrap_err();
        assert!(error.to_string().contains("Only text selections"));
        for (kind, title) in [
            (ViewKind::Panel, "Echo panel"),
            (ViewKind::Card, "Echo card"),
        ] {
            let document = futures_lite::future::block_on(enabled.view(kind, title)).unwrap();
            assert_eq!(document.title, title);
            let action =
                futures_lite::future::block_on(enabled.view_action(kind, title, "confirm"))
                    .unwrap();
            assert!(matches!(action.effect, Some(Effect::Message { text }) if text == "Confirmed"));
        }

        let mut changed = enabled.manifest.clone();
        changed.permissions.clear();
        fs::write(
            enabled.directory.join("manifest.json"),
            serde_json::to_vec(&changed).unwrap(),
        )
        .unwrap();
        assert!(futures_lite::future::block_on(enabled.execute("stale", None, None)).is_err());
        assert!(enabled.check_authorized("hotkey.register").is_err());
        assert!(list(data.path()).is_err());
        changed.hotkeys.clear();
        fs::write(
            enabled.directory.join("manifest.json"),
            serde_json::to_vec(&changed).unwrap(),
        )
        .unwrap();
        enabled.stop_session().unwrap();
        let changed = list(data.path()).unwrap().pop().unwrap();
        assert!(!changed.enabled());
        enable(&changed, true).unwrap();
        let unprivileged = list(data.path()).unwrap().pop().unwrap();
        let (_session, _events) = unprivileged.start_session().unwrap();
        assert!(unprivileged.check_authorized("hotkey.register").is_err());
        assert!(!unprivileged.allows_view(ViewKind::Card, "Echo card"));
        assert!(!unprivileged.offers_super_actions(SuperSelectionKind::Text));
        assert!(
            futures_lite::future::block_on(unprivileged.super_action(
                "echo-files",
                SuperSelection::Files { paths: &paths },
                None
            ),)
            .is_err()
        );
        let missing_attachment = futures_lite::future::block_on(unprivileged.execute(
            "deny",
            Some("text"),
            Some(LauncherAttachment::Text {
                text: "private".into(),
            }),
        ))
        .unwrap_err();
        assert!(missing_attachment.to_string().contains("permission"));
        let reason =
            futures_lite::future::block_on(unprivileged.execute("deny", None, None)).unwrap_err();
        assert!(reason.to_string().contains("clipboard.write"));
        enable(&unprivileged, false).unwrap();
        assert!(futures_lite::future::block_on(unprivileged.search("echo disabled")).is_err());
        uninstall(&unprivileged).unwrap();
        assert!(list(data.path()).unwrap().is_empty());
    }
}
