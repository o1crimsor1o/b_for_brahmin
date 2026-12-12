//! Profiles: named snapshots of which mods are enabled, their load order, and (as in the original F76Manager) the game settings:
//! the tweak values and Pip-Boy colors that were set in the INI files. Saving, loading, renaming and deleting all live here so the
//! TUI and the GUI behave identically.

use crate::tr;
use crate::{launch::Branch, pipboy::{PipboySession, Rgb, Target}, tweaks::{self, TweakSession, Value}, Profile, State};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::{Path, PathBuf}};

/// The settings part of a profile. Only options that were set in the INI files are stored; options a profile does not list are left
/// exactly as they are when it is loaded, so a profile never writes a value you did not choose.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileSettings {
    /// Tweak id to value (`true`, `"High"` or `50` in the JSON).
    #[serde(default)] pub tweaks: BTreeMap<String, Value>,
    /// Pip-Boy screen (`pipboy`, `quickboy`, `power_armor`) to `#RRGGBB`.
    #[serde(default)] pub pipboy: BTreeMap<String, String>,
}
impl ProfileSettings {
    /// Whether the profile has no stored tweak values or colors.
    pub fn is_empty(&self) -> bool { self.tweaks.is_empty() && self.pipboy.is_empty() }
}

const MAX_NAME_CHARS: usize = 60;

fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), "{}", tr!("a profile needs a name"));
    anyhow::ensure!(name.chars().count() <= MAX_NAME_CHARS, "profile names are limited to {MAX_NAME_CHARS} characters");
    anyhow::ensure!(!name.chars().any(char::is_control), "{}", tr!("profile names cannot contain control characters"));
    Ok(name.to_string())
}
pub(crate) fn position(state: &State, name: &str) -> Option<usize> { state.profiles.iter().position(|profile| profile.name.eq_ignore_ascii_case(name.trim())) }
/// "Profile 1", "Profile 2"... the first one not taken.
pub fn next_default_name(state: &State) -> String { (1..).map(|n| format!("Profile {n}")).find(|name| position(state, name).is_none()).expect("unbounded range") }

/// Read the settings currently set in the INI files of a prefix.
pub fn capture_settings(prefix: &Path) -> ProfileSettings {
    let tweak_session = TweakSession::load(prefix);
    let pipboy_session = PipboySession::load(prefix);
    ProfileSettings {
        tweaks: tweaks::CATALOG.iter().filter_map(|tweak| tweak_session.current(tweak.id).map(|value| (tweak.id.to_string(), value.clone()))).collect(),
        pipboy: Target::ALL.into_iter().filter_map(|target| pipboy_session.saved(target).map(|color| (target.slug().to_string(), color.to_hex()))).collect(),
    }
}

/// Result of saving a profile from the current setup.
#[derive(Debug)]
pub struct Saved {
    /// Name of the saved profile.
    pub name: String,
    /// Whether an existing profile was replaced.
    pub replaced: bool,
    /// Number of enabled mods in the snapshot.
    pub enabled: usize,
    /// Number of tweak values stored.
    pub tweaks: usize,
    /// Number of colors stored.
    pub colors: usize,
}
impl Saved {
    /// Format the saved profile's name and capture counts for display.
    pub fn summary(&self) -> String {
        let (name, enabled, tweaks, colors) = (&self.name, self.enabled, self.tweaks, self.colors);
        if self.replaced { tr!("Updated profile '{name}': {enabled} enabled mod(s), {tweaks} tweak(s), {colors} Pip-Boy color(s)", name, enabled, tweaks, colors) }
        else { tr!("Saved profile '{name}': {enabled} enabled mod(s), {tweaks} tweak(s), {colors} Pip-Boy color(s)", name, enabled, tweaks, colors) }
    }
}

/// Snapshot the current mods (and, when a prefix is set, the INI settings) as a profile. A blank `name` picks "Profile N".
/// An existing name is only replaced when `overwrite` is true, and the profile keeps its place in the list.
pub fn save_profile(state: &mut State, name: &str, overwrite: bool) -> Result<Saved> {
    let name = if name.trim().is_empty() { next_default_name(state) } else { clean_name(name)? };
    let existing = position(state, &name);
    anyhow::ensure!(existing.is_none() || overwrite, "a profile named '{}' already exists", state.profiles[existing.unwrap_or(0)].name);
    let settings = state.prefix.as_deref().map(capture_settings);
    let previous = existing.map(|index| &state.profiles[index]);
    let name = previous.map_or(name, |profile| profile.name.clone());
    let profile = Profile {
        name: name.clone(),
        enabled: state.mods.iter().filter(|entry| entry.enabled).filter(|entry| previous.is_none_or(|profile| {
            profile.enabled.contains(&entry.name) || !group_includes(profile, entry)
        })).map(|entry| entry.name.clone()).collect(),
        groups: existing.map_or_else(Vec::new, |index| state.profiles[index].groups.clone()),
        order: state.mods.iter().map(|entry| entry.name.clone()).collect(),
        settings,
        // an update keeps the install the profile is for
        branch: existing.and_then(|index| state.profiles[index].branch),
    };
    let saved = Saved { name, replaced: existing.is_some(), enabled: profile.enabled.len(), tweaks: profile.settings.as_ref().map_or(0, |s| s.tweaks.len()), colors: profile.settings.as_ref().map_or(0, |s| s.pipboy.len()) };
    match existing { Some(index) => state.profiles[index] = profile, None => state.profiles.push(profile) }
    Ok(saved)
}

/// Replace an existing profile with the current state.
pub fn update_profile(state: &mut State, name: &str) -> Result<Saved> {
    let index = position(state, name).with_context(|| format!("no profile named '{name}'"))?;
    let existing = state.profiles[index].name.clone();
    save_profile(state, &existing, true)
}

/// Rename a profile in memory after checking the new name.
pub fn rename_profile(state: &mut State, name: &str, new_name: &str) -> Result<()> {
    let index = position(state, name).with_context(|| format!("no profile named '{name}'"))?;
    let new_name = clean_name(new_name)?;
    anyhow::ensure!(position(state, &new_name).is_none_or(|other| other == index), tr!("a profile named '{new_name}' already exists"));
    if state.launch_setup.as_deref() == Some(state.profiles[index].name.as_str()) { state.launch_setup = Some(new_name.clone()); }
    state.profiles[index].name = new_name;
    Ok(())
}

/// Remove a named profile in memory and clear any launch selection that refers to it.
pub fn delete_profile(state: &mut State, name: &str) -> Result<()> {
    let index = position(state, name).with_context(|| format!("no profile named '{name}'"))?;
    if state.launch_setup.as_deref() == Some(state.profiles[index].name.as_str()) { state.launch_setup = None; }
    state.profiles.remove(index);
    Ok(())
}

/// The install a profile is for, as shown: Live, PTS, or either.
pub fn branch_label(branch: Option<Branch>) -> &'static str { match branch { Some(branch) => branch.name(), None => tr!("either install") } }
/// The next choice when cycling a profile's install: either, Live, PTS.
pub fn next_branch(branch: Option<Branch>) -> Option<Branch> { match branch { None => Some(Branch::Live), Some(Branch::Live) => Some(Branch::Pts), Some(Branch::Pts) => None } }
/// Choose the install a profile is for (`None`: whichever is active when it is loaded).
pub fn set_branch(state: &mut State, name: &str, branch: Option<Branch>) -> Result<String> {
    let index = position(state, name).with_context(|| format!("no profile named '{name}'"))?;
    state.profiles[index].branch = branch;
    Ok(tr!("{name} is now for {install}", name = state.profiles[index].name, install = branch_label(branch)))
}

/// Before a profile is loaded: switch to the install it is for, if that is not the active one. Returns what the switch did.
pub fn switch_for(state: &mut State, state_file: &Path, name: &str) -> Result<Option<String>> {
    let index = position(state, name).with_context(|| format!("no profile named '{name}'"))?;
    let Some(wanted) = state.profiles[index].branch else { return Ok(None) };
    let active = crate::branches::active(state).with_context(|| tr!("{name} is for {install}, but the game folder is not a Steam install of Fallout 76", name, install = wanted.name()))?;
    if active == wanted { return Ok(None); }
    Ok(Some(crate::branches::switch_here(state, state_file, wanted)?))
}

/// A profile enables its individually saved mods and the current membership of its groups.
pub fn includes(profile: &Profile, entry: &crate::ModEntry) -> bool {
    profile.enabled.contains(&entry.name) || group_includes(profile, entry)
}

fn group_includes(profile: &Profile, entry: &crate::ModEntry) -> bool {
    entry.group.as_ref().is_some_and(|group| profile.groups.iter().any(|saved| saved.eq_ignore_ascii_case(group)))
}

/// Replace a profile's groups and restore the original selection if persisting fails.
pub fn set_groups(state: &mut State, state_file: &Path, profile: &str, groups: &std::collections::BTreeSet<String>) -> Result<String> {
    let index = position(state, profile).context(tr!("that profile no longer exists"))?;
    let selected: Vec<_> = state.groups.iter().filter(|group| groups.contains(*group)).cloned().collect();
    anyhow::ensure!(selected.len() == groups.len(), "{}", tr!("that group no longer exists"));
    let previous = std::mem::replace(&mut state.profiles[index].groups, selected);
    if let Err(error) = state.save_to(state_file) {
        state.profiles[index].groups = previous;
        return Err(error);
    }
    Ok(tr!("Saved").into())
}

/// Result of applying a profile to the mod list in memory.
#[derive(Debug, Default)]
pub struct ModsOutcome {
    /// Number of mods enabled after applying the profile.
    pub enabled: usize,
    /// Names referenced by the profile that are missing from the library.
    pub missing: Vec<String>,
    /// Whether applying the profile changed the mod list.
    pub changed: bool,
}

/// Apply a profile's enabled mods and load order. Mods the profile does not list are disabled and placed last; mods it lists that no
/// longer exist are reported.
pub fn load_profile_mods(state: &mut State, name: &str) -> Result<ModsOutcome> {
    let profile = state.profiles[position(state, name).with_context(|| format!("no profile named '{name}'"))?].clone();
    let before = state.mods.iter().map(|entry| (entry.name.clone(), entry.enabled)).collect::<Vec<_>>();
    for entry in &mut state.mods { entry.enabled = includes(&profile, entry); }
    if !profile.order.is_empty() {
        // sort by the profile's saved order (stable, so unlisted mods keep their relative order at the end), then number 1..n
        state.mods.sort_by_key(|entry| profile.order.iter().position(|saved| saved == &entry.name).unwrap_or(usize::MAX));
    }
    for (index, entry) in state.mods.iter_mut().enumerate() { entry.load_order = index + 1; }
    let after = state.mods.iter().map(|entry| (entry.name.clone(), entry.enabled)).collect::<Vec<_>>();
    let missing = profile.enabled.iter().filter(|saved| !state.mods.iter().any(|entry| &entry.name == *saved)).cloned().collect::<Vec<_>>();
    let changed = before != after;
    if changed { state.deployment_pending = true; }
    Ok(ModsOutcome { enabled: state.mods.iter().filter(|entry| entry.enabled).count(), missing, changed })
}

/// Result of applying saved game INI settings.
#[derive(Debug, Default)]
pub struct SettingsOutcome {
    /// Number of saved tweaks applied.
    pub tweaks: usize,
    /// Number of saved colors applied.
    pub colors: usize,
    /// Settings skipped during application.
    pub skipped: Vec<String>,
    /// Paths of INI backups made while writing the settings.
    pub backups: Vec<PathBuf>,
}

/// Write a profile's settings into the INI files. Only values that differ from what is there are written, with a backup first.
/// Entries that no longer exist or are not valid (a tweak that was removed, a bad color) are skipped and listed.
pub fn apply_settings(prefix: &Path, settings: &ProfileSettings, backups_dir: &Path) -> Result<SettingsOutcome> {
    let mut outcome = SettingsOutcome::default();
    let mut tweak_session = TweakSession::load(prefix);
    for (id, value) in &settings.tweaks {
        if let Err(error) = tweak_session.set(id, value.clone()) { outcome.skipped.push(format!("{id}: {error:#}")); }
    }
    if tweak_session.pending_count() > 0 {
        let summary = tweak_session.save(backups_dir)?;
        outcome.tweaks = summary.applied;
        outcome.backups.extend(summary.backups);
    }
    let mut pipboy_session = PipboySession::load(prefix); // loaded after the tweak save so both see the same files
    for (slug, hex) in &settings.pipboy {
        match (Target::from_slug(slug), Rgb::parse_hex(hex)) {
            (Some(target), Ok(color)) => pipboy_session.set_color(target, color),
            (None, _) => outcome.skipped.push(tr!("{slug}: unknown Pip-Boy screen", slug)),
            (_, Err(error)) => outcome.skipped.push(format!("{slug}: {error:#}")),
        }
    }
    if pipboy_session.pending_count() > 0 {
        let summary = pipboy_session.save(backups_dir)?;
        outcome.colors = summary.applied;
        outcome.backups.extend(summary.backups);
    }
    Ok(outcome)
}

/// Result of loading the requested profile.
#[derive(Debug)]
pub struct LoadReport {
    /// Name of the loaded profile.
    pub name: String,
    /// Outcome of applying its mod selection and order.
    pub mods: ModsOutcome,
    /// `None` when settings were not applied (mods-only load, an old profile without settings, or no prefix set).
    pub settings: Option<SettingsOutcome>,
    /// Settings error recorded after the mod selection was applied.
    pub settings_error: Option<String>,
    /// Informational message when settings are left unapplied.
    pub settings_note: Option<&'static str>,
    /// Enabled mods changed while BA2s are deployed, so the frontend should run its deploy to keep the INI lists in step.
    pub redeploy: bool,
}
impl LoadReport {
    /// Summarize the mod and settings results for display.
    pub fn summary(&self) -> String {
        let mut text = tr!("Loaded profile '{name}': {enabled} enabled mod(s)", name = self.name, enabled = self.mods.enabled);
        if !self.mods.missing.is_empty() { text += &tr!(", {missing} saved mod(s) no longer exist ({missing2})", missing = self.mods.missing.len(), missing2 = self.mods.missing.join(", ")); }
        if let Some(settings) = &self.settings {
            text += &tr!(", {tweaks} tweak(s) and {colors} Pip-Boy color(s) written", tweaks = settings.tweaks, colors = settings.colors);
            if !settings.skipped.is_empty() { text += &tr!(", skipped: {skipped}", skipped = settings.skipped.join("; ")); }
        }
        if let Some(error) = &self.settings_error { text += &tr!(". Settings were not applied: {error}", error); }
        if let Some(note) = self.settings_note { text += &format!(". {note}"); }
        text
    }
}

/// Load a profile: its mods and load order, then (unless `mods_only`) its settings. Mods are always applied even if the settings fail.
pub fn load_profile(state: &mut State, name: &str, mods_only: bool, backups_dir: &Path) -> Result<LoadReport> {
    let canonical = state.profiles[position(state, name).with_context(|| format!("no profile named '{name}'"))?].name.clone();
    let settings = state.profiles[position(state, name).unwrap_or(0)].settings.clone();
    let mods = load_profile_mods(state, &canonical)?;
    let (mut applied, mut settings_error, mut settings_note) = (None, None, None);
    if !mods_only {
        match (&settings, state.prefix.as_deref()) {
            (Some(settings), Some(prefix)) => match apply_settings(prefix, settings, backups_dir) { Ok(outcome) => applied = Some(outcome), Err(error) => settings_error = Some(format!("{error:#}")) },
            (Some(_), None) => settings_note = Some(tr!("This profile has settings, but no Proton/Wine prefix is set, so they were not applied")),
            (None, _) => {}
        }
    }
    let redeploy = mods.changed && state.has_deployed_ba2();
    Ok(LoadReport { name: canonical, mods, settings: applied, settings_error, settings_note, redeploy })
}

/// One-line description for lists: `Base (3 enabled, 12 tweaks, 1 Pip-Boy color)`.
pub fn describe(profile: &Profile) -> String {
    let settings = match &profile.settings {
        Some(settings) => tr!("{tweaks} tweak(s), {pipboy} Pip-Boy color(s)", tweaks = settings.tweaks.len(), pipboy = settings.pipboy.len()),
        None => "no settings".to_string(),
    };
    let text = tr!("{name} ({enabled} enabled, {settings})", settings, name = profile.name, enabled = profile.enabled.len()).to_string();
    match profile.branch { Some(branch) => format!("{text} • {}", branch.name()), None => text }
}

/// What the user asked for on the Profiles page. Both frontends build one of these and hand it to [`perform`].
#[derive(Clone, Copy, Debug)]
pub enum Action<'a> {
    /// Capture the current setup under a new name.
    SaveNew(&'a str),
    /// Replace the named profile with the current setup.
    Update(&'a str),
    /// Rename the existing profile to the second name.
    Rename(&'a str, &'a str),
    /// Remove the named profile.
    Delete(&'a str),
    /// Apply a saved setup.
    Load {
        /// Name of the profile to apply.
        name: &'a str,
        /// Whether to leave saved game settings unapplied.
        mods_only: bool,
    },
    /// Associate the named profile with an optional installation branch.
    SetBranch(&'a str, Option<Branch>),
}

/// The kinds of profile action, for building UI. Frontends `match` on this without a wildcard arm, so a new kind cannot be forgotten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    /// Save under a new name.
    SaveNew,
    /// Replace an existing profile from the current setup.
    Update,
    /// Rename an existing profile.
    Rename,
    /// Delete an existing profile.
    Delete,
    /// Apply the saved mods and available game settings.
    Load,
    /// Apply the mod selection and order only.
    LoadModsOnly,
    /// Choose the installation associated with the profile.
    SetBranch,
}
impl ActionKind {
    /// All profile actions in menu order.
    pub const ALL: [ActionKind; 7] = [ActionKind::SaveNew, ActionKind::Update, ActionKind::Rename, ActionKind::Delete, ActionKind::Load, ActionKind::LoadModsOnly, ActionKind::SetBranch];
    /// Return the localized action label.
    pub fn label(self) -> &'static str {
        match self { Self::SaveNew => tr!("Save as new profile"), Self::Update => tr!("Update from current"), Self::Rename => tr!("Rename"), Self::Delete => tr!("Delete"), Self::Load => tr!("Load"), Self::LoadModsOnly => tr!("Load mods only"), Self::SetBranch => tr!("Live or PTS") }
    }
    /// Return the action's position in the menu.
    pub fn index(self) -> usize { match self { Self::SaveNew => 0, Self::Update => 1, Self::Rename => 2, Self::Delete => 3, Self::Load => 4, Self::LoadModsOnly => 5, Self::SetBranch => 6 } }
    /// Everything except saving a new profile works on an existing one.
    pub fn needs_existing_profile(self) -> bool { !matches!(self, Self::SaveNew) }
}
impl Action<'_> {
    /// Return the interface action kind corresponding to the request.
    pub fn kind(&self) -> ActionKind {
        match self { Action::SaveNew(_) => ActionKind::SaveNew, Action::Update(_) => ActionKind::Update, Action::Rename(..) => ActionKind::Rename, Action::Delete(_) => ActionKind::Delete, Action::Load { mods_only: false, .. } => ActionKind::Load, Action::Load { mods_only: true, .. } => ActionKind::LoadModsOnly, Action::SetBranch(..) => ActionKind::SetBranch }
    }
}

/// Result of executing a Profiles page action.
#[derive(Debug)]
pub struct Done {
    /// Display message describing the outcome.
    pub message: String,
    /// Enabled mods changed while BA2s are deployed: run the frontend's deploy.
    pub redeploy: bool,
    /// The INI files were written, so any open tweak or Pip-Boy editor holds stale values.
    pub ini_changed: bool,
}

/// Carry out an action on `state`. The caller saves the state file and, if asked, redeploys and refreshes its editors.
pub fn perform(state: &mut State, action: Action, backups_dir: &Path) -> Result<Done> {
    let done = |message: String| Done { message, redeploy: false, ini_changed: false };
    Ok(match action {
        Action::SaveNew(name) => done(save_profile(state, name, false)?.summary()),
        Action::Update(name) => done(update_profile(state, name)?.summary()),
        Action::Rename(name, new_name) => { rename_profile(state, name, new_name)?; done(tr!("Renamed profile '{name}' to '{new_name}'", name, new_name = new_name.trim())) }
        Action::Delete(name) => { delete_profile(state, name)?; done(tr!("Deleted profile '{name}'", name)) }
        Action::SetBranch(name, branch) => done(set_branch(state, name, branch)?),
        Action::Load { name, mods_only } => {
            let report = load_profile(state, name, mods_only, backups_dir)?;
            let ini_changed = report.settings.as_ref().is_some_and(|settings| settings.tweaks + settings.colors > 0);
            Done { message: report.summary(), redeploy: report.redeploy, ini_changed }
        }
    })
}

/// [`perform`] for the frontends: loading a profile first switches to the install it is for (see [`switch_for`]); backups go to the
/// state folder's `Backups`. Logged to the activity log.
pub fn perform_here(state: &mut State, state_file: &Path, action: Action) -> Result<Done> {
    let was_on: std::collections::HashSet<String> = state.mods.iter().filter(|entry| entry.enabled).map(|entry| entry.name.clone()).collect();
    let result = (|| -> Result<Done> {
        let switched = match action { Action::Load { name, .. } => switch_for(state, state_file, name)?, _ => None };
        let backups = state_file.parent().unwrap_or(Path::new(".")).join("Backups");
        let mut done = perform(state, action, &backups)?;
        if let Some(switched) = switched {
            done.message = format!("{switched}. {}", done.message);
            // another install has another prefix, so any open INI editor is stale; and its game folder needs this profile deployed
            done.ini_changed = true;
            done.redeploy = done.redeploy || state.deployment_pending;
        }
        Ok(done)
    })();
    // a load lists the mods it turned on and off
    let changes: Vec<String> = state.mods.iter().filter(|entry| entry.enabled != was_on.contains(&entry.name))
        .map(|entry| if entry.enabled { tr!("enabled {name}", name = entry.name).to_string() } else { tr!("disabled {name}", name = entry.name).to_string() }).collect();
    crate::activity::logged_with(state_file, "Profile", result, |done| (done.message.clone(), changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ini_docs::IniTarget, test_util::TempDir, ArchiveList, ModEntry};

    const INI_DIR: &str = "prefix/Documents/My Games/Fallout 76";
    fn mod_entry(name: &str, enabled: bool, order: usize) -> ModEntry { ModEntry { name: name.into(), source: PathBuf::from(format!("/lib/{name}")), enabled, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index } }
    fn state(mods: &[(&str, bool)]) -> State { State { mods: mods.iter().enumerate().map(|(i, (name, on))| mod_entry(name, *on, i + 1)).collect(), ..State::default() } }
    fn names(state: &State) -> Vec<&str> { state.mods.iter().map(|m| m.name.as_str()).collect() }
    fn enabled(state: &State) -> Vec<&str> { state.mods.iter().filter(|m| m.enabled).map(|m| m.name.as_str()).collect() }
    fn with_prefix(dir: &TempDir, state: &mut State) { std::fs::create_dir_all(dir.path().join("prefix/drive_c")).unwrap(); state.prefix = Some(dir.path().join("prefix")); }
    fn set_tweaks(dir: &TempDir, changes: &[(&str, Value)]) {
        let mut session = TweakSession::load(&dir.path().join("prefix"));
        for (id, value) in changes { session.set(id, value.clone()).unwrap(); }
        session.save(&dir.path().join("setup-backups")).unwrap();
    }
    fn ini(dir: &TempDir, file: &str) -> String { std::fs::read_to_string(dir.path().join(INI_DIR).join(file)).unwrap_or_default() }

    // ---- saving, naming, renaming, deleting

    #[test]
    fn saving_snapshots_enabled_mods_and_order_and_names_blank_ones_in_sequence() {
        let mut state = state(&[("a", true), ("b", false), ("c", true)]);
        let saved = save_profile(&mut state, "  ", false).unwrap();
        assert_eq!((saved.name.as_str(), saved.enabled, saved.replaced), ("Profile 1", 2, false));
        assert_eq!(state.profiles[0].enabled, vec!["a", "c"]);
        assert_eq!(state.profiles[0].order, vec!["a", "b", "c"]);
        assert!(state.profiles[0].settings.is_none(), "no prefix, so no settings to capture");
        assert_eq!(save_profile(&mut state, "", false).unwrap().name, "Profile 2");
        state.profiles[0].name = "Mine".into();
        assert_eq!(save_profile(&mut state, "", false).unwrap().name, "Profile 1", "the first free number is reused");
        assert_eq!(save_profile(&mut state, "  Ultra  ", false).unwrap().name, "Ultra", "names are trimmed");
    }

    #[test]
    fn names_are_validated_and_duplicates_need_an_explicit_overwrite_that_keeps_the_position() {
        let mut state = state(&[("a", true)]);
        save_profile(&mut state, "First", false).unwrap();
        save_profile(&mut state, "Second", false).unwrap();
        assert!(save_profile(&mut state, "first", false).unwrap_err().to_string().contains("already exists"), "case-insensitive");
        assert!(save_profile(&mut state, &"x".repeat(61), false).is_err());
        assert!(save_profile(&mut state, "bad\u{7}name", false).is_err());
        state.mods[0].enabled = false;
        let replaced = save_profile(&mut state, "FIRST", true).unwrap();
        assert!(replaced.replaced);
        assert_eq!(replaced.name, "First", "the stored spelling is kept");
        assert_eq!(state.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["First", "Second"], "position unchanged");
        assert!(state.profiles[0].enabled.is_empty());
    }

    #[test]
    fn update_rename_and_delete_work_by_name_and_report_unknown_names() {
        let mut state = state(&[("a", true), ("b", true)]);
        save_profile(&mut state, "One", false).unwrap();
        save_profile(&mut state, "Two", false).unwrap();
        state.mods[1].enabled = false;
        assert_eq!(update_profile(&mut state, "one").unwrap().enabled, 1);
        assert!(update_profile(&mut state, "nope").is_err());
        rename_profile(&mut state, "One", "Uno").unwrap();
        rename_profile(&mut state, "Uno", "UNO").unwrap();
        assert_eq!(state.profiles[0].name, "UNO", "renaming to a different case of itself is allowed");
        assert!(rename_profile(&mut state, "UNO", "two").unwrap_err().to_string().contains("already exists"));
        assert!(rename_profile(&mut state, "UNO", " ").is_err() && rename_profile(&mut state, "ghost", "x").is_err());
        delete_profile(&mut state, "uno").unwrap();
        assert_eq!(state.profiles.len(), 1);
        assert!(delete_profile(&mut state, "uno").is_err());
    }

    // ---- loading mods

    #[test]
    fn loading_restores_enabled_state_and_the_saved_load_order() {
        let mut state = state(&[("a", true), ("b", false), ("c", true)]);
        save_profile(&mut state, "Base", false).unwrap();
        // the user reorders and toggles things afterwards
        state.mods.reverse();
        for (i, entry) in state.mods.iter_mut().enumerate() { entry.load_order = i + 1; entry.enabled = !entry.enabled; }
        assert_eq!(names(&state), vec!["c", "b", "a"]);
        let outcome = load_profile_mods(&mut state, "base").unwrap();
        assert_eq!(names(&state), vec!["a", "b", "c"], "the saved order wins over the current load_order numbers");
        assert_eq!(state.mods.iter().map(|m| m.load_order).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(enabled(&state), vec!["a", "c"]);
        assert!(outcome.changed && state.deployment_pending && outcome.enabled == 2);
    }

    #[test]
    fn loading_puts_unlisted_mods_last_disabled_and_reports_mods_that_are_gone() {
        let mut state = state(&[("a", true), ("b", true), ("gone", true)]);
        save_profile(&mut state, "P", false).unwrap();
        state.mods.retain(|m| m.name != "gone");
        state.mods.insert(0, mod_entry("new", true, 1));
        let outcome = load_profile_mods(&mut state, "P").unwrap();
        assert_eq!(names(&state), vec!["a", "b", "new"]);
        assert_eq!(enabled(&state), vec!["a", "b"], "a mod added after the profile was saved is off");
        assert_eq!(outcome.missing, vec!["gone"]);
    }

    #[test]
    fn loading_an_identical_setup_changes_nothing_and_does_not_flag_a_redeploy() {
        let mut state = state(&[("a", true), ("b", false)]);
        save_profile(&mut state, "P", false).unwrap();
        state.deployment_pending = false;
        let outcome = load_profile_mods(&mut state, "P").unwrap();
        assert!(!outcome.changed && !state.deployment_pending);
        assert!(load_profile_mods(&mut state, "missing").is_err());
    }

    // ---- settings

    #[test]
    fn saving_with_a_prefix_captures_only_what_is_set_in_the_ini_files() {
        let dir = TempDir::new("profile-capture");
        let mut state = state(&[("a", true)]);
        with_prefix(&dir, &mut state);
        set_tweaks(&dir, &[("godrays", Value::Bool(false)), ("treedist", Value::Number(30000)), ("shadows", Value::choice("Ultra"))]);
        let mut colors = PipboySession::load(&dir.path().join("prefix"));
        colors.set_color(Target::Pipboy, Rgb::new(255, 182, 66));
        colors.save(&dir.path().join("setup-backups")).unwrap();

        let saved = save_profile(&mut state, "Look", false).unwrap();
        let settings = state.profiles[0].settings.clone().unwrap();
        assert_eq!(settings.tweaks.get("godrays"), Some(&Value::Bool(false)));
        assert_eq!(settings.tweaks.get("treedist"), Some(&Value::Number(30000)));
        assert_eq!(settings.tweaks.get("shadows"), Some(&Value::choice("Ultra")));
        assert!(!settings.tweaks.contains_key("grassfade"), "an option the INI never set is not stored");
        assert!(!settings.tweaks.contains_key("fov"), "so a profile never invents an FOV");
        assert_eq!(settings.pipboy.get("pipboy").map(String::as_str), Some("#FFB642"));
        assert!(!settings.pipboy.contains_key("quickboy"));
        assert_eq!(saved.colors, 1);
        assert!(saved.summary().contains("1 Pip-Boy color(s)"));
    }

    #[test]
    fn loading_a_profile_writes_its_settings_back_and_switching_between_two_profiles_works() {
        let dir = TempDir::new("profile-switch");
        let backups = dir.path().join("Backups");
        let mut state = state(&[("a", true)]);
        with_prefix(&dir, &mut state);
        set_tweaks(&dir, &[("godrays", Value::Bool(true)), ("treedist", Value::Number(50000)), ("fpscap", Value::choice("144"))]);
        save_profile(&mut state, "Pretty", false).unwrap();
        set_tweaks(&dir, &[("godrays", Value::Bool(false)), ("treedist", Value::Number(8000)), ("fpscap", Value::choice("60"))]);
        save_profile(&mut state, "Fast", false).unwrap();

        let report = load_profile(&mut state, "pretty", false, &backups).unwrap();
        let settings = report.settings.as_ref().unwrap();
        // godrays, treedist and fpscap, plus vsync: the frame rate cap writes iPresentInterval, so the snapshot captured it too
        assert_eq!((settings.tweaks, report.name.as_str()), (4, "Pretty"));
        assert!(!settings.backups.is_empty());
        let session = TweakSession::load(&dir.path().join("prefix"));
        assert_eq!((session.value("godrays"), session.value("treedist"), session.value("fpscap")), (Value::Bool(true), Value::Number(50000), Value::choice("144")));
        assert!(ini(&dir, "Fallout76Prefs.ini").contains("fTreeLoadDistance=50000.0000"));

        load_profile(&mut state, "Fast", false, &backups).unwrap();
        let session = TweakSession::load(&dir.path().join("prefix"));
        assert_eq!((session.value("godrays"), session.value("treedist"), session.value("fpscap")), (Value::Bool(false), Value::Number(8000), Value::choice("60")));
    }

    #[test]
    fn loading_pip_boy_colors_writes_both_ini_files() {
        let dir = TempDir::new("profile-colors");
        let mut state = state(&[("a", true)]);
        with_prefix(&dir, &mut state);
        state.profiles.push(Profile { name: "Amber".into(), enabled: vec![], groups: Vec::new(), order: vec![], settings: Some(ProfileSettings { tweaks: BTreeMap::new(), pipboy: [("quickboy".to_string(), "#FFB642".to_string())].into() }), branch: None });
        let report = load_profile(&mut state, "Amber", false, &dir.path().join("Backups")).unwrap();
        assert_eq!(report.settings.unwrap().colors, 1);
        for file in ["Fallout76Custom.ini", "Fallout76Prefs.ini"] { assert!(ini(&dir, file).contains("fQuickBoyEffectColorR=1.000"), "{file}"); }
    }

    #[test]
    fn applying_the_same_settings_twice_writes_nothing_the_second_time() {
        let dir = TempDir::new("profile-idempotent");
        let mut state = state(&[]);
        with_prefix(&dir, &mut state);
        set_tweaks(&dir, &[("godrays", Value::Bool(false))]);
        save_profile(&mut state, "P", false).unwrap();
        let backups = dir.path().join("Backups");
        let again = load_profile(&mut state, "P", false, &backups).unwrap().settings.unwrap();
        assert_eq!((again.tweaks, again.colors, again.backups.len()), (0, 0, 0));
        assert!(!backups.exists() || std::fs::read_dir(&backups).unwrap().count() == 0, "an unchanged INI is not backed up");
    }

    #[test]
    fn mods_only_loading_leaves_the_ini_files_alone() {
        let dir = TempDir::new("profile-mods-only");
        let mut state = state(&[("a", true)]);
        with_prefix(&dir, &mut state);
        set_tweaks(&dir, &[("godrays", Value::Bool(false))]);
        save_profile(&mut state, "P", false).unwrap();
        set_tweaks(&dir, &[("godrays", Value::Bool(true))]);
        let report = load_profile(&mut state, "P", true, &dir.path().join("Backups")).unwrap();
        assert!(report.settings.is_none());
        assert_eq!(TweakSession::load(&dir.path().join("prefix")).value("godrays"), Value::Bool(true));
    }

    #[test]
    fn invalid_or_obsolete_settings_are_skipped_and_listed_without_stopping_the_rest() {
        let dir = TempDir::new("profile-skip");
        let mut state = state(&[]);
        with_prefix(&dir, &mut state);
        let settings = ProfileSettings {
            tweaks: [("godrays".to_string(), Value::Bool(false)), ("removed_option".to_string(), Value::Bool(true)), ("shadows".to_string(), Value::choice("Insane")), ("treedist".to_string(), Value::Number(1))].into(),
            pipboy: [("pipboy".to_string(), "#GGGGGG".to_string()), ("hud".to_string(), "#FFFFFF".to_string())].into(),
        };
        state.profiles.push(Profile { name: "Old".into(), enabled: vec![], groups: Vec::new(), order: vec![], settings: Some(settings), branch: None });
        let report = load_profile(&mut state, "Old", false, &dir.path().join("Backups")).unwrap();
        let outcome = report.settings.as_ref().unwrap();
        assert_eq!(outcome.tweaks, 1, "the valid option was still applied");
        assert_eq!(outcome.skipped.len(), 5, "{:?}", outcome.skipped);
        assert!(report.summary().contains("skipped"));
        assert_eq!(TweakSession::load(&dir.path().join("prefix")).value("godrays"), Value::Bool(false));
    }

    #[test]
    fn settings_without_a_prefix_are_reported_not_lost_and_old_profiles_load_fine() {
        let mut state = state(&[("a", true)]);
        state.profiles.push(Profile { name: "Has".into(), enabled: vec!["a".into()], groups: Vec::new(), order: vec![], settings: Some(ProfileSettings { tweaks: [("godrays".to_string(), Value::Bool(false))].into(), pipboy: BTreeMap::new() }), branch: None });
        state.profiles.push(Profile { name: "Old".into(), enabled: vec!["a".into()], groups: Vec::new(), order: vec![], settings: None, branch: None });
        let report = load_profile(&mut state, "Has", false, Path::new("/nonexistent")).unwrap();
        assert!(report.settings.is_none() && report.summary().contains("no Proton/Wine prefix"), "{}", report.summary());
        let old = load_profile(&mut state, "Old", false, Path::new("/nonexistent")).unwrap();
        assert!(old.settings.is_none() && old.settings_note.is_none() && old.settings_error.is_none());
    }

    #[test]
    fn load_requests_a_redeploy_only_when_mods_changed_and_ba2s_are_deployed() {
        let mut state = state(&[("a", true), ("b", false)]);
        save_profile(&mut state, "P", false).unwrap();
        state.mods[1].enabled = true;
        assert!(!load_profile(&mut state, "P", true, Path::new("/x")).unwrap().redeploy, "nothing deployed yet");
        state.mods[1].enabled = true;
        state.deployed_files.push(crate::DeployedFile { path: PathBuf::from("f76i1.ba2"), sha256: String::new(), symlink_target: None, source_path: None, source_size: None, source_mtime_ns: None, original: None, original_build: None });
        assert!(load_profile(&mut state, "P", true, Path::new("/x")).unwrap().redeploy);
        assert!(!load_profile(&mut state, "P", true, Path::new("/x")).unwrap().redeploy, "already matching, so no change");
    }

    // ---- storage format

    #[test]
    fn profiles_from_before_settings_still_load_and_settings_round_trip_as_plain_json() {
        let old: Profile = serde_json::from_str(r#"{"name":"Legacy","enabled":["a"],"order":["a","b"]}"#).unwrap();
        assert!(old.settings.is_none());
        assert!(!serde_json::to_string(&old).unwrap().contains("settings"), "profiles without settings stay as small as before");
        let settings = ProfileSettings { tweaks: [("godrays".to_string(), Value::Bool(false)), ("shadows".to_string(), Value::choice("High")), ("treedist".to_string(), Value::Number(30000))].into(), pipboy: [("pipboy".to_string(), "#1EFF00".to_string())].into() };
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains(r#""godrays":false"#) && json.contains(r#""shadows":"High""#) && json.contains(r#""treedist":30000"#), "{json}");
        let back: ProfileSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
        let _ = IniTarget::Custom;
    }

    #[test]
    fn target_slugs_round_trip() {
        for target in Target::ALL { assert_eq!(Target::from_slug(target.slug()), Some(target)); }
        assert_eq!(Target::from_slug("hud"), None);
    }

    #[test]
    fn perform_runs_every_action_and_reports_what_the_frontends_need_to_do_next() {
        let dir = TempDir::new("profile-perform");
        let backups = dir.path().join("Backups");
        let mut state = state(&[("a", true), ("b", false)]);
        with_prefix(&dir, &mut state);
        set_tweaks(&dir, &[("godrays", Value::Bool(false))]);
        let saved = perform(&mut state, Action::SaveNew("Base"), &backups).unwrap();
        assert!(saved.message.contains("Saved profile 'Base'") && !saved.redeploy && !saved.ini_changed);
        assert!(perform(&mut state, Action::SaveNew("base"), &backups).is_err());
        set_tweaks(&dir, &[("godrays", Value::Bool(true))]);
        state.mods[1].enabled = true;
        state.deployed_files.push(crate::DeployedFile { path: PathBuf::from("f76i1.ba2"), sha256: String::new(), symlink_target: None, source_path: None, source_size: None, source_mtime_ns: None, original: None, original_build: None });
        let loaded = perform(&mut state, Action::Load { name: "base", mods_only: false }, &backups).unwrap();
        assert!(loaded.redeploy && loaded.ini_changed, "mods changed with BA2s deployed, and godrays was written back");
        assert!(loaded.message.contains("Loaded profile 'Base'") && loaded.message.contains("1 tweak(s)"), "{}", loaded.message);
        let mods_only = perform(&mut state, Action::Load { name: "Base", mods_only: true }, &backups).unwrap();
        assert!(!mods_only.ini_changed && !mods_only.redeploy);
        assert!(perform(&mut state, Action::Rename("Base", "Main"), &backups).unwrap().message.contains("Renamed profile 'Base' to 'Main'"));
        assert!(perform(&mut state, Action::Update("main"), &backups).unwrap().message.starts_with("Updated profile 'Main'"));
        assert!(perform(&mut state, Action::Delete("Main"), &backups).unwrap().message.contains("Deleted"));
        assert!(state.profiles.is_empty());
        assert!(perform(&mut state, Action::Delete("Main"), &backups).is_err());
    }

    #[test]
    fn describe_summarizes_mods_and_settings_for_a_list() {
        let mut state = state(&[("a", true), ("b", true)]);
        save_profile(&mut state, "Plain", false).unwrap();
        assert_eq!(describe(&state.profiles[0]), "Plain (2 enabled, no settings)");
        state.profiles[0].settings = Some(ProfileSettings { tweaks: [("godrays".to_string(), Value::Bool(true))].into(), pipboy: [("pipboy".to_string(), "#FFFFFF".to_string())].into() });
        assert_eq!(describe(&state.profiles[0]), "Plain (2 enabled, 1 tweak(s), 1 Pip-Boy color(s))");
    }

    #[test]
    fn a_profile_for_pts_switches_to_pts_when_loaded_and_rename_follows_the_launch_choice() {
        let dir = TempDir::new("profile-branch");
        dir.write("steamapps/appmanifest_1151340.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout76\"\n}\n");
        dir.write("steamapps/appmanifest_1836200.acf", b"\"AppState\"\n{\n\t\"installdir\"\t\t\"Fallout 76 Playtest\"\n}\n");
        for at in ["steamapps/common/Fallout76/Data", "steamapps/common/Fallout 76 Playtest/Data"] { std::fs::create_dir_all(dir.path().join(at)).unwrap(); }
        let state_file = dir.path().join("state/state.json");
        let mut state = State { game_dir: Some(dir.path().join("steamapps/common/Fallout76")), ..state(&[("a", true)]) };
        state.parked_branches.push(crate::branches::Parked { game_dir: Some(dir.path().join("steamapps/common/Fallout 76 Playtest")), ..crate::branches::Parked::empty(Branch::Pts) });
        save_profile(&mut state, "Test", false).unwrap();
        assert_eq!(set_branch(&mut state, "test", Some(Branch::Pts)).unwrap(), "Test is now for PTS");
        assert!(describe(&state.profiles[0]).ends_with("• PTS"));
        update_profile(&mut state, "Test").unwrap();
        assert_eq!(state.profiles[0].branch, Some(Branch::Pts), "updating keeps the install");
        let done = perform_here(&mut state, &state_file, Action::Load { name: "Test", mods_only: true }).unwrap();
        assert_eq!(crate::branches::active(&state).unwrap(), Branch::Pts);
        assert!(done.message.starts_with("Switched to PTS") && done.ini_changed, "{}", done.message);
        assert!(perform_here(&mut state, &state_file, Action::Load { name: "Test", mods_only: true }).unwrap().message.starts_with("Loaded"), "already there: no switch");
        state.launch_setup = Some("Test".into());
        rename_profile(&mut state, "Test", "PTS run").unwrap();
        assert_eq!(state.launch_setup.as_deref(), Some("PTS run"), "the launch choice follows a rename");
        delete_profile(&mut state, "PTS run").unwrap();
        assert_eq!(state.launch_setup, None);
        assert_eq!(next_branch(None), Some(Branch::Live));
        assert_eq!(next_branch(Some(Branch::Pts)), None);
    }

    #[test]
    fn every_action_kind_is_listed_once_and_matches_its_action() {
        for (position, kind) in ActionKind::ALL.into_iter().enumerate() { assert_eq!(kind.index(), position, "{kind:?}"); assert!(kind.label().is_ascii() && !kind.label().is_empty()); }
        let actions = [Action::SaveNew("a"), Action::Update("a"), Action::Rename("a", "b"), Action::Delete("a"), Action::Load { name: "a", mods_only: false }, Action::Load { name: "a", mods_only: true }, Action::SetBranch("a", None)];
        assert_eq!(actions.map(|action| action.kind()), ActionKind::ALL);
        assert_eq!(ActionKind::ALL.iter().filter(|kind| !kind.needs_existing_profile()).count(), 1);
    }
}
