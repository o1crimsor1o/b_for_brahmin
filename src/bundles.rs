//! Bundles: several loose-file mods packed together into one shared BA2, as the original F76Manager offers. Fewer archives keep the
//! INI archive lists short and load faster than many loose files.
//!
//! A bundle is a named set of member mods. The members stay in the library as they are; [`build`] merges their files in load order
//! (a later member wins a file both have, as in a deploy), packs the result into `<name> - Bundle.ba2` and, when there are textures,
//! `<name> - Bundle - Textures.ba2`, adds those archives to the mod list, and disables the members so their loose copies leave the
//! game folder on the next deploy. Because the members are kept, a bundle can be rebuilt after a change and [`dissolve`]d again:
//! the archives go to the Trash and the members are turned back on (the original's "keep them loose").
//!
//! Files can be added to a bundle ([`add_files`]): they go into a member of its own, `<name> - Extra files`. Any change to the
//! members marks the bundle stale until it is rebuilt; the health check says so.

use crate::tr;
use crate::{activity, ba2, fold_path, library, modorder, ArchiveList, ModEntry, State};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

/// A named collection of loose mods and their generated outputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    /// Name used to identify the bundle and derive output names.
    pub name: String,
    /// Member mod names, in the order they were added. Building uses their load order, not this order.
    pub members: Vec<String>,
    /// Names of the archives the last build added to the mod list.
    #[serde(default)] pub archives: Vec<String>,
    /// The members changed since the last build (or it was never built).
    #[serde(default = "yes")] pub stale: bool,
}
fn yes() -> bool { true }

impl Bundle {
    /// Return the generated filename for the general BA2.
    pub fn general_name(&self) -> String { format!("{} - Bundle.ba2", self.name) }
    /// Return the generated filename for the texture BA2.
    pub fn texture_name(&self) -> String { format!("{} - Bundle - Textures.ba2", self.name) }
    /// Return the generated name for the loose-file output.
    pub fn extras_name(&self) -> String { format!("{} - Extra files", self.name) }
    /// Whether a previous build recorded generated archives.
    pub fn is_built(&self) -> bool { !self.archives.is_empty() }
    /// One line for lists: members, whether it is built and current.
    pub fn describe(&self) -> String {
        let status = match (self.is_built(), self.stale) { (false, _) => "not built yet", (true, true) => "needs a rebuild", (true, false) => "built" };
        tr!("{name} • {members} member(s) • {status}", status, name = self.name, members = self.members.len())
    }
}

fn find<'a>(state: &'a State, name: &str) -> Result<&'a Bundle> { state.bundles.iter().find(|bundle| bundle.name.eq_ignore_ascii_case(name)).with_context(|| format!("there is no bundle named '{name}'")) }
fn find_mut<'a>(state: &'a mut State, name: &str) -> Result<&'a mut Bundle> { state.bundles.iter_mut().find(|bundle| bundle.name.eq_ignore_ascii_case(name)).with_context(|| format!("there is no bundle named '{name}'")) }
fn mod_index(state: &State, name: &str) -> Option<usize> { state.mods.iter().position(|entry| entry.name.eq_ignore_ascii_case(name)) }
/// The bundle a mod belongs to, if any.
pub fn bundle_of<'a>(state: &'a State, mod_name: &str) -> Option<&'a Bundle> { state.bundles.iter().find(|bundle| bundle.members.iter().any(|member| member.eq_ignore_ascii_case(mod_name))) }
/// True when the mod is an archive a bundle build produced.
pub fn is_bundle_archive(state: &State, mod_name: &str) -> bool { state.bundles.iter().any(|bundle| bundle.archives.iter().any(|archive| archive.eq_ignore_ascii_case(mod_name))) }

fn checked_name(name: &str) -> Result<String> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), "{}", tr!("type a name for the bundle"));
    anyhow::ensure!(name.len() <= 100 && !name.starts_with('.') && !name.contains(['/', '\\', '\0', ',']), tr!("a bundle name cannot start with a dot or contain / \\ or commas"));
    Ok(name.to_string())
}

fn save(state: &mut State, state_file: &Path, before: (Vec<ModEntry>, Vec<Bundle>, bool), message: String) -> Result<String> {
    if let Err(error) = state.save_to(state_file) { (state.mods, state.bundles, state.deployment_pending) = before; return Err(error); }
    Ok(message)
}
fn snapshot(state: &State) -> (Vec<ModEntry>, Vec<Bundle>, bool) { (state.mods.clone(), state.bundles.clone(), state.deployment_pending) }

/// Put the mod at `index` into the bundle `name`, creating the bundle when there is none by that name. Only loose-file mods can be
/// members, and a mod belongs to at most one bundle.
pub fn add_member(state: &mut State, state_file: &Path, name: &str, index: usize) -> Result<String> {
    let result = add_member_unlogged(state, state_file, name, index);
    activity::logged(state_file, "Bundle", result, |message| message.clone())
}
fn add_member_unlogged(state: &mut State, state_file: &Path, name: &str, index: usize) -> Result<String> {
    let name = checked_name(name)?;
    let entry = state.mods.get(index).context(tr!("no mod is selected"))?.clone();
    anyhow::ensure!(entry.source.is_dir(), "{} is a BA2 archive; only loose-file mods can go into a bundle", entry.name);
    if let Some(current) = bundle_of(state, &entry.name) {
        anyhow::ensure!(!current.name.eq_ignore_ascii_case(&name), "{} is already in the bundle {}", entry.name, current.name);
        anyhow::bail!("{} is already in the bundle {}; take it out of that one first", entry.name, current.name);
    }
    let before = snapshot(state);
    let created = !state.bundles.iter().any(|bundle| bundle.name.eq_ignore_ascii_case(&name));
    if created { state.bundles.push(Bundle { name: name.clone(), members: Vec::new(), archives: Vec::new(), stale: true }); }
    let bundle = find_mut(state, &name)?;
    bundle.members.push(entry.name.clone());
    bundle.stale = true;
    let bundle_name = bundle.name.clone();
    save(state, state_file, before, if created { tr!("Created the bundle {bundle_name} and added {name}; build it to pack the members into one BA2", bundle_name, name = entry.name) } else { tr!("Added {name} to the bundle {bundle_name}; build it to pack the members into one BA2", bundle_name, name = entry.name) })
}

/// Take a mod out of its bundle. The mod is enabled again when the bundle was built, since its files are then only in the archive
/// until the bundle is rebuilt. A bundle left with no members is removed (its archives are left for [`dissolve`] or the Trash).
pub fn remove_member(state: &mut State, state_file: &Path, mod_name: &str) -> Result<String> {
    let result = remove_member_unlogged(state, state_file, mod_name);
    activity::logged(state_file, "Bundle", result, |message| message.clone())
}
fn remove_member_unlogged(state: &mut State, state_file: &Path, mod_name: &str) -> Result<String> {
    let bundle = bundle_of(state, mod_name).with_context(|| format!("{mod_name} is not in a bundle"))?.clone();
    let before = snapshot(state);
    let built = bundle.is_built();
    let target = find_mut(state, &bundle.name)?;
    target.members.retain(|member| !member.eq_ignore_ascii_case(mod_name));
    target.stale = true;
    if built { if let Some(index) = mod_index(state, mod_name) { state.mods[index].enabled = true; state.deployment_pending = true; } }
    state.bundles.retain(|each| !each.members.is_empty());
    let message = tr!("Took {mod_name} out of the bundle {name}{built}", mod_name, name = bundle.name, built = if built { "; it is enabled again and the bundle needs a rebuild" } else { "" });
    save(state, state_file, before, message)
}

/// Mark the bundle that `mod_name` belongs to as needing a rebuild (after its files changed). Saved with the caller's next save.
pub fn mark_changed(state: &mut State, mod_name: &str) {
    if let Some(name) = bundle_of(state, mod_name).map(|bundle| bundle.name.clone()) { if let Ok(bundle) = find_mut(state, &name) { bundle.stale = true; } }
}

/// Copy files or folders into the bundle's own extra-files member, creating it the first time. See [`library::add_files`].
pub fn add_files(state: &mut State, state_file: &Path, name: &str, sources: &[PathBuf], into: &Path) -> Result<String> {
    let result = add_files_unlogged(state, state_file, name, sources, into);
    activity::logged(state_file, "Bundle", result, |message| message.clone())
}
fn add_files_unlogged(state: &mut State, state_file: &Path, name: &str, sources: &[PathBuf], into: &Path) -> Result<String> {
    let bundle = find(state, name)?.clone();
    let extras = bundle.extras_name();
    if mod_index(state, &extras).is_none() {
        let folder = library::mods_dir(state, state_file).join(&extras);
        anyhow::ensure!(!folder.exists(), "{} already exists in the library but is not a mod", folder.display());
        fs::create_dir_all(&folder)?;
        let load_order = state.mods.iter().map(|entry| entry.load_order).max().unwrap_or(0) + 1;
        state.mods.push(ModEntry { name: extras.clone(), source: folder.clone(), enabled: false, load_order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        find_mut(state, &bundle.name)?.members.push(extras.clone());
        if let Err(error) = state.save_to(state_file) {
            state.mods.retain(|entry| entry.name != extras);
            find_mut(state, &bundle.name)?.members.retain(|member| member != &extras);
            let _ = fs::remove_dir(&folder);
            return Err(error);
        }
    }
    let index = mod_index(state, &extras).context(tr!("the extra-files member is missing"))?;
    let added = library::add_files(state, state_file, index, sources, into)?;
    find_mut(state, &bundle.name)?.stale = true;
    state.save_to(state_file)?;
    Ok(tr!("{message}; build the bundle {name} to pack them", message = added.message.trim_end_matches(". Deploy to apply them."), name = bundle.name))
}

fn nanos() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default() }

/// Pack the bundle's members into its BA2(s), replacing an earlier build, and disable the members. The archives keep their place in
/// the load order on a rebuild and join the end the first time. If anything fails, the library and the mod list are left as they
/// were.
pub fn build(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let result = build_unlogged(state, state_file, name);
    activity::logged(state_file, "Build bundle", result, |message| message.clone())
}
fn build_unlogged(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let bundle = find(state, name)?.clone();
    anyhow::ensure!(!bundle.members.is_empty(), "the bundle {} has no members; add mods to it first", bundle.name);
    let mut members: Vec<ModEntry> = bundle.members.iter().map(|member| mod_index(state, member).map(|index| state.mods[index].clone()).with_context(|| format!("the member {member} is no longer in the library; take it out of the bundle"))).collect::<Result<_>>()?;
    members.sort_by_key(|entry| entry.load_order);
    let library_dir = library::mods_dir(state, state_file);
    fs::create_dir_all(&library_dir)?;
    let staging = library_dir.join(format!(".bundle-{}", nanos()));
    fs::create_dir(&staging)?;
    let outcome = build_in(state, state_file, &bundle, &members, &library_dir, &staging);
    let _ = fs::remove_dir_all(&staging);
    outcome
}

fn build_in(state: &mut State, state_file: &Path, bundle: &Bundle, members: &[ModEntry], library_dir: &Path, staging: &Path) -> Result<String> {
    // Merge: a later member's file replaces an earlier one's, matched without letter case like the game does.
    let merged = staging.join("merged");
    let mut chosen: BTreeMap<String, (PathBuf, PathBuf)> = BTreeMap::new();
    for member in members {
        anyhow::ensure!(member.source.is_dir(), "the member {} is not a loose-file folder any more", member.name);
        let root = if member.source.join("Data").is_dir() { member.source.join("Data") } else { member.source.clone() };
        for item in walkdir::WalkDir::new(&root).follow_links(false) {
            let item = item?;
            anyhow::ensure!(!item.file_type().is_symlink(), "the member {} contains a symlink: {}", member.name, item.path().display());
            if !item.file_type().is_file() { continue; }
            let relative = item.path().strip_prefix(&root)?.to_path_buf();
            chosen.insert(fold_path(&relative), (relative, item.path().to_path_buf()));
        }
    }
    anyhow::ensure!(!chosen.is_empty(), "the members of {} have no files", bundle.name);
    for (relative, source) in chosen.values() {
        let target = merged.join(relative);
        if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
        if fs::hard_link(source, &target).is_err() { fs::copy(source, &target).with_context(|| format!("copying {}", source.display()))?; }
    }
    let (has_general, has_textures) = ba2::source_kinds(&merged)?;
    let outputs: Vec<String> = [has_general.then(|| bundle.general_name()), has_textures.then(|| bundle.texture_name())].into_iter().flatten().collect();
    for output in &outputs {
        let owned_by_us = bundle.archives.iter().any(|archive| archive.eq_ignore_ascii_case(output));
        anyhow::ensure!(owned_by_us || (mod_index(state, output).is_none() && !library_dir.join(output).exists()), "{output} already exists in the library and is not this bundle's archive");
    }
    let built = staging.join("built");
    fs::create_dir(&built)?;
    let general = has_general.then(|| built.join(bundle.general_name()));
    let textures = has_textures.then(|| built.join(bundle.texture_name()));
    let (general_count, texture_count) = ba2::pack(&merged, general.as_deref(), textures.as_deref())?;

    // Swap the archives in. The previous build's files are set aside until the state is saved, so a failure can put them back.
    let old_dir = staging.join("old");
    fs::create_dir(&old_dir)?;
    let mut set_aside: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut placed: Vec<PathBuf> = Vec::new();
    let before = snapshot(state);
    let swap = (|| -> Result<()> {
        for archive in &bundle.archives {
            let Some(index) = mod_index(state, archive) else { continue };
            let path = state.mods[index].source.clone();
            if path.exists() { let aside = old_dir.join(archive); fs::rename(&path, &aside)?; set_aside.push((path, aside)); }
        }
        for output in &outputs { let target = library_dir.join(output); fs::rename(built.join(output), &target)?; placed.push(target); }
        Ok(())
    })();
    let undo = |placed: &[PathBuf], set_aside: &[(PathBuf, PathBuf)]| {
        for path in placed { let _ = fs::remove_file(path); }
        for (path, aside) in set_aside { let _ = fs::rename(aside, path); }
    };
    if let Err(error) = swap { undo(&placed, &set_aside); return Err(error); }

    // Update the mod list: keep a rebuilt archive's place, add new ones at the end, drop an archive the bundle no longer needs.
    let next_order = state.mods.iter().map(|entry| entry.load_order).max().unwrap_or(0);
    let mut added = 0;
    for output in &outputs {
        match mod_index(state, output) {
            Some(index) => { state.mods[index].source = library_dir.join(output); state.mods[index].enabled = true; }
            None => { added += 1; state.mods.push(ModEntry { name: output.clone(), source: library_dir.join(output), enabled: true, load_order: next_order + added, group: None, deploy_name: None, archive_list: ArchiveList::Index }); }
        }
    }
    state.mods.retain(|entry| !bundle.archives.iter().any(|archive| archive.eq_ignore_ascii_case(&entry.name)) || outputs.iter().any(|output| output.eq_ignore_ascii_case(&entry.name)));
    modorder::sort_by_load_order(&mut state.mods);
    modorder::renumber(&mut state.mods);
    for member in members { if let Some(index) = mod_index(state, &member.name) { state.mods[index].enabled = false; } }
    let target = find_mut(state, &bundle.name)?;
    target.archives = outputs.clone();
    target.stale = false;
    state.deployment_pending = true;
    if let Err(error) = state.save_to(state_file) { (state.mods, state.bundles, state.deployment_pending) = before; undo(&placed, &set_aside); return Err(error); }
    Ok(tr!("Built the bundle {name}: {chosen} file(s) from {members} mod(s) into {outputs} ({general_count} general, {texture_count} texture); the members are disabled. Deploy to apply.", general_count, texture_count, name = bundle.name, chosen = chosen.len(), members = members.len(), outputs = outputs.join(" and ")))
}

/// Undo a bundle: its archives go to the Trash, its members are enabled again, and the bundle is removed. The extra-files member,
/// if any, stays in the library as an ordinary mod.
pub fn dissolve(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let result = dissolve_unlogged(state, state_file, name);
    activity::logged(state_file, "Dissolve bundle", result, |message| message.clone())
}
fn dissolve_unlogged(state: &mut State, state_file: &Path, name: &str) -> Result<String> {
    let bundle = find(state, name)?.clone();
    for archive in &bundle.archives {
        if let Some(index) = mod_index(state, archive) {
            library::remove_mod(state, state_file, index).with_context(|| format!("moving {archive} to the Trash"))?;
        }
    }
    let before = snapshot(state);
    for member in &bundle.members { if let Some(index) = mod_index(state, member) { state.mods[index].enabled = true; } }
    state.bundles.retain(|each| !each.name.eq_ignore_ascii_case(&bundle.name));
    state.deployment_pending = true;
    save(state, state_file, before, tr!("Dissolved the bundle {name}: {archives} archive(s) moved to the Trash and {members} member(s) enabled again. Deploy to apply.", name = bundle.name, archives = bundle.archives.len(), members = bundle.members.len()))
}

/// Problems for the health check: bundles that need a rebuild, members whose loose files are enabled next to the built archive, and
/// members that are no longer in the library.
pub fn problems(state: &State) -> Vec<String> {
    let mut out = Vec::new();
    for bundle in &state.bundles {
        if bundle.is_built() && bundle.stale { out.push(tr!("{name} changed since it was built; rebuild it", name = bundle.name)); }
        for member in &bundle.members {
            match mod_index(state, member) {
                None => out.push(tr!("{name} lists {member}, which is no longer in the library", member, name = bundle.name)),
                Some(index) if bundle.is_built() && state.mods[index].enabled => out.push(tr!("{member} is enabled as well as the bundle {name}, so its files are deployed twice", member, name = bundle.name)),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploy, test_util::TempDir};

    fn setup(label: &str) -> (TempDir, State, PathBuf) {
        let dir = TempDir::new(label);
        fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        (dir, State::default(), PathBuf::new())
    }
    fn loose(dir: &TempDir, state: &mut State, state_file: &Path, name: &str, files: &[(&str, &str)]) -> usize {
        for (relative, contents) in files { dir.write(&format!("in/{name}/{relative}"), contents.as_bytes()); }
        library::import_folder(state, state_file, &dir.path().join(format!("in/{name}"))).unwrap();
        state.mods.len() - 1
    }
    fn names(state: &State) -> Vec<(String, bool)> { state.mods.iter().map(|entry| (entry.name.clone(), entry.enabled)).collect() }
    fn entries(path: &Path) -> Vec<String> { let (_, list) = ba2::list(path).unwrap(); let mut list: Vec<String> = list.into_iter().map(|name| name.replace('\\', "/")).collect(); list.sort(); list }

    #[test]
    fn building_merges_members_in_load_order_into_one_archive_and_disables_them() {
        let (dir, mut state, _) = setup("bundle-build");
        let state_file = dir.path().join("state/state.json");
        let rocks = loose(&dir, &mut state, &state_file, "Rocks", &[("Meshes/rock.nif", "old rock"), ("Meshes/pebble.nif", "pebble")]);
        let fixes = loose(&dir, &mut state, &state_file, "Fixes", &[("meshes/ROCK.nif", "fixed rock")]);
        assert!(add_member(&mut state, &state_file, "Scenery", rocks).unwrap().starts_with("Created the bundle Scenery and added Rocks"));
        add_member(&mut state, &state_file, "Scenery", fixes).unwrap();
        let message = build(&mut state, &state_file, "scenery").unwrap();
        assert!(message.starts_with("Built the bundle Scenery: 2 file(s) from 2 mod(s) into Scenery - Bundle.ba2"), "{message}");
        let archive = library::legacy_mods_dir(&state_file).join("Scenery - Bundle.ba2");
        assert_eq!(entries(&archive), ["meshes/pebble.nif", "meshes/rock.nif"], "one rock.nif: the later member's");
        let extracted = dir.path().join("check");
        ba2::extract(&archive, &extracted).unwrap();
        assert_eq!(fs::read_to_string(extracted.join("meshes/rock.nif")).unwrap(), "fixed rock");
        assert_eq!(names(&state), [("Rocks".into(), false), ("Fixes".into(), false), ("Scenery - Bundle.ba2".into(), true)]);
        assert!(!state.bundles[0].stale && state.deployment_pending && problems(&state).is_empty());
        let saved: State = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        assert_eq!(saved.bundles, state.bundles);
    }

    #[test]
    fn textures_get_their_own_archive_and_a_rebuild_keeps_the_archives_place() {
        let (dir, mut state, _) = setup("bundle-textures");
        let state_file = dir.path().join("state/state.json");
        let a = loose(&dir, &mut state, &state_file, "A", &[("Meshes/a.nif", "a")]);
        add_member(&mut state, &state_file, "Pack", a).unwrap();
        build(&mut state, &state_file, "Pack").unwrap();
        loose(&dir, &mut state, &state_file, "Last", &[("x.txt", "x")]);
        dir.write("in/Tex/Textures/t.dds", &crate::test_util::tiny_dds(7));
        library::import_folder(&mut state, &state_file, &dir.path().join("in/Tex")).unwrap();
        let tex = mod_index(&state, "Tex").unwrap();
        add_member(&mut state, &state_file, "Pack", tex).unwrap();
        assert!(problems(&state).iter().any(|problem| problem.contains("rebuild")));
        let message = build(&mut state, &state_file, "Pack").unwrap();
        assert!(message.contains("into Pack - Bundle.ba2 and Pack - Bundle - Textures.ba2 (1 general, 1 texture)"), "{message}");
        assert_eq!(state.bundles[0].archives, ["Pack - Bundle.ba2", "Pack - Bundle - Textures.ba2"]);
        let order: Vec<_> = state.mods.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(order, ["A", "Pack - Bundle.ba2", "Last", "Tex", "Pack - Bundle - Textures.ba2"], "the rebuilt archive keeps its place; the new one joins the end");
        assert_eq!(entries(&library::legacy_mods_dir(&state_file).join("Pack - Bundle - Textures.ba2")), ["textures/t.dds"]);
    }

    #[test]
    fn a_failed_rebuild_keeps_the_previous_archive_and_the_mod_list() {
        let (dir, mut state, _) = setup("bundle-rebuild-fail");
        let state_file = dir.path().join("state/state.json");
        let a = loose(&dir, &mut state, &state_file, "A", &[("Meshes/a.nif", "a")]);
        add_member(&mut state, &state_file, "Pack", a).unwrap();
        build(&mut state, &state_file, "Pack").unwrap();
        let archive = library::legacy_mods_dir(&state_file).join("Pack - Bundle.ba2");
        let first = fs::read(&archive).unwrap();
        let member = library::legacy_mods_dir(&state_file).join("A");
        std::os::unix::fs::symlink(member.join("Meshes/a.nif"), member.join("Meshes/link.nif")).unwrap();
        state.bundles[0].stale = true;
        let before = names(&state);
        assert!(build(&mut state, &state_file, "Pack").unwrap_err().to_string().contains("symlink"));
        assert_eq!(fs::read(&archive).unwrap(), first, "the previous build is untouched");
        assert_eq!(names(&state), before);
        assert!(state.bundles[0].stale);
        assert!(fs::read_dir(library::legacy_mods_dir(&state_file)).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with('.')), "no staging folder is left behind");
    }

    #[test]
    fn dissolving_trashes_the_archives_and_turns_the_members_back_on() {
        let (dir, mut state, _) = setup("bundle-dissolve");
        let state_file = dir.path().join("state/state.json");
        let a = loose(&dir, &mut state, &state_file, "A", &[("Meshes/a.nif", "a")]);
        add_member(&mut state, &state_file, "Pack", a).unwrap();
        build(&mut state, &state_file, "Pack").unwrap();
        let message = dissolve(&mut state, &state_file, "Pack").unwrap();
        assert!(message.starts_with("Dissolved the bundle Pack: 1 archive(s) moved to the Trash and 1 member(s) enabled again"), "{message}");
        assert_eq!(names(&state), [("A".into(), true)]);
        assert!(state.bundles.is_empty() && !library::legacy_mods_dir(&state_file).join("Pack - Bundle.ba2").exists());
        assert!(fs::read_dir(library::trash_dir(&state_file)).unwrap().count() == 1);
    }

    #[test]
    fn members_must_be_loose_mods_in_one_bundle_and_taking_one_out_of_a_built_bundle_enables_it() {
        let (dir, mut state, _) = setup("bundle-members");
        let state_file = dir.path().join("state/state.json");
        let a = loose(&dir, &mut state, &state_file, "A", &[("Meshes/a.nif", "a")]);
        let b = loose(&dir, &mut state, &state_file, "B", &[("Meshes/b.nif", "b")]);
        add_member(&mut state, &state_file, "One", a).unwrap();
        assert!(add_member(&mut state, &state_file, "Two", a).unwrap_err().to_string().contains("already in the bundle One"));
        assert!(add_member(&mut state, &state_file, "  ", b).unwrap_err().to_string().contains("type a name"));
        assert!(add_member(&mut state, &state_file, "a/b", b).is_err());
        add_member(&mut state, &state_file, "One", b).unwrap();
        build(&mut state, &state_file, "One").unwrap();
        let archive = mod_index(&state, "One - Bundle.ba2").unwrap();
        assert!(add_member(&mut state, &state_file, "Two", archive).unwrap_err().to_string().contains("only loose-file mods"));
        assert!(remove_member(&mut state, &state_file, "B").unwrap().contains("it is enabled again"));
        assert!(state.mods[mod_index(&state, "B").unwrap()].enabled && state.bundles[0].stale);
        let a_index = mod_index(&state, "A").unwrap();
        state.mods[a_index].enabled = true;
        assert!(problems(&state).iter().any(|problem| problem.contains("deployed twice")));
    }

    #[test]
    fn files_added_to_a_bundle_go_into_its_extra_files_member() {
        let (dir, mut state, _) = setup("bundle-extras");
        let state_file = dir.path().join("state/state.json");
        let a = loose(&dir, &mut state, &state_file, "A", &[("Meshes/a.nif", "a")]);
        add_member(&mut state, &state_file, "Pack", a).unwrap();
        let extra = dir.write("loose/b.nif", b"b");
        let message = add_files(&mut state, &state_file, "Pack", &[extra], Path::new("Meshes")).unwrap();
        assert!(message.starts_with("Added 1 and replaced 0 file(s) in Pack - Extra files") && message.ends_with("build the bundle Pack to pack them"), "{message}");
        assert_eq!(state.bundles[0].members, ["A", "Pack - Extra files"]);
        build(&mut state, &state_file, "Pack").unwrap();
        assert_eq!(entries(&library::legacy_mods_dir(&state_file).join("Pack - Bundle.ba2")), ["meshes/a.nif", "meshes/b.nif"]);
    }

    #[test]
    fn a_built_bundle_deploys_as_one_archive_instead_of_the_loose_files() {
        let (dir, mut state, _) = setup("bundle-deploy");
        let state_file = dir.path().join("state/state.json");
        state.game_dir = Some(dir.path().join("game"));
        let a = loose(&dir, &mut state, &state_file, "A", &[("Meshes/a.nif", "a")]);
        deploy::deploy(&mut state, &state_file).unwrap();
        assert!(dir.path().join("game/Data/Meshes/a.nif").exists());
        add_member(&mut state, &state_file, "Pack", a).unwrap();
        build(&mut state, &state_file, "Pack").unwrap();
        deploy::deploy(&mut state, &state_file).unwrap();
        assert!(!dir.path().join("game/Data/Meshes/a.nif").exists(), "the member's loose file left the game folder");
        assert!(dir.path().join("game/Data/f76i1.ba2").exists(), "the bundle is deployed as the first index-list alias");
    }
}
