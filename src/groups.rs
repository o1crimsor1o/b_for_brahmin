//! Mod groups: named sets of mods that can be turned on or off together. A mod is in at most one group (`ModEntry::group`); the
//! group names, kept sorted, are `State::groups`. Names compare without regard to case. Every change is saved, and put back in
//! memory when the save fails.

use crate::{tr, State};
use anyhow::{Context, Result};
use std::{collections::BTreeSet, path::Path};

/// `name` trimmed, when it is a usable group name: 1–64 characters, none of them control characters.
pub fn validate_name(name: &str) -> Result<&str> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control), "{}", tr!("group name must be 1–64 characters without control characters"));
    Ok(name)
}

fn find(state: &State, name: &str) -> Option<usize> { state.groups.iter().position(|group| group.eq_ignore_ascii_case(name)) }
fn is_member(group: &str) -> impl Fn(&crate::ModEntry) -> bool + '_ { move |entry| entry.group.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(group)) }

/// Save `state`, or put back what `before` holds and fail.
fn save(state: &mut State, state_file: &Path, before: Snapshot, message: String) -> Result<String> {
    if let Err(error) = state.save_to(state_file) { (state.groups, state.mods, state.profiles, state.deployment_pending) = before; return Err(error); }
    Ok(message)
}
type Snapshot = (Vec<String>, Vec<crate::ModEntry>, Vec<crate::Profile>, bool);
fn snapshot(state: &State) -> Snapshot { (state.groups.clone(), state.mods.clone(), state.profiles.clone(), state.deployment_pending) }
fn sort(state: &mut State) { state.groups.sort_by_key(|group| group.to_lowercase()); }

/// Add an empty group.
pub fn create(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let name = validate_name(name)?;
    anyhow::ensure!(find(state, name).is_none(), "{}", tr!("a group with that name already exists"));
    let before = snapshot(state);
    state.groups.push(name.to_string());
    sort(state);
    save(state, state_file, before, tr!("Created group {name}; assign mods to it on the Mods page", name))
}

/// Return the names of mods assigned to the group using case-insensitive group lookup.
pub fn members(state: &State, group: &str) -> BTreeSet<String> {
    state.mods.iter().filter(|entry| is_member(group)(entry)).map(|entry| entry.name.clone()).collect()
}

fn replace_members(state: &mut State, group: &str, selected: &BTreeSet<String>) {
    for entry in &mut state.mods {
        if selected.contains(&entry.name) { entry.group = Some(group.to_owned()); }
        else if is_member(group)(entry) { entry.group = None; }
    }
}

/// Replace a group's membership and persist it, reverting the edits if saving fails.
pub fn edit_members(state: &mut State, state_file: &Path, group: &str, selected: &BTreeSet<String>) -> Result<String> {
    let group = state.groups.get(find(state, group).context(tr!("that group no longer exists"))?).unwrap().clone();
    anyhow::ensure!(selected.iter().all(|name| state.mods.iter().any(|entry| entry.name == *name)), "A selected mod is no longer in the library");
    let before = snapshot(state);
    replace_members(state, &group, selected);
    save(state, state_file, before, tr!("Saved").into())
}

/// Whether an installed mod included in this profile already belongs to a group.
pub fn profile_members_already_grouped(state: &State, name: &str) -> bool {
    crate::profiles::position(state, name).is_some_and(|index| {
        state.mods.iter().any(|entry| entry.group.is_some() && crate::profiles::includes(&state.profiles[index], entry))
    })
}

/// Seed a standalone group from the profile’s enabled mods.
pub fn create_from_profile(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let index = crate::profiles::position(state, name).context(tr!("that profile no longer exists"))?;
    let profile = &state.profiles[index];
    let selected = state.mods.iter().filter(|entry| crate::profiles::includes(profile, entry)).map(|entry| entry.name.clone()).collect();
    let group = if find(state, &profile.name).is_none() { profile.name.clone() } else {
        (2..).map(|number| {
            let suffix = format!(" ({number})");
            let base: String = profile.name.chars().take(64 - suffix.len()).collect();
            format!("{base}{suffix}")
        }).find(|name| find(state, name).is_none()).expect("unbounded group names")
    };
    validate_name(&group)?;
    let before = snapshot(state);
    state.groups.push(group.clone());
    sort(state);
    replace_members(state, &group, &selected);
    save(state, state_file, before, tr!("Created group {group} from profile {profile}", group, profile = name))
}

/// Rename a group and every mod's membership with it. Changing only the letter case is allowed.
pub fn rename(state: &mut State, state_file: &Path, old: &str, new: &str) -> Result<String> {
    let new = validate_name(new)?;
    let at = find(state, old).context(tr!("that group no longer exists"))?;
    anyhow::ensure!(find(state, new).is_none_or(|other| other == at), "{}", tr!("a group with that name already exists"));
    let before = snapshot(state);
    let old = std::mem::replace(&mut state.groups[at], new.to_string());
    for entry in state.mods.iter_mut().filter(|entry| is_member(&old)(entry)) { entry.group = Some(new.to_string()); }
    for group in state.profiles.iter_mut().flat_map(|profile| &mut profile.groups) {
        if group.eq_ignore_ascii_case(&old) { *group = new.to_owned(); }
    }
    sort(state);
    save(state, state_file, before, tr!("Renamed group {old} to {name}", old, name = new))
}

/// Remove a group; its mods stay, ungrouped.
pub fn delete(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let at = find(state, name).context(tr!("that group no longer exists"))?;
    let before = snapshot(state);
    let group = state.groups.remove(at);
    let mut unassigned = 0usize;
    for entry in state.mods.iter_mut().filter(|entry| is_member(&group)(entry)) { entry.group = None; unassigned += 1; }
    for profile in &mut state.profiles { profile.groups.retain(|name| !name.eq_ignore_ascii_case(&group)); }
    save(state, state_file, before, tr!("Deleted group {group}; unassigned {unassigned} mod(s)", group, unassigned))
}

/// Enable every mod of the group, or disable them all when they are all enabled already. Like turning one mod on or off, this
/// queues a deploy rather than running one.
pub fn toggle(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let group = state.groups.get(find(state, name).context(tr!("that group no longer exists"))?).cloned().unwrap_or_default();
    let before = snapshot(state);
    let members: Vec<&mut crate::ModEntry> = state.mods.iter_mut().filter(|entry| is_member(&group)(entry)).collect();
    anyhow::ensure!(!members.is_empty(), "{}", tr!("this group has no assigned mods yet"));
    let enable = members.iter().any(|entry| !entry.enabled);
    let changed = members.len();
    for entry in members { entry.enabled = enable; }
    state.deployment_pending = true;
    save(state, state_file, before, if enable { tr!("Enabled {changed} mod(s) in {group}", changed, group) } else { tr!("Disabled {changed} mod(s) in {group}", changed, group) })
}

/// Put the mod at `index` into the group `name` (created when new, matched without regard to case), or take it out of its group
/// when `name` is blank.
pub fn assign(state: &mut State, state_file: &Path, index: usize, name: &str) -> Result<String> {
    let mod_name = state.mods.get(index).context(tr!("no mod is selected"))?.name.clone();
    let before = snapshot(state);
    if name.trim().is_empty() {
        state.mods[index].group = None;
        return save(state, state_file, before, tr!("Removed {name} from its group", name = mod_name));
    }
    let name = validate_name(name)?;
    let group = match find(state, name) { Some(at) => state.groups[at].clone(), None => { state.groups.push(name.to_string()); sort(state); name.to_string() } };
    state.mods[index].group = Some(group.clone());
    save(state, state_file, before, tr!("Assigned {name} to group {group}", group, name = mod_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ArchiveList, ModEntry};

    fn setup(dir: &TempDir) -> (State, std::path::PathBuf) {
        let mods = ["A", "B", "C"].iter().enumerate().map(|(at, name)| ModEntry { name: (*name).into(), source: dir.path().join(name), enabled: at == 0, load_order: at + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }).collect();
        (State { mods, ..State::default() }, dir.path().join("state.json"))
    }

    #[test]
    fn groups_are_created_sorted_renamed_and_deleted_with_their_members_kept() {
        let dir = TempDir::new("groups-life");
        let (mut state, state_file) = setup(&dir);
        create(&mut state, &state_file, " zeta ").unwrap();
        create(&mut state, &state_file, "Alpha").unwrap();
        assert_eq!(state.groups, ["Alpha", "zeta"]);
        assert!(create(&mut state, &state_file, "ALPHA").unwrap_err().to_string().contains("already exists"));
        for bad in ["", "   ", &"x".repeat(65), "a\nb"] { assert!(create(&mut state, &state_file, bad).is_err(), "{bad:?}"); }
        assign(&mut state, &state_file, 1, "alpha").unwrap();
        assert_eq!(state.mods[1].group.as_deref(), Some("Alpha"), "an existing group is matched without regard to case");
        rename(&mut state, &state_file, "Alpha", "beta").unwrap();
        assert_eq!((state.groups.clone(), state.mods[1].group.clone()), (vec!["beta".to_string(), "zeta".into()], Some("beta".into())));
        assert!(rename(&mut state, &state_file, "beta", "Zeta").unwrap_err().to_string().contains("already exists"));
        rename(&mut state, &state_file, "beta", "BETA").unwrap();
        assert!(delete(&mut state, &state_file, "beta").unwrap().contains("unassigned 1 mod(s)"));
        assert!(state.mods[1].group.is_none() && state.mods.len() == 3);
        let saved: State = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(saved.groups, ["zeta"]);
    }

    #[test]
    fn toggling_a_group_turns_all_on_then_all_off_and_queues_a_deploy() {
        let dir = TempDir::new("groups-toggle");
        let (mut state, state_file) = setup(&dir);
        assert!(toggle(&mut state, &state_file, "none").is_err());
        create(&mut state, &state_file, "G").unwrap();
        assert!(toggle(&mut state, &state_file, "G").unwrap_err().to_string().contains("no assigned mods"));
        for index in [0, 1] { assign(&mut state, &state_file, index, "G").unwrap(); }
        assert!(toggle(&mut state, &state_file, "g").unwrap().starts_with("Enabled 2"));
        assert!(state.mods[0].enabled && state.mods[1].enabled && !state.mods[2].enabled && state.deployment_pending);
        assert!(toggle(&mut state, &state_file, "G").unwrap().starts_with("Disabled 2"));
        assign(&mut state, &state_file, 0, "  ").unwrap();
        assert!(state.mods[0].group.is_none());
    }

    #[test]
    fn profiles_include_current_group_members_in_addition_to_direct_mods() {
        let dir = TempDir::new("profile-group");
        let (mut state, state_file) = setup(&dir);
        crate::profiles::save_profile(&mut state, "Snapshot", false).unwrap();
        create_from_profile(&mut state, &state_file, "Snapshot").unwrap();
        assert_eq!(members(&state, "Snapshot"), BTreeSet::from(["A".into()]));
        assert!(state.profiles[0].groups.is_empty());
        assert!(crate::load_state(&state_file).unwrap().0.profiles[0].groups.is_empty());
        assert_eq!(state.profiles[0].enabled, ["A"]);
        edit_members(&mut state, &state_file, "Snapshot", &BTreeSet::from(["B".into()])).unwrap();
        assert_eq!(crate::profiles::load_profile_mods(&mut state, "Snapshot").unwrap().enabled, 1);
        crate::profiles::set_groups(&mut state, &state_file, "Snapshot", &BTreeSet::from(["Snapshot".into()])).unwrap();
        let result = crate::profiles::load_profile_mods(&mut state, "Snapshot").unwrap();
        assert_eq!(result.enabled, 2);
        assert_eq!(state.mods.iter().map(|entry| entry.enabled).collect::<Vec<_>>(), [true, true, false]);
        crate::profiles::update_profile(&mut state, "Snapshot").unwrap();
        assert_eq!(state.profiles[0].enabled, ["A"]);
        rename(&mut state, &state_file, "Snapshot", "Renamed").unwrap();
        let (saved, _) = crate::load_state(&state_file).unwrap();
        assert_eq!(saved.profiles[0].groups, ["Renamed"]);
        delete(&mut state, &state_file, "Renamed").unwrap();
        assert!(state.profiles[0].groups.is_empty());
        assert_eq!(crate::profiles::load_profile_mods(&mut state, "Snapshot").unwrap().enabled, 1);
    }

    #[test]
    fn a_failed_save_leaves_the_groups_as_they_were() {
        let dir = TempDir::new("groups-fail");
        let (mut state, _) = setup(&dir);
        let blocked = dir.write("file", b"x").join("state.json");
        assert!(create(&mut state, &blocked, "G").is_err());
        assert!(state.groups.is_empty());
    }
}
