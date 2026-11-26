//! Languages. The original F76Manager ships 11 translations besides English; `locales/*.json` holds the part of them this port
//! uses (tweak names, descriptions and warnings, option values, categories, presets, page titles, Pip-Boy screens and a few
//! buttons), copied by `tools/import-locales.py`. Anything without a translation is shown in English.
//!
//! The language is chosen in Settings and kept in [`State::language`](crate::State) as a code such as `de-DE`; unset means the
//! system's (`LC_ALL`, `LC_MESSAGES`, then `LANG`). The current language is per thread: each frontend draws on one thread, and
//! tests running side by side do not see each other's choice.

use std::{cell::Cell, collections::HashMap, ffi::OsString, sync::OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Language { #[default] English, German, Spanish, French, Italian, Japanese, Korean, Polish, PortugueseBrazil, Russian, ChineseSimplified, ChineseTraditional }

impl Language {
    pub const ALL: [Language; 12] = [Language::English, Language::German, Language::Spanish, Language::French, Language::Italian, Language::Japanese, Language::Korean,
        Language::Polish, Language::PortugueseBrazil, Language::Russian, Language::ChineseSimplified, Language::ChineseTraditional];
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en-US", Self::German => "de-DE", Self::Spanish => "es-ES", Self::French => "fr-FR", Self::Italian => "it-IT", Self::Japanese => "ja-JP",
            Self::Korean => "ko-KR", Self::Polish => "pl-PL", Self::PortugueseBrazil => "pt-BR", Self::Russian => "ru-RU", Self::ChineseSimplified => "zh-CN", Self::ChineseTraditional => "zh-TW",
        }
    }
    /// The language's name in itself, as a language picker shows it.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::English => "English", Self::German => "Deutsch", Self::Spanish => "Español", Self::French => "Français", Self::Italian => "Italiano", Self::Japanese => "日本語",
            Self::Korean => "한국어", Self::Polish => "Polski", Self::PortugueseBrazil => "Português (Brasil)", Self::Russian => "Русский", Self::ChineseSimplified => "简体中文", Self::ChineseTraditional => "繁體中文",
        }
    }
    /// Whether text in it needs a CJK font, which the GUI's built-in fonts lack.
    pub fn needs_cjk_font(self) -> bool { matches!(self, Self::Japanese | Self::Korean | Self::ChineseSimplified | Self::ChineseTraditional) }
    /// A code as stored in the state file (`de-DE`, also `de_DE` or `de`).
    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.split(['.', '@']).next().unwrap_or_default().replace('_', "-").to_ascii_lowercase();
        if let Some(exact) = Self::ALL.into_iter().find(|language| language.code().eq_ignore_ascii_case(&code)) { return Some(exact); }
        if matches!(code.as_str(), "zh-hk" | "zh-mo" | "zh-hant") { return Some(Self::ChineseTraditional); }
        let base = code.split('-').next().unwrap_or_default();
        Self::ALL.into_iter().find(|language| language.code().split('-').next() == Some(base))
    }
    /// The system's language from the locale variables; English when they name none of these languages.
    pub fn from_env(var: &dyn Fn(&str) -> Option<OsString>) -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|name| var(name)).map(|value| value.to_string_lossy().into_owned()).find(|value| !value.is_empty())
            .and_then(|value| if value == "C" || value == "POSIX" { None } else { Self::from_code(&value) }).unwrap_or_default()
    }
    fn source(self) -> &'static str {
        match self {
            Self::English => "{}", Self::German => include_str!("../locales/de-DE.json"), Self::Spanish => include_str!("../locales/es-ES.json"),
            Self::French => include_str!("../locales/fr-FR.json"), Self::Italian => include_str!("../locales/it-IT.json"), Self::Japanese => include_str!("../locales/ja-JP.json"),
            Self::Korean => include_str!("../locales/ko-KR.json"), Self::Polish => include_str!("../locales/pl-PL.json"), Self::PortugueseBrazil => include_str!("../locales/pt-BR.json"),
            Self::Russian => include_str!("../locales/ru-RU.json"), Self::ChineseSimplified => include_str!("../locales/zh-CN.json"), Self::ChineseTraditional => include_str!("../locales/zh-TW.json"),
        }
    }
    /// The language's table, parsed once and kept for the life of the program.
    fn table(self) -> &'static HashMap<String, String> {
        static TABLES: OnceLock<Vec<HashMap<String, String>>> = OnceLock::new();
        let tables = TABLES.get_or_init(|| Self::ALL.iter().map(|language| serde_json::from_str(language.source()).unwrap_or_default()).collect());
        &tables[Self::ALL.iter().position(|language| *language == self).unwrap_or(0)]
    }
}

/// The language the stored choice stands for: the chosen code, or the system's when there is none.
pub fn resolve(choice: Option<&str>, var: &dyn Fn(&str) -> Option<OsString>) -> Language { choice.and_then(Language::from_code).unwrap_or_else(|| Language::from_env(var)) }

thread_local! { static CURRENT: Cell<Language> = const { Cell::new(Language::English) }; }
pub fn current() -> Language { CURRENT.with(Cell::get) }
pub fn set(language: Language) { CURRENT.with(|current| current.set(language)); }
/// Use the language the state file asks for (or the system's). Frontends call this at startup; [`crate::settings`] after a change.
pub fn apply(state: &crate::State) { set(resolve(state.language.as_deref(), &|name| std::env::var_os(name))); }

/// `key` in the current language, or `english` when it has no translation.
pub fn text<'a>(key: &str, english: &'a str) -> &'a str {
    match current().table().get(key) { Some(translated) => translated.as_str(), None => english }
}
/// A tweak option value (`High`, `16x`, `None`…) in the current language.
pub fn option(value: &str) -> &str { text(&format!("opt_{}", value.to_ascii_lowercase()), value) }

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
        move |name| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.into())
    }

    #[test]
    fn every_table_parses_and_has_the_tweak_names() {
        for language in Language::ALL.into_iter().skip(1) {
            let table = language.table();
            assert!(table.len() > 100, "{language:?} has only {} keys", table.len());
            assert!(table.contains_key("tweak_godrays") && table.contains_key("opt_high"), "{language:?}");
            assert!(!table.contains_key("tweak_fpscap_desc"), "Windows-only advice is left out");
        }
    }

    #[test]
    fn codes_and_the_system_locale_pick_a_language() {
        assert_eq!(Language::from_code("de_DE.UTF-8"), Some(Language::German));
        assert_eq!(Language::from_code("pt_PT"), Some(Language::PortugueseBrazil), "the closest one by language");
        assert_eq!(Language::from_code("zh_HK"), Some(Language::ChineseTraditional));
        assert_eq!(Language::from_code("zh"), Some(Language::ChineseSimplified));
        assert_eq!(Language::from_code("sv_SE"), None);
        assert_eq!(Language::from_env(&env(&[("LANG", "fr_FR.UTF-8")])), Language::French);
        assert_eq!(Language::from_env(&env(&[("LC_ALL", "C"), ("LANG", "fr_FR.UTF-8")])), Language::English, "LC_ALL wins, and C means English");
        assert_eq!(Language::from_env(&env(&[("LC_MESSAGES", "ja_JP.UTF-8"), ("LANG", "fr_FR.UTF-8")])), Language::Japanese);
        assert_eq!(resolve(Some("ko-KR"), &env(&[("LANG", "fr_FR.UTF-8")])), Language::Korean, "a stored choice beats the system");
        assert_eq!(resolve(None, &env(&[])), Language::English);
    }

    #[test]
    fn text_falls_back_to_english_and_the_choice_is_per_thread() {
        assert_eq!(text("tweak_godrays", "Godrays"), "Godrays");
        set(Language::German);
        assert_eq!(text("tweak_godrays", "Godrays"), "Lichtstrahlen");
        assert_eq!(option("High"), "Hoch");
        assert_eq!(text("no_such_key", "As written"), "As written");
        std::thread::spawn(|| assert_eq!(current(), Language::English)).join().unwrap();
        set(Language::English);
    }
}
