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
    fn exports_shared_dependency_once_and_keeps_it_for_standard_consumers() -> Result<()> {
        use crate::pack_dependencies::{Bundle, BundleFile};
        let temp = TempDir::new("pack-shared-bundle");
        let mut state = State::default();
        for (load_order, name) in ["Standard", "Optional"].into_iter().enumerate() {
            state.mods.push(ModEntry {
                name: name.into(),
                source: temp.write(&format!("{name}.ba2"), b"fixture"),
                enabled: true,
                load_order,
                group: None,
                deploy_name: None,
                archive_list: ArchiveList::Index,
            });
        }
        state.nsfw_mods.insert("Optional".into());
        state.pack_dependencies.push(Bundle {
            name: "Shared runtime".into(),
            files: vec![BundleFile {
                source: temp.write("dxgi.dll", b"fixture"),
                destination: "dxgi.dll".into(),
            }],
            consumers: BTreeSet::from(["Standard".into(), "Optional".into()]),
            xscal: None,
        });
        let output = temp.path().join("pack.json");
        export_pack_draft(&state, &output)?;
        let draft: serde_json::Value = serde_json::from_slice(&std::fs::read(output)?)?;
        let files = draft["files"].as_array().context("file array expected")?;
        assert_eq!(files.iter().filter(|file| file["destination"] == "dxgi.dll").count(), 1);
        assert_eq!(
            draft["mod_files"]["Standard"],
            serde_json::json!(["Data/Standard.ba2", "dxgi.dll"])
        );
        assert_eq!(
            draft["mod_files"]["Optional"],
            serde_json::json!(["Data/Optional.ba2", "dxgi.dll"])
        );
        assert_eq!(draft["nsfw_mods"]["Optional"], serde_json::json!(["Data/Optional.ba2"]));
        Ok(())
    }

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

/// Write the active setup as input for the curated pack publisher.
pub fn export_pack_draft(state: &State, output: &Path) -> Result<()> {
    #[derive(Serialize)]
    struct PackSource {
        source: PathBuf,
        root: &'static str,
        destination: String,
    }

    let real_names = |list| -> Result<Vec<String>> {
        crate::active_ba2s(&state.mods, list)
            .iter()
            .map(|entry| {
                entry.source.file_name().and_then(|name| name.to_str())
                    .map(str::to_owned).context("archive filename must be UTF-8")
            })
            .collect()
    };
    let mut files = std::collections::BTreeMap::<String, PackSource>::new();
    let mut standard = BTreeSet::new();
    let mut mod_files = std::collections::BTreeMap::<String, BTreeSet<String>>::new();
    let mut nsfw_mods = std::collections::BTreeMap::<String, Vec<String>>::new();
    let active_bundles: Vec<_> = state.pack_dependencies.iter()
        .filter(|bundle| state.mods.iter().any(|entry| entry.enabled && bundle.consumers.contains(&entry.name)))
        .cloned().collect();
    crate::pack_dependencies::validate(&active_bundles)?;
    for entry in state.mods.iter().filter(|entry| entry.enabled) {
        let managed = deploy::pack_export_files(entry, &state.attached_files)?
            .into_iter().map(|(source, destination)| {
                let destination = match destination.strip_prefix(deploy::GAME_ROOT) {
                    Ok(path) => portable(path)?,
                    Err(_) => format!("Data/{}", portable(&destination)?),
                };
                Ok((source, destination))
            }).collect::<Result<Vec<_>>>()?;
        let dependencies = active_bundles.iter().filter(|bundle| bundle.consumers.contains(&entry.name))
            .flat_map(|bundle| &bundle.files)
            .map(|file| (file.source.clone(), file.destination.clone()));
        for (source, destination) in managed.into_iter().chain(dependencies) {
            let key = destination.to_uppercase();
            let source = source.canonicalize()?;
            mod_files.entry(entry.name.clone()).or_default().insert(key.clone());
            if state.nsfw_mods.contains(&entry.name) {
                nsfw_mods.entry(entry.name.clone()).or_default().push(destination.clone());
            } else {
                standard.insert(key.clone());
            }
            if let Some(existing) = files.get(&key) {
                ensure!(existing.source == source, "multiple pack files target {destination}");
            } else {
                files.insert(key, PackSource { source, root: "game", destination });
            }
        }
    }
    ensure!(!files.is_empty(), "enable at least one mod before making a pack");
    nsfw_mods.retain(|_, paths| {
        paths.retain(|path| !standard.contains(&path.to_uppercase()));
        !paths.is_empty()
    });
    let mod_files = mod_files.into_iter().map(|(mod_name, paths)| {
        let destinations = paths.into_iter()
            .map(|path| files[&path].destination.clone())
            .collect::<Vec<_>>();
        (mod_name, destinations)
    }).collect::<std::collections::BTreeMap<_, _>>();
    let files: Vec<_> = files.into_values().collect();
    let version = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let xscal: Vec<_> = active_bundles.iter().filter_map(|bundle| {
        let compatibility = bundle.xscal.as_ref()?;
        Some(serde_json::json!({
            "name": bundle.name,
            "consumers": bundle.consumers.iter().filter(|name|
                state.mods.iter().any(|entry| entry.enabled && &entry.name == *name)
            ).collect::<Vec<_>>(),
            "tested_versions": compatibility.tested_versions,
            "files": bundle.files.iter().map(|file| &file.destination).collect::<Vec<_>>(),
            "builds": compatibility.builds,
        }))
    }).collect();
    let draft = serde_json::json!({
        "pack_id": "fallout76",
        "version": version.to_string(),
        "files": files,
        "nsfw_mods": nsfw_mods,
        "mod_files": mod_files,
        "xscal": xscal,
        "archives": {
            "archive2": real_names(ArchiveList::Archive2)?,
            "index": real_names(ArchiveList::Index)?,
        },
    });
    atomic_write(output, &serde_json::to_vec_pretty(&draft)?)?;
    Ok(())
}
