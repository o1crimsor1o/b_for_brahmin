//! Launching the game, as the original F76Manager does: deploy whatever is queued, then start Fallout 76 through Steam. Whether the
//! configured install is the Live game or the Public Test Server is read from Steam's app manifests, so the game that starts is the one
//! that was just deployed into. Both frontends call [`launch`], and the program that is run is passed in so tests never start Steam.

use crate::tr;
use crate::{deploy::{self, DeployReport}, shared_config::manifest_install_dir, State};
use anyhow::{Context, Result};
use std::{ffi::OsStr, path::{Path, PathBuf}, process::{Command, Stdio}};

/// Which Steam app the configured game folder belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Branch {
    /// Public game installation.
    Live,
    /// Public Test Server installation.
    Pts,
}

impl Branch {
    /// Supported Steam installations in UI order.
    pub const ALL: [Branch; 2] = [Branch::Live, Branch::Pts];
    /// Return the Steam application ID for the branch.
    pub fn app_id(self) -> u32 { match self { Self::Live => 1151340, Self::Pts => 1836200 } }
    /// Return the branch label used in the interface.
    pub fn name(self) -> &'static str { match self { Self::Live => "Live", Self::Pts => "PTS" } }
    /// The URL Steam handles to start the game.
    pub fn steam_url(self) -> String { format!("steam://rungameid/{}", self.app_id()) }
}

/// The install folder (the one holding `Fallout76.exe`), whether the configured path is that folder or its `Data` folder.
pub fn install_root(state: &State) -> Result<PathBuf> {
    let data = state.data_dir()?;
    data.parent().map(Path::to_path_buf).context(tr!("the game folder has no parent folder"))
}


/// Work out whether `root` is the Live game or the PTS from the app manifests in its Steam library (`steamapps/common/<installdir>`).
/// A Steam library folder without a matching manifest counts as Live; a folder outside any Steam library is not a Steam install.
pub fn detect_branch(root: &Path) -> Result<Branch> {
    let folder = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let common = root.parent().filter(|parent| parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("common")));
    let steamapps = common.and_then(Path::parent).filter(|parent| parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("steamapps")));
    let steamapps = steamapps.with_context(|| format!("{} is not inside a Steam library (steamapps/common), so it cannot be started through Steam; start it from its own launcher", root.display()))?;
    for branch in [Branch::Pts, Branch::Live] {
        let manifest = steamapps.join(format!("appmanifest_{}.acf", branch.app_id()));
        if manifest_install_dir(&manifest).is_some_and(|dir| dir.eq_ignore_ascii_case(&folder)) { return Ok(branch); }
    }
    Ok(Branch::Live)
}

/// The Steam build id of the install at `root` (the folder holding `Fallout76.exe`), from its app manifest. `None` outside Steam.
pub fn build_id(root: &Path) -> Option<String> {
    let branch = detect_branch(root).ok()?;
    let steamapps = root.parent()?.parent()?;
    crate::shared_config::manifest_field(&steamapps.join(format!("appmanifest_{}.acf", branch.app_id())), "buildid")
}

/// The first executable called `name` in a `PATH`-style list of folders.
pub fn find_program(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var).map(|dir| dir.join(name)).find(|candidate| crate::archive::is_executable(candidate))
}

/// The command that hands `url` to Steam: the `steam` client when it is on `PATH`, otherwise `xdg-open`, which reaches Flatpak and
/// other Steam installs through their registered `steam://` handler.
pub fn steam_command(url: &str, path_var: &OsStr) -> Result<(PathBuf, Vec<String>)> {
    let program = ["steam", "xdg-open"].into_iter().find_map(|name| find_program(name, path_var));
    let program = program.context(tr!("neither `steam` nor `xdg-open` was found on PATH, so Steam cannot be asked to start the game"))?;
    Ok((program, vec![url.to_string()]))
}

/// Start `program` without tying it to this process: no inherited terminal (the TUI owns it), and reaped in the background so it
/// never lingers as a zombie. Steam keeps running after the manager quits.
pub fn spawn_detached(program: &Path, args: &[String]) -> Result<()> {
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        .with_context(|| format!("could not run {}", program.display()))?;
    std::thread::spawn(move || { let _ = child.wait(); });
    Ok(())
}

/// Result of preparing and starting the requested installation.
#[derive(Debug)]
pub struct LaunchReport {
    /// Branch requested from Steam.
    pub branch: Branch,
    /// Deployment report when launch first applied pending changes.
    pub deployed: Option<DeployReport>,
    /// The launch setup (profile) loaded first, if any.
    pub setup: Option<String>,
}
impl LaunchReport {
    /// Format a launch status message and include deployment details when available.
    pub fn summary(&self) -> String {
        let started = tr!("Asked Steam to start Fallout 76 ({name})", name = self.branch.name());
        let text = match &self.deployed { Some(report) => format!("{}. {started}", report.summary()), None => tr!("Deployment is up to date. {started}", started).to_string() };
        match &self.setup { Some(setup) => format!("{}: {text}", tr!("With {setup}", setup)), None => text }
    }
}

/// [`launch`] with a launch setup: the profile `setup` is loaded first (its enabled mods and load order, and its tweak and Pip-Boy
/// values), so the deploy before starting brings the game folder and the INI archive lists in line with it. `None` starts the current
/// setup. The choice is remembered for next time. Nothing is started when loading or deploying fails.
pub fn launch_setup(state: &mut State, state_file: &Path, setup: Option<&str>, run: impl FnOnce(&Path, &[String]) -> Result<()>) -> Result<LaunchReport> {
    let result = launch_setup_with_path(state, state_file, setup, &std::env::var_os("PATH").unwrap_or_default(), run);
    crate::activity::logged(state_file, "Launch", result, |value| value.summary())
}
fn launch_setup_with_path(state: &mut State, state_file: &Path, setup: Option<&str>, path_var: &OsStr, run: impl FnOnce(&Path, &[String]) -> Result<()>) -> Result<LaunchReport> {
    {
        state.launch_setup = setup.map(str::to_string);
        if let Some(name) = setup {
            crate::profiles::switch_for(state, state_file, name)?;
            let backups = state_file.parent().context(tr!("state directory missing"))?.join("Backups");
            let loaded = crate::profiles::load_profile(state, name, false, &backups)?;
            if let Some(error) = loaded.settings_error { anyhow::bail!("{}", tr!("could not apply the settings of {name}: {error}", name, error)); }
            state.deployment_pending |= loaded.mods.changed;
        }
        state.save_to(state_file)?;
        let mut report = launch_with_path(state, state_file, path_var, run)?;
        report.setup = setup.map(str::to_string);
        Ok(report)
    }
}

/// Deploy when anything is queued or the game folder is out of step with the enabled mods, then start the game through Steam with
/// `run(program, args)`. Nothing is started when the deploy fails, so the game never runs with a half-applied mod list.
pub fn launch(state: &mut State, state_file: &Path, run: impl FnOnce(&Path, &[String]) -> Result<()>) -> Result<LaunchReport> {
    let result = launch_unlogged(state, state_file, run);
    crate::activity::logged(state_file, "Launch", result, |value| value.summary())
}
fn launch_unlogged(state: &mut State, state_file: &Path, run: impl FnOnce(&Path, &[String]) -> Result<()>) -> Result<LaunchReport> {
    launch_with_path(state, state_file, &std::env::var_os("PATH").unwrap_or_default(), run)
}

fn launch_with_path(state: &mut State, state_file: &Path, path_var: &OsStr, run: impl FnOnce(&Path, &[String]) -> Result<()>) -> Result<LaunchReport> {
    let branch = detect_branch(&install_root(state)?)?;
    let (program, args) = steam_command(&branch.steam_url(), path_var)?;
    let needs_deploy = state.deployment_pending || deploy::preview(state).map_or(true, |preview| !preview.is_empty());
    let deployed = if needs_deploy { Some(deploy::deploy(state, state_file).context(tr!("deploy failed, so the game was not started"))?) } else { None };
    run(&program, &args)?;
    Ok(LaunchReport { branch, deployed, setup: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ArchiveList, ModEntry};
    use std::{cell::RefCell, fs, os::unix::fs::PermissionsExt};

    const LIVE: &str = "steamapps/common/Fallout76";
    const PTS: &str = "steamapps/common/Fallout 76 Playtest";

    fn manifest(dir: &TempDir, branch: Branch, installdir: &str) {
        dir.write(&format!("steamapps/appmanifest_{}.acf", branch.app_id()), format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{}\"\n\t\"installdir\"\t\t\"{installdir}\"\n}}\n", branch.app_id()).as_bytes());
    }
    fn fake_program(dir: &TempDir, name: &str) -> PathBuf {
        let path = dir.write(&format!("bin/{name}"), b"#!/bin/sh\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
    fn game(dir: &TempDir, at: &str) -> State {
        fs::create_dir_all(dir.path().join(at).join("Data")).unwrap();
        State { game_dir: Some(dir.path().join(at)), ..State::default() }
    }
    fn add_loose_mod(dir: &TempDir, state: &mut State, name: &str) {
        dir.write(&format!("lib/{name}/Meshes/{name}.nif"), b"mesh");
        let load_order = state.mods.len() + 1;
        state.mods.push(ModEntry { name: name.into(), source: dir.path().join(format!("lib/{name}")), enabled: true, load_order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        state.deployment_pending = true;
    }

    #[test]
    fn the_branch_comes_from_the_manifest_whose_installdir_is_the_game_folder() {
        let dir = TempDir::new("launch-branch");
        manifest(&dir, Branch::Live, "Fallout76");
        manifest(&dir, Branch::Pts, "Fallout 76 Playtest");
        assert_eq!(detect_branch(&dir.path().join(LIVE)).unwrap(), Branch::Live);
        assert_eq!(detect_branch(&dir.path().join(PTS)).unwrap(), Branch::Pts);
        assert_eq!(detect_branch(&dir.path().join("steamapps/common/fallout 76 playtest")).unwrap(), Branch::Pts, "Steam folder names are matched without case");
    }

    #[test]
    fn a_steam_library_without_manifests_is_live_and_a_folder_outside_steam_is_refused() {
        let dir = TempDir::new("launch-nomanifest");
        assert_eq!(detect_branch(&dir.path().join(LIVE)).unwrap(), Branch::Live);
        let error = detect_branch(&dir.path().join("Games/fallout76/drive_c/Fallout76")).unwrap_err().to_string();
        assert!(error.contains("not inside a Steam library"), "{error}");
    }

    #[test]
    fn the_build_id_comes_from_the_branchs_manifest() {
        let dir = TempDir::new("launch-build");
        dir.write("steamapps/appmanifest_1151340.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout76\"\n\t\"buildid\"\t\t\"26647506\"\n}\n");
        assert_eq!(build_id(&dir.path().join(LIVE)).as_deref(), Some("26647506"));
        assert_eq!(build_id(&dir.path().join("Games/Fallout76")), None, "no build id outside Steam");
    }

    #[test]
    fn urls_use_the_steam_app_ids() {
        assert_eq!(Branch::Live.steam_url(), "steam://rungameid/1151340");
        assert_eq!(Branch::Pts.steam_url(), "steam://rungameid/1836200");
    }

    #[test]
    fn steam_is_preferred_and_xdg_open_is_the_fallback() {
        let dir = TempDir::new("launch-path");
        let xdg = fake_program(&dir, "xdg-open");
        let path = dir.path().join("bin").into_os_string();
        assert_eq!(steam_command("steam://x", &path).unwrap(), (xdg, vec!["steam://x".to_string()]));
        let steam = fake_program(&dir, "steam");
        assert_eq!(steam_command("steam://x", &path).unwrap().0, steam);
        dir.write("other/steam", b"not executable");
        assert_eq!(find_program("steam", &dir.path().join("other").into_os_string()), None, "a file without the execute bit is not a program");
        assert!(steam_command("steam://x", OsStr::new("")).unwrap_err().to_string().contains("xdg-open"));
    }

    #[test]
    fn launching_deploys_what_is_queued_and_then_runs_steam_with_the_branch_url() {
        let dir = TempDir::new("launch-deploy");
        let steam = fake_program(&dir, "steam");
        manifest(&dir, Branch::Pts, "Fallout 76 Playtest");
        let mut state = game(&dir, PTS);
        add_loose_mod(&dir, &mut state, "Rocks");
        let state_file = dir.path().join("state/state.json");
        let ran = RefCell::new(None);
        let report = launch_with_path(&mut state, &state_file, &dir.path().join("bin").into_os_string(), |program, args| { *ran.borrow_mut() = Some((program.to_path_buf(), args.to_vec())); Ok(()) }).unwrap();
        assert_eq!(ran.into_inner(), Some((steam, vec!["steam://rungameid/1836200".to_string()])));
        assert!(dir.path().join(PTS).join("Data/Meshes/Rocks.nif").exists());
        assert!(!state.deployment_pending);
        assert!(report.summary().starts_with("Deployed 1 files") && report.summary().ends_with("(PTS)"), "{}", report.summary());
    }

    #[test]
    fn a_launch_setup_loads_its_profile_and_deploys_before_starting() {
        let dir = TempDir::new("launch-setup");
        fake_program(&dir, "steam");
        manifest(&dir, Branch::Live, "Fallout76");
        let mut state = game(&dir, LIVE);
        add_loose_mod(&dir, &mut state, "Rocks");
        let state_file = dir.path().join("state/state.json");
        crate::profiles::save_profile(&mut state, "With rocks", false).unwrap();
        state.mods[0].enabled = false;
        crate::profiles::save_profile(&mut state, "No mods", false).unwrap();
        let path = dir.path().join("bin").into_os_string();
        let report = launch_setup_with_path(&mut state, &state_file, Some("With rocks"), &path, |_, _| Ok(())).unwrap();
        assert!(state.mods[0].enabled && dir.path().join(LIVE).join("Data/Meshes/Rocks.nif").exists(), "the profile's mods are deployed");
        assert!(report.summary().starts_with("With With rocks: Deployed 1 files"), "{}", report.summary());
        assert_eq!(state.launch_setup.as_deref(), Some("With rocks"), "the choice is remembered");
        launch_setup_with_path(&mut state, &state_file, Some("No mods"), &path, |_, _| Ok(())).unwrap();
        assert!(!state.mods[0].enabled && !dir.path().join(LIVE).join("Data/Meshes/Rocks.nif").exists(), "switching setups takes the mods out again");
        let started = RefCell::new(false);
        assert!(launch_setup_with_path(&mut state, &state_file, Some("Gone"), &path, |_, _| { *started.borrow_mut() = true; Ok(()) }).is_err());
        assert!(!started.into_inner(), "an unknown setup starts nothing");
        launch_setup_with_path(&mut state, &state_file, None, &path, |_, _| Ok(())).unwrap();
        assert_eq!(state.launch_setup, None);
    }

    #[test]
    fn an_up_to_date_deployment_is_not_redone() {
        let dir = TempDir::new("launch-uptodate");
        fake_program(&dir, "steam");
        let mut state = game(&dir, LIVE);
        add_loose_mod(&dir, &mut state, "Rocks");
        let state_file = dir.path().join("state/state.json");
        deploy::deploy(&mut state, &state_file).unwrap();
        let report = launch_with_path(&mut state, &state_file, &dir.path().join("bin").into_os_string(), |_, _| Ok(())).unwrap();
        assert!(report.deployed.is_none());
        assert_eq!(report.summary(), "Deployment is up to date. Asked Steam to start Fallout 76 (Live)");
    }

    #[test]
    fn a_failed_deploy_does_not_start_the_game() {
        let dir = TempDir::new("launch-fail");
        fake_program(&dir, "steam");
        let mut state = game(&dir, LIVE);
        add_loose_mod(&dir, &mut state, "Rocks");
        dir.write(&format!("{LIVE}/Data/Meshes/Rocks.nif"), b"someone else's file");
        let started = RefCell::new(false);
        let error = launch_with_path(&mut state, &dir.path().join("state/state.json"), &dir.path().join("bin").into_os_string(), |_, _| { *started.borrow_mut() = true; Ok(()) }).unwrap_err();
        assert!(format!("{error:#}").contains("the game was not started"), "{error:#}");
        assert!(!started.into_inner());
    }

    #[test]
    fn nothing_is_deployed_when_steam_cannot_be_found() {
        let dir = TempDir::new("launch-nosteam");
        let mut state = game(&dir, LIVE);
        add_loose_mod(&dir, &mut state, "Rocks");
        assert!(launch_with_path(&mut state, &dir.path().join("state/state.json"), OsStr::new(""), |_, _| Ok(())).is_err());
        assert!(state.deployment_pending && !dir.path().join(LIVE).join("Data/Meshes/Rocks.nif").exists());
    }
}
