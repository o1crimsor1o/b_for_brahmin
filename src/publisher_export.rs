//! Export a saved profile for the B-for-Brahmin publisher without applying or deploying it.

use crate::{atomic_write, deploy, library, profiles, tr, ArchiveList, State};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub const FILENAME: &str = "b_for_brahmin_export.json";

#[derive(Serialize)]
struct Export<'a> {
    schema_version: u32,
    source_app: &'static str,
    source_app_version: &'static str,
    profile_name: &'a str,
    mods_root_dir: PathBuf,
    mods: Vec<ExportMod>,
}

#[derive(Serialize)]
struct ExportMod {
    id: String,
    name: String,
    enabled: bool,
    load_order: u32,
    ini_list: Option<&'static str>,
    files: Vec<ExportFile>,
}

#[derive(Serialize)]
struct ExportFile {
    relative_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<String>,
}

fn portable(path: &Path) -> Result<String> {
    crate::validate_relative(path)?;
    path.to_str()
        .map(str::to_owned)
        .context("export paths must be UTF-8")
}

pub fn export_to(state: &State, state_file: &Path, name: &str, output: &Path) -> Result<String> {
    let root = library::mods_dir(state, state_file)
        .canonicalize()
        .context("opening the mod library")?;
    let name =
        &state.profiles[profiles::position(state, name).context(tr!("no profile selected"))?].name;
    let mut configured = State {
        mods: state.mods.clone(),
        profiles: state.profiles.clone(),
        ..State::default()
    };
    crate::modorder::sort_by_load_order(&mut configured.mods);
    let result = profiles::load_profile_mods(&mut configured, name)?;
    ensure!(
        result.missing.is_empty(),
        "profile mods missing from the library: {}",
        result.missing.join(", ")
    );
    let mut ids = BTreeSet::new();
    let mut mods = Vec::new();
    for entry in configured.mods {
        let id = entry
            .name
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("-");
        ensure!(
            !id.is_empty() && ids.insert(id.clone()),
            "duplicate export ID for {:?}",
            entry.name
        );
        let files = deploy::profile_export_files(&entry, &state.attached_files)?
            .into_iter()
            .map(|(source, destination)| {
                let source = source.canonicalize()?;
                let relative_path = portable(source.strip_prefix(&root).with_context(|| {
                    format!(
                        "{} is outside the publisher's mod library",
                        source.display()
                    )
                })?)?;
                let destination = portable(&destination)?;
                Ok(ExportFile {
                    destination: (destination != relative_path).then_some(destination),
                    relative_path,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let ini_list = entry.source.is_file().then_some(match entry.archive_list {
            ArchiveList::Index => "sResourceIndexFileList",
            ArchiveList::Archive2 => "sResourceArchive2List",
        });
        mods.push(ExportMod {
            id,
            name: entry.name,
            enabled: entry.enabled,
            load_order: u32::try_from(entry.load_order)?,
            ini_list,
            files,
        });
    }
    let export = Export {
        schema_version: 1,
        source_app: "b-for-brahmin",
        source_app_version: crate::about::VERSION,
        profile_name: name,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ModEntry, Profile};

    #[test]
    fn exports_saved_order_without_changing_current_state() -> Result<()> {
        let temp = TempDir::new("publisher-profile-export");
        let first = temp.write("First.ba2", b"first");
        temp.write("Second/Data/MCM/options.ini", b"settings");
        let mut state = State {
            library_dir: Some(temp.path().to_path_buf()),
            ..State::default()
        };
        state.mods = vec![
            ModEntry {
                name: "First".into(),
                source: first,
                enabled: false,
                load_order: 1,
                group: None,
                deploy_name: None,
                archive_list: ArchiveList::Index,
            },
            ModEntry {
                name: "Second".into(),
                source: temp.path().join("Second"),
                enabled: true,
                load_order: 2,
                group: None,
                deploy_name: None,
                archive_list: ArchiveList::Index,
            },
        ];
        state.profiles.push(Profile {
            name: "Rotation".into(),
            enabled: vec!["First".into()],
            groups: Vec::new(),
            order: vec!["Second".into(), "First".into()],
            settings: None,
            branch: None,
        });
        let output = temp.path().join(FILENAME);
        export_to(&state, &temp.path().join("state.json"), "Rotation", &output)?;
        let payload: serde_json::Value = serde_json::from_slice(&std::fs::read(output)?)?;
        assert_eq!(payload["mods"][0]["name"], "Second");
        assert_eq!(payload["mods"][0]["enabled"], false);
        assert_eq!(
            payload["mods"][0]["files"][0]["destination"],
            "MCM/options.ini"
        );
        assert_eq!(payload["mods"][1]["load_order"], 2);
        assert_eq!(payload["mods"][1]["enabled"], true);
        assert_eq!(state.mods[0].name, "First");
        assert!(!state.mods[0].enabled);
        Ok(())
    }
}
