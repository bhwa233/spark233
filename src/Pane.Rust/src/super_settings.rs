use crate::{clipboard, storage};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i32)]
pub enum Trigger {
    Middle = 2,
    #[default]
    Back = 4,
    Forward = 8,
}

impl Trigger {
    pub const ALL: [Self; 3] = [Self::Back, Self::Forward, Self::Middle];

    pub fn name(self) -> &'static str {
        match self {
            Self::Back => "Mouse back button",
            Self::Forward => "Mouse forward button",
            Self::Middle => "Middle button",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub trigger: Trigger,
    pub hold_ms: i32,
    pub fullscreen: bool,
    pub clipboard_fallback: bool,
    pub excluded_programs: Vec<String>,
    pub apps: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            trigger: Trigger::Back,
            hold_ms: 400,
            fullscreen: true,
            clipboard_fallback: true,
            excluded_programs: Vec::new(),
            apps: Vec::new(),
        }
    }
}

impl Settings {
    pub const MAX_APPS: usize = 8;

    pub fn read(data: &Path) -> clipboard::Result<Self> {
        match fs::read(data.join("super-panel.json")) {
            Ok(bytes) => {
                let settings: Self = serde_json::from_slice(&bytes)?;
                settings.validate()?;
                Ok(settings)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, data: &Path) -> clipboard::Result<()> {
        self.validate()?;
        fs::create_dir_all(data)?;
        storage::write_atomic(&data.join("super-panel.json"), &serde_json::to_vec(self)?)?;
        Ok(())
    }

    pub fn is_excluded(&self, process_name: Option<&str>) -> bool {
        let Some(name) = process_name else {
            return false;
        };
        let lower = name.trim().to_ascii_lowercase();
        self.excluded_programs.iter().any(|item| {
            let candidate = item.trim().to_ascii_lowercase();
            !candidate.is_empty()
                && (lower == candidate || lower.strip_suffix(".exe") == Some(candidate.as_str()))
        })
    }

    fn validate(&self) -> io::Result<()> {
        // Match the original setting control's 100–1000 ms range.
        if !(100..=1000).contains(&self.hold_ms) {
            return Err(io::Error::other(
                "Hold duration must be between 100 and 1000 milliseconds",
            ));
        }
        // Preserve the original Super Panel's eight favorite app slots.
        if self.apps.len() > Self::MAX_APPS {
            return Err(io::Error::other(
                "Super Panel supports up to eight favorite apps",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn super_settings_excludes_programs_case_insensitively() {
        let settings = Settings {
            excluded_programs: vec!["KeePassXC.exe".to_owned(), "valorant".to_owned()],
            ..Settings::default()
        };
        assert!(settings.is_excluded(Some("keepassxc.exe")));
        assert!(settings.is_excluded(Some("VALORANT.EXE")));
        assert!(!settings.is_excluded(Some("notepad.exe")));
    }
}
