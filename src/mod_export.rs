//! JSON snapshots for the B-for-Brahmin downloader's publisher.

use crate::{State, archive_list_key, atomic_write, is_ba2_file, library, profiles, tr};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub const FILE_NAME: &str = "b_for_brahmin_export.json";

#[derive(Serialize)]
struct Export<'a> {
    schema_version: u32,
    source_app: &'static str,
    source_app_version: &'static str,
    profile_name: Option<&'a str>,
    mods_root_dir: PathBuf,
    mods: Vec<ExportMod<'a>>,
}

#[derive(Serialize)]
struct ExportMod<'a> {
    id: String,
    name: &'a str,
    enabled: bool,
    load_order: Option<u32>,
    ini_list: Option<&'static str>,
    files: Vec<ExportFile>,
}

#[derive(Serialize)]
struct ExportFile {
    relative_path: String,
    kind: &'static str,
    size_bytes: u64,
}

/// Export enabled mods from the current list or from a saved profile.
pub fn write(
    state: &State,
    state_file: &Path,
    profile_name: Option<&str>,
    output: &Path,
) -> Result<String> {
    let profile = profile_name
        .map(|name| {
            profiles::position(state, name)
                .map(|index| &state.profiles[index])
                .context(tr!("no profile selected"))
        })
        .transpose()?;
    let library = library::mods_dir(state, state_file);
    let root = library
        .canonicalize()
        .with_context(|| format!("opening mod library {}", library.display()))?;
    let mut entries: Vec<_> = state.mods.iter().collect();
    if let Some(profile) = profile {
        entries.sort_by_key(|entry| {
            profile
                .order
                .iter()
                .position(|name| name == &entry.name)
                .unwrap_or(usize::MAX)
        });
    } else {
        entries.sort_by_key(|entry| entry.load_order);
    }
    let mut mods = Vec::new();
    let mut destinations = BTreeMap::new();
    for (index, entry) in entries.into_iter().enumerate() {
        if !profile.map_or(entry.enabled, |profile| profiles::includes(profile, entry)) {
            continue;
        }
        let mut files = BTreeMap::new();
        for source in library::mod_sources(state, entry) {
            let source = source
                .canonicalize()
                .with_context(|| format!("opening {}", source.display()))?;
            ensure!(
                source.starts_with(&root),
                "{} is outside the mod library {}",
                source.display(),
                root.display()
            );
            library::visit_files(&source, |path, size_bytes| {
                let relative_path = export_path(path.strip_prefix(&root)?)?;
                let extension = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .unwrap_or_default();
                let kind = if extension.eq_ignore_ascii_case("ba2") {
                    "archive"
                } else if ["ini", "json"]
                    .iter()
                    .any(|ext| extension.eq_ignore_ascii_case(ext))
                {
                    "config"
                } else {
                    "other"
                };
                files.insert(
                    relative_path.clone(),
                    ExportFile {
                        relative_path,
                        kind,
                        size_bytes,
                    },
                );
                Ok(())
            })?;
        }
        for file in files.values() {
            if let Some(previous) =
                destinations.insert(file.relative_path.to_lowercase(), entry.name.as_str())
            {
                anyhow::bail!(
                    "{} is used by both '{}' and '{}'",
                    file.relative_path,
                    previous,
                    entry.name
                );
            }
        }
        let order = if profile.is_some() {
            index + 1
        } else {
            entry.load_order
        };
        // Names uniquely identify entries in the library. Hashing the name keeps IDs portable
        // across library moves, including names with punctuation or non-ASCII characters.
        mods.push(ExportMod {
            id: format!("mod-{:x}", Sha256::digest(entry.name.as_bytes())),
            name: &entry.name,
            enabled: true,
            load_order: (order != 0).then(|| u32::try_from(order)).transpose()?,
            ini_list: is_ba2_file(&entry.source).then(|| archive_list_key(entry.archive_list)),
            files: files.into_values().collect(),
        });
    }
    let export = Export {
        schema_version: 1,
        source_app: "b-for-brahmin",
        source_app_version: env!("CARGO_PKG_VERSION"),
        profile_name: profile.map(|profile| profile.name.as_str()),
        mods_root_dir: root,
        mods,
    };
    atomic_write(output, &serde_json::to_vec_pretty(&export)?)?;
    Ok(tr!(
        "Exported {mods} mod(s) to {path}",
        mods = export.mods.len(),
        path = output.display()
    ))
}

fn export_path(path: &Path) -> Result<String> {
    crate::validate_relative(path)?;
    let mut parts = Vec::new();
    for part in path.iter() {
        let part = part
            .to_str()
            .with_context(|| format!("{} is not valid UTF-8", path.display()))?;
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                });
        ensure!(
            !device
                && !part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                && !part.ends_with([' ', '.'])
                && !part.chars().any(char::is_control),
            "{} cannot be exported as a Windows-compatible path",
            path.display()
        );
        parts.push(part);
    }
    ensure!(
        !parts[0].eq_ignore_ascii_case(".staging"),
        "{} is inside the staging directory",
        path.display()
    );
    Ok(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArchiveList, ModEntry, Profile, attached::Attached, test_util::TempDir};
    use serde_json::Value;

    #[test]
    fn exports_live_selection_and_saved_profile_with_fresh_file_lengths() {
        let dir = TempDir::new("downloader-export");
        let root = dir.path().join("mods");
        let config = dir.write("mods/MOD_CONFIGS/settings.json", b"{}");
        dir.write("mods/Loose/Data/asset.bin", b"loose");
        let mut state = State {
            library_dir: Some(root.clone()),
            mods: vec![
                ModEntry {
                    name: "Archive".into(),
                    source: dir.write("mods/main.ba2", b"1234"),
                    enabled: true,
                    load_order: 1,
                    group: None,
                    deploy_name: None,
                    archive_list: ArchiveList::Archive2,
                },
                ModEntry {
                    name: "Loose".into(),
                    source: root.join("Loose"),
                    enabled: false,
                    load_order: 2,
                    group: Some("Extras".into()),
                    deploy_name: None,
                    archive_list: ArchiveList::Index,
                },
            ],
            profiles: vec![Profile {
                name: "Rotation".into(),
                enabled: vec!["Archive".into()],
                groups: vec!["Extras".into()],
                order: vec!["Loose".into(), "Archive".into()],
                settings: None,
                branch: None,
            }],
            ..State::default()
        };
        state.attached_files.insert(
            "Archive".into(),
            vec![Attached {
                source: config.clone(),
                path: "settings.json".into(),
            }],
        );
        let output = dir.path().join(FILE_NAME);
        let state_file = dir.path().join("state.json");
        let read_export =
            || serde_json::from_slice::<Value>(&std::fs::read(&output).unwrap()).unwrap();

        assert_eq!(
            library::SizeCache::default().mod_size(&state, &state.mods[0]),
            Some(6)
        );
        write(&state, &state_file, None, &output).unwrap();
        let live = read_export();
        assert_eq!(live["schema_version"], 1);
        assert_eq!(
            live["mods_root_dir"],
            serde_json::to_value(root.canonicalize().unwrap()).unwrap()
        );
        assert_eq!(live["mods"].as_array().unwrap().len(), 1);
        assert_eq!(live["mods"][0]["ini_list"], "sResourceArchive2List");
        assert_eq!(
            live["mods"][0]["files"][0],
            serde_json::json!({
                "relative_path": "MOD_CONFIGS/settings.json", "kind": "config", "size_bytes": 2
            })
        );
        assert_eq!(
            live["mods"][0]["files"][1],
            serde_json::json!({
                "relative_path": "main.ba2", "kind": "archive", "size_bytes": 4
            })
        );

        std::fs::write(config, b"{  }").unwrap();
        write(&state, &state_file, Some("Rotation"), &output).unwrap();
        let saved = read_export();
        assert_eq!(saved["profile_name"], "Rotation");
        assert_eq!(saved["mods"][0]["name"], "Loose");
        assert_eq!(saved["mods"][0]["enabled"], true);
        assert_eq!(
            saved["mods"][0]["files"][0]["relative_path"],
            "Loose/Data/asset.bin"
        );
        assert_eq!(saved["mods"][1]["id"], live["mods"][0]["id"]);
        assert_eq!(saved["mods"][1]["load_order"], 2);
        assert_eq!(saved["mods"][1]["files"][0]["size_bytes"], 4);
        assert!(!state.mods[1].enabled);
    }
}
