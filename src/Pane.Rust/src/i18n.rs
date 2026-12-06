use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Auto,
    ZhHans,
    ZhHant,
    En,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::Auto, Self::ZhHans, Self::ZhHant, Self::En];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Follow System / 跟随系统",
            Self::ZhHans => "简体中文",
            Self::ZhHant => "繁體中文",
            Self::En => "English",
        }
    }

    pub fn resolve(self) -> ResolvedLanguage {
        match self {
            Self::ZhHans => ResolvedLanguage::ZhHans,
            Self::ZhHant => ResolvedLanguage::ZhHant,
            Self::En => ResolvedLanguage::En,
            Self::Auto => detect_system_language(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ResolvedLanguage {
    ZhHans = 0,
    ZhHant = 1,
    En = 2,
}

static ACTIVE: AtomicU8 = AtomicU8::new(ResolvedLanguage::ZhHans as u8);

pub fn set_language(language: Language) {
    ACTIVE.store(language.resolve() as u8, Ordering::Relaxed);
}

pub fn current() -> ResolvedLanguage {
    match ACTIVE.load(Ordering::Relaxed) {
        1 => ResolvedLanguage::ZhHant,
        2 => ResolvedLanguage::En,
        _ => ResolvedLanguage::ZhHans,
    }
}

fn detect_system_language() -> ResolvedLanguage {
    if let Ok(lang) = std::env::var("PANE_UI_LANG") {
        let lower = lang.to_ascii_lowercase();
        if lower.contains("hant") || lower.contains("tw") || lower.contains("hk") {
            return ResolvedLanguage::ZhHant;
        }
        if lower.starts_with("zh") {
            return ResolvedLanguage::ZhHans;
        }
        if lower.starts_with("en") {
            return ResolvedLanguage::En;
        }
    }
    #[cfg(windows)]
    {
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        let primary = lang_id & 0x03ff;
        let sub = (lang_id >> 10) & 0x3f;
        if primary == 0x04 {
            // 0x0404 TW, 0x0c04 HK, 0x1404 MO -> Traditional Chinese
            if matches!(sub, 0x01 | 0x03 | 0x05) {
                return ResolvedLanguage::ZhHant;
            }
            return ResolvedLanguage::ZhHans;
        }
    }
    ResolvedLanguage::En
}

/// Returns localized text for `(zh-Hans, zh-Hant, en)` based on active UI language.
pub fn tr(zh_hans: &'static str, zh_hant: &'static str, en: &'static str) -> &'static str {
    match current() {
        ResolvedLanguage::ZhHans => zh_hans,
        ResolvedLanguage::ZhHant => zh_hant,
        ResolvedLanguage::En => en,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_between_simplified_traditional_and_english() {
        set_language(Language::ZhHans);
        assert_eq!(tr("设置", "設定", "Settings"), "设置");
        set_language(Language::ZhHant);
        assert_eq!(tr("设置", "設定", "Settings"), "設定");
        set_language(Language::En);
        assert_eq!(tr("设置", "設定", "Settings"), "Settings");
    }
}
