//! Starting either interface: everything done to the saved state before the first screen, so the TUI and the GUI start alike. A new
//! install gets `~/fo76mods` as its library; a library from the oldest versions (`Mods` next to the state file) is moved into the
//! current one; paths are found again when the saved ones are gone; load order and groups are tidied; the library is scanned; and
//! the game build is noted. Problems become a notice for the status bar instead of stopping the start.

use crate::{deploy, i18n, library, modorder, normalize_game_dir, shared_config, tr, updates, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}};

/// What the interface shows first, if anything.
#[derive(Debug, Default)]
pub struct Started {
    /// Startup message to show in the frontend, when present.
    pub notice: Option<String>,
}

/// Shared data directory for both frontends, including installations predating the rename.
pub fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("org", "F76Manager", "F76Manager")
}

fn is_prefix(path: &Path) -> bool { ["drive_c", "Documents", "My Documents"].iter().any(|name| path.join(name).is_dir()) }

/// Get `state` (as loaded; `existed` is false on a first run) ready for an interface, and save it. `game_dir` and `prefix` are the
/// TUI's command-line choices; otherwise saved paths that are gone are found again through the launchers.
pub fn prepare(state: &mut State, state_file: &Path, existed: bool, game_dir: Option<PathBuf>, prefix: Option<PathBuf>) -> Started {
    prepare_with(state, state_file, existed, game_dir, prefix, &|| (shared_config::discover_game(), shared_config::discover_prefix()))
}
/// [`prepare`] with the path discovery passed in, for tests.
pub fn prepare_with(state: &mut State, state_file: &Path, existed: bool, game_dir: Option<PathBuf>, prefix: Option<PathBuf>, discover: &dyn Fn() -> (Option<PathBuf>, Option<PathBuf>)) -> Started {
    i18n::apply(state);
    let mut notices: Vec<String> = Vec::new();
    if !existed { state.library_dir = library::home_library(); }
    let legacy = migrate_legacy(state, state_file).unwrap_or_else(|error| { notices.push(tr!("Could not migrate old Mods folder: {error}", error = format!("{error:#}"))); None });
    if !state.virtual_mode_configured { state.virtual_mode = true; state.virtual_mode_configured = true; }
    modorder::normalize(&mut state.mods);
    let groups: Vec<String> = state.mods.iter().filter_map(|entry| entry.group.clone()).collect();
    for group in groups { if !state.groups.iter().any(|known| known.eq_ignore_ascii_case(&group)) { state.groups.push(group); } }
    let needs_game = game_dir.is_none() && state.game_dir.as_ref().and_then(|path| normalize_game_dir(path)).is_none();
    let needs_prefix = prefix.is_none() && state.prefix.as_ref().is_none_or(|path| !is_prefix(path));
    let (found_game, found_prefix) = if needs_game || needs_prefix { discover() } else { (None, None) };
    if let Some(game_dir) = game_dir { state.game_dir = Some(game_dir); } else if needs_game { state.game_dir = found_game; }
    if let Some(prefix) = prefix { state.prefix = Some(prefix); } else if needs_prefix { state.prefix = found_prefix; }
    let data_dir = state_file.parent().unwrap_or(Path::new("."));
    match shared_config::bootstrap_ini_mods(state, data_dir) {
        Ok(result) => notices.extend(bootstrap_notice(&result, state, state_file)),
        Err(error) => notices.push(tr!("Could not read initial BA2 configuration: {error}", error = format!("{error:#}"))),
    }
    updates::note(state);
    let saved = state.save_to(state_file).map_err(|error| notices.push(format!("{error:#}")));
    // The old state still references the old library until the save succeeds.
    if let (Ok(()), Some(old)) = (saved, legacy) {
        // the game's links still point into the old folder: deploy again from the new one, and only then remove the old one
        let refreshed = if state.deployed_files.is_empty() { Ok(()) } else { deploy::deploy(state, state_file).map(|_| ()) };
        match refreshed.and_then(|()| fs::remove_dir_all(&old).context(tr!("removing the old Mods folder"))) {
            Ok(()) => notices.push(tr!("Moved the mod library from {old} to {new}", old = old.display(), new = library::mods_dir(state, state_file).display())),
            Err(error) => notices.push(tr!("Migrated mod library; the old folder was kept: {error}", error = format!("{error:#}"))),
        }
    }
    if let Some(update) = updates::pending(state) { notices.push(update.message()); }
    Started { notice: notices.pop() }
}

/// Move a library from the oldest versions (`Mods` next to the state file) into the current library folder, when that does not exist
/// yet, and rename the old `Trash`. Returns the old folder, which the caller removes once the game's links point at the new one.
fn migrate_legacy(state: &mut State, state_file: &Path) -> Result<Option<PathBuf>> {
    let data_dir = state_file.parent().unwrap_or(Path::new("."));
    let (old_trash, new_trash) = (data_dir.join("Trash"), library::trash_dir(state_file));
    if old_trash.is_dir() && !new_trash.exists() { fs::rename(old_trash, new_trash)?; }
    let (old, new) = (data_dir.join("Mods"), library::mods_dir(state, state_file));
    if !old.is_dir() || new.exists() { return Ok(None); }
    deploy::copy_tree(&old, &new)?;
    for entry in &mut state.mods { if let Ok(relative) = entry.source.strip_prefix(&old) { entry.source = new.join(relative); } }
    Ok(Some(old))
}

/// What reading the INI archive lists and the library found at startup, for the status line; `None` when there is nothing to say.
pub fn bootstrap_notice(result: &shared_config::IniBootstrap, state: &State, state_file: &Path) -> Option<String> {
    Some(if result.removed > 0 { tr!("Removed {removed} missing mod(s) from the library index; apply deployment changes to clean up", removed = result.removed) }
        else if result.imported > 0 || result.discovered > 0 { tr!("Loaded {imported} INI-listed BA2(s) and discovered {discovered} additional library mod(s)", imported = result.imported, discovered = result.discovered) }
        else if !result.missing.is_empty() { tr!("Some INI-listed BA2s are missing from {library}: {missing}", library = library::mods_dir(state, state_file).display(), missing = result.missing.join(", ")) }
        else if state.mods.is_empty() { tr!("No mods found. Expected library: {mods_dir}", mods_dir = library::mods_dir(state, state_file).display()) }
        else { return None })
}

/// Scan the library folder again (the Mods page's rescan): mods added to or removed from it by hand are picked up, then saved.
pub fn rescan(state: &mut State, state_file: &Path) -> Result<String> {
    let result = shared_config::bootstrap_ini_mods(state, state_file.parent().unwrap_or(Path::new("."))).context(tr!("Library scan failed"))?;
    state.save_to(state_file)?;
    let total = state.mods.len();
    Ok(if result.removed > 0 { tr!("Removed {removed} missing mod(s); {total} remain. Deploy to clean up", total, removed = result.removed) }
        else if result.imported + result.discovered > 0 { tr!("Found {discovered} new mod(s); {total} total", discovered = result.imported + result.discovered, total) }
        else if total > 0 { tr!("Library scan complete; {total} mod(s) registered", total) }
        else { tr!("No mods found. Expected library: {mods_dir}", mods_dir = library::mods_dir(state, state_file).display()) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ArchiveList, ModEntry};

    #[test]
    fn startup_keeps_the_legacy_library_when_saving_state_fails() {
        let dir = TempDir::new("startup-migration-save-fails");
        let state_file = dir.path().join("state.json");
        fs::create_dir(&state_file).unwrap();
        dir.write("Mods/Rocks/Meshes/rock.nif", b"mesh");
        let mut state = State {
            library_dir: Some(dir.path().join("new-library")),
            ..State::default()
        };

        let started = prepare_with(&mut state, &state_file, true, None, None, &|| (None, None));

        assert!(started.notice.is_some());
        assert!(dir.path().join("Mods/Rocks/Meshes/rock.nif").is_file());
    }

    #[test]
    fn a_first_start_tidies_the_state_and_moves_a_library_from_the_oldest_versions() {
        let dir = TempDir::new("startup");
        let state_file = dir.path().join("data/state.json");
        dir.write("data/Mods/Rocks/Meshes/rock.nif", b"mesh");
        dir.write("data/Mods/Trees/tree.nif", b"tree");
        dir.write("data/Mods/Grass/grass.nif", b"grass");
        dir.write("data/Trash/old/x", b"x");
        dir.write("game/Fallout76.exe", b"MZ");
        std::fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        let entry = |name: &str, order: usize, group: Option<&str>| ModEntry { name: name.into(), source: dir.path().join("data/Mods").join(name), enabled: false, load_order: order, group: group.map(str::to_string), deploy_name: None, archive_list: ArchiveList::Index };
        let mut state = State { mods: vec![entry("Rocks", 5, Some("Scenery")), entry("Trees", 0, None), entry("Grass", 5, None)], library_dir: Some(dir.path().join("fo76mods")), ..State::default() };
        let game = dir.path().join("game");
        let started = prepare_with(&mut state, &state_file, true, None, None, &|| (Some(game.clone()), None));
        assert_eq!(state.mods.iter().map(|entry| (entry.name.as_str(), entry.load_order)).collect::<Vec<_>>(), [("Rocks", 1), ("Grass", 2), ("Trees", 3)], "positions are made unique, unplaced mods last");
        assert_eq!(state.groups, ["Scenery"]);
        assert_eq!(state.game_dir, Some(game), "a missing game folder is found again");
        assert!(state.virtual_mode && state.virtual_mode_configured);
        assert!(dir.path().join("fo76mods/Rocks/Meshes/rock.nif").is_file() && !dir.path().join("data/Mods").exists(), "the old library moved into the chosen folder");
        assert!(state.mods[0].source.starts_with(dir.path().join("fo76mods")));
        assert!(library::trash_dir(&state_file).join("old/x").is_file());
        assert!(started.notice.unwrap().starts_with("Moved the mod library"));
        assert!(crate::load_state(&state_file).unwrap().1, "the state is saved");
    }
}
