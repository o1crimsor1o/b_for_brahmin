//! Languages. The original F76Manager ships 11 translations besides English; `locales/*.json` holds the part of them this port
//! uses (tweak names, descriptions and warnings, option values, categories, presets, page titles, Pip-Boy screens and a few
//! buttons), copied by `tools/import-locales.py`. Anything without a translation is shown in English.
//!
//! The language is chosen in Settings and kept in [`State::language`](crate::State) as a code such as `de-DE`; unset means the
//! system's (`LC_ALL`, `LC_MESSAGES`, then `LANG`). The current language is per thread: each frontend draws on one thread, and
//! tests running side by side do not see each other's choice.

use std::{cell::Cell, collections::HashMap, ffi::OsString, sync::OnceLock};

/// Available interface languages, including the English source text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Language {
    /// English source strings.
    #[default] English,
    /// German.
    German,
    /// Spanish.
    Spanish,
    /// French.
    French,
    /// Italian.
    Italian,
    /// Japanese.
    Japanese,
    /// Korean.
    Korean,
    /// Polish.
    Polish,
    /// Brazilian Portuguese.
    PortugueseBrazil,
    /// Russian.
    Russian,
    /// Simplified Chinese.
    ChineseSimplified,
    /// Traditional Chinese.
    ChineseTraditional,
}

impl Language {
    /// Languages in the order used by the interface.
    pub const ALL: [Language; 12] = [Language::English, Language::German, Language::Spanish, Language::French, Language::Italian, Language::Japanese, Language::Korean,
        Language::Polish, Language::PortugueseBrazil, Language::Russian, Language::ChineseSimplified, Language::ChineseTraditional];
    /// Return the persisted locale code.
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
/// Return the current thread's interface language.
pub fn current() -> Language { CURRENT.with(Cell::get) }
/// Set the language for lookups on the current thread.
pub fn set(language: Language) { CURRENT.with(|current| current.set(language)); }
/// Use the language the state file asks for (or the system's). Frontends call this at startup; [`crate::settings`] after a change.
pub fn apply(state: &crate::State) { set(resolve(state.language.as_deref(), &|name| std::env::var_os(name))); }

/// `key` in the current language, or `english` when it has no translation.
pub fn text<'a>(key: &str, english: &'a str) -> &'a str {
    match current().table().get(key) { Some(translated) => translated.as_str(), None => english }
}
/// A tweak option value (`High`, `16x`, `None`…) in the current language.
pub fn option(value: &str) -> &str { text(&format!("opt_{}", value.to_ascii_lowercase()), value) }

// ---- the port's own interface text
//
// Text written for this port (not in the original) is translated through [`tr!`](crate::tr): the English text is the key in
// `locales/ui/<code>.json`, and `{name}` placeholders are filled in after the lookup, so a translation can move them around.

impl Language {
    fn ui_source(self) -> &'static str {
        match self {
            Self::English => "{}", Self::German => include_str!("../locales/ui/de-DE.json"), Self::Spanish => include_str!("../locales/ui/es-ES.json"),
            Self::French => include_str!("../locales/ui/fr-FR.json"), Self::Italian => include_str!("../locales/ui/it-IT.json"), Self::Japanese => include_str!("../locales/ui/ja-JP.json"),
            Self::Korean => include_str!("../locales/ui/ko-KR.json"), Self::Polish => include_str!("../locales/ui/pl-PL.json"), Self::PortugueseBrazil => include_str!("../locales/ui/pt-BR.json"),
            Self::Russian => include_str!("../locales/ui/ru-RU.json"), Self::ChineseSimplified => include_str!("../locales/ui/zh-CN.json"), Self::ChineseTraditional => include_str!("../locales/ui/zh-TW.json"),
        }
    }
    fn ui_table(self) -> &'static HashMap<String, String> {
        static TABLES: OnceLock<Vec<HashMap<String, String>>> = OnceLock::new();
        let tables = TABLES.get_or_init(|| Self::ALL.iter().map(|language| serde_json::from_str(language.ui_source()).unwrap_or_default()).collect());
        &tables[Self::ALL.iter().position(|language| *language == self).unwrap_or(0)]
    }
}

/// `english` in the current language (the port's own text; see [`tr!`](crate::tr)).
pub fn ui(english: &'static str) -> &'static str { current().ui_table().get(english).map_or(english, String::as_str) }
/// Put `values` into the `{name}` placeholders of `template`. `{{` and `}}` stand for literal braces.
pub fn fill(template: &str, values: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail.starts_with("{{") || tail.starts_with("}}") { out.push_str(&tail[..1]); rest = &tail[2..]; continue; }
        match (tail.starts_with('{'), tail.find('}')) {
            (true, Some(end)) => { let name = &tail[1..end]; match values.iter().find(|(key, _)| *key == name) { Some((_, value)) => out.push_str(value), None => out.push_str(&tail[..=end]) }; rest = &tail[end + 1..]; }
            _ => { out.push_str(&tail[..1]); rest = &tail[1..]; }
        }
    }
    out.push_str(rest);
    out
}
/// The placeholder names in a template, sorted, for checking that a translation keeps them all.
pub fn placeholders(template: &str) -> Vec<String> {
    let cleaned = template.replace("{{", "").replace("}}", "");
    let mut names: Vec<String> = cleaned.split('{').skip(1).filter_map(|part| part.split_once('}').map(|(name, _)| name.to_string())).collect();
    names.sort(); names.dedup();
    names
}
/// Every language's catalog of the port's own text, for the test that keeps them complete.
pub fn ui_catalogs() -> Vec<(Language, &'static HashMap<String, String>)> { Language::ALL.into_iter().skip(1).map(|language| (language, language.ui_table())).collect() }

/// Translate the port's own interface text. `tr!("Rescan library")` gives a `&'static str`; with values,
/// `tr!("Saved {name} in {folder}", name, folder = path.display())` gives a `String` with the placeholders filled in.
#[macro_export]
macro_rules! tr {
    ($text:literal) => { $crate::i18n::ui($text) };
    ($text:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => { $crate::i18n::fill($crate::i18n::ui($text), &[$((stringify!($name), $crate::tr_value!($name $(, $value)?))),+]) };
}
#[doc(hidden)]
#[macro_export]
macro_rules! tr_value { ($name:ident) => { $name.to_string() }; ($name:ident, $value:expr) => { $value.to_string() }; }

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
        move |name| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.into())
    }

    #[test]
    fn templates_fill_named_placeholders_and_keep_braces() {
        assert_eq!(fill("Saved {name} in {mod}", &[("name", "a.ini".into()), ("mod", "Pack".into())]), "Saved a.ini in Pack");
        assert_eq!(fill("{{literal}} {missing} {n}", &[("n", "1".into())]), "{literal} {missing} 1");
        assert_eq!(placeholders("{b} and {a} and {b} {{x}}"), vec!["a".to_string(), "b".to_string()]);
        let (name, count) = ("x", 3);
        assert_eq!(crate::tr!("{name} has {count} files, {total} in all", name, count, total = count * 2), "x has 3 files, 6 in all");
        assert_eq!(crate::tr!("Plain text"), "Plain text");
    }

    #[test]
    fn every_tr_text_in_the_source_is_translated_in_every_language_with_the_same_placeholders() {
        let mut texts = std::collections::BTreeSet::new();
        // every `tr!("...")` in the sources, except this file's own examples
        for file in walkdir::WalkDir::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).into_iter().flatten().filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rs") && !entry.path().ends_with("i18n.rs")) {
            let source = std::fs::read_to_string(file.path()).unwrap();
            let mut rest = source.as_str();
            while let Some(at) = rest.find("tr!(\"") {
                let tail = &rest[at + 5..];
                // `include_str!(` and the like end in `tr!(` too
                if rest[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') { rest = tail; continue; }
                let bytes = tail.as_bytes();
                let mut end = 0;
                while end < bytes.len() && !(bytes[end] == b'"' && (end == 0 || bytes[end - 1] != b'\\')) { end += 1; }
                // undo the source escapes: \\ \" \n \t
                let (mut text, mut chars) = (String::new(), tail[..end].chars());
                while let Some(c) = chars.next() { text.push(if c == '\\' { match chars.next() { Some('n') => '\n', Some('t') => '\t', Some(other) => other, None => '\\' } } else { c }); }
                texts.insert(text);
                rest = &tail[end.min(tail.len())..];
            }
        }
        for (language, catalog) in ui_catalogs() {
            let missing: Vec<&String> = texts.iter().filter(|text| !catalog.contains_key(*text)).collect();
            assert!(missing.is_empty(), "{language:?} lacks {} texts, first {:?}", missing.len(), missing.iter().take(5).collect::<Vec<_>>());
            for (english, translated) in catalog.iter() {
                assert!(texts.contains(english), "{language:?} translates {english:?}, which the source no longer has");
                assert_eq!(placeholders(english), placeholders(translated), "{language:?}: {english:?} -> {translated:?}");
            }
        }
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
