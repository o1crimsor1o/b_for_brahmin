//! The Settings page, shared by both interfaces: the game folder, the Proton/Wine prefix and the 7-Zip program, the deployment
//! mode, where the manager keeps its files, and upkeep (emptying the Trash, removing old deployment backups, clearing the activity
//! log, resetting the settings). The interfaces list [`Setting::ALL`] and call [`set_path`] or [`run`]; every change is logged.
//!
//! Paths cannot change while files are deployed: the manager would lose track of files it put in the old game folder, and the BA2
//! aliases it wrote into the old prefix's INI lists. Undeploy first, or use the Live/PTS switch, which keeps both records.

use crate::tr;
use crate::{activity, archive, branches, i18n::{self, Language}, launch::Branch, library, normalize_game_dir, shared_config, theme, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}};

/// Deployment backups kept by [`Setting::PruneBackups`].
pub const DEPLOY_BACKUPS_KEPT: usize = 10;

/// The headings the Settings page is split into, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// Active game and deployment settings.
    Game,
    /// Live installation paths.
    Live,
    /// Public Test Server installation paths.
    Pts,
    /// Mod and download locations.
    Mods,
    /// Display preferences.
    Interface,
    /// Maintenance actions.
    Upkeep,
}
impl Group {
    /// Return the localized group heading.
    pub fn label(self) -> &'static str {
        match self { Self::Game => tr!("Game install"), Self::Live => tr!("Live"), Self::Pts => tr!("PTS (Public Test Server)"), Self::Mods => tr!("Mods and deployment"), Self::Interface => tr!("Interface"), Self::Upkeep => tr!("Upkeep") }
    }
}

/// An editable preference or maintenance action in the Settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// Select the active installation branch.
    Branch,
    /// Run installation discovery again.
    Redetect,
    /// Set the active installation's game directory.
    GameDir,
    /// Set the active installation's prefix.
    Prefix,
    /// Set the PTS game directory.
    PtsGameDir,
    /// Set the PTS prefix.
    PtsPrefix,
    /// Set the mod library location.
    Library,
    /// Set the attached configuration directory.
    ModConfigs,
    /// Set the directory watched for mod downloads.
    Downloads,
    /// Choose managed symlinks or copies for deployment.
    DeployMode,
    /// Set the external 7-Zip executable.
    SevenZip,
    /// Choose the interface language.
    Language,
    /// Remove files from the manager trash.
    EmptyTrash,
    /// Prune old INI backups.
    PruneBackups,
    /// Clear the activity log.
    ClearActivity,
    /// Reset manager preferences.
    Reset,
}

impl Setting {
    /// Every setting, grouped (see [`Setting::group`]) in page order.
    pub const ALL: [Setting; 16] = [Setting::Branch, Setting::Redetect, Setting::GameDir, Setting::Prefix, Setting::PtsGameDir, Setting::PtsPrefix, Setting::Library, Setting::ModConfigs, Setting::Downloads, Setting::DeployMode, Setting::SevenZip, Setting::Language, Setting::EmptyTrash, Setting::PruneBackups, Setting::ClearActivity, Setting::Reset];
    /// Return the settings section that owns this row.
    pub fn group(self) -> Group {
        match self {
            Self::Branch | Self::Redetect => Group::Game, Self::GameDir | Self::Prefix => Group::Live, Self::PtsGameDir | Self::PtsPrefix => Group::Pts,
            Self::Library | Self::ModConfigs | Self::Downloads | Self::DeployMode | Self::SevenZip => Group::Mods, Self::Language => Group::Interface,
            Self::EmptyTrash | Self::PruneBackups | Self::ClearActivity | Self::Reset => Group::Upkeep,
        }
    }
    /// The install a path setting belongs to.
    pub fn branch(self) -> Option<Branch> { match self { Self::GameDir | Self::Prefix => Some(Branch::Live), Self::PtsGameDir | Self::PtsPrefix => Some(Branch::Pts), _ => None } }
    /// Return the localized row label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Branch => tr!("Active install"), Self::GameDir => tr!("Live game folder"), Self::Prefix => tr!("Live Proton prefix"), Self::PtsGameDir => tr!("PTS game folder"), Self::PtsPrefix => tr!("PTS Proton prefix"), Self::Library => tr!("Mod library"), Self::Redetect => tr!("Detect paths again"), Self::DeployMode => tr!("Deployment mode"), Self::Language => tr!("Language"),
            Self::ModConfigs => tr!("Mod configs folder"), Self::SevenZip => tr!("7-Zip program"), Self::Downloads => tr!("Downloads folder"), Self::EmptyTrash => tr!("Empty the Trash"), Self::PruneBackups => tr!("Remove old deployment backups"),
            Self::ClearActivity => tr!("Clear the activity log"), Self::Reset => tr!("Reset settings"),
        }
    }
    /// Return localized help for using the preference or action.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Branch => tr!("The install the manager works on now. Enter switches between Live and PTS; each keeps its own folders, INI files and deployed mods"),
            Self::GameDir => tr!("The folder with Fallout76.exe and Data. Cannot change while files are deployed"),
            Self::Prefix => tr!("Where the INI files live (Documents/My Games/Fallout 76). Cannot change while files are deployed"),
            Self::PtsGameDir => tr!("The Public Test Server's folder (Steam installs it as Fallout 76 Playtest). Blank finds it through Steam when you switch"),
            Self::PtsPrefix => tr!("The PTS Proton prefix (steamapps/compatdata/1836200/pfx), with its own INI files. Start the PTS once through Steam to create it"),
            Self::Library => tr!("Where your mods are kept. Changing it moves them there and updates the game's links; files attached to mods go in its attachment folder"),
            Self::Redetect => tr!("Find the game folder and prefix again through Steam and the other launchers"),
            Self::DeployMode => tr!("Symlinks into Data, or copies. Applies on the next deploy"),
            Self::Language => tr!("The interface language. Automatic follows LANG"),
            Self::SevenZip => tr!("Used to import .7z and .rar archives. Blank finds 7zz, 7z or 7za on PATH"),
            Self::ModConfigs => tr!("Folder scanned by In-game config. Blank uses MOD_CONFIGS in the mod library"),
            Self::Downloads => tr!("New .zip, .7z, .rar and .ba2 files here are offered for import on the Dashboard and the Mods page. Blank turns this off"),
            Self::EmptyTrash => tr!("Permanently delete the mods you moved to the Trash"),
            Self::PruneBackups => tr!("Keep the 10 newest backups made by deploys, undeploys and restores; INI backups are not touched"),
            Self::ClearActivity => tr!("Start the activity log afresh"),
            Self::Reset => tr!("Detect paths again, use symlinks, the default theme and 7-Zip from PATH. Mods, groups and profiles are kept"),
        }
    }
    /// A path is typed or picked for it.
    pub fn takes_path(self) -> bool { matches!(self, Self::GameDir | Self::Prefix | Self::PtsGameDir | Self::PtsPrefix | Self::Library | Self::ModConfigs | Self::SevenZip | Self::Downloads) }
    /// It deletes something or undoes choices, so the interfaces ask first.
    pub fn needs_confirmation(self) -> bool { matches!(self, Self::EmptyTrash | Self::PruneBackups | Self::ClearActivity | Self::Reset) }
}

/// Where the manager keeps its own files, for the Settings page.
pub fn locations(state: &State, state_file: &Path) -> Vec<(&'static str, PathBuf)> {
    let dir = state_file.parent().unwrap_or(Path::new(".")).to_path_buf();
    vec![(tr!("State file"), state_file.to_path_buf()), (tr!("Mod library"), library::mods_dir(state, state_file)), (Setting::ModConfigs.label(), library::mod_configs_dir(state, state_file)), ("Trash", library::trash_dir(state_file)),
        ("Backups", dir.join("Backups")), ("Activity log", activity::log_path(state_file)), ("Themes", theme::themes_dir(state_file))]
}

fn deployment_backups(state_file: &Path) -> Vec<PathBuf> {
    let root = state_file.parent().unwrap_or(Path::new(".")).join("Backups");
    let mut found: Vec<(u128, PathBuf)> = fs::read_dir(&root).into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stamp = ["deploy-", "undeploy-", "restore-"].iter().find_map(|prefix| name.strip_prefix(prefix))?.parse().ok()?;
        entry.path().is_dir().then(|| (stamp, entry.path()))
    }).collect();
    found.sort_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    found.into_iter().map(|(_, path)| path).collect()
}
fn trash_items(state_file: &Path) -> Vec<PathBuf> { fs::read_dir(library::trash_dir(state_file)).into_iter().flatten().flatten().map(|entry| entry.path()).collect() }
fn total_size(paths: &[PathBuf]) -> u64 { paths.iter().filter_map(|path| library::size_on_disk(path).ok()).sum() }

/// The current value of every setting, in [`Setting::ALL`] order. This reads the disk (Trash and backup sizes), so the interfaces
/// call it when the page opens and after a change, not on every frame.
pub fn values(state: &State, state_file: &Path) -> Vec<(Setting, String)> {
    let shown = |path: &Option<PathBuf>, none: &str| path.as_deref().map(|path| path.display().to_string()).unwrap_or_else(|| none.to_string());
    Setting::ALL.into_iter().map(|setting| (setting, match setting {
        Setting::Branch => match branches::active(state) { Ok(branch) => tr!("{name} (Enter switches to {other})", name = branch.name(), other = branches::other(branch).name()), Err(_) => tr!("not a Steam install").into() },
        Setting::GameDir | Setting::Prefix | Setting::PtsGameDir | Setting::PtsPrefix => {
            let branch = setting.branch().unwrap_or(Branch::Live);
            let (game, prefix) = branches::paths(state, branch);
            let active = branches::is_active(state, branch);
            let path = if matches!(setting, Setting::GameDir | Setting::PtsGameDir) { game } else { prefix };
            let none = if branch == Branch::Pts && !active { tr!("found through Steam when you switch") } else { tr!("not set") };
            let shown = shown(&path, none);
            if active { tr!("{path} (active)", path = shown) } else { shown }
        }
        Setting::Library => library::mods_dir(state, state_file).display().to_string(),
        Setting::ModConfigs => library::mod_configs_dir(state, state_file).display().to_string(),
        Setting::Redetect => String::new(),
        Setting::DeployMode => if state.virtual_mode { "symlinks".into() } else { "copies".into() },
        Setting::Language => language_value(state.language.as_deref(), &|name| std::env::var_os(name)),
        Setting::SevenZip => match (&state.seven_zip, archive::archive_tool(state.seven_zip.as_deref())) {
            (Some(chosen), _) => chosen.display().to_string(),
            (None, Some(found)) => tr!("automatic ({found})", found = found.display()),
            (None, None) => "automatic (none found on PATH)".into(),
        },
        Setting::Downloads => match &state.downloads_dir { Some(dir) => tr!("{path} ({count} new)", path = dir.display(), count = crate::downloads::pending(state).len()), None => tr!("off").into() },
        Setting::EmptyTrash => { let items = trash_items(state_file); tr!("{count} item(s), {size}", count = items.len(), size = library::format_size(total_size(&items))) }
        Setting::PruneBackups => { let backups = deployment_backups(state_file); tr!("{count} deployment backup(s), {size}", count = backups.len(), size = library::format_size(total_size(&backups))) }
        Setting::ClearActivity => tr!("{count} entries", count = activity::recent(state_file, usize::MAX).len()),
        Setting::Reset => String::new(),
    })).collect()
}

fn ensure_nothing_deployed(state: &State, what: &str) -> Result<()> {
    anyhow::ensure!(state.deployed_files.is_empty(), "{} file(s) are deployed into the current game folder; undeploy them before changing the {what}", state.deployed_files.len());
    // INI settings from mods live in the prefix; with another prefix the next deploy could not take them back out
    anyhow::ensure!(state.ini_merges.is_empty(), "{}", tr!("{count} game INI setting(s) from mods are in the current prefix; undeploy before changing the {what}", count = state.ini_merges.len(), what));
    Ok(())
}
fn is_prefix(path: &Path) -> bool { ["drive_c", "Documents", "My Documents"].iter().any(|name| path.join(name).is_dir()) }

fn save(state: &mut State, state_file: &Path, before: State, message: String) -> Result<String> {
    if let Err(error) = state.save_to(state_file) { *state = before; return Err(error); }
    Ok(message)
}

/// Set the game folder, prefix or 7-Zip program. `None` clears the 7-Zip choice (back to `PATH`); the folders cannot be cleared.
pub fn set_path(state: &mut State, state_file: &Path, setting: Setting, path: Option<PathBuf>) -> Result<String> {
    let result = set_path_unlogged(state, state_file, setting, path);
    activity::logged(state_file, "Settings", result, |message| message.clone())
}
fn set_path_unlogged(state: &mut State, state_file: &Path, setting: Setting, path: Option<PathBuf>) -> Result<String> {
    let before = state.clone_for_settings();
    // a path of the install that is not active goes into its parked record
    if let Some(branch) = setting.branch().filter(|branch| !branches::is_active(state, *branch)) {
        let is_game = matches!(setting, Setting::GameDir | Setting::PtsGameDir);
        let path = match (&path, is_game) { (Some(path), true) => Some(normalize_game_dir(path).with_context(|| format!("{} has no Fallout76.exe or Data folder", path.display()))?), (Some(path), false) => { anyhow::ensure!(is_prefix(path), "{} does not look like a Wine prefix (no drive_c or Documents folder)", path.display()); Some(path.clone()) } (None, _) => None };
        if is_game { branches::set_inactive_paths(state, branch, Some(path.clone()), None)?; } else { branches::set_inactive_paths(state, branch, None, Some(path.clone()))?; }
        let message = match path { Some(path) => tr!("{setting} set to {path}", setting = setting.label(), path = path.display()).to_string(), None => tr!("{setting} cleared; it is found through Steam at the next switch", setting = setting.label()).to_string() };
        return save(state, state_file, before, message);
    }
    match setting {
        Setting::GameDir | Setting::PtsGameDir => {
            let path = path.context(tr!("choose the Fallout 76 folder"))?;
            let game = normalize_game_dir(&path).with_context(|| format!("{} has no Fallout76.exe or Data folder", path.display()))?;
            if state.game_dir.as_ref() == Some(&game) { return Ok(tr!("The game folder is already {game}", game = game.display())); }
            ensure_nothing_deployed(state, tr!("game folder"))?;
            state.game_dir = Some(game.clone());
            save(state, state_file, before, tr!("Game folder set to {game}", game = game.display()))
        }
        Setting::Prefix | Setting::PtsPrefix => {
            let path = path.context(tr!("choose the Proton/Wine prefix"))?;
            anyhow::ensure!(is_prefix(&path), "{} does not look like a Wine prefix (no drive_c or Documents folder)", path.display());
            if state.prefix.as_ref() == Some(&path) { return Ok(tr!("The prefix is already {path}", path = path.display())); }
            ensure_nothing_deployed(state, "prefix")?;
            state.prefix = Some(path.clone());
            save(state, state_file, before, tr!("Prefix set to {path}", path = path.display()))
        }
        Setting::SevenZip => {
            if let Some(path) = &path { anyhow::ensure!(archive::is_executable(path), "{} is not an executable program", path.display()); }
            state.seven_zip = path.clone();
            save(state, state_file, before, match path { Some(path) => tr!("7-Zip program set to {path}", path = path.display()), None => "7-Zip is found on PATH again".into() })
        }
        Setting::Library => {
            let path = path.context(tr!("choose the folder for the mod library"))?;
            library::move_library(state, state_file, &path)
        }
        Setting::ModConfigs => {
            let path = path.map(std::path::absolute).transpose()?;
            if let Some(path) = &path { crate::safe_files::Folder::open(path, false)?; }
            state.mod_configs_dir = path;
            let folder = library::mod_configs_dir(state, state_file);
            save(state, state_file, before, tr!("Mod configs folder set to {path}", path = folder.display()))
        }
        Setting::Downloads => {
            if let Some(path) = &path { anyhow::ensure!(path.is_dir(), "{} is not a folder", path.display()); }
            state.downloads_dir = path.clone();
            save(state, state_file, before, match path { Some(path) => tr!("Downloads folder set to {path}", path = path.display()), None => tr!("Downloads folder turned off").into() })
        }
        other => anyhow::bail!("{} does not take a path", other.label()),
    }
}

/// The Language row's value: the chosen language, or "automatic" with the one the system gives.
fn language_value(choice: Option<&str>, var: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> String {
    match choice.and_then(Language::from_code) { Some(language) => language.native_name().into(), None => tr!("automatic ({native_name})", native_name = Language::from_env(var).native_name()) }
}
/// Choose the interface language; `None` follows the system. The new language takes effect at once.
pub fn set_language(state: &mut State, state_file: &Path, language: Option<Language>) -> Result<String> {
    let result = set_language_unlogged(state, state_file, language);
    activity::logged(state_file, "Settings", result, |message| message.clone())
}
fn set_language_unlogged(state: &mut State, state_file: &Path, language: Option<Language>) -> Result<String> {
    let before = state.clone_for_settings();
    state.language = language.map(|language| language.code().to_string());
    // switch first, so the confirmation is in the language just chosen
    let previous = i18n::current();
    i18n::apply(state);
    let message = tr!("Language: {name}", name = language_value(state.language.as_deref(), &|name| std::env::var_os(name)));
    let saved = save(state, state_file, before, message);
    if saved.is_err() { i18n::set(previous); }
    saved
}
/// Run a setting that is an action. The interfaces ask first for the ones that [`need confirmation`](Setting::needs_confirmation).
pub fn run(state: &mut State, state_file: &Path, setting: Setting) -> Result<String> { run_with(state, state_file, setting, &|| (shared_config::discover_game(), shared_config::discover_prefix())) }

/// [`run`] with the path discovery passed in, for tests.
pub fn run_with(state: &mut State, state_file: &Path, setting: Setting, discover: &dyn Fn() -> (Option<PathBuf>, Option<PathBuf>)) -> Result<String> {
    let result = run_unlogged(state, state_file, setting, discover);
    activity::logged(state_file, "Settings", result, |message| message.clone())
}
fn run_unlogged(state: &mut State, state_file: &Path, setting: Setting, discover: &dyn Fn() -> (Option<PathBuf>, Option<PathBuf>)) -> Result<String> {
    let before = state.clone_for_settings();
    match setting {
        Setting::Redetect | Setting::Reset => {
            let (game, prefix) = discover();
            if (game.is_some() && game != state.game_dir) || (prefix.is_some() && prefix != state.prefix) { ensure_nothing_deployed(state, "paths")?; }
            if game.is_some() { state.game_dir = game; }
            if prefix.is_some() { state.prefix = prefix; }
            let found = tr!("game folder {path}, prefix {path2}", path = state.game_dir.as_deref().map_or("not found".into(), |path| path.display().to_string()), path2 = state.prefix.as_deref().map_or("not found".into(), |path| path.display().to_string()));
            if setting == Setting::Redetect { return save(state, state_file, before, tr!("Detected {found}", found)); }
            state.virtual_mode = true; state.virtual_mode_configured = true; state.seven_zip = None; state.language = None; i18n::apply(state); state.theme_id = String::new(); state.theme = crate::ThemeId::default();
            save(state, state_file, before, tr!("Settings reset: {found}, symlink deployment, the default theme and 7-Zip from PATH", found))
        }
        Setting::DeployMode => {
            state.virtual_mode = !state.virtual_mode; state.virtual_mode_configured = true;
            if !state.deployed_files.is_empty() { state.deployment_pending = true; }
            let mode = if state.virtual_mode { "symlinks" } else { "copies" };
            save(state, state_file, before, tr!("Deployment mode: {mode}; applies on the next deploy", mode))
        }
        Setting::Language => {
            // automatic, then each language in turn, then automatic again
            let current = state.language.as_deref().and_then(Language::from_code);
            let next = match current { None => Some(Language::ALL[0]), Some(language) => Language::ALL.iter().position(|item| *item == language).and_then(|at| Language::ALL.get(at + 1).copied()) };
            set_language_unlogged(state, state_file, next)
        }
        Setting::EmptyTrash => {
            let items = trash_items(state_file);
            let bytes = total_size(&items);
            for item in &items { if item.is_dir() { fs::remove_dir_all(item) } else { fs::remove_file(item) }.with_context(|| format!("deleting {}", item.display()))?; }
            Ok(tr!("Emptied the Trash: deleted {count} item(s), {bytes}", count = items.len(), bytes = library::format_size(bytes)))
        }
        Setting::PruneBackups => {
            let old: Vec<PathBuf> = deployment_backups(state_file).into_iter().skip(DEPLOY_BACKUPS_KEPT).collect();
            let bytes = total_size(&old);
            for backup in &old { fs::remove_dir_all(backup).with_context(|| format!("deleting {}", backup.display()))?; }
            Ok(tr!("Removed {count} old deployment backup(s), {bytes}; the newest {kept} are kept", count = old.len(), bytes = library::format_size(bytes), kept = DEPLOY_BACKUPS_KEPT))
        }
        Setting::ClearActivity => {
            let path = activity::log_path(state_file);
            if path.exists() { fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?; }
            Ok(tr!("Cleared the activity log").into())
        }
        Setting::Branch => {
            let from = branches::active(state).context(tr!("switching needs a Steam install of Fallout 76 as the game folder"))?;
            branches::switch_here(state, state_file, branches::other(from))
        }
        other => anyhow::bail!("{} takes a path; choose one", other.label()),
    }
}

impl State {
    fn clone_for_settings(&self) -> State { serde_json::from_value(serde_json::to_value(self).expect("state serializes")).expect("state round-trips") }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploy, test_util::TempDir};
    use std::os::unix::fs::PermissionsExt;

    fn setup(label: &str) -> (TempDir, State, PathBuf) { let dir = TempDir::new(label); let state_file = dir.path().join("state/state.json"); (dir, State::default(), state_file) }
    fn game(dir: &TempDir, at: &str) -> PathBuf { fs::create_dir_all(dir.path().join(at).join("Data")).unwrap(); dir.path().join(at) }

    #[test]
    fn settings_come_in_groups_and_the_pts_paths_are_kept_for_the_switch() {
        let mut groups: Vec<Group> = Setting::ALL.iter().map(|setting| setting.group()).collect();
        groups.dedup();
        assert_eq!(groups, [Group::Game, Group::Live, Group::Pts, Group::Mods, Group::Interface, Group::Upkeep], "each group's settings sit together, in page order");
        let (dir, mut state, state_file) = setup("settings-pts");
        dir.write("steamapps/appmanifest_1151340.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout76\"\n}\n");
        dir.write("steamapps/appmanifest_1836200.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout 76 Playtest\"\n}\n");
        let (live, pts) = (game(&dir, "steamapps/common/Fallout76"), game(&dir, "steamapps/common/Fallout 76 Playtest"));
        fs::create_dir_all(dir.path().join("pts-pfx/drive_c")).unwrap();
        state.game_dir = Some(live.clone());
        let value = |state: &State, setting| values(state, &state_file).into_iter().find(|(each, _)| *each == setting).unwrap().1;
        assert!(value(&state, Setting::Branch).starts_with("Live (Enter switches to PTS)"));
        assert!(value(&state, Setting::GameDir).ends_with("(active)"));
        assert_eq!(value(&state, Setting::PtsGameDir), "found through Steam when you switch");
        assert!(set_path(&mut state, &state_file, Setting::PtsGameDir, Some(live.clone())).unwrap_err().to_string().contains("is the Live install, not PTS"));
        set_path(&mut state, &state_file, Setting::PtsGameDir, Some(pts.clone())).unwrap();
        set_path(&mut state, &state_file, Setting::PtsPrefix, Some(dir.path().join("pts-pfx"))).unwrap();
        assert_eq!(value(&state, Setting::PtsGameDir), pts.display().to_string());
        assert_eq!(state.game_dir.as_ref(), Some(&live), "the active install is untouched");
        let message = run(&mut state, &state_file, Setting::Branch).unwrap();
        assert!(message.starts_with("Switched to PTS"), "{message}");
        assert_eq!((state.game_dir.clone(), state.prefix.clone()), (Some(pts), Some(dir.path().join("pts-pfx"))), "the PTS paths set beforehand are used");
        assert!(value(&state, Setting::PtsGameDir).ends_with("(active)") && !value(&state, Setting::GameDir).ends_with("(active)"));
        // a blank path of the inactive install clears it (Steam finds it again at the next switch)
        set_path(&mut state, &state_file, Setting::GameDir, None).unwrap();
        set_path(&mut state, &state_file, Setting::Prefix, None).unwrap();
        assert!(state.parked_branches.is_empty());
    }

    #[test]
    fn the_language_cycles_through_automatic_and_every_language_and_takes_effect() {
        let dir = TempDir::new("settings-language");
        let state_file = dir.path().join("state.json");
        let mut state = State::default();
        assert!(run(&mut state, &state_file, Setting::Language).unwrap().starts_with("Language: English"));
        assert_eq!(state.language.as_deref(), Some("en-US"));
        run(&mut state, &state_file, Setting::Language).unwrap();
        assert_eq!(state.language.as_deref(), Some("de-DE"));
        assert_eq!(i18n::current(), Language::German, "the choice applies at once");
        assert_eq!(serde_json::from_slice::<State>(&fs::read(&state_file).unwrap()).unwrap().language.as_deref(), Some("de-DE"), "and is saved");
        set_language(&mut state, &state_file, Some(Language::ChineseTraditional)).unwrap();
        assert!(run(&mut state, &state_file, Setting::Language).unwrap().starts_with("Language: automatic"), "after the last language comes automatic");
        assert_eq!(state.language, None);
        assert!(values(&state, &state_file).iter().any(|(setting, value)| *setting == Setting::Language && value.starts_with("automatic (")));
        i18n::set(Language::English);
    }

    #[test]
    fn paths_are_checked_and_cannot_change_while_files_are_deployed() {
        let (dir, mut state, state_file) = setup("settings-paths");
        let first = game(&dir, "games/A");
        assert!(set_path(&mut state, &state_file, Setting::GameDir, Some(dir.path().join("nothing"))).unwrap_err().to_string().contains("no Fallout76.exe or Data"));
        assert!(set_path(&mut state, &state_file, Setting::GameDir, Some(first.clone())).unwrap().starts_with("Game folder set to"));
        assert!(set_path(&mut state, &state_file, Setting::Prefix, Some(dir.path().join("games"))).unwrap_err().to_string().contains("does not look like a Wine prefix"));
        fs::create_dir_all(dir.path().join("pfx/drive_c")).unwrap();
        set_path(&mut state, &state_file, Setting::Prefix, Some(dir.path().join("pfx"))).unwrap();
        dir.write("lib/Rocks/rock.nif", b"x");
        state.mods.push(crate::ModEntry { name: "Rocks".into(), source: dir.path().join("lib/Rocks"), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: crate::ArchiveList::Index });
        deploy::deploy(&mut state, &state_file).unwrap();
        let second = game(&dir, "games/B");
        assert!(set_path(&mut state, &state_file, Setting::GameDir, Some(second)).unwrap_err().to_string().contains("undeploy them before changing the game folder"));
        assert_eq!(state.game_dir, Some(first.clone()));
        assert!(set_path(&mut state, &state_file, Setting::GameDir, Some(first)).unwrap().starts_with("The game folder is already"), "choosing the same folder is fine");
        let saved: State = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(saved.prefix, Some(dir.path().join("pfx")));
        state.deployed_files.clear();
        state.ini_merges.push(crate::merge::IniMerge { file: "Fallout76Custom.ini".into(), section: "Display".into(), key: "fGamma".into(), value: "1.4".into(), previous: None, owner: "Bright".into() });
        fs::create_dir_all(dir.path().join("pfx2/drive_c")).unwrap();
        assert!(set_path(&mut state, &state_file, Setting::Prefix, Some(dir.path().join("pfx2"))).unwrap_err().to_string().contains("1 game INI setting(s) from mods"), "a mod's INI settings in the prefix hold the prefix too");
    }

    #[test]
    fn the_seven_zip_choice_must_be_a_program_and_blank_goes_back_to_path() {
        let (dir, mut state, state_file) = setup("settings-7z");
        let not_program = dir.write("tools/readme.txt", b"x");
        assert!(set_path(&mut state, &state_file, Setting::SevenZip, Some(not_program)).unwrap_err().to_string().contains("not an executable"));
        let program = dir.write("tools/7zz", b"#!/bin/sh\n");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        set_path(&mut state, &state_file, Setting::SevenZip, Some(program.clone())).unwrap();
        assert_eq!(archive::archive_tool(state.seven_zip.as_deref()), Some(program.clone()));
        let shown = values(&state, &state_file).into_iter().find(|(setting, _)| *setting == Setting::SevenZip).unwrap().1;
        assert_eq!(shown, program.display().to_string());
        assert_eq!(set_path(&mut state, &state_file, Setting::SevenZip, None).unwrap(), "7-Zip is found on PATH again");
        assert_eq!(state.seven_zip, None);
    }

    #[test]
    fn upkeep_empties_the_trash_keeps_the_newest_deploy_backups_and_clears_the_log() {
        let (dir, mut state, state_file) = setup("settings-upkeep");
        dir.write("state/f76-manager-trash/Old-1/a.txt", b"12345");
        dir.write("state/f76-manager-trash/Old-2/b.txt", b"678");
        for stamp in 1..=12 { dir.write(&format!("state/Backups/deploy-{stamp}/x.nif"), b"x"); }
        dir.write("state/Backups/ini-5-Fallout76Custom.ini.bak", b"ini");
        activity::record(&state_file, "Deploy", true, "ok");
        let shown = values(&state, &state_file);
        assert_eq!(shown.iter().find(|(setting, _)| *setting == Setting::EmptyTrash).unwrap().1, "2 item(s), 8 B");
        assert_eq!(shown.iter().find(|(setting, _)| *setting == Setting::PruneBackups).unwrap().1, "12 deployment backup(s), 12 B");
        assert_eq!(run(&mut state, &state_file, Setting::EmptyTrash).unwrap(), "Emptied the Trash: deleted 2 item(s), 8 B");
        assert!(trash_items(&state_file).is_empty());
        assert!(run(&mut state, &state_file, Setting::PruneBackups).unwrap().starts_with("Removed 2 old deployment backup(s)"));
        assert!(!dir.path().join("state/Backups/deploy-1").exists() && !dir.path().join("state/Backups/deploy-2").exists() && dir.path().join("state/Backups/deploy-3").exists());
        assert!(dir.path().join("state/Backups/ini-5-Fallout76Custom.ini.bak").exists(), "INI backups are not touched");
        run(&mut state, &state_file, Setting::ClearActivity).unwrap();
        assert_eq!(activity::recent(&state_file, 10).iter().map(|entry| entry.detail.as_str()).collect::<Vec<_>>(), ["Cleared the activity log"], "the clear itself is the first new entry");
    }

    #[test]
    fn reset_rediscovers_paths_and_restores_defaults_but_keeps_mods_and_profiles() {
        let (dir, mut state, state_file) = setup("settings-reset");
        let found = game(&dir, "found");
        state.virtual_mode = false; state.theme_id = "amber".into(); state.groups = vec!["Keep".into()];
        state.profiles.push(crate::Profile { name: "Mine".into(), enabled: vec![], groups: Vec::new(), order: vec![], settings: None, branch: None });
        let message = run_with(&mut state, &state_file, Setting::Reset, &|| (Some(found.clone()), None)).unwrap();
        assert!(message.starts_with("Settings reset:") && message.contains("prefix not found"), "{message}");
        assert!(state.virtual_mode && state.theme_id.is_empty() && state.game_dir == Some(found));
        assert_eq!((state.groups.len(), state.profiles.len()), (1, 1));
        assert!(run(&mut state, &state_file, Setting::GameDir).unwrap_err().to_string().contains("takes a path"));
    }

    #[test]
    fn switching_the_deployment_mode_queues_a_deploy_when_files_are_deployed() {
        let (_dir, mut state, state_file) = setup("settings-mode");
        assert_eq!(run(&mut state, &state_file, Setting::DeployMode).unwrap(), "Deployment mode: copies; applies on the next deploy");
        assert!(!state.virtual_mode && !state.deployment_pending, "nothing deployed, nothing to redo");
        run(&mut state, &state_file, Setting::DeployMode).unwrap();
        assert!(state.virtual_mode);
    }
}
