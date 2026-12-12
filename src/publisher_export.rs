//! Export a saved profile for the B-for-Brahmin publisher without applying or deploying it.

use crate::{atomic_write, deploy, library, profiles, tr, ArchiveList, State};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// Default filename for the saved-profile handoff.
pub const FILENAME: &str = "b_for_brahmin_export.json";
/// Default filename for the publisher pack draft.
pub const PACK_DRAFT_FILENAME: &str = "mod-pack-draft.json";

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
    /// Whether the mod is marked NSFW here. The publisher cannot tell a missing value from "safe".
    nsfw: bool,
    files: Vec<ExportFile>,
}

#[derive(Serialize)]
struct ExportFile {
    relative_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<String>,
    /// `archive`, `config` or `other`. Updates keep a player's edited copy of a `config` file.
    kind: &'static str,
}

/// Classify an exported file for the publisher's update policy.
fn file_kind(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default().to_ascii_lowercase();
    match extension.as_str() {
        "ba2" => "archive",
        "ini" | "json" | "jsonc" | "xml" | "cfg" | "toml" | "yaml" | "yml" => "config",
        _ => "other",
    }
}

/// Refuse a path that Windows cannot store. Packs and catalogs built on Linux are installed there, and the
/// publisher rejects the whole export for one such name. Keep these rules in step with `is_relative_path` in the
/// downloader's `brahmin-core/src/manifest.rs`.
fn ensure_windows_path(path: &str) -> Result<()> {
    for name in path.split('/') {
        let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_uppercase();
        let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|port| {
                matches!(port, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            });
        ensure!(
            !device
                && !name.is_empty()
                && !name.ends_with([' ', '.'])
                && !name.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                && !name.chars().any(char::is_control),
            "{path:?} cannot be used on Windows. Rename {name:?} in the mod library, then export again."
        );
    }
    Ok(())
}

fn portable(path: &Path) -> Result<String> {
    crate::validate_relative(path)?;
    let path = path.to_str().context("export paths must be UTF-8")?;
    ensure_windows_path(path)?;
    Ok(path.to_owned())
}

fn profile_mods(state: &State, name: &str) -> Result<Vec<crate::ModEntry>> {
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
    Ok(configured.mods)
}

/// Write the named profile's export and return a display message.
pub fn export_to(state: &State, state_file: &Path, name: &str, output: &Path) -> Result<String> {
    let root = library::mods_dir(state, state_file)
        .canonicalize()
        .context("opening the mod library")?;
    let name =
        &state.profiles[profiles::position(state, name).context(tr!("no profile selected"))?].name;
    let configured = profile_mods(state, name)?;
    let mut ids = BTreeSet::new();
    let mut mods = Vec::new();
    for entry in configured {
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
                    kind: file_kind(&source),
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
            nsfw: state.nsfw_mods.contains(&entry.name),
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

/// Serializable publisher draft prepared from the current setup or a saved profile.
#[derive(Serialize)]
pub struct PackDraft {
    pack_id: &'static str,
    version: String,
    /// Local sources and their destinations in the draft.
    pub files: Vec<PackSource>,
    /// Dependency bundle names paired with their packaged paths.
    #[serde(skip)]
    pub bundles: Vec<(String, Vec<String>)>,
    nsfw_mods: OrderedModFiles,
    mod_files: OrderedModFiles,
    archives: PackArchives,
}

#[derive(Serialize)]
struct PackArchives {
    archive2: Vec<String>,
    index: Vec<String>,
}

/// A source file and its destination in the publisher's pack.
#[derive(Serialize)]
pub struct PackSource {
    /// Path to the local file read by the publisher.
    pub source: PathBuf,
    /// Publisher root identifier for the destination.
    pub root: &'static str,
    /// Path of the file in the exported pack.
    pub destination: String,
}

#[derive(Default)]
struct OrderedModFiles(Vec<(String, Vec<String>)>);

impl Serialize for OrderedModFiles {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(name, paths)| (name, paths)))
    }
}

fn add_pack_source(files: &mut BTreeMap<String, PackSource>, source: &Path, destination: String) -> Result<String> {
    use std::collections::btree_map::Entry;

    ensure_windows_path(&destination)?;
    let key = destination.to_uppercase();
    let source = source.canonicalize()?;
    match files.entry(key.clone()) {
        Entry::Occupied(existing) => {
            ensure!(existing.get().source == source, "multiple pack files target {destination}");
        }
        Entry::Vacant(slot) => {
            slot.insert(PackSource { source, root: "game", destination });
        }
    }
    Ok(key)
}

impl PackDraft {
    /// Return the ordered list of mods and their packaged file paths.
    pub fn mods(&self) -> &[(String, Vec<String>)] {
        &self.mod_files.0
    }

    /// Whether the named mod was marked for optional inclusion.
    pub fn is_optional(&self, name: &str) -> bool {
        self.nsfw_mods.0.iter().any(|(optional, _)| optional == name)
    }

    /// Serialize the draft to the requested path.
    pub fn save(&self, output: &Path) -> Result<()> {
        atomic_write(output, &serde_json::to_vec_pretty(self)?)
    }
}

/// Write the active setup as input for the curated pack publisher.
pub fn export_pack_draft(state: &State, output: &Path) -> Result<()> {
    prepare_pack_draft(state, None)?.save(output)
}

/// Prepare the named profile's publisher draft and write it to disk.
pub fn export_profile_pack_draft(state: &State, profile: &str, output: &Path) -> Result<()> {
    prepare_pack_draft(state, Some(profile))?.save(output)
}

/// Prepare an in-memory draft, validating the selected sources and destinations.
pub fn prepare_pack_draft(state: &State, profile: Option<&str>) -> Result<PackDraft> {
    let configured;
    let mods = if let Some(profile) = profile {
        configured = profile_mods(state, profile)?;
        &configured
    } else {
        &state.mods
    };
    let real_names = |list| -> Result<Vec<String>> {
        crate::active_ba2s(mods, list)
            .iter()
            .map(|entry| {
                entry.source.file_name().and_then(|name| name.to_str())
                    .map(str::to_owned).context("archive filename must be UTF-8")
            })
            .collect()
    };
    let mut enabled: Vec<_> = mods.iter().filter(|entry| entry.enabled).collect();
    enabled.sort_by_key(|entry| entry.load_order);
    let active_bundles: Vec<_> = state.pack_dependencies.iter()
        .filter(|bundle| bundle.always_include || enabled.iter().any(|entry| bundle.consumers.contains(&entry.name)))
        .cloned().collect();
    crate::pack_dependencies::validate(&active_bundles)?;

    let mut files = BTreeMap::new();
    let mut standard = BTreeSet::new();
    for file in active_bundles.iter().filter(|bundle| bundle.always_include).flat_map(|bundle| &bundle.files) {
        standard.insert(add_pack_source(&mut files, &file.source, file.destination.clone())?);
    }

    let mut mod_files = OrderedModFiles::default();
    let mut nsfw_mods = OrderedModFiles::default();
    for entry in enabled {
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
        let paths = managed.into_iter().chain(dependencies)
            .map(|(source, destination)| add_pack_source(&mut files, &source, destination))
            .collect::<Result<BTreeSet<_>>>()?;
        if paths.is_empty() {
            continue;
        }
        if state.nsfw_mods.contains(&entry.name) {
            nsfw_mods.0.push((entry.name.clone(), paths.iter().cloned().collect()));
        } else {
            standard.extend(paths.iter().cloned());
        }
        mod_files.0.push((entry.name.clone(), paths.into_iter().collect()));
    }
    ensure!(!files.is_empty(), "enable a mod or add files to an always-included bundle before making a pack");
    nsfw_mods.0.retain_mut(|(_, paths)| {
        paths.retain(|key| !standard.contains(key));
        !paths.is_empty()
    });
    for (_, paths) in mod_files.0.iter_mut().chain(&mut nsfw_mods.0) {
        for path in paths {
            *path = files[path].destination.clone();
        }
    }
    let version = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let bundles = active_bundles.into_iter().map(|bundle| {
        let destinations = bundle.files.iter()
            .map(|file| files[&file.destination.to_uppercase()].destination.clone())
            .collect::<BTreeSet<_>>().into_iter().collect();
        (bundle.name, destinations)
    }).collect();
    Ok(PackDraft {
        pack_id: "fallout76",
        version: version.to_string(),
        files: files.into_values().collect(),
        bundles,
        nsfw_mods,
        mod_files,
        archives: PackArchives {
            archive2: real_names(ArchiveList::Archive2)?,
            index: real_names(ArchiveList::Index)?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ModEntry, Profile};

    /// The publisher refuses these names, so the export has to fail first and say which file it is.
    #[test]
    fn refuses_names_that_windows_cannot_store() {
        for path in ["cfg/what?.json", "nul.ini", "COM1", "cfg/name.", "a/ /b"] {
            assert!(ensure_windows_path(path).is_err(), "{path}");
        }
        for path in ["cfg/a.json", "Data/Better Inventory.ba2", "console.txt", "COM10.ini"] {
            ensure_windows_path(path).unwrap();
        }
    }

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
            always_include: false,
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
    fn pack_draft_orders_mod_names_by_load_order() -> Result<()> {
        let temp = TempDir::new("pack-mod-order");
        let mut state = State::default();
        for (name, load_order, archive_list, enabled) in [
            ("Alpha", 3, ArchiveList::Index, true),
            ("Disabled", 0, ArchiveList::Index, false),
            ("Zulu", 1, ArchiveList::Index, true),
            ("Middle", 2, ArchiveList::Archive2, true),
        ] {
            state.mods.push(ModEntry {
                name: name.into(),
                source: temp.write(&format!("{name}.ba2"), b"fixture"),
                enabled,
                load_order,
                group: None,
                deploy_name: None,
                archive_list,
            });
        }
        let output = temp.path().join("pack.json");
        export_pack_draft(&state, &output)?;
        let raw = std::fs::read_to_string(output)?;
        assert!(raw.contains(concat!(
            "\"mod_files\": {\n",
            "    \"Zulu\": [\n      \"Data/Zulu.ba2\"\n    ],\n",
            "    \"Middle\": [\n      \"Data/Middle.ba2\"\n    ],\n",
            "    \"Alpha\": [\n      \"Data/Alpha.ba2\"\n    ]\n",
            "  }",
        )));
        let draft: serde_json::Value = serde_json::from_str(&raw)?;
        assert_eq!(draft["archives"]["index"], serde_json::json!(["Zulu.ba2", "Alpha.ba2"]));
        assert_eq!(draft["archives"]["archive2"], serde_json::json!(["Middle.ba2"]));
        Ok(())
    }

    #[test]
    fn exports_always_included_files_without_enabled_mods() -> Result<()> {
        use crate::pack_dependencies::{Bundle, BundleFile};

        let temp = TempDir::new("pack-extra-files");
        let mut state = State::default();
        for (name, destination, always_include) in [
            ("xScal", "xscal.ini", true),
            ("Unlinked", "Data/unused.txt", false),
        ] {
            state.pack_dependencies.push(Bundle {
                name: name.into(),
                files: vec![BundleFile {
                    source: temp.write(name, b"fixture"),
                    destination: destination.into(),
                }],
                always_include,
                ..Bundle::default()
            });
        }
        let output = temp.path().join("pack.json");
        export_pack_draft(&state, &output)?;
        let draft: serde_json::Value = serde_json::from_slice(&std::fs::read(output)?)?;
        let files = draft["files"].as_array().context("file array expected")?;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["destination"], "xscal.ini");
        assert_eq!(files[0]["root"], "game");
        assert_eq!(draft["mod_files"], serde_json::json!({}));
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
        state.nsfw_mods.insert("Second".into());
        let output = temp.path().join(FILENAME);
        export_to(&state, &temp.path().join("state.json"), "Rotation", &output)?;
        let payload: serde_json::Value = serde_json::from_slice(&std::fs::read(output)?)?;
        assert_eq!(payload["mods"][0]["name"], "Second");
        assert_eq!(payload["mods"][0]["enabled"], false);
        assert_eq!(
            payload["mods"][0]["files"][0]["destination"],
            "MCM/options.ini"
        );
        assert_eq!(payload["mods"][0]["nsfw"], true);
        assert_eq!(payload["mods"][0]["files"][0]["kind"], "config");
        assert_eq!(payload["mods"][1]["nsfw"], false);
        assert_eq!(payload["mods"][1]["files"][0]["kind"], "archive");
        assert_eq!(payload["mods"][1]["load_order"], 2);
        assert_eq!(payload["mods"][1]["enabled"], true);
        state.pack_dependencies.push(crate::pack_dependencies::Bundle {
            name: "xScal".into(),
            files: vec![crate::pack_dependencies::BundleFile {
                source: temp.write("xscal.ini", b"fixture"),
                destination: "xscal.ini".into(),
            }],
            always_include: true,
            ..Default::default()
        });
        let pack = temp.path().join(PACK_DRAFT_FILENAME);
        let preview = prepare_pack_draft(&state, Some("Rotation"))?;
        assert_eq!(preview.mods(), &[("First".into(), vec!["Data/First.ba2".into()])]);
        assert_eq!(preview.bundles, [("xScal".into(), vec!["xscal.ini".into()])]);
        preview.save(&pack)?;
        let draft: serde_json::Value = serde_json::from_slice(&std::fs::read(pack)?)?;
        assert_eq!(draft["archives"]["index"], serde_json::json!(["First.ba2"]));
        assert!(draft.get("bundles").is_none());
        assert_eq!(draft["mod_files"], serde_json::json!({"First": ["Data/First.ba2"]}));
        assert!(draft["files"].as_array().unwrap().iter().any(|file| file["destination"] == "xscal.ini"));
        assert_eq!(state.mods[0].name, "First");
        assert!(!state.mods[0].enabled);
        Ok(())
    }
}
