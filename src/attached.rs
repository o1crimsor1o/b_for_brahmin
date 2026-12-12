//! Loose files attached to a mod: config files and the like that a mod needs in the game's `Data` folder but that are not inside it
//! (an INI or JSON shipped beside a BA2, or your own settings for it). They live in the library's attachment folder, laid out like the
//! game's (`<library>/MOD_CONFIGS/MCM/Settings/x.ini` goes to `Data/MCM/Settings/x.ini`; a path under `@game/` goes to the install folder),
//! and are deployed with their mod: linked while it is enabled, removed when it is disabled. Each file belongs to one mod.

use crate::{library, tr, validate_relative, State};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::{Path, PathBuf}};

/// One attached file: where it is in the library, and its path under the game's `Data` folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    /// Path to the file in the library.
    pub source: PathBuf,
    /// Relative deployment path for the attached file.
    pub path: PathBuf,
}

/// A file or a folder of files the selected mod can attach from the library's attachment folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Path of the candidate within the selection tree.
    pub path: PathBuf,
    /// Whether the row represents a directory.
    pub directory: bool,
    /// Whether the file is selected, or all files in the directory are selected.
    pub attached: bool,
}

impl Choice {
    /// Format the selection row for display.
    pub fn label(&self) -> String {
        format!("{}{}", self.path.display(), if self.directory { "/" } else { "" })
    }
}

/// Toggle a file or every file in a folder. Folder ticks reflect the individual file selections.
pub fn toggle(choices: &mut [Choice], index: usize) {
    let Some(choice) = choices.get_mut(index) else { return };
    choice.attached = !choice.attached;
    if choice.directory {
        let (folder, attached) = (choice.path.clone(), choice.attached);
        for file in choices.iter_mut().filter(|item| !item.directory && item.path.starts_with(&folder)) {
            file.attached = attached;
        }
    }
    update_folders(choices);
}

fn update_folders(choices: &mut [Choice]) {
    let incomplete: HashSet<PathBuf> = choices.iter().filter(|item| !item.directory && !item.attached)
        .flat_map(|file| file.path.ancestors().skip(1).map(Path::to_path_buf)).collect();
    for folder in choices.iter_mut().filter(|item| item.directory) {
        folder.attached = !incomplete.contains(&folder.path);
    }
}

/// Collect selected file paths from the attachment picker.
pub fn selected_files(choices: &[Choice]) -> Vec<PathBuf> {
    choices.iter().filter(|choice| !choice.directory && choice.attached).map(|choice| choice.path.clone()).collect()
}

/// The files attached to a mod.
pub fn of<'a>(state: &'a State, name: &str) -> &'a [Attached] { state.attached_files.get(name).map_or(&[], |files| files.as_slice()) }
/// Whether a library file is attached to some mod (such files may be edited while linked into the game).
pub fn is_attached(state: &State, source: &Path) -> bool { state.attached_files.values().flatten().any(|file| file.source == source) }

/// List unclaimed files and folders that can be selected as a unit, with current attachments ticked.
/// The library's attachment folder is created if needed so users can copy files into it.
pub fn choices(state: &State, state_file: &Path, index: usize) -> Result<Vec<Choice>> {
    let name = &state.mods.get(index).context(tr!("no mod is selected"))?.name;
    let root = library::attached_root(state, state_file);
    std::fs::create_dir_all(&root)?;
    let others: HashSet<&Path> = state.attached_files.iter().filter(|(owner, _)| *owner != name).flat_map(|(_, files)| files.iter().map(|file| file.path.as_path())).collect();
    let mine: HashSet<&Path> = of(state, name).iter().map(|file| file.path.as_path()).collect();
    let mut found = Vec::new();
    for item in walkdir::WalkDir::new(&root).min_depth(1).follow_links(false).sort_by_file_name()
        .into_iter().filter_entry(|item| !item.file_name().to_string_lossy().starts_with('.'))
    {
        let item = item?;
        if !item.file_type().is_file() && !item.file_type().is_dir() { continue; }
        let path = item.path().strip_prefix(&root)?.to_path_buf();
        let directory = item.file_type().is_dir();
        if others.contains(path.as_path()) || (directory && others.iter().any(|other| other.starts_with(&path))) { continue; }
        found.push(Choice { attached: mine.contains(path.as_path()), path, directory });
    }
    let folders_with_files: HashSet<PathBuf> = found.iter().filter(|choice| !choice.directory)
        .flat_map(|file| file.path.ancestors().skip(1).map(Path::to_path_buf)).collect();
    found.retain(|choice| !choice.directory || folders_with_files.contains(&choice.path));
    update_folders(&mut found);
    Ok(found)
}

/// Give the mod at `index` exactly the `chosen` files (paths under the library's attachment folder). A deploy applies it.
pub fn set(state: &mut State, state_file: &Path, index: usize, chosen: &[PathBuf]) -> Result<String> {
    let result = set_unlogged(state, state_file, index, chosen);
    crate::activity::logged_with(state_file, "Attach files", result, |message| (message.clone(), chosen.iter().map(|path| path.display().to_string()).collect()))
}
fn set_unlogged(state: &mut State, state_file: &Path, index: usize, chosen: &[PathBuf]) -> Result<String> {
    let name = state.mods.get(index).context(tr!("no mod is selected"))?.name.clone();
    let root = library::attached_root(state, state_file);
    let mut files = Vec::new();
    for path in chosen {
        validate_relative(path)?;
        let source = root.join(path);
        anyhow::ensure!(source.is_file(), "{}", tr!("{path} is not a file in the library's attachment folder", path = path.display()));
        if let Some((owner, _)) = state.attached_files.iter().find(|(owner, files)| **owner != name && files.iter().any(|file| file.path == *path)) {
            anyhow::bail!("{}", tr!("{path} already belongs to {owner}", path = path.display(), owner));
        }
        files.push(Attached { source, path: path.clone() });
    }
    let previous = state.attached_files.get(&name).cloned();
    if files.is_empty() { state.attached_files.remove(&name); } else { state.attached_files.insert(name.clone(), files); }
    let was_pending = state.deployment_pending;
    state.deployment_pending = true;
    if let Err(error) = state.save_to(state_file) {
        match previous { Some(previous) => { state.attached_files.insert(name, previous); } None => { state.attached_files.remove(&name); } }
        state.deployment_pending = was_pending;
        return Err(error);
    }
    Ok(tr!("{name} now has {count} attached file(s). Deploy to apply.", name, count = chosen.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploy, test_util::TempDir, ArchiveList, ModEntry};

    #[test]
    fn attached_files_are_linked_with_their_mod_and_removed_when_it_is_disabled() {
        let dir = TempDir::new("attached");
        let state_file = dir.path().join("state/state.json");
        dir.write("game/Data/.keep", b"");
        dir.write("game/Fallout76.exe", b"MZ");
        let library = dir.path().join("mods");
        dir.write("mods/Rocks.ba2", b"BTDX");
        dir.write("mods/Data/MCM/Config/Rocks/settings.ini", b"[Main]\nbEnabled=1\n");
        dir.write("mods/Data/MCM/Config/Rocks/widgets/layout.xml", b"<layout/>");
        dir.write("mods/Data/Rocks.json", b"{\"on\": true}");
        dir.write("mods/Data/Other.ini", b"[A]\n");
        let mut state = State { game_dir: Some(dir.path().join("game")), library_dir: Some(library.clone()), virtual_mode: true, ..State::default() };
        let entry = |name: &str, source: PathBuf| ModEntry { name: name.into(), source, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index };
        state.mods = vec![entry("Rocks", library.join("Rocks.ba2")), ModEntry { load_order: 2, ..entry("Trees", library.join("Trees")) }];
        dir.write("mods/Trees/Meshes/tree.nif", b"tree");
        let mut picker = choices(&state, &state_file, 0).unwrap();
        let listed: Vec<String> = picker.iter().map(Choice::label).collect();
        assert_eq!(listed, ["MCM/", "MCM/Config/", "MCM/Config/Rocks/", "MCM/Config/Rocks/settings.ini", "MCM/Config/Rocks/widgets/", "MCM/Config/Rocks/widgets/layout.xml", "Other.ini", "Rocks.json"]);
        toggle(&mut picker, 0);
        assert!(picker[..6].iter().all(|choice| choice.attached));
        toggle(&mut picker, 3);
        assert!(picker[..4].iter().all(|choice| !choice.attached));
        assert!(picker[4..6].iter().all(|choice| choice.attached));
        toggle(&mut picker, 2);
        toggle(&mut picker, 7);
        set(&mut state, &state_file, 0, &selected_files(&picker)).unwrap();
        assert!(choices(&state, &state_file, 0).unwrap()[..6].iter().all(|choice| choice.attached));
        assert!(state.deployment_pending);
        assert!(choices(&state, &state_file, 1).unwrap().iter().all(|choice| choice.path == Path::new("Other.ini")), "another mod's files are not offered");
        assert!(set(&mut state, &state_file, 1, &[PathBuf::from("Rocks.json")]).unwrap_err().to_string().contains("already belongs to Rocks"));
        deploy::deploy(&mut state, &state_file).unwrap();
        let linked = dir.path().join("game/Data/MCM/Config/Rocks/settings.ini");
        assert!(std::fs::symlink_metadata(&linked).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&linked).unwrap(), "[Main]\nbEnabled=1\n");
        let widget = dir.path().join("game/Data/MCM/Config/Rocks/widgets/layout.xml");
        assert!(std::fs::symlink_metadata(&widget).unwrap().file_type().is_symlink());
        // editing the library copy shows in the game at once, and needs no deploy and raises no warning
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(library.join("Data/MCM/Config/Rocks/settings.ini"), "[Main]\nbEnabled=0\n").unwrap();
        assert_eq!(std::fs::read_to_string(&linked).unwrap(), "[Main]\nbEnabled=0\n");
        assert!(deploy::preview(&state).unwrap().is_empty());
        assert!(!crate::health::check(&state, &state_file, crate::health::Scan::Cheap).iter().any(|finding| finding.title == "Library files"));
        state.mods[0].enabled = false;
        deploy::deploy(&mut state, &state_file).unwrap();
        assert!(!linked.exists() && !widget.exists() && !dir.path().join("game/Data/Rocks.json").exists(), "disabling the mod removes its attached files");
        assert!(dir.path().join("game/Data/Meshes/tree.nif").exists());
    }

    #[test]
    fn a_config_the_game_rewrote_is_let_go_when_detached_and_kept_when_still_attached() {
        let dir = TempDir::new("attached-game-saves");
        let state_file = dir.path().join("state/state.json");
        dir.write("game/Data/.keep", b"");
        dir.write("game/Fallout76.exe", b"MZ");
        let library = dir.path().join("mods");
        dir.write("mods/PLM.ba2", b"BTDX");
        dir.write("mods/Data/perkloadoutmanager.ini", b"[Loadouts]\nfirst=1\n");
        dir.write("mods/Data/PLM-Priority-Perks.json", b"{}");
        let mut state = State { game_dir: Some(dir.path().join("game")), library_dir: Some(library.clone()), virtual_mode: true, ..State::default() };
        state.mods = vec![ModEntry { name: "PLM.ba2".into(), source: library.join("PLM.ba2"), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }];
        set(&mut state, &state_file, 0, &[PathBuf::from("perkloadoutmanager.ini"), PathBuf::from("PLM-Priority-Perks.json")]).unwrap();
        deploy::deploy(&mut state, &state_file).unwrap();
        let in_game = |name: &str| dir.path().join("game/Data").join(name);
        // playing: the mod saves both files by writing new ones over the manager's links
        for (name, text) in [("perkloadoutmanager.ini", "[Loadouts]\nfirst=1\nsecond=2\n"), ("PLM-Priority-Perks.json", "{\"perks\": 3}")] {
            std::fs::remove_file(in_game(name)).unwrap();
            std::fs::write(in_game(name), text).unwrap();
        }
        // the user takes the INI out of the manager's hands (the mod manages it) and keeps the JSON attached
        set(&mut state, &state_file, 0, &[PathBuf::from("PLM-Priority-Perks.json")]).unwrap();
        let report = deploy::deploy(&mut state, &state_file).unwrap();
        let ini = in_game("perkloadoutmanager.ini");
        assert!(std::fs::symlink_metadata(&ini).unwrap().file_type().is_file() && std::fs::read_to_string(&ini).unwrap().contains("second=2"), "the detached INI is the game's, untouched");
        assert!(!state.deployed_files.iter().any(|owned| owned.path == Path::new("perkloadoutmanager.ini")), "and no longer the manager's");
        assert_eq!(std::fs::read_to_string(library.join("Data/perkloadoutmanager.ini")).unwrap(), "[Loadouts]\nfirst=1\n", "its library copy is not overwritten");
        let json = in_game("PLM-Priority-Perks.json");
        assert!(std::fs::symlink_metadata(&json).unwrap().file_type().is_symlink(), "the attached JSON is linked again");
        assert_eq!(std::fs::read_to_string(library.join("Data/PLM-Priority-Perks.json")).unwrap(), "{\"perks\": 3}", "with the settings the game saved");
        assert!(report.summary().contains("left perkloadoutmanager.ini to the game") && report.summary().contains("kept the settings the game saved in PLM-Priority-Perks.json"), "{}", report.summary());
        // undeploying after the game saved again keeps those settings too and leaves the game's file
        std::fs::remove_file(&json).unwrap();
        std::fs::write(&json, "{\"perks\": 4}").unwrap();
        deploy::undeploy(&mut state, &state_file).unwrap();
        assert_eq!(std::fs::read_to_string(library.join("Data/PLM-Priority-Perks.json")).unwrap(), "{\"perks\": 4}");
        assert!(state.deployed_files.is_empty());
        // the activity log lists the specifics of each step
        let log = crate::activity::recent(&state_file, 10);
        let deployed = log.iter().find(|entry| entry.action == "Deploy" && entry.ok).unwrap();
        assert!(deployed.items.iter().any(|item| item == "removed perkloadoutmanager.ini") || deployed.items.iter().any(|item| item.starts_with("added")), "{:?}", deployed.items);
        let attach = log.iter().find(|entry| entry.action == "Attach files").unwrap();
        assert_eq!(attach.items, ["PLM-Priority-Perks.json"]);
    }

}
