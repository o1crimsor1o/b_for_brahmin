//! Merging configuration that mods ship instead of overwriting it, as the original F76Manager does.
//!
//! Two kinds are handled:
//! - **Game INI snippets.** A mod whose top level holds `Fallout76Custom.ini` or `Fallout76Prefs.ini` means "set these keys", not
//!   "put this file in Data". [`apply_game_ini`] sets them in the prefix's real INI files and records each key's previous value, so
//!   the next deploy (or an undeploy) can put it back. A key changed by hand since is left alone. The archive lists stay the
//!   manager's own.
//! - **Config files inside Data** (`.ini`, `.json`, `.jsonc`, `.txt`). When a file is already there that the manager did not put there, or
//!   several enabled mods ship the same one, the deployed file is [`merge`]d: the existing file (or the first mod's) is the base and
//!   each mod is layered on in load order. INI keys are set, JSON objects merged key by key, and text files gain the lines they lack.

use crate::{ini_docs::{IniDocs, IniTarget}, set_ini_value};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// File names at the top of a mod that are game INI snippets rather than files for Data.
pub const GAME_INIS: [&str; 2] = ["Fallout76Custom.ini", "Fallout76Prefs.ini"];
/// Keys the manager writes itself on every deploy; a snippet cannot set them.
const MANAGED_KEYS: [(&str, &str); 2] = [("Archive", "sResourceIndexFileList"), ("Archive", "sResourceArchive2List")];

/// Identify a game INI by its filename.
pub fn game_ini_target(file_name: &str) -> Option<IniTarget> {
    if file_name.eq_ignore_ascii_case(GAME_INIS[0]) { Some(IniTarget::Custom) } else if file_name.eq_ignore_ascii_case(GAME_INIS[1]) { Some(IniTarget::Prefs) } else { None }
}
fn target_name(target: IniTarget) -> &'static str { match target { IniTarget::Custom => GAME_INIS[0], IniTarget::Prefs => GAME_INIS[1] } }

/// `(section, key, value)` for every setting in an INI text, in order. Keys before the first section have an empty section.
pub fn ini_entries(text: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    let mut out = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') { continue; }
        if line.starts_with('[') && line.ends_with(']') { section = line[1..line.len() - 1].trim().to_string(); continue; }
        if let Some((key, value)) = line.split_once('=') { if !key.trim().is_empty() { out.push((section.clone(), key.trim().to_string(), value.trim().to_string())); } }
    }
    out
}

/// One key a mod's snippet set in a game INI file, and what it was before, so it can be put back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IniMerge {
    /// Name of the game INI modified by the merge.
    pub file: String,
    /// INI section containing the affected key.
    pub section: String,
    /// Key modified or introduced by the merge.
    pub key: String,
    /// Value written by the merge.
    pub value: String,
    /// Value before the merge, if the key existed.
    pub previous: Option<String>,
    /// Mod that supplied the applied value.
    pub owner: String,
}

/// A game INI snippet from an enabled mod.
pub struct Snippet {
    /// Mod that provided the snippet.
    pub owner: String,
    /// Game INI document affected by the snippet.
    pub target: IniTarget,
    /// Raw INI text supplied by the mod.
    pub text: String,
}

/// Undo `old` (newest first) and apply `snippets` in load order. Returns the new records and notes for the status line: keys that
/// were changed by hand and so left alone, and keys a snippet may not set.
pub fn apply_game_ini(docs: &mut IniDocs, old: &[IniMerge], snippets: &[Snippet]) -> (Vec<IniMerge>, Vec<String>) {
    let mut notes = Vec::new();
    for merge in old.iter().rev() {
        let Some(target) = game_ini_target(&merge.file) else { continue };
        if docs.get(target, &merge.section, &merge.key).as_deref() != Some(merge.value.as_str()) {
            notes.push(format!("{} [{}] {} was changed outside the manager, so it was left as it is", merge.file, merge.section, merge.key));
            continue;
        }
        match &merge.previous { Some(previous) => docs.set(target, &merge.section, &merge.key, previous), None => docs.remove(target, &merge.section, &merge.key) }
    }
    let mut records = Vec::new();
    for snippet in snippets {
        for (section, key, value) in ini_entries(&snippet.text) {
            if section.is_empty() { notes.push(format!("{}: {key} in {} is outside any [section] and was skipped", snippet.owner, target_name(snippet.target))); continue; }
            if MANAGED_KEYS.iter().any(|(s, k)| s.eq_ignore_ascii_case(&section) && k.eq_ignore_ascii_case(&key)) { notes.push(format!("{}: {key} is managed by the manager and was skipped", snippet.owner)); continue; }
            let previous = docs.get(snippet.target, &section, &key);
            docs.set(snippet.target, &section, &key, &value);
            records.push(IniMerge { file: target_name(snippet.target).into(), section, key, value, previous, owner: snippet.owner.clone() });
        }
    }
    (records, notes)
}

/// `(file, section, key, value)` for every setting the snippets would set, in the order [`apply_game_ini`] records them, so a
/// preview can tell whether the game INI files are in step.
pub fn wanted_settings(snippets: &[Snippet]) -> Vec<(String, String, String, String)> {
    let mut docs = IniDocs::from_text("", "");
    apply_game_ini(&mut docs, &[], snippets).0.into_iter().map(|merge| (merge.file, merge.section, merge.key, merge.value)).collect()
}

/// The config formats that are merged instead of replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Merge INI settings by section and key.
    Ini,
    /// Merge JSON objects.
    Json,
    /// Merge text by line.
    Text,
}

/// Identify the supported merge format from the path extension.
pub fn format_of(path: &Path) -> Option<Format> {
    match path.extension()?.to_string_lossy().to_ascii_lowercase().as_str() { "ini" => Some(Format::Ini), "json" | "jsonc" => Some(Format::Json), "txt" => Some(Format::Text), _ => None }
}

fn text_of(bytes: &[u8], what: &str) -> Result<String> { String::from_utf8(bytes.to_vec()).with_context(|| format!("{what} is not UTF-8 text, so it cannot be merged")) }

/// Merge `layers` (owner and contents, in load order) onto `base` (the file already in the game, if any). Line endings follow the
/// base, or the first layer when there is no base.
pub fn merge(format: Format, base: Option<&[u8]>, layers: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    anyhow::ensure!(base.is_some() || !layers.is_empty(), "nothing to merge");
    let mut texts: Vec<(String, String)> = Vec::new();
    if let Some(base) = base { texts.push(("the existing file".into(), text_of(base, "the existing file")?)); }
    for (owner, bytes) in layers { texts.push((owner.clone(), text_of(bytes, owner)?)); }
    let crlf = texts[0].1.contains("\r\n");
    let (first_owner, first) = texts.remove(0);
    let merged = match format {
        Format::Ini => {
            let mut out = crate::normalize_ini(&first);
            for (_, text) in &texts { for (section, key, value) in ini_entries(text) { out = set_key(&out, &section, &key, &value); } }
            out
        }
        Format::Json => {
            let mut out: serde_json::Value = crate::configs::parse_jsonc(&first).map_err(|issue| anyhow::anyhow!("{first_owner} is not valid JSON: {}", issue.text()))?;
            for (owner, text) in &texts { let layer: serde_json::Value = crate::configs::parse_jsonc(text).map_err(|issue| anyhow::anyhow!("{owner} is not valid JSON: {}", issue.text()))?; merge_json(&mut out, layer); }
            serde_json::to_string_pretty(&out)? + "\n"
        }
        Format::Text => {
            let mut lines: Vec<String> = first.trim_start_matches('\u{feff}').lines().map(|line| line.trim_end_matches('\r').to_string()).collect();
            for (_, text) in &texts {
                for line in text.trim_start_matches('\u{feff}').lines().map(|line| line.trim_end_matches('\r')) {
                    if !line.trim().is_empty() && !lines.iter().any(|existing| existing.trim() == line.trim()) { lines.push(line.to_string()); }
                }
            }
            if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" }
        }
    };
    Ok(if crlf { merged.replace('\n', "\r\n") } else { merged }.into_bytes())
}

/// Set a key, in a `[section]` or, for an empty section, before the first section header.
fn set_key(text: &str, section: &str, key: &str, value: &str) -> String {
    if !section.is_empty() { return set_ini_value(text, section, key, value); }
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let first_section = lines.iter().position(|line| line.trim().starts_with('[')).unwrap_or(lines.len());
    match lines[..first_section].iter().position(|line| line.split_once('=').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(key))) {
        Some(index) => lines[index] = format!("{key}={value}"),
        None => lines.insert(first_section, format!("{key}={value}")),
    }
    lines.join("\n") + "\n"
}

/// Objects are merged key by key; anything else in `layer` replaces what is in `base`.
fn merge_json(base: &mut serde_json::Value, layer: serde_json::Value) {
    match (base, layer) {
        (serde_json::Value::Object(base), serde_json::Value::Object(layer)) => {
            for (key, value) in layer { match base.get_mut(&key) { Some(existing) => merge_json(existing, value), None => { base.insert(key, value); } } }
        }
        (base, layer) => *base = layer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(owner: &str, text: &str) -> (String, Vec<u8>) { (owner.into(), text.as_bytes().to_vec()) }
    fn text(bytes: Vec<u8>) -> String { String::from_utf8(bytes).unwrap() }

    #[test]
    fn ini_files_get_each_mods_keys_on_top_of_the_existing_file_keeping_its_comments_and_line_endings() {
        let base = b"; game settings\r\n[General]\r\nbA=0\r\nkeep=yes\r\n";
        let merged = text(merge(Format::Ini, Some(base), &[layer("First", "[General]\nbA=1\n[New]\nx=1\n"), layer("Second", "[General]\nbA=2\nloose=top\n")]).unwrap());
        assert_eq!(merged, "; game settings\r\n[General]\r\nbA=2\r\nkeep=yes\r\nloose=top\r\n\r\n[New]\r\nx=1\r\n", "a new section gets a blank line before it, as everywhere else");
        let globals = text(merge(Format::Ini, None, &[layer("A", "top=1\n[S]\nk=v\n"), layer("B", "top=2\nother=3\n")]).unwrap());
        assert_eq!(globals, "top=2\nother=3\n[S]\nk=v\n", "keys before any section are kept before the first section");
    }

    #[test]
    fn json_objects_merge_key_by_key_and_other_values_are_replaced() {
        let merged = text(merge(Format::Json, Some(br#"{"ui":{"scale":1,"theme":"dark"},"list":[1,2],"v":1}"#), &[layer("Mod", r#"{"ui":{"scale":2},"list":[3],"new":true}"#)]).unwrap());
        let value: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(value, serde_json::json!({"ui": {"scale": 2, "theme": "dark"}, "list": [3], "v": 1, "new": true}));
        assert!(merge(Format::Json, None, &[layer("Good", "{}"), layer("Broken", "{nope")]).unwrap_err().to_string().contains("Broken is not valid JSON"));
    }

    #[test]
    fn commented_json_layers_merge_without_modifying_the_sources() {
        let base = br#"{"base": true, /* annotation */ "replace": false,}"#;
        let layers = [layer("Mod", "{\n// annotation\n\"replace\": true,\n}")];
        assert_eq!(format_of(Path::new("settings.jsonc")), Some(Format::Json));
        let merged = merge(Format::Json, Some(base), &layers).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&merged).unwrap(), serde_json::json!({"base": true, "replace": true}));
    }

    #[test]
    fn text_files_gain_the_lines_they_do_not_have() {
        let merged = text(merge(Format::Text, Some(b"alpha\nbeta\n"), &[layer("A", "beta\ngamma\n\n"), layer("B", "  alpha \ndelta\n")]).unwrap());
        assert_eq!(merged, "alpha\nbeta\ngamma\ndelta\n");
        assert!(merge(Format::Text, Some(&[0xff, 0xfe, 0x00]), &[layer("A", "x")]).unwrap_err().to_string().contains("not UTF-8"));
        assert_eq!(format_of(Path::new("Interface/Settings.JSON")), Some(Format::Json));
        assert_eq!(format_of(Path::new("Meshes/a.nif")), None);
    }

    #[test]
    fn game_ini_snippets_are_applied_and_undone_leaving_hand_edits_alone() {
        let mut docs = IniDocs::from_text("[Display]\nfGamma=1.0\n[Archive]\nsResourceIndexFileList=SeventySix - Textures01.ba2\n", "");
        let snippets = vec![
            Snippet { owner: "Bright".into(), target: IniTarget::Custom, text: "[Display]\nfGamma=1.4\n[Archive]\nsResourceIndexFileList=evil.ba2\n".into() },
            Snippet { owner: "Brighter".into(), target: IniTarget::Custom, text: "[Display]\nfGamma=1.6\nbNew=1\n".into() },
        ];
        let (records, notes) = apply_game_ini(&mut docs, &[], &snippets);
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fGamma").as_deref(), Some("1.6"), "the later mod wins");
        assert_eq!(docs.get(IniTarget::Custom, "Archive", "sResourceIndexFileList").as_deref(), Some("SeventySix - Textures01.ba2"));
        assert!(notes.iter().any(|note| note.contains("managed by the manager")));
        assert_eq!(records.len(), 3);
        let (none, _) = apply_game_ini(&mut docs, &records, &[]);
        assert!(none.is_empty());
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fGamma").as_deref(), Some("1.0"), "undone back to the original value");
        assert_eq!(docs.get(IniTarget::Custom, "Display", "bNew"), None, "a key the snippet added is removed again");
        let (records, _) = apply_game_ini(&mut docs, &[], &snippets[1..]);
        docs.set(IniTarget::Custom, "Display", "fGamma", "2.0");
        let (_, notes) = apply_game_ini(&mut docs, &records, &[]);
        assert_eq!(docs.get(IniTarget::Custom, "Display", "fGamma").as_deref(), Some("2.0"), "a hand edit is kept");
        assert!(notes.iter().any(|note| note.contains("fGamma was changed outside the manager")));
    }
}
