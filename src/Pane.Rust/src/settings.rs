use crate::{clipboard, i18n::Language, storage};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_SPACE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModuleId {
    Launcher,
    Clipboard,
    Ai,
    FolderJump,
    Words,
    Traffic,
    Notes,
    Screenshots,
}

impl ModuleId {
    pub const ALL: [Self; 8] = [
        Self::Launcher,
        Self::Clipboard,
        Self::Ai,
        Self::FolderJump,
        Self::Words,
        Self::Traffic,
        Self::Notes,
        Self::Screenshots,
    ];

    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Self::Launcher => tr("启动器", "Launcher"),
            Self::Clipboard => tr("剪贴板", "Clipboard"),
            Self::Ai => tr("AI 与翻译", "AI & Translation"),
            Self::FolderJump => tr("文件对话框跳转", "Folder Jump"),
            Self::Words => tr("分词", "Words"),
            Self::Traffic => tr("流量监控", "Network Traffic"),
            Self::Notes => tr("便签", "Notes"),
            Self::Screenshots => tr("截图与 OCR", "Screenshots & OCR"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Self::System => tr("跟随系统", "System"),
            Self::Light => tr("浅色", "Light"),
            Self::Dark => tr("深色", "Dark"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropKind {
    #[default]
    Acrylic,
    Mica,
    Tabbed,
    None,
}

impl BackdropKind {
    pub const ALL: [Self; 4] = [Self::Acrylic, Self::Mica, Self::Tabbed, Self::None];
    pub fn label(self) -> &'static str {
        match self {
            Self::Acrylic => crate::i18n::tr("亚克力", "Acrylic"),
            Self::Mica => crate::i18n::tr("云母", "Mica"),
            Self::Tabbed => crate::i18n::tr("云母变体", "Mica Alt"),
            Self::None => crate::i18n::tr("纯色", "Solid"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlassParameters {
    pub tint_opacity: f32,
    pub luminosity_opacity: f32,
    pub saturation: f32,
    pub highlight: f32,
    pub shadow: f32,
    pub extra_blur: f32,
    pub backdrop: BackdropKind,
}

impl Default for GlassParameters {
    fn default() -> Self {
        Self {
            tint_opacity: 0.72,
            luminosity_opacity: 0.85,
            saturation: 1.1,
            highlight: 0.14,
            shadow: 0.25,
            extra_blur: 0.0,
            backdrop: BackdropKind::Acrylic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeySpec {
    pub modifiers: u32,
    pub vk: u32,
}

impl HotkeySpec {
    // The six left/right modifier codes accepted by Pane's DoubleTap recognizer.
    const DOUBLE_TAP_NAMES: [&str; 6] = [
        "Left Shift",
        "Right Shift",
        "Left Ctrl",
        "Right Ctrl",
        "Left Alt",
        "Right Alt",
    ];

    pub fn new(modifiers: u32, vk: u32) -> Self {
        Self { modifiers, vk }
    }

    pub fn double_tap_key(self) -> Option<u32> {
        (self.modifiers == 0 && (0xA0..=0xA5).contains(&self.vk)).then_some(self.vk)
    }

    pub fn parse_double_tap(text: &str) -> Option<Self> {
        let key = text.trim().strip_suffix("×2")?.trim_end();
        let index = Self::DOUBLE_TAP_NAMES
            .iter()
            .position(|name| name.eq_ignore_ascii_case(key))?;
        Some(Self::new(0, 0xA0 + index as u32))
    }

    pub fn format(self) -> String {
        if let Some(key) = self.double_tap_key() {
            return format!("{} ×2", Self::DOUBLE_TAP_NAMES[(key - 0xA0) as usize]);
        }
        let mut parts = Vec::new();
        if self.modifiers & MOD_CONTROL != 0 {
            parts.push("Ctrl".to_owned());
        }
        if self.modifiers & MOD_ALT != 0 {
            parts.push("Alt".to_owned());
        }
        if self.modifiers & MOD_SHIFT != 0 {
            parts.push("Shift".to_owned());
        }
        if self.modifiers & MOD_WIN != 0 {
            parts.push("Win".to_owned());
        }
        let key = match self.vk {
            v if v == u32::from(VK_SPACE) => "Space".to_owned(),
            0x30..=0x39 | 0x41..=0x5A => char::from(self.vk as u8).to_string(),
            0x70..=0x87 => format!("F{}", self.vk - 0x6F),
            other => format!("VK_{other:#X}"),
        };
        parts.push(key);
        parts.join("+")
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut modifiers = 0u32;
        let mut vk = None;
        for part in text.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= MOD_CONTROL,
                "alt" => modifiers |= MOD_ALT,
                "shift" => modifiers |= MOD_SHIFT,
                "win" | "meta" | "super" => modifiers |= MOD_WIN,
                "space" => vk = Some(u32::from(VK_SPACE)),
                other if other.len() == 1 => {
                    let ch = other.as_bytes()[0].to_ascii_uppercase();
                    if ch.is_ascii_alphanumeric() {
                        vk = Some(u32::from(ch));
                    } else {
                        return None;
                    }
                }
                other if other.starts_with('f') && other.len() <= 3 => {
                    let n: u32 = other[1..].parse().ok()?;
                    if (1..=24).contains(&n) {
                        vk = Some(0x6F + n);
                    } else {
                        return None;
                    }
                }
                other if other.starts_with("vk_0x") => {
                    let key = u32::from_str_radix(&other[5..], 16).ok()?;
                    if !(1..=0xFE).contains(&key) {
                        return None;
                    }
                    vk = Some(key);
                }
                _ => return None,
            }
        }
        Some(Self { modifiers, vk: vk? })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    pub launcher: HotkeySpec,
    pub clipboard: HotkeySpec,
    pub notes: HotkeySpec,
    pub words: Option<HotkeySpec>,
    pub screenshots: HotkeySpec,
    pub screenshot_history: HotkeySpec,
    pub desktop_cards: HotkeySpec,
    pub pause_double_tap_in_fullscreen: bool,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            launcher: HotkeySpec::new(MOD_ALT, u32::from(VK_SPACE)),
            clipboard: HotkeySpec::new(MOD_ALT, u32::from(b'V')),
            notes: HotkeySpec::new(MOD_CONTROL | MOD_ALT, u32::from(b'N')),
            words: None,
            screenshots: HotkeySpec::new(MOD_ALT, u32::from(b'A')),
            screenshot_history: HotkeySpec::new(MOD_CONTROL | MOD_ALT, u32::from(b'A')),
            desktop_cards: HotkeySpec::new(MOD_CONTROL | MOD_ALT, u32::from(b'D')),
            pause_double_tap_in_fullscreen: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordsJoinMode {
    #[default]
    Smart,
    Space,
    None,
}

impl WordsJoinMode {
    pub const ALL: [Self; 3] = [Self::Smart, Self::Space, Self::None];
    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Self::Smart => tr("智能拼接", "Smart"),
            Self::Space => tr("空格拼接", "Space"),
            Self::None => tr("换行拼接", "Line"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordsSettings {
    pub close_after_copy: bool,
    pub drag_punctuation: bool,
    pub join: WordsJoinMode,
}

impl Default for WordsSettings {
    fn default() -> Self {
        Self {
            close_after_copy: true,
            drag_punctuation: false,
            join: WordsJoinMode::Smart,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    pub auto_update: bool,
    pub install_on_startup: bool,
    pub mirror_url: String,
    pub ignored_version: Option<String>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto_update: true,
            install_on_startup: false,
            mirror_url: String::new(),
            ignored_version: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostSettings {
    pub version: u32,
    pub language: Language,
    pub theme: ThemeMode,
    pub accent_color: String,
    pub font_family: String,
    pub panel_radius: f32,
    pub motion_speed: f32,
    pub glass_light: GlassParameters,
    pub glass_dark: GlassParameters,
    pub start_with_windows: bool,
    pub show_tray_icon: bool,
    pub show_card_desktop_trigger: bool,
    pub large_files_directory: Option<PathBuf>,
    #[serde(deserialize_with = "deserialize_modules")]
    pub modules: BTreeMap<ModuleId, bool>,
    pub hotkeys: HotkeysConfig,
    pub words: WordsSettings,
    pub update: UpdateSettings,
}

// Existing settings and cloud snapshots may still contain the removed module.
fn deserialize_modules<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<ModuleId, bool>, D::Error> {
    let mut modules = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
    modules.remove("gestures");
    serde_json::from_value(serde_json::Value::Object(modules)).map_err(serde::de::Error::custom)
}

impl Default for HostSettings {
    fn default() -> Self {
        let mut modules = BTreeMap::new();
        for id in ModuleId::ALL {
            modules.insert(id, true);
        }
        Self {
            version: 1,
            language: Language::Auto,
            theme: ThemeMode::System,
            accent_color: "#5874c9".to_owned(),
            font_family: "MiSans".to_owned(),
            panel_radius: 12.0,
            motion_speed: 1.0,
            glass_light: GlassParameters::default(),
            glass_dark: GlassParameters {
                tint_opacity: 0.78,
                luminosity_opacity: 0.88,
                ..GlassParameters::default()
            },
            start_with_windows: false,
            show_tray_icon: true,
            show_card_desktop_trigger: true,
            large_files_directory: None,
            modules,
            hotkeys: HotkeysConfig::default(),
            words: WordsSettings::default(),
            update: UpdateSettings::default(),
        }
    }
}

impl HostSettings {
    pub fn read(data: &Path) -> clipboard::Result<Self> {
        let path = data.join("host-settings.json");
        let mut settings: Self = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        for id in ModuleId::ALL {
            settings.modules.entry(id).or_insert(true);
        }
        Ok(settings)
    }

    pub fn save(&self, data: &Path) -> clipboard::Result<()> {
        fs::create_dir_all(data)?;
        storage::write_atomic(
            &data.join("host-settings.json"),
            &serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }

    pub fn module_enabled(&self, id: ModuleId) -> bool {
        self.modules.get(&id).copied().unwrap_or(true)
    }

    pub fn set_module_enabled(&mut self, id: ModuleId, enabled: bool) {
        self.modules.insert(id, enabled);
    }

    /// Returns allowlisted syncable settings fields (excluding device-local paths & window bounds).
    pub fn sync_allowlist(&self) -> serde_json::Value {
        serde_json::json!({
            "language": self.language,
            "theme": self.theme,
            "accent_color": self.accent_color,
            "font_family": self.font_family,
            "panel_radius": self.panel_radius,
            "motion_speed": self.motion_speed,
            "glass_light": self.glass_light,
            "glass_dark": self.glass_dark,
            "modules": self.modules,
            "words": self.words,
        })
    }

    pub fn apply_sync_allowlist(&mut self, value: &serde_json::Value) {
        let Some(obj) = value.as_object() else {
            return;
        };
        if let Some(v) = obj
            .get("language")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.language = v;
        }
        if let Some(v) = obj
            .get("theme")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.theme = v;
        }
        if let Some(v) = obj.get("accent_color").and_then(|v| v.as_str()) {
            self.accent_color = v.to_owned();
        }
        if let Some(v) = obj.get("font_family").and_then(|v| v.as_str()) {
            self.font_family = v.to_owned();
        }
        if let Some(v) = obj.get("panel_radius").and_then(|v| v.as_f64()) {
            self.panel_radius = v as f32;
        }
        if let Some(v) = obj.get("motion_speed").and_then(|v| v.as_f64()) {
            self.motion_speed = v as f32;
        }
        if let Some(v) = obj
            .get("glass_light")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.glass_light = v;
        }
        if let Some(v) = obj
            .get("glass_dark")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.glass_dark = v;
        }
        if let Some(v) = obj
            .get("modules")
            .and_then(|v| deserialize_modules(v.clone()).ok())
        {
            for (k, val) in v {
                self.modules.insert(k, val);
            }
        }
        if let Some(v) = obj
            .get("words")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.words = v;
        }
    }

    pub fn validate_large_files_dir(dir: &Path) -> io::Result<()> {
        if !dir.is_absolute() {
            return Err(io::Error::other(
                "Large files directory must be an absolute path",
            ));
        }
        fs::create_dir_all(dir)?;
        let probe = tempfile::NamedTempFile::new_in(dir)?;
        drop(probe);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_settings_roundtrip_and_sync_allowlist_preserve_local_paths() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = HostSettings::default();
        settings.language = Language::ZhHans;
        settings.theme = ThemeMode::Dark;
        settings.large_files_directory = Some(dir.path().join("assets"));
        settings.set_module_enabled(ModuleId::Traffic, false);
        settings.save(dir.path()).unwrap();

        let loaded = HostSettings::read(dir.path()).unwrap();
        assert_eq!(loaded.language, Language::ZhHans);
        assert_eq!(loaded.theme, ThemeMode::Dark);
        assert!(!loaded.module_enabled(ModuleId::Traffic));
        assert!(loaded.module_enabled(ModuleId::Launcher));

        let synced = loaded.sync_allowlist();
        assert!(synced.get("large_files_directory").is_none());
        let mut other = HostSettings::default();
        other.large_files_directory = Some(PathBuf::from(r"D:\LocalOnly"));
        other.apply_sync_allowlist(&synced);
        assert_eq!(other.language, Language::ZhHans);
        assert_eq!(
            other.large_files_directory,
            Some(PathBuf::from(r"D:\LocalOnly"))
        );

        let parsed = HotkeySpec::parse("Ctrl+Alt+Space").unwrap();
        assert_eq!(parsed.format(), "Ctrl+Alt+Space");
    }
}
