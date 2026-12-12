//! Exporting and importing the mod list: a small JSON file with every mod's name, kind, size, whether it is enabled, its load order,
//! group and INI list, plus the group names. It holds no mod files, so it can be shared to show someone a setup, or kept to restore
//! one. Importing applies the list to the mods already in the library (matched by name, ignoring case) and reports the ones that
//! are missing, which the user then has to get and import.

use crate::tr;
use crate::{atomic_write, library, modorder, ArchiveList, State};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::Path};

/// Format marker and version, so a file from a later release that this one cannot read is refused instead of misread.
// Keep the original format identifier so older exports and readers stay compatible.
const FORMAT: &str = "f76manager-modlist";
const VERSION: u32 = 1;
/// Mod lists are small; anything bigger is not one.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Source kind in the portable mod-list format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Directory of loose files.
    Loose,
    /// BA2 archive.
    Ba2,
}

/// One mod entry in the portable list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedMod {
    /// Mod name used for matching an installed entry.
    pub name: String,
    /// Expected source kind.
    pub kind: Kind,
    /// Whether this mod is enabled in the exported list.
    pub enabled: bool,
    /// Group assigned to the entry, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub group: Option<String>,
    /// Game archive list used for a BA2.
    #[serde(default)] pub archive_list: ArchiveList,
    /// Size in bytes when it was exported, to help find the same download. Not used when importing.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub size: Option<u64>,
}

/// Serializable load-order and group information for sharing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModList {
    /// Identifier used to recognize the mod-list format.
    pub format: String,
    /// Schema version of the exported list.
    pub version: u32,
    /// The manager version that wrote the file.
    #[serde(default)] pub exported_by: String,
    /// Mods in load order, first to last.
    pub mods: Vec<ListedMod>,
    /// Group names declared by the export.
    #[serde(default)] pub groups: Vec<String>,
}

/// The current mod list, in load order.
pub fn export(state: &State) -> ModList {
    let mut mods: Vec<_> = state.mods.iter().collect();
    mods.sort_by_key(|entry| entry.load_order);
    let mods = mods.into_iter().map(|entry| ListedMod {
        name: entry.name.clone(),
        kind: if entry.source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ba2")) { Kind::Ba2 } else { Kind::Loose },
        enabled: entry.enabled, group: entry.group.clone(), archive_list: entry.archive_list, size: library::size_on_disk(&entry.source).ok(),
    }).collect();
    ModList { format: FORMAT.into(), version: VERSION, exported_by: format!("{} {}", crate::about::NAME, crate::about::VERSION), mods, groups: state.groups.clone() }
}

/// Write the current mod list to `path` as JSON.
pub fn export_to(state: &State, path: &Path) -> Result<String> {
    let list = export(state);
    atomic_write(path, &serde_json::to_vec_pretty(&list)?).with_context(|| format!("writing {}", path.display()))?;
    Ok(tr!("Exported {mods} mod(s) to {path}", mods = list.mods.len(), path = path.display()))
}

/// Read a mod list file, refusing anything that is not one this version understands.
pub fn read(path: &Path) -> Result<ModList> {
    let size = fs::metadata(path).with_context(|| format!("mod list not found: {}", path.display()))?.len();
    anyhow::ensure!(size <= MAX_BYTES, "{} is too big to be a mod list", path.display());
    let list: ModList = serde_json::from_slice(&fs::read(path)?).with_context(|| format!("{} is not a mod list", path.display()))?;
    anyhow::ensure!(list.format == FORMAT, "{} is not a B for Brahmin mod list", path.display());
    anyhow::ensure!(list.version <= VERSION, "{} was written by a newer release of B for Brahmin (list version {}); update to import it", path.display(), list.version);
    Ok(list)
}

/// Counts and names describing the applied mod list.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Mods in the list that were found in the library and set as listed.
    pub matched: usize,
    /// Mods in the list that are not in the library.
    pub missing: Vec<String>,
    /// Library mods the list does not mention. They are disabled and placed after the listed ones, keeping their order.
    pub unlisted: Vec<String>,
}
impl Applied {
    /// Summarize the import outcome for display.
    pub fn summary(&self) -> String {
        let mut text = tr!("Applied the mod list to {matched} mod(s)", matched = self.matched);
        if !self.unlisted.is_empty() { text += &tr!("; {unlisted} not in the list were disabled", unlisted = self.unlisted.len()); }
        if !self.missing.is_empty() { text += &tr!("; missing from the library: {missing}", missing = self.missing.join(", ")); }
        text + ". Deploy to apply."
    }
}

/// Make the library match `list`: the listed mods that are in the library get the list's enabled state, group and INI list and
/// its load order; library mods the list does not name are disabled and follow, in their current order. The list's groups are
/// added to the known groups. The state is saved; a deploy is queued.
pub fn apply(state: &mut State, state_file: &Path, list: &ModList) -> Result<Applied> {
    let before = (state.mods.clone(), state.groups.clone(), state.deployment_pending);
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (index, entry) in state.mods.iter().enumerate() { by_name.entry(entry.name.to_lowercase()).or_insert(index); }
    let mut taken = vec![false; state.mods.len()];
    let mut order = Vec::new();
    let mut result = Applied::default();
    for listed in &list.mods {
        match by_name.get(&listed.name.to_lowercase()) {
            Some(&index) if !taken[index] => {
                taken[index] = true;
                let entry = &mut state.mods[index];
                entry.enabled = listed.enabled;
                entry.group = listed.group.clone();
                entry.archive_list = listed.archive_list;
                order.push(index);
                result.matched += 1;
            }
            Some(_) => {}
            None => result.missing.push(listed.name.clone()),
        }
    }
    let mut rest: Vec<usize> = (0..state.mods.len()).filter(|index| !taken[*index]).collect();
    rest.sort_by_key(|index| state.mods[*index].load_order);
    for &index in &rest { state.mods[index].enabled = false; result.unlisted.push(state.mods[index].name.clone()); }
    order.extend(rest);
    let mut reordered: Vec<_> = order.into_iter().map(|index| state.mods[index].clone()).collect();
    modorder::renumber(&mut reordered);
    state.mods = reordered;
    for group in list.groups.iter().chain(list.mods.iter().filter_map(|listed| listed.group.as_ref())) {
        if !state.groups.iter().any(|known| known.eq_ignore_ascii_case(group)) { state.groups.push(group.clone()); }
    }
    state.deployment_pending = true;
    if let Err(error) = state.save_to(state_file) { (state.mods, state.groups, state.deployment_pending) = before; return Err(error); }
    Ok(result)
}

/// Read the list at `path` and apply it.
pub fn import_from(state: &mut State, state_file: &Path, path: &Path) -> Result<Applied> {
    let result = read(path).and_then(|list| apply(state, state_file, &list));
    crate::activity::logged(state_file, "Import mod list", result, |value| value.summary())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ModEntry};

    fn library(dir: &TempDir, mods: &[(&str, bool)]) -> State {
        let mods = mods.iter().enumerate().map(|(index, (name, enabled))| {
            let source = if name.ends_with(".ba2") { dir.write(&format!("lib/{name}"), b"ba2!") } else { dir.write(&format!("lib/{name}/file.txt"), b"x").parent().unwrap().to_path_buf() };
            ModEntry { name: (*name).into(), source, enabled: *enabled, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }
        }).collect();
        State { mods, ..State::default() }
    }
    fn names(state: &State) -> Vec<(String, bool, usize)> { state.mods.iter().map(|entry| (entry.name.clone(), entry.enabled, entry.load_order)).collect() }

    #[test]
    fn export_lists_mods_in_load_order_with_their_settings_and_round_trips_through_a_file() {
        let dir = TempDir::new("modlist-export");
        let mut state = library(&dir, &[("Rocks", true), ("Trees.ba2", false)]);
        state.mods.swap(0, 1);
        state.mods[0].group = Some("Scenery".into());
        state.mods[0].archive_list = ArchiveList::Archive2;
        state.groups = vec!["Scenery".into()];
        let path = dir.path().join("out/list.json");
        assert!(export_to(&state, &path).unwrap().starts_with("Exported 2 mod(s)"));
        let list = read(&path).unwrap();
        assert_eq!(list.mods.iter().map(|listed| (listed.name.as_str(), listed.kind)).collect::<Vec<_>>(), [("Rocks", Kind::Loose), ("Trees.ba2", Kind::Ba2)], "load order, not vector order");
        assert_eq!((list.mods[1].group.as_deref(), list.mods[1].archive_list, list.mods[1].size), (Some("Scenery"), ArchiveList::Archive2, Some(4)));
        assert_eq!(list, export(&state));
    }

    #[test]
    fn importing_sets_enabled_order_and_groups_disables_unlisted_mods_and_reports_missing_ones() {
        let dir = TempDir::new("modlist-apply");
        let state_file = dir.path().join("state/state.json");
        let mut state = library(&dir, &[("A", true), ("B", true), ("C", false), ("D", true)]);
        let list = ModList { format: FORMAT.into(), version: VERSION, exported_by: String::new(), groups: vec!["Fixes".into()], mods: vec![
            ListedMod { name: "c".into(), kind: Kind::Loose, enabled: true, group: Some("Fixes".into()), archive_list: ArchiveList::Index, size: None },
            ListedMod { name: "Gone".into(), kind: Kind::Ba2, enabled: true, group: None, archive_list: ArchiveList::Index, size: None },
            ListedMod { name: "A".into(), kind: Kind::Loose, enabled: false, group: None, archive_list: ArchiveList::Index, size: None },
        ] };
        let applied = apply(&mut state, &state_file, &list).unwrap();
        assert_eq!(names(&state), [("C".into(), true, 1), ("A".into(), false, 2), ("B".into(), false, 3), ("D".into(), false, 4)]);
        assert_eq!((applied.matched, applied.missing.clone(), applied.unlisted.clone()), (2, vec!["Gone".to_string()], vec!["B".to_string(), "D".to_string()]));
        assert_eq!(state.mods[0].group.as_deref(), Some("Fixes"));
        assert_eq!(state.groups, ["Fixes"]);
        assert!(state.deployment_pending);
        let saved: State = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(names(&saved), names(&state));
        assert_eq!(applied.summary(), "Applied the mod list to 2 mod(s); 2 not in the list were disabled; missing from the library: Gone. Deploy to apply.");
    }

    #[test]
    fn files_that_are_not_mod_lists_or_are_too_new_are_refused() {
        let dir = TempDir::new("modlist-read");
        let not_json = dir.write("a.json", b"hello");
        assert!(read(&not_json).unwrap_err().to_string().contains("not a mod list"));
        let other = dir.write("b.json", br#"{"format":"something-else","version":1,"mods":[]}"#);
        assert!(read(&other).unwrap_err().to_string().contains("not a B for Brahmin mod list"));
        let newer = dir.write("c.json", br#"{"format":"f76manager-modlist","version":99,"mods":[]}"#);
        assert!(read(&newer).unwrap_err().to_string().contains("newer release of B for Brahmin"));
        assert!(read(&dir.path().join("missing.json")).is_err());
    }

    #[test]
    fn a_failed_save_leaves_the_library_as_it_was() {
        let dir = TempDir::new("modlist-savefail");
        let mut state = library(&dir, &[("A", true), ("B", true)]);
        dir.write("blocker", b"a file where the state folder should be");
        let list = ModList { format: FORMAT.into(), version: VERSION, exported_by: String::new(), groups: vec![], mods: vec![ListedMod { name: "B".into(), kind: Kind::Loose, enabled: true, group: None, archive_list: ArchiveList::Index, size: None }] };
        assert!(apply(&mut state, &dir.path().join("blocker/state.json"), &list).is_err());
        assert_eq!(names(&state), [("A".into(), true, 1), ("B".into(), true, 2)]);
        assert!(!state.deployment_pending);
    }
}
