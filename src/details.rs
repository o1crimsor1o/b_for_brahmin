//! What a mod contains and what it does to the game, for the Mods page: its files by top folder, its size, the game files it would
//! replace, and which other mods it overrides or is overridden by (by load order, among the enabled mods).

use crate::{ba2, deploy, fold_path, is_ba2_file, tr, State};
use anyhow::{Context, Result};
use std::{collections::{BTreeMap, HashSet}, path::{Path, PathBuf}};

/// File and conflict information for one registered mod.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    /// Display name of the mod.
    pub name: String,
    /// `Loose files`, or the BA2 kind.
    pub kind: String,
    /// Number of files reported for the mod.
    pub files: usize,
    /// Total reported size in bytes.
    pub bytes: u64,
    /// File counts by top folder (`Textures`, `Meshes`…), largest first.
    pub folders: Vec<(String, usize)>,
    /// Files that exist in the game's `Data` without being the manager's (the mod would replace them).
    pub game_files: usize,
    /// Other mods and how many of their files this one overrides (it loads later), or that override it.
    pub overrides: Vec<(String, usize)>,
    /// Mod names paired with the number of paths they override.
    pub overridden_by: Vec<(String, usize)>,
    /// Files other mods also ship with identical contents.
    pub identical: usize,
    /// Loose files attached to the mod, by their path under `Data`.
    pub attached: Vec<PathBuf>,
}

impl Details {
    /// The details as lines of text, for both interfaces.
    pub fn lines(&self) -> Vec<String> {
        let list = |items: &[(String, usize)]| items.iter().map(|(name, count)| format!("{name} ({count})")).collect::<Vec<_>>().join(", ");
        let mut lines = vec![tr!("{name}: {kind}, {files} file(s), {size}", name = self.name, kind = self.kind, files = self.files, size = crate::library::format_size(self.bytes)).to_string()];
        if !self.folders.is_empty() { lines.push(tr!("Folders: {folders}", folders = list(&self.folders))); }
        if self.game_files > 0 { lines.push(tr!("Replaces {count} file(s) the game has (needs \"may replace game files\")", count = self.game_files)); }
        lines.push(match (self.overrides.is_empty(), self.overridden_by.is_empty()) {
            (true, true) => tr!("No conflicts with the enabled mods").into(),
            _ => {
                let mut parts = Vec::new();
                if !self.overrides.is_empty() { parts.push(tr!("overrides {mods}", mods = list(&self.overrides)).to_string()); }
                if !self.overridden_by.is_empty() { parts.push(tr!("is overridden by {mods}", mods = list(&self.overridden_by)).to_string()); }
                tr!("Conflicts: {parts}", parts = parts.join("; "))
            }
        });
        if !self.attached.is_empty() { lines.push(tr!("Attached files: {files}", files = self.attached.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", "))); }
        if self.identical > 0 { lines.push(tr!("{count} file(s) also shipped identically by other mods (harmless)", count = self.identical)); }
        lines
    }
}

/// The files of a mod as deployed under `Data`, or inside its archive.
fn contents(source: &Path) -> Result<(String, Vec<PathBuf>)> {
    if source.is_file() && is_ba2_file(source) {
        let (kind, names) = ba2::list(source)?;
        return Ok((tr!("BA2 archive ({kind})", kind), names.into_iter().map(|name| PathBuf::from(name.replace('\\', "/"))).collect()));
    }
    anyhow::ensure!(source.is_dir(), "{} is missing", source.display());
    let root = if source.join("Data").is_dir() { source.join("Data") } else { source.to_path_buf() };
    let mut files = Vec::new();
    for item in walkdir::WalkDir::new(&root).follow_links(false) {
        let item = item?;
        if !item.file_type().is_file() { continue; }
        files.push(item.path().strip_prefix(&root)?.to_path_buf());
    }
    Ok((tr!("Loose files").into(), files))
}

/// Details of the mod at `index`. A disabled mod is compared with the enabled ones as if it were enabled.
pub fn of(state: &State, index: usize) -> Result<Details> {
    let entry = state.mods.get(index).context(tr!("no mod is selected"))?;
    let (kind, files) = contents(&entry.source)?;
    let bytes = crate::library::mod_sources(state, entry).try_fold(0u64, |total, source| {
        total.checked_add(crate::library::size_on_disk(source)?).context("file sizes overflow u64")
    })?;
    let mut folders: BTreeMap<String, usize> = BTreeMap::new();
    for file in &files {
        let top = if file.components().count() > 1 { file.components().next().map(|first| first.as_os_str().to_string_lossy().into_owned()).unwrap_or_default() } else { tr!("(top level)").into() };
        *folders.entry(top).or_default() += 1;
    }
    let mut folders: Vec<(String, usize)> = folders.into_iter().collect();
    folders.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    // loose files the game already has and the manager did not put there
    let game_files = match (entry.source.is_dir(), state.data_dir().ok().filter(|data| data.is_dir())) {
        (true, Some(data)) => {
            let ours: HashSet<String> = state.deployed_files.iter().map(|file| fold_path(&file.path)).collect();
            files.iter().filter(|file| !ours.contains(&fold_path(file)) && std::fs::symlink_metadata(deploy::target_of(&data, file)).is_ok_and(|meta| meta.is_file())).count()
        }
        _ => 0,
    };
    let mut mods = state.mods.clone();
    mods[index].enabled = true;
    let mut overrides: BTreeMap<String, usize> = BTreeMap::new();
    let mut overridden_by: BTreeMap<String, usize> = BTreeMap::new();
    let (mut identical, mut seen) = (0, HashSet::new());
    for conflict in deploy::analyze_conflicts(&mods)? {
        let Some(at) = conflict.mods.iter().position(|name| *name == entry.name) else { continue };
        // loose files are listed both as Data files and as contained assets ("<scope>: <path>"): count each path once
        let path = conflict.path.split_once(": ").map_or(conflict.path.as_str(), |(_, path)| path);
        if !seen.insert(fold_path(Path::new(path))) { continue; }
        if conflict.status == deploy::ConflictStatus::Identical { identical += 1; continue; }
        for name in &conflict.mods[..at] { *overrides.entry(name.clone()).or_default() += 1; }
        for name in &conflict.mods[at + 1..] { *overridden_by.entry(name.clone()).or_default() += 1; }
    }
    Ok(Details { name: entry.name.clone(), kind, files: files.len(), bytes, folders, game_files, overrides: overrides.into_iter().collect(), overridden_by: overridden_by.into_iter().collect(), identical, attached: crate::attached::of(state, &entry.name).iter().map(|file| file.path.clone()).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ArchiveList, ModEntry};

    #[test]
    fn details_count_files_by_folder_and_show_which_mods_override_which() {
        let dir = TempDir::new("details");
        dir.write("game/Data/Meshes/vanilla.nif", b"game");
        dir.write("game/Fallout76.exe", b"MZ");
        for (name, files) in [("Rocks", &[("Meshes/rock.nif", "a"), ("Meshes/stone.nif", "s"), ("Textures/rock.dds", "t"), ("Meshes/vanilla.nif", "v")][..]), ("Better Rocks", &[("Data/Meshes/rock.nif", "b"), ("Data/Textures/rock.dds", "t")][..])] {
            for (path, contents) in files { dir.write(&format!("lib/{name}/{path}"), contents.as_bytes()); }
        }
        let entry = |name: &str, order: usize, enabled: bool| ModEntry { name: name.into(), source: dir.path().join("lib").join(name), enabled, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index };
        let state = State { game_dir: Some(dir.path().join("game")), mods: vec![entry("Rocks", 1, true), entry("Better Rocks", 2, false)], ..State::default() };
        let rocks = of(&state, 0).unwrap();
        assert_eq!((rocks.files, rocks.bytes, rocks.kind.as_str()), (4, 4, "Loose files"));
        assert_eq!(rocks.folders, vec![("Meshes".into(), 3), ("Textures".into(), 1)]);
        assert_eq!(rocks.game_files, 1, "Meshes/vanilla.nif is the game's");
        assert!(rocks.overridden_by.is_empty() && rocks.identical == 0, "Better Rocks is disabled, so Rocks has no conflicts: {rocks:?}");
        let better = of(&state, 1).unwrap();
        assert_eq!(better.overrides, vec![("Rocks".into(), 1)], "a disabled mod is shown as if enabled; the identical texture is not an override");
        assert_eq!(better.identical, 1);
        let lines = better.lines().join("\n");
        assert!(lines.contains("overrides Rocks (1)") && lines.contains("Folders: Meshes (1), Textures (1)"), "{lines}");
    }
}
