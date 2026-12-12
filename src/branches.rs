//! Live and PTS branches. The original F76Manager keeps separate INI snapshots for the two and swaps them, because on Windows both
//! read the same `Documents/My Games/Fallout 76`. Under Proton each Steam app has its own prefix, so the INI files are already
//! separate; what has to be kept apart here is the manager's own record of each install: its game folder, its prefix, the files
//! deployed into it and the BA2 aliases written to its INI lists. Switching parks the active branch's record and brings back the
//! other one's (found through Steam the first time), so each install keeps its own deployment and nothing is lost when switching.
//! The mod library, load order, groups and profiles are shared by both branches.

use crate::tr;
use crate::{deploy, launch::{self, Branch}, shared_config, DeployedFile, State};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Everything the manager keeps per install, for the branch that is not active.
#[derive(Clone, Serialize, Deserialize)]
pub struct Parked {
    /// Steam installation represented by this record.
    pub branch: Branch,
    /// Saved game directory for this branch.
    pub game_dir: Option<PathBuf>,
    /// Saved Wine or Proton prefix for this branch.
    pub prefix: Option<PathBuf>,
    /// Manager-owned files tracked for this installation.
    #[serde(default)] pub deployed_files: Vec<DeployedFile>,
    /// Short archive aliases tracked for INI synchronization.
    #[serde(default)] pub managed_archive_aliases: Vec<String>,
    /// Original archive filenames tracked for INI reconciliation.
    #[serde(default)] pub managed_source_archive_names: Vec<String>,
    /// Whether deployment changes are queued for this branch.
    #[serde(default)] pub deployment_pending: bool,
    /// The game INI keys mods' snippets set in this install's prefix, with their previous values (see [`crate::merge`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub ini_merges: Vec<crate::merge::IniMerge>,
}

impl Parked {
    /// A record for an install the manager has not deployed into.
    pub fn empty(branch: Branch) -> Self {
        Self { branch, game_dir: None, prefix: None, deployed_files: Vec::new(), managed_archive_aliases: Vec::new(), managed_source_archive_names: Vec::new(), deployment_pending: false, ini_merges: Vec::new() }
    }
    fn take_from(state: &mut State, branch: Branch) -> Self {
        Self {
            branch, game_dir: state.game_dir.take(), prefix: state.prefix.take(), deployed_files: std::mem::take(&mut state.deployed_files),
            managed_archive_aliases: std::mem::take(&mut state.managed_archive_aliases), managed_source_archive_names: std::mem::take(&mut state.managed_source_archive_names),
            deployment_pending: state.deployment_pending, ini_merges: std::mem::take(&mut state.ini_merges),
        }
    }
    fn restore_into(self, state: &mut State) {
        state.game_dir = self.game_dir; state.prefix = self.prefix; state.deployed_files = self.deployed_files;
        state.managed_archive_aliases = self.managed_archive_aliases; state.managed_source_archive_names = self.managed_source_archive_names;
        state.deployment_pending = self.deployment_pending; state.ini_merges = self.ini_merges;
    }
}

/// The branch of the configured game folder, read from Steam's app manifests.
pub fn active(state: &State) -> Result<Branch> { launch::detect_branch(&launch::install_root(state)?) }

/// Whether `branch`'s paths are the ones in use (a game folder that is not a Steam install counts as Live).
pub fn is_active(state: &State, branch: Branch) -> bool { active(state).map_or(branch == Branch::Live, |active| active == branch) }

/// The game folder and prefix of `branch`: the ones in use when it is active, else its parked record (none until it was used or set).
pub fn paths(state: &State, branch: Branch) -> (Option<PathBuf>, Option<PathBuf>) {
    if is_active(state, branch) { return (state.game_dir.clone(), state.prefix.clone()); }
    state.parked_branches.iter().find(|parked| parked.branch == branch).map_or((None, None), |parked| (parked.game_dir.clone(), parked.prefix.clone()))
}

/// The other branch: Live for PTS and PTS for Live.
pub fn other(branch: Branch) -> Branch { match branch { Branch::Live => Branch::Pts, Branch::Pts => Branch::Live } }

/// Make `to` the active branch. Its parked record is restored, or, the first time, its install and prefix are found through Steam
/// with `find(app_id)`. A deploy is queued when the enabled mods no longer match what was deployed into that install.
pub fn switch(state: &mut State, state_file: &Path, to: Branch, find: impl Fn(u32) -> Option<(PathBuf, Option<PathBuf>)>) -> Result<String> {
    let result = switch_unlogged(state, state_file, to, find);
    crate::activity::logged(state_file, "Switch branch", result, |value| value.clone())
}
fn switch_unlogged(state: &mut State, state_file: &Path, to: Branch, find: impl Fn(u32) -> Option<(PathBuf, Option<PathBuf>)>) -> Result<String> {
    let from = active(state).context(tr!("switching branches needs a Steam install of Fallout 76 as the game folder"))?;
    if from == to { return Ok(tr!("Already on {name}", name = to.name())); }
    let before = state.clone_branch_fields();
    let incoming = match state.parked_branches.iter().position(|parked| parked.branch == to) {
        // a record set up in Settings may lack the game folder (or the prefix): Steam fills in what is missing
        Some(index) if state.parked_branches[index].game_dir.is_none() => {
            let (game, prefix) = find(to.app_id()).with_context(|| format!("Fallout 76 {} is not installed in any Steam library", to.name()))?;
            let mut parked = state.parked_branches.remove(index);
            parked.game_dir = Some(game);
            if parked.prefix.is_none() { parked.prefix = prefix; }
            parked
        }
        Some(index) => state.parked_branches.remove(index),
        None => {
            let (game, prefix) = find(to.app_id()).with_context(|| format!("Fallout 76 {} is not installed in any Steam library", to.name()))?;
            Parked { game_dir: Some(game), prefix, ..Parked::empty(to) }
        }
    };
    let outgoing = Parked::take_from(state, from);
    state.parked_branches.retain(|parked| parked.branch != from);
    state.parked_branches.push(outgoing);
    incoming.restore_into(state);
    if deploy::preview(state).map_or(true, |preview| !preview.is_empty()) { state.deployment_pending = true; }
    if let Err(error) = state.save_to(state_file) { state.restore_branch_fields(before); return Err(error); }
    let prefix = match &state.prefix { Some(prefix) => tr!("prefix {prefix}", prefix = prefix.display()), None => "no prefix yet (start the game once through Steam to create it)".into() };
    let deploy = if state.deployment_pending { tr!("; deploy to bring it in step with your enabled mods") } else { "" };
    Ok(tr!("Switched to {name} ({path}, {prefix}){deploy}", prefix, deploy, name = to.name(), path = state.game_dir.as_deref().map(|path| path.display().to_string()).unwrap_or_default()))
}

/// Set the game folder or prefix of the branch that is not active (its parked record is made if needed). The folder must be that
/// branch's install; nothing may be deployed into it, since the manager would lose track of those files.
pub fn set_inactive_paths(state: &mut State, branch: Branch, game_dir: Option<Option<PathBuf>>, prefix: Option<Option<PathBuf>>) -> Result<()> {
    if let Some(Some(game)) = &game_dir {
        let found = launch::detect_branch(game).with_context(|| tr!("{path} is not a Steam install of Fallout 76", path = game.display()))?;
        anyhow::ensure!(found == branch, "{}", tr!("{path} is the {found} install, not {wanted}", path = game.display(), found = found.name(), wanted = branch.name()));
    }
    let index = match state.parked_branches.iter().position(|parked| parked.branch == branch) {
        Some(index) => index,
        None => { state.parked_branches.push(Parked::empty(branch)); state.parked_branches.len() - 1 }
    };
    let parked = &mut state.parked_branches[index];
    anyhow::ensure!(parked.deployed_files.is_empty(), "{}", tr!("{count} file(s) are deployed into the {name} install; switch to it and undeploy them first", count = parked.deployed_files.len(), name = branch.name()));
    if let Some(game) = game_dir { parked.game_dir = game; }
    if let Some(prefix) = prefix { parked.prefix = prefix; }
    // a record with nothing in it is the same as none: found through Steam at the next switch
    if parked.game_dir.is_none() && parked.prefix.is_none() { state.parked_branches.remove(index); }
    Ok(())
}

/// Switch with Steam discovery on this machine.
pub fn switch_here(state: &mut State, state_file: &Path, to: Branch) -> Result<String> { switch(state, state_file, to, shared_config::steam_install) }

/// What is needed to put the branch fields back after a failed save.
pub struct BranchFields(Option<PathBuf>, Option<PathBuf>, Vec<DeployedFile>, Vec<String>, Vec<String>, bool, Vec<Parked>, Vec<crate::merge::IniMerge>);
impl State {
    fn clone_branch_fields(&self) -> BranchFields {
        BranchFields(self.game_dir.clone(), self.prefix.clone(), self.deployed_files.clone(), self.managed_archive_aliases.clone(), self.managed_source_archive_names.clone(), self.deployment_pending, self.parked_branches.clone(), self.ini_merges.clone())
    }
    fn restore_branch_fields(&mut self, fields: BranchFields) {
        let BranchFields(game_dir, prefix, deployed, aliases, sources, pending, parked, merges) = fields;
        self.ini_merges = merges;
        (self.game_dir, self.prefix, self.deployed_files, self.managed_archive_aliases, self.managed_source_archive_names, self.deployment_pending, self.parked_branches) = (game_dir, prefix, deployed, aliases, sources, pending, parked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ArchiveList, ModEntry};
    use std::fs;

    const LIVE: &str = "steamapps/common/Fallout76";
    const PTS: &str = "steamapps/common/Fallout 76 Playtest";

    fn installs(dir: &TempDir) -> impl Fn(u32) -> Option<(PathBuf, Option<PathBuf>)> + '_ {
        dir.write("steamapps/appmanifest_1151340.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout76\"\n}\n");
        dir.write("steamapps/appmanifest_1836200.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout 76 Playtest\"\n}\n");
        for at in [LIVE, PTS] { fs::create_dir_all(dir.path().join(at).join("Data")).unwrap(); }
        fs::create_dir_all(dir.path().join("steamapps/compatdata/1836200/pfx/drive_c")).unwrap();
        move |app_id| match app_id { 1836200 => Some((dir.path().join(PTS), Some(dir.path().join("steamapps/compatdata/1836200/pfx")))), _ => None }
    }
    fn on_live(dir: &TempDir) -> State {
        dir.write("lib/Rocks/Meshes/rock.nif", b"mesh");
        let rocks = ModEntry { name: "Rocks".into(), source: dir.path().join("lib/Rocks"), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index };
        State { game_dir: Some(dir.path().join(LIVE)), prefix: Some(dir.path().join("live-pfx")), mods: vec![rocks], ..State::default() }
    }

    #[test]
    fn the_game_ini_keys_mods_set_stay_with_the_install_whose_prefix_has_them() {
        let dir = TempDir::new("branches-ini-merges");
        let find = installs(&dir);
        let state_file = dir.path().join("state/state.json");
        let mut state = on_live(&dir);
        let live_record = crate::merge::IniMerge { file: "Fallout76Custom.ini".into(), section: "Display".into(), key: "fGamma".into(), value: "1.4".into(), previous: Some("1.0".into()), owner: "Bright".into() };
        state.ini_merges = vec![live_record.clone()];
        switch(&mut state, &state_file, Branch::Pts, &find).unwrap();
        assert!(state.ini_merges.is_empty(), "the PTS prefix has none of Live's mod settings");
        assert_eq!(state.parked_branches[0].ini_merges, std::slice::from_ref(&live_record));
        switch(&mut state, &state_file, Branch::Live, &find).unwrap();
        assert_eq!(state.ini_merges, [live_record], "back on Live, its records can undo its keys again");
    }

    #[test]
    fn each_branch_keeps_its_own_install_prefix_and_deployment() {
        let dir = TempDir::new("branches");
        let find = installs(&dir);
        let state_file = dir.path().join("state/state.json");
        let mut state = on_live(&dir);
        deploy::deploy(&mut state, &state_file).unwrap();
        assert_eq!(active(&state).unwrap(), Branch::Live);

        let message = switch(&mut state, &state_file, Branch::Pts, &find).unwrap();
        assert!(message.starts_with("Switched to PTS") && message.ends_with("deploy to bring it in step with your enabled mods"), "{message}");
        assert_eq!(active(&state).unwrap(), Branch::Pts);
        assert_eq!(state.prefix, Some(dir.path().join("steamapps/compatdata/1836200/pfx")));
        assert!(state.deployed_files.is_empty() && state.deployment_pending, "the PTS has nothing deployed yet");
        deploy::deploy(&mut state, &state_file).unwrap();
        assert!(dir.path().join(PTS).join("Data/Meshes/rock.nif").exists());

        let message = switch(&mut state, &state_file, Branch::Live, &find).unwrap();
        assert!(message.starts_with("Switched to Live") && !message.contains("deploy to"), "Live is still in step: {message}");
        assert_eq!((state.prefix.clone(), state.deployed_files.len()), (Some(dir.path().join("live-pfx")), 1), "Live's record came back");
        deploy::undeploy(&mut state, &state_file).unwrap();
        assert!(!dir.path().join(LIVE).join("Data/Meshes/rock.nif").exists());
        assert!(dir.path().join(PTS).join("Data/Meshes/rock.nif").exists(), "undeploying Live leaves the PTS alone");

        let saved: State = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(saved.parked_branches.len(), 1);
        assert_eq!((saved.parked_branches[0].branch, saved.parked_branches[0].deployed_files.len()), (Branch::Pts, 1));
    }

    #[test]
    fn switching_to_the_active_branch_or_an_uninstalled_one_changes_nothing() {
        let dir = TempDir::new("branches-noop");
        let state_file = dir.path().join("state/state.json");
        fs::create_dir_all(dir.path().join(LIVE).join("Data")).unwrap();
        let mut state = on_live(&dir);
        assert_eq!(switch(&mut state, &state_file, Branch::Live, |_| None).unwrap(), "Already on Live");
        let error = switch(&mut state, &state_file, Branch::Pts, |_| None).unwrap_err().to_string();
        assert!(error.contains("PTS is not installed"), "{error}");
        assert_eq!(state.game_dir, Some(dir.path().join(LIVE)));
        assert!(state.parked_branches.is_empty() && !state_file.exists());
    }

    #[test]
    fn a_game_folder_outside_steam_cannot_switch() {
        let dir = TempDir::new("branches-nonsteam");
        let mut state = State { game_dir: Some(dir.path().join("Games/Fallout76")), ..State::default() };
        assert!(switch(&mut state, &dir.path().join("state.json"), Branch::Pts, |_| None).unwrap_err().to_string().contains("needs a Steam install"));
    }

    #[test]
    fn a_failed_save_puts_the_active_branch_back() {
        let dir = TempDir::new("branches-savefail");
        let find = installs(&dir);
        let mut state = on_live(&dir);
        dir.write("blocker", b"a file where the state folder should be");
        assert!(switch(&mut state, &dir.path().join("blocker/state.json"), Branch::Pts, &find).is_err());
        assert_eq!((state.game_dir.clone(), state.prefix.clone()), (Some(dir.path().join(LIVE)), Some(dir.path().join("live-pfx"))));
        assert!(state.parked_branches.is_empty());
    }
}
