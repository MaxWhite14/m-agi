use std::sync::atomic::{AtomicU8, Ordering};

pub const DEFAULT_LANG_ID: &str = "en";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiLang {
    #[default]
    En = 0,
    Ru = 1,
}

impl UiLang {
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ru => "ru",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::En => "English (EN)",
            Self::Ru => "Русский (RU)",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::En => Self::Ru,
            Self::Ru => Self::En,
        }
    }

    pub fn from_code(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ru" | "rus" | "russian" | "рус" | "русский" => Self::Ru,
            _ => Self::En,
        }
    }
}

static ACTIVE_LANG: AtomicU8 = AtomicU8::new(0);

/// Global lock used by tests that temporarily flip `ACTIVE_LANG` so parallel tests stay isolated.
pub static TEST_LANG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn active_lang() -> UiLang {
    match ACTIVE_LANG.load(Ordering::Relaxed) {
        1 => UiLang::Ru,
        _ => UiLang::En,
    }
}

pub fn set_active_lang(code: &str) -> UiLang {
    let lang = UiLang::from_code(code);
    ACTIVE_LANG.store(lang as u8, Ordering::Relaxed);
    lang
}

pub fn init_lang_from_config_or_env(cfg_lang: &str) -> UiLang {
    if let Some(env_val) = std::env::var("M_AGI_LANG")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return set_active_lang(&env_val);
    }
    set_active_lang(cfg_lang)
}

pub fn tr<'a>(en: &'a str, ru: &'a str) -> &'a str {
    match active_lang() {
        UiLang::En => en,
        UiLang::Ru => ru,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RestoreEnGuard;
    impl Drop for RestoreEnGuard {
        fn drop(&mut self) {
            set_active_lang(DEFAULT_LANG_ID);
        }
    }

    #[test]
    fn default_is_en_and_switches_between_en_and_ru() {
        let _lock = TEST_LANG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _restore = RestoreEnGuard;

        set_active_lang(DEFAULT_LANG_ID);
        assert_eq!(DEFAULT_LANG_ID, "en");
        assert_eq!(UiLang::default(), UiLang::En);
        assert_eq!(active_lang(), UiLang::En);
        assert_eq!(UiLang::En.code(), "en");
        assert_eq!(UiLang::Ru.code(), "ru");
        assert_eq!(UiLang::En.display_name(), "English (EN)");
        assert_eq!(UiLang::Ru.display_name(), "Русский (RU)");
        assert_eq!(UiLang::En.toggle(), UiLang::Ru);
        assert_eq!(UiLang::Ru.toggle(), UiLang::En);
        assert_eq!(tr("Hello", "Привет"), "Hello");

        assert_eq!(set_active_lang("ru"), UiLang::Ru);
        assert_eq!(active_lang(), UiLang::Ru);
        assert_eq!(tr("Hello", "Привет"), "Привет");

        assert_eq!(set_active_lang("русский"), UiLang::Ru);
        assert_eq!(set_active_lang("en"), UiLang::En);
        assert_eq!(active_lang(), UiLang::En);
        assert_eq!(tr("Hello", "Привет"), "Hello");
    }
}
