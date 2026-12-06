use crate::{
    clipboard,
    platform::host::{VolumeActionKind, WindowActionKind},
    settings::HotkeySpec,
    storage,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LCONTROL, VK_LEFT, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_T, VK_TAB, VK_UP,
    VK_W,
};

pub(crate) mod send_keys;
mod wgestures_source;

pub fn parse_vk_chord(input: &str) -> Option<Vec<u16>> {
    let mut keys = Vec::new();
    for raw in input.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        let vk = match raw.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => VK_LCONTROL,
            "alt" => VK_LMENU,
            "shift" => VK_LSHIFT,
            "win" | "meta" | "super" => VK_LWIN,
            "left" | "←" => VK_LEFT,
            "right" | "→" => VK_RIGHT,
            "up" | "↑" => VK_UP,
            "down" | "↓" => VK_DOWN,
            "home" => VK_HOME,
            "end" => VK_END,
            "pgup" | "pageup" => VK_PRIOR,
            "pgdn" | "pagedown" => VK_NEXT,
            "tab" => VK_TAB,
            "enter" | "return" => VK_RETURN,
            "esc" | "escape" => VK_ESCAPE,
            "space" => VK_SPACE,
            "backspace" | "bs" => VK_BACK,
            "del" | "delete" => VK_DELETE,
            s if s.starts_with("0x") => u16::from_str_radix(&s[2..], 16)
                .ok()
                .filter(|key| (1..=254).contains(key))?,
            s if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() => {
                u16::from(s.as_bytes()[0].to_ascii_uppercase())
            }
            s if s.starts_with('f') && s.len() <= 3 => {
                let n: u16 = s[1..].parse().ok()?;
                if (1..=24).contains(&n) {
                    0x6F + n
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        keys.push(vk);
    }
    (!keys.is_empty()).then_some(keys)
}

pub fn parse_key_sequence(input: &str) -> Option<Vec<Vec<u16>>> {
    let steps: Option<Vec<_>> = input
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(parse_vk_chord)
        .collect();
    steps.filter(|s| !s.is_empty())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Up,
    UpRight,
    Right,
    DownRight,
    Down,
    DownLeft,
    Left,
    UpLeft,
}

impl Direction {
    pub fn arrow(self) -> &'static str {
        match self {
            Self::Up => "↑",
            Self::UpRight => "↗",
            Self::Right => "→",
            Self::DownRight => "↘",
            Self::Down => "↓",
            Self::DownLeft => "↙",
            Self::Left => "←",
            Self::UpLeft => "↖",
        }
    }

    pub fn parse_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "u" | "up" | "↑" => Some(Self::Up),
            "ur" | "up_right" | "upright" | "↗" => Some(Self::UpRight),
            "r" | "right" | "→" => Some(Self::Right),
            "dr" | "down_right" | "downright" | "↘" => Some(Self::DownRight),
            "d" | "down" | "↓" => Some(Self::Down),
            "dl" | "down_left" | "downleft" | "↙" => Some(Self::DownLeft),
            "l" | "left" | "←" => Some(Self::Left),
            "ul" | "up_left" | "upleft" | "↖" => Some(Self::UpLeft),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModifierButton {
    WheelUp,
    WheelDown,
    LeftClick,
    MiddleClick,
    X1Click,
    X2Click,
}

impl ModifierButton {
    pub fn from_native(value: i32) -> Option<Self> {
        match value {
            1 => Some(Self::WheelUp),
            2 => Some(Self::WheelDown),
            4 => Some(Self::MiddleClick),
            8 => Some(Self::LeftClick),
            32 => Some(Self::X1Click),
            64 => Some(Self::X2Click),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WheelUp => "Wheel↑",
            Self::WheelDown => "Wheel↓",
            Self::LeftClick => "LeftClick",
            Self::MiddleClick => "MiddleClick",
            Self::X1Click => "X1Click",
            Self::X2Click => "X2Click",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "snake_case")]
pub enum GestureTrigger {
    #[default]
    Right = 1,
    Middle = 2,
    X1 = 4,
    X2 = 8,
}

impl GestureTrigger {
    pub const ALL: [Self; 4] = [Self::Right, Self::Middle, Self::X1, Self::X2];

    pub fn from_native(value: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|button| i32::from(*button as u8) == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Right => "Right",
            Self::Middle => "Middle",
            Self::X1 => "X1",
            Self::X2 => "X2",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GesturePattern {
    Stroke {
        directions: Vec<Direction>,
    },
    Modified {
        directions: Vec<Direction>,
        button: ModifierButton,
    },
}

impl GesturePattern {
    pub fn label(&self) -> String {
        match self {
            Self::Stroke { directions } => directions
                .iter()
                .map(|d| d.arrow())
                .collect::<Vec<_>>()
                .join(" "),
            Self::Modified { directions, button } => {
                let prefix = directions
                    .iter()
                    .map(|d| d.arrow())
                    .collect::<Vec<_>>()
                    .join(" ");
                if prefix.is_empty() {
                    button.label().to_owned()
                } else {
                    format!("{prefix} + {}", button.label())
                }
            }
        }
    }

    pub fn parse_stroke(input: &str) -> Option<Self> {
        let dirs: Option<Vec<_>> = input
            .split(|c: char| c.is_whitespace() || c == ',' || c == '-' || c == '>')
            .filter(|s| !s.is_empty())
            .map(Direction::parse_token)
            .collect();
        let dirs = dirs?;
        (!dirs.is_empty()).then_some(Self::Stroke { directions: dirs })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GestureAction {
    DoNothing,
    TaskSwitch,
    PauseGestures,
    Hotkey {
        keys: Vec<u16>,
    },
    KeySequence {
        steps: Vec<Vec<u16>>,
    },
    SendText {
        sequence: String,
    },
    WebSearchSelected {
        url_template: String,
    },
    RunCommand {
        command: String,
        args: Option<String>,
    },
    CommandScript {
        code: String,
        working_directory_from_target: bool,
        show_window: bool,
    },
    Window {
        action: WindowActionKind,
    },
    SnapWindow {
        right: bool,
    },
    Volume {
        action: VolumeActionKind,
        #[serde(default = "one_volume_step")]
        step: i32,
    },
    AdjustVolume {
        step: i32,
    },
    OpenTarget {
        target: String,
    },
}

impl GestureAction {
    pub fn summary(&self) -> String {
        match self {
            Self::DoNothing => "Do nothing".to_owned(),
            Self::TaskSwitch => "Switch tasks".to_owned(),
            Self::PauseGestures => "Pause gestures".to_owned(),
            Self::Hotkey { keys } => format!("Hotkey ({} keys)", keys.len()),
            Self::KeySequence { steps } => format!("Key sequence ({} steps)", steps.len()),
            Self::SendText { .. } => "Send keys or text".to_owned(),
            Self::WebSearchSelected { .. } => "Web search selected text".to_owned(),
            Self::RunCommand { command, .. } => format!("Run {command}"),
            Self::CommandScript { code, .. } => format!("Run {code}"),
            Self::Window { action } => format!("Window: {action:?}"),
            Self::SnapWindow { right: true } => "Snap window right".to_owned(),
            Self::SnapWindow { right: false } => "Snap window left".to_owned(),
            Self::Volume {
                action: VolumeActionKind::Mute,
                ..
            } => "Toggle mute".to_owned(),
            Self::Volume { action, step } => format!("Volume: {action:?} ({step})"),
            Self::AdjustVolume { step } => format!("Adjust volume ({step})"),
            Self::OpenTarget { target } => format!("Open {target}"),
        }
    }
}

fn one_volume_step() -> i32 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GestureBinding {
    pub name: String,
    #[serde(default)]
    pub trigger: GestureTrigger,
    pub pattern: GesturePattern,
    pub action: GestureAction,
    #[serde(default = "default_true")]
    pub execute_on_modifier: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppGestureRule {
    pub process_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_class: Option<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub independent: bool,
    #[serde(default)]
    pub bindings: Vec<GestureBinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GestureSettings {
    pub enabled: bool,
    pub enabled_buttons: u8,
    pub show_trail: bool,
    pub fade_trail: bool,
    pub trail_colors: [u32; 4],
    pub show_hint: bool,
    pub pause_in_fullscreen: bool,
    pub allow_diagonal_multi_stroke: bool,
    pub stationary_timeout_ms: i32,
    pub bindings: Vec<GestureBinding>,
    pub app_rules: Vec<AppGestureRule>,
}

impl Default for GestureSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            enabled_buttons: GestureTrigger::Right as u8,
            show_trail: true,
            fade_trail: true,
            trail_colors: [0x58_74_c9; 4],
            show_hint: true,
            pause_in_fullscreen: true,
            allow_diagonal_multi_stroke: false,
            stationary_timeout_ms: 0,
            bindings: default_bindings(),
            app_rules: Vec::new(),
        }
    }
}

pub fn default_bindings() -> Vec<GestureBinding> {
    use Direction::*;
    use GestureTrigger::Right as RightButton;
    vec![
        GestureBinding {
            name: "Back / 后退".to_owned(),
            trigger: RightButton,
            execute_on_modifier: false,
            pattern: GesturePattern::Stroke {
                directions: vec![Left],
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_LMENU, VK_LEFT],
            },
            enabled: true,
        },
        GestureBinding {
            name: "Forward / 前进".to_owned(),
            trigger: RightButton,
            execute_on_modifier: false,
            pattern: GesturePattern::Stroke {
                directions: vec![Right],
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_LMENU, VK_RIGHT],
            },
            enabled: true,
        },
        GestureBinding {
            name: "Scroll to Top / 回到顶部".to_owned(),
            trigger: RightButton,
            execute_on_modifier: false,
            pattern: GesturePattern::Stroke {
                directions: vec![Up],
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_HOME],
            },
            enabled: true,
        },
        GestureBinding {
            name: "Scroll to Bottom / 到底部".to_owned(),
            trigger: RightButton,
            execute_on_modifier: false,
            pattern: GesturePattern::Stroke {
                directions: vec![Down],
            },
            action: GestureAction::Hotkey { keys: vec![VK_END] },
            enabled: true,
        },
        GestureBinding {
            name: "Close Tab / 关闭标签页".to_owned(),
            trigger: RightButton,
            execute_on_modifier: false,
            pattern: GesturePattern::Stroke {
                directions: vec![Down, Right],
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_LCONTROL, VK_W],
            },
            enabled: true,
        },
        GestureBinding {
            name: "Reopen Tab / 重新打开标签页".to_owned(),
            trigger: RightButton,
            execute_on_modifier: false,
            pattern: GesturePattern::Stroke {
                directions: vec![Left, Up],
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_LCONTROL, VK_LSHIFT, VK_T],
            },
            enabled: true,
        },
        GestureBinding {
            name: "Previous Tab / 上一个标签页".to_owned(),
            trigger: RightButton,
            execute_on_modifier: true,
            pattern: GesturePattern::Modified {
                directions: Vec::new(),
                button: ModifierButton::WheelUp,
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_LCONTROL, VK_LSHIFT, VK_TAB],
            },
            enabled: true,
        },
        GestureBinding {
            name: "Next Tab / 下一个标签页".to_owned(),
            trigger: RightButton,
            execute_on_modifier: true,
            pattern: GesturePattern::Modified {
                directions: Vec::new(),
                button: ModifierButton::WheelDown,
            },
            action: GestureAction::Hotkey {
                keys: vec![VK_LCONTROL, VK_TAB],
            },
            enabled: true,
        },
    ]
}

impl GestureSettings {
    pub fn read(data: &Path) -> clipboard::Result<Self> {
        match fs::read(data.join("gestures.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, data: &Path) -> clipboard::Result<()> {
        fs::create_dir_all(data)?;
        storage::write_atomic(
            &data.join("gestures.json"),
            &serde_json::to_vec_pretty(self)?,
        )?;
        Ok(())
    }

    pub fn resolve<'a>(
        &'a self,
        trigger: GestureTrigger,
        pattern: &GesturePattern,
        app: Option<usize>,
    ) -> Option<&'a GestureBinding> {
        if !self.enabled || self.enabled_buttons & trigger as u8 == 0 {
            return None;
        }
        let matches = |binding: &&GestureBinding| {
            binding.enabled && binding.trigger == trigger && &binding.pattern == pattern
        };
        if let Some(index) = app {
            let rule = &self.app_rules[index];
            if rule.disabled {
                return None;
            }
            if let Some(binding) = rule.bindings.iter().find(matches) {
                return Some(binding);
            }
            if rule.independent {
                return None;
            }
        }
        self.bindings.iter().find(matches)
    }

    pub fn resolve_modifier(
        &self,
        trigger: GestureTrigger,
        pattern: &GesturePattern,
        app: Option<usize>,
    ) -> Option<&GestureBinding> {
        self.resolve(trigger, pattern, app).or_else(|| {
            let GesturePattern::Modified { directions, .. } = pattern else {
                return None;
            };
            if directions.is_empty() {
                return None;
            }
            self.resolve(
                trigger,
                &GesturePattern::Stroke {
                    directions: directions.clone(),
                },
                app,
            )
            .filter(|binding| {
                matches!(
                    binding.action,
                    GestureAction::TaskSwitch | GestureAction::AdjustVolume { .. }
                )
            })
        })
    }
}

#[derive(Clone, Debug)]
pub struct WGesturesImportPreview {
    pub global_bindings: Vec<GestureBinding>,
    pub app_rules: Vec<AppGestureRule>,
    pub skipped: usize,
    pub options: WGesturesOptions,
}

/// Parses a WGestures gesture configuration into Pane gesture rules.
pub fn preview_wgestures_import(path: &Path) -> clipboard::Result<WGesturesImportPreview> {
    let source = wgestures_source::Source::read(path)?;
    let raw = source
        .gestures
        .strip_prefix(&[0xef, 0xbb, 0xbf])
        .unwrap_or(&source.gestures);
    let value: serde_json::Value = serde_json::from_slice(raw)?;
    let mut options = source
        .config
        .as_deref()
        .map(WGesturesOptions::parse)
        .transpose()?
        .unwrap_or_default();
    let (global, version) = match value.get("Global") {
        Some(app) => match value.get("FileVersion").and_then(|v| v.as_str()) {
            Some("1") => (app, 1),
            Some("2") => (app, 2),
            Some("3") => (app, 3),
            _ => return Err(io::Error::other("Unsupported WGestures file version").into()),
        },
        None => (
            value
                .get("GlobalApp")
                .ok_or_else(|| io::Error::other("WGestures file is missing global rules"))?,
            0,
        ),
    };
    let apps: Vec<_> = match value.get("Apps") {
        Some(serde_json::Value::Object(apps)) => apps
            .iter()
            .map(|(path, app)| (path.as_str(), app))
            .collect(),
        Some(serde_json::Value::Array(apps)) if version == 0 => {
            apps.iter().map(|app| ("", app)).collect()
        }
        _ => return Err(io::Error::other("WGestures file is missing application rules").into()),
    };
    let mut global_bindings = Vec::new();
    let mut app_rules = Vec::new();
    let mut skipped = 0usize;

    parse_wg_intents(global, version, &mut global_bindings, &mut skipped)?;
    for (path, app) in apps {
        let path = app
            .get("ExecutablePath")
            .and_then(|v| v.as_str())
            .unwrap_or(path);
        let path = if version == 0 && path.is_empty() {
            app.get("Name").and_then(|v| v.as_str()).unwrap_or_default()
        } else {
            path
        };
        let Some(exe) = Path::new(path).file_name().and_then(|n| n.to_str()) else {
            skipped += 1;
            continue;
        };
        let disabled = app.get("IsGesturingEnabled").and_then(|v| v.as_bool()) == Some(false);
        let independent = app.get("InheritGlobalGestures").and_then(|v| v.as_bool()) == Some(false);
        let mut bindings = Vec::new();
        parse_wg_intents(app, version, &mut bindings, &mut skipped)?;
        app_rules.push(AppGestureRule {
            window_class: None,
            process_name: exe.to_owned(),
            disabled,
            independent,
            bindings,
        });
    }
    if options.enabled_buttons.is_none() {
        let buttons = global_bindings
            .iter()
            .chain(app_rules.iter().flat_map(|rule| &rule.bindings))
            .fold(0, |mask, binding| mask | binding.trigger as u8);
        options.enabled_buttons = (buttons != 0).then_some(buttons);
    }
    Ok(WGesturesImportPreview {
        global_bindings,
        app_rules,
        skipped,
        options,
    })
}

#[derive(Clone, Debug, Default)]
pub struct WGesturesOptions {
    pub enabled_buttons: Option<u8>,
    pub show_trail: Option<bool>,
    pub fade_trail: Option<bool>,
    pub trail_colors: [Option<u32>; 4],
    pub show_hint: Option<bool>,
    pub pause_in_fullscreen: Option<bool>,
    pub stationary_timeout_ms: Option<i32>,
    pub pause_hotkey: Option<HotkeySpec>,
}

impl WGesturesOptions {
    pub fn has_settings(&self) -> bool {
        self.enabled_buttons.is_some()
            || self.show_trail.is_some()
            || self.fade_trail.is_some()
            || self.trail_colors.iter().any(Option::is_some)
            || self.show_hint.is_some()
            || self.pause_in_fullscreen.is_some()
            || self.stationary_timeout_ms.is_some()
            || self.pause_hotkey.is_some()
    }

    fn parse(bytes: &[u8]) -> clipboard::Result<Self> {
        let xml = str::from_utf8(bytes)?.trim_start_matches('\u{feff}');
        // Official plist files declare Apple's external DTD. roxmltree uses no
        // external entity resolver unless the caller explicitly supplies one.
        let document = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )?;
        let root = document.root_element();
        let invalid =
            || io::Error::new(io::ErrorKind::InvalidData, "Invalid WGestures config.plist");
        let dict = root
            .first_element_child()
            .filter(|node| root.has_tag_name("plist") && node.has_tag_name("dict"))
            .ok_or_else(invalid)?;
        let mut pairs = dict.children().filter(|node| node.is_element());
        let mut options = Self::default();
        let mut stay_timeout = None;
        let mut stay_ms = None;
        while let Some(key) = pairs.next() {
            if !key.has_tag_name("key") {
                return Err(invalid().into());
            }
            let value = pairs.next().ok_or_else(invalid)?;
            let flag = || match value.tag_name().name() {
                "true" => Ok(true),
                "false" => Ok(false),
                _ => Err(invalid()),
            };
            match key.text() {
                Some("PathTrackerTriggerButton") => {
                    let buttons: u8 = value.text().ok_or_else(invalid)?.trim().parse()?;
                    if buttons & !15 != 0 {
                        return Err(invalid().into());
                    }
                    options.enabled_buttons = Some(buttons);
                }
                Some("GestureViewShowPath") => options.show_trail = Some(flag()?),
                Some("GestureViewFadeOut") => options.fade_trail = Some(flag()?),
                Some(
                    key @ ("GestureViewMainPathColor"
                    | "GestureViewMiddleBtnMainColor"
                    | "GestureViewXBtnPathColor"),
                ) => {
                    let argb = value.text().ok_or_else(invalid)?.trim().parse::<i32>()?;
                    let color = Some(argb as u32 & 0xff_ffff);
                    match key {
                        "GestureViewMainPathColor" => options.trail_colors[0] = color,
                        "GestureViewMiddleBtnMainColor" => options.trail_colors[1] = color,
                        _ => options.trail_colors[2..].fill(color),
                    }
                }
                Some("GestureViewShowCommandName") => options.show_hint = Some(flag()?),
                Some("GestureParserDisableInFullScreenMode") => {
                    options.pause_in_fullscreen = Some(flag()?)
                }
                Some("PathTrackerStayTimeout") => stay_timeout = Some(flag()?),
                Some("PathTrackerStayTimeoutMillis") => {
                    stay_ms = Some(value.text().ok_or_else(invalid)?.trim().parse::<i32>()?);
                }
                Some("PauseResumeHotKey") => {
                    let text = value.text().ok_or_else(invalid)?;
                    let encoded: String = text.split_ascii_whitespace().collect();
                    let bytes = STANDARD.decode(encoded)?;
                    let key: [u8; 8] = bytes.try_into().map_err(|_| invalid())?;
                    let vk = u32::from_le_bytes(key[..4].try_into()?);
                    let modifiers = u32::from_le_bytes(key[4..].try_into()?);
                    options.pause_hotkey = Some(HotkeySpec::new(modifiers, vk));
                }
                _ => {}
            }
        }
        options.stationary_timeout_ms = match stay_timeout {
            Some(false) => Some(0),
            Some(true) => Some(stay_ms.unwrap_or(1200)),
            None => None,
        };
        if options.stationary_timeout_ms.is_some_and(|ms| ms < 0) {
            return Err(invalid().into());
        }
        Ok(options)
    }

    pub fn apply(self, settings: &mut GestureSettings) {
        if let Some(value) = self.enabled_buttons {
            settings.enabled_buttons = value;
        }
        if let Some(value) = self.show_trail {
            settings.show_trail = value;
        }
        if let Some(value) = self.fade_trail {
            settings.fade_trail = value;
        }
        for (current, imported) in settings.trail_colors.iter_mut().zip(self.trail_colors) {
            if let Some(color) = imported {
                *current = color;
            }
        }
        if let Some(value) = self.show_hint {
            settings.show_hint = value;
        }
        if let Some(value) = self.pause_in_fullscreen {
            settings.pause_in_fullscreen = value;
        }
        if let Some(value) = self.stationary_timeout_ms {
            settings.stationary_timeout_ms = value;
        }
    }
}

fn parse_wg_intents(
    app: &serde_json::Value,
    version: u8,
    out: &mut Vec<GestureBinding>,
    skipped: &mut usize,
) -> clipboard::Result<()> {
    let list = app
        .get("GestureIntents")
        .and_then(|v| v.as_array())
        .ok_or_else(|| io::Error::other("WGestures file is missing gesture rules"))?;
    for intent in list {
        let intent = if version == 1 {
            &intent["Value"]
        } else {
            intent
        };
        let name = intent
            .get("Name")
            .and_then(|v| v.as_str())
            .unwrap_or("Imported Gesture")
            .to_owned();
        let gesture = &intent["Gesture"];
        let (trigger, button) = if version > 0 {
            let trigger = gesture["GestureButton"]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .and_then(|n| n.checked_add(i32::from(version != 3)))
                .and_then(GestureTrigger::from_native);
            let Some(trigger) = trigger else {
                *skipped += 1;
                continue;
            };
            (
                trigger,
                gesture["Modifier"]
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok()),
            )
        } else {
            (GestureTrigger::Right, Some(0))
        };
        let pattern = gesture
            .get("Dirs")
            .and_then(|d| d.as_array())
            .and_then(|arr| {
                let dirs: Option<Vec<_>> = arr
                    .iter()
                    .map(|item| {
                        item.as_i64()
                            .and_then(|n| match n {
                                0 => Some(Direction::Up),
                                1 => Some(Direction::UpRight),
                                2 => Some(Direction::Right),
                                3 => Some(Direction::DownRight),
                                4 => Some(Direction::Down),
                                5 => Some(Direction::DownLeft),
                                6 => Some(Direction::Left),
                                7 => Some(Direction::UpLeft),
                                _ => None,
                            })
                            .or_else(|| item.as_str().and_then(Direction::parse_token))
                    })
                    .collect();
                let directions = dirs?;
                let button = match button? {
                    0 if !directions.is_empty() => {
                        return Some(GesturePattern::Stroke { directions });
                    }
                    code => ModifierButton::from_native(code)?,
                };
                Some(GesturePattern::Modified { directions, button })
            });
        let execute_on_modifier = intent["ExecuteOnModifier"].as_bool().unwrap_or(false);
        if let Some(pattern) = pattern
            && let Some(action) = parse_wg_command(&intent["Command"], execute_on_modifier)
        {
            out.push(GestureBinding {
                name,
                trigger,
                pattern,
                action,
                execute_on_modifier,
                enabled: true,
            });
        } else {
            *skipped += 1;
        }
    }
    Ok(())
}

fn parse_wg_command(cmd: &serde_json::Value, execute_on_modifier: bool) -> Option<GestureAction> {
    let command_type = cmd["$type"]
        .as_str()
        .and_then(|value| value.split(',').next())
        .and_then(|value| value.rsplit('.').next());
    match command_type {
        Some("DoNothingCommand") => return Some(GestureAction::DoNothing),
        Some("TaskSwitcherCommand") => return Some(GestureAction::TaskSwitch),
        Some("PauseWGesturesCommand") => return Some(GestureAction::PauseGestures),
        Some("SendTextCommand") => {
            let sequence = cmd["Text"].as_str()?;
            send_keys::parse(sequence)?;
            return Some(GestureAction::SendText {
                sequence: sequence.to_owned(),
            });
        }
        Some("CmdCommand") => {
            return Some(GestureAction::CommandScript {
                code: cmd["Code"].as_str()?.to_owned(),
                working_directory_from_target: cmd["AutoSetWorkingDir"].as_bool().unwrap_or(true),
                show_window: cmd["ShowWindow"].as_bool().unwrap_or(true),
            });
        }
        Some("WindowControlCommand") => {
            let code = cmd["ChangeWindowStateTo"].as_u64()?;
            if matches!(code, 4 | 5) {
                return Some(GestureAction::SnapWindow { right: code == 5 });
            }
            return Some(GestureAction::Window {
                action: match code {
                    0 => WindowActionKind::MaximizeRestore,
                    1 => WindowActionKind::Minimize,
                    2 => WindowActionKind::Close,
                    3 => WindowActionKind::ToggleTopmost,
                    _ => return None,
                },
            });
        }
        Some("ChangeAudioVolumeCommand") => {
            return Some(if execute_on_modifier {
                GestureAction::AdjustVolume {
                    // Match the old Pane executor's 1–100 volume-key taps per wheel step.
                    step: cmd["Delta"].as_i64().unwrap_or(1).clamp(1, 100) as i32,
                }
            } else {
                GestureAction::Volume {
                    action: VolumeActionKind::Mute,
                    step: 1,
                }
            });
        }
        Some("WebSearchCommand") => {
            return Some(GestureAction::WebSearchSelected {
                url_template: cmd["SearchEngineUrl"].as_str()?.replace("{0}", "{query}"),
            });
        }
        Some("OpenFileCommand") => {
            return Some(GestureAction::OpenTarget {
                target: cmd["FilePath"].as_str()?.to_owned(),
            });
        }
        Some("HotKeyCommand" | "GotoUrlCommand") | None => {}
        Some(_) => return None,
    }
    if let Some(keys) = cmd.get("Keys").and_then(|v| v.as_array()) {
        let key = |value: &serde_json::Value| u16::try_from(value.as_u64()?).ok();
        let mut chord: Vec<_> = cmd
            .get("Modifiers")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .map(key)
            .collect::<Option<_>>()?;
        let mut keys = keys.iter().map(key);
        if let Some(first) = keys.next() {
            chord.push(first?);
        }
        if chord.is_empty() {
            return None;
        }
        let mut steps = vec![chord];
        for key in keys {
            steps.push(vec![key?]);
        }
        return Some(if steps.len() == 1 {
            GestureAction::Hotkey { keys: steps.pop()? }
        } else {
            GestureAction::KeySequence { steps }
        });
    }
    if let Some(url) = cmd.get("Url").and_then(|v| v.as_str()) {
        return Some(GestureAction::OpenTarget {
            target: url.to_owned(),
        });
    }
    if let Some(path) = cmd.get("Command").and_then(|v| v.as_str()) {
        return Some(GestureAction::RunCommand {
            command: path.to_owned(),
            args: cmd
                .get("Arguments")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
        });
    }
    None
}

const CLOCKWISE: [Direction; 8] = [
    Direction::Up,
    Direction::UpRight,
    Direction::Right,
    Direction::DownRight,
    Direction::Down,
    Direction::DownLeft,
    Direction::Left,
    Direction::UpLeft,
];

pub struct Gesture {
    anchor: (i32, i32),
    threshold: f64,
    segments: Vec<Direction>,
    points: Vec<(i32, i32)>,
    first: (f64, f64),
    modifier: Option<ModifierButton>,
    frozen: bool,
    diagonal_multi_stroke: bool,
}

impl Gesture {
    pub(crate) fn points(&self) -> &[(i32, i32)] {
        &self.points
    }

    pub fn new(x: i32, y: i32, dpi: u32, diagonal_multi_stroke: bool) -> Self {
        Self {
            anchor: (x, y),
            // Match the existing minimum segment length of 48 DIP.
            threshold: 48. * f64::from(dpi) / 96.,
            segments: Vec::new(),
            points: vec![(x, y)],
            first: (0., 0.),
            modifier: None,
            frozen: false,
            diagonal_multi_stroke,
        }
    }

    pub fn current_pattern(&self) -> Option<GesturePattern> {
        if let Some(button) = self.modifier {
            return Some(GesturePattern::Modified {
                directions: self.segments.clone(),
                button,
            });
        }
        (!self.segments.is_empty()).then(|| GesturePattern::Stroke {
            directions: self.segments.clone(),
        })
    }

    pub fn add(&mut self, x: i32, y: i32) {
        if self.frozen {
            return;
        }
        if self
            .points
            .last()
            .is_none_or(|&(lx, ly)| (lx - x).abs() + (ly - y).abs() >= 4)
        {
            self.points.push((x, y));
        }
        let dx = f64::from(x) - f64::from(self.anchor.0);
        let dy = f64::from(y) - f64::from(self.anchor.1);
        let distance = dx.hypot(dy);
        if distance < self.threshold {
            return;
        }
        let angle = dx.atan2(-dy).to_degrees().rem_euclid(360.);
        let quadrant = (angle / 90.) as usize;
        let local = angle % 90.;
        let offset = usize::from(local > 20.) + usize::from(local > 70.);
        let mut direction = CLOCKWISE[(quadrant * 2 + offset) % CLOCKWISE.len()];
        if !self.diagonal_multi_stroke {
            match self.segments.as_mut_slice() {
                [] => self.first = (dx, dy),
                [first]
                    if CLOCKWISE
                        .iter()
                        .skip(1)
                        .step_by(2)
                        .any(|entry| entry == first) =>
                {
                    if direction != *first {
                        let (first_x, first_y) = self.first;
                        let cosine =
                            (first_x * dx + first_y * dy) / (first_x.hypot(first_y) * distance);
                        if cosine > 36_f64.to_radians().cos() {
                            direction = *first;
                        } else {
                            *first = cardinal(first_x, first_y);
                            direction = cardinal(dx, dy);
                        }
                    }
                }
                _ => direction = cardinal(dx, dy),
            }
        }
        self.anchor = (x, y);
        if self.segments.last() != Some(&direction) {
            self.segments.push(direction);
        }
    }

    pub fn modify_pattern(&mut self, value: i32) -> Option<GesturePattern> {
        self.modifier = Some(ModifierButton::from_native(value)?);
        self.current_pattern()
    }

    pub fn freeze(&mut self) {
        self.frozen = true;
    }

    #[cfg(test)]
    pub fn modify(&mut self, value: i32) -> Option<&'static [u16]> {
        self.modify_pattern(value)?;
        let keys: &'static [u16] = match (self.segments.as_slice(), value) {
            ([], 1) => &[VK_LCONTROL, VK_LSHIFT, VK_TAB],
            ([], 2) => &[VK_LCONTROL, VK_TAB],
            _ => return None,
        };
        self.frozen = true;
        Some(keys)
    }

    #[cfg(test)]
    pub fn finish(self) -> Option<&'static [u16]> {
        use Direction::*;
        if self.modifier.is_some() {
            return None;
        }
        Some(match self.segments.as_slice() {
            [Left] => &[VK_LMENU, VK_LEFT],
            [Right] => &[VK_LMENU, VK_RIGHT],
            [Up] => &[VK_HOME],
            [Down] => &[VK_END],
            [Down, Right] => &[VK_LCONTROL, VK_W],
            [Left, Up] => &[VK_LCONTROL, VK_LSHIFT, VK_T],
            _ => return None,
        })
    }
}

fn cardinal(dx: f64, dy: f64) -> Direction {
    if dx.abs() > dy.abs() {
        if dx > 0. {
            Direction::Right
        } else {
            Direction::Left
        }
    } else if dy > 0. {
        Direction::Down
    } else {
        Direction::Up
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_use_dpi_and_keep_default_multistroke_and_wheel_behavior() {
        let mut gesture = Gesture::new(0, 0, 192, false);
        gesture.add(0, 70);
        assert!(gesture.segments.is_empty());
        gesture.add(0, 100);
        gesture.add(0, 200);
        gesture.add(105, 200);
        assert_eq!(gesture.finish(), Some(&[VK_LCONTROL, VK_W][..]));

        let mut gesture = Gesture::new(0, 0, 96, false);
        gesture.add(60, -60);
        assert_eq!(gesture.segments, [Direction::UpRight]);
        gesture.add(140, -132);
        assert_eq!(gesture.segments, [Direction::UpRight]);
        gesture.add(140, -195);
        assert_eq!(gesture.segments, [Direction::Up]);

        let mut gesture = Gesture::new(0, 0, 96, true);
        gesture.add(60, -60);
        gesture.add(120, 0);
        assert_eq!(gesture.segments, [Direction::UpRight, Direction::DownRight]);

        let mut gesture = Gesture::new(0, 0, 96, false);
        assert_eq!(
            gesture.modify(1),
            Some(&[VK_LCONTROL, VK_LSHIFT, VK_TAB][..])
        );
        gesture.add(0, 90);
        assert_eq!(gesture.modify(2), Some(&[VK_LCONTROL, VK_TAB][..]));
        assert_eq!(gesture.finish(), None);
    }

    #[test]
    fn modifier_uses_continuous_stroke_only_without_an_exact_binding() {
        let mut settings = GestureSettings::default();
        let trigger = GestureTrigger::Right;
        let pattern = GesturePattern::Modified {
            directions: vec![Direction::Left],
            button: ModifierButton::WheelUp,
        };
        assert!(settings.resolve_modifier(trigger, &pattern, None).is_none());
        settings.bindings[0].action = GestureAction::AdjustVolume { step: 5 };
        assert_eq!(
            settings
                .resolve_modifier(trigger, &pattern, None)
                .unwrap()
                .action,
            GestureAction::AdjustVolume { step: 5 }
        );
        let mut exact = settings.bindings[0].clone();
        exact.pattern = pattern.clone();
        exact.action = GestureAction::DoNothing;
        settings.app_rules.push(AppGestureRule {
            process_name: "fixture.exe".to_owned(),
            window_class: None,
            disabled: false,
            independent: true,
            bindings: vec![exact],
        });
        assert_eq!(
            settings
                .resolve_modifier(trigger, &pattern, Some(0))
                .unwrap()
                .action,
            GestureAction::DoNothing
        );
        settings.app_rules[0].bindings.clear();
        assert!(
            settings
                .resolve_modifier(trigger, &pattern, Some(0))
                .is_none()
        );
    }

    #[test]
    fn per_app_rules_and_wgestures_import_work() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = GestureSettings::default();
        settings.app_rules.push(AppGestureRule {
            window_class: None,
            process_name: "code.exe".to_owned(),
            disabled: false,
            independent: false,
            bindings: vec![GestureBinding {
                name: "Close Editor".to_owned(),
                trigger: GestureTrigger::Right,
                pattern: GesturePattern::parse_stroke("D R").unwrap(),
                action: GestureAction::Window {
                    action: WindowActionKind::Minimize,
                },
                enabled: true,
                execute_on_modifier: false,
            }],
        });
        settings.save(dir.path()).unwrap();
        let loaded = GestureSettings::read(dir.path()).unwrap();
        let pat = GesturePattern::parse_stroke("D R").unwrap();
        assert_eq!(
            loaded
                .resolve(GestureTrigger::Right, &pat, Some(0))
                .unwrap()
                .name,
            "Close Editor"
        );
        assert_eq!(
            loaded
                .resolve(GestureTrigger::Right, &pat, None)
                .unwrap()
                .name,
            "Close Tab / 关闭标签页"
        );

        let wg_path = dir.path().join("sample.wg");
        fs::write(
            &wg_path,
            r#"{"GlobalApp":{"GestureIntents":[{"Name":"Open Pane","Gesture":{"Dirs":[0,2]},"Command":{"Url":"https://example.com"}}]},"Apps":[{"Name":"notepad.exe","IsGesturingEnabled":false,"GestureIntents":[]}]}"#,
        )
        .unwrap();
        let preview = preview_wgestures_import(&wg_path).unwrap();
        assert_eq!(preview.global_bindings.len(), 1);
        assert_eq!(preview.app_rules.len(), 1);
        assert!(preview.app_rules[0].disabled);

        assert_eq!(
            parse_wg_command(
                &serde_json::json!({"$type":"WindowControlCommand","ChangeWindowStateTo":4}),
                false,
            ),
            Some(GestureAction::SnapWindow { right: false }),
        );
        assert_eq!(
            parse_wg_command(&serde_json::json!({"$type":"PauseWGesturesCommand"}), false),
            Some(GestureAction::PauseGestures),
        );
        assert_eq!(
            parse_wg_command(
                &serde_json::json!({"$type":"ChangeAudioVolumeCommand","Delta":3}),
                true,
            ),
            Some(GestureAction::AdjustVolume { step: 3 }),
        );
    }

    #[test]
    fn parses_hotkey_chords_and_key_sequences() {
        let chord = parse_vk_chord("Ctrl+Shift+T").unwrap();
        assert_eq!(chord, vec![VK_LCONTROL, VK_LSHIFT, u16::from(b'T')]);
        let seq = parse_key_sequence("Ctrl+C; Ctrl+V; Enter").unwrap();
        assert_eq!(seq.len(), 3);
        assert_eq!(seq[0], vec![VK_LCONTROL, u16::from(b'C')]);
        assert_eq!(seq[1], vec![VK_LCONTROL, u16::from(b'V')]);
        assert!(parse_vk_chord("Ctrl+NotAKey").is_none());
        assert!(parse_key_sequence(";;;").is_none());

        let strokes = send_keys::parse("^(v{enter 2}){}}中").unwrap();
        use send_keys::Key::{Character, Virtual};
        assert_eq!(
            strokes
                .iter()
                .map(|s| (s.key, s.modifiers, s.repeat))
                .collect::<Vec<_>>(),
            [
                (Character('v'), 2, 1),
                (Virtual(VK_RETURN), 2, 2),
                (Character('}'), 0, 1),
                (Character('中'), 0, 1)
            ],
        );
        assert!(send_keys::parse("^(v").is_none());
    }
}
