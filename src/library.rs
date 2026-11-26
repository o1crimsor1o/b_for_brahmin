//! The mod library: importing a folder, a ZIP/7z/RAR archive or a BA2, extracting a BA2 into a loose-file mod, packing a loose-file
//! mod into BA2s, and moving a mod into the recoverable Trash. These used to be written once per frontend and had started to differ,
//! so both now call these functions and only choose what to show afterwards.
//!
//! Every operation works the same way: files are built in a hidden staging folder inside the library, moved into place only once
//! they are complete, and then the state file is saved. If any step fails, what was added is removed again and the state is left as
//! it was.

use crate::{archive, ba2, deploy, fold_path, is_ba2_file, modorder, ArchiveList, ModEntry, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

/// Where imported mods live: `f76manager-mods` next to the state file.
pub fn mods_dir(state_file: &Path) -> PathBuf { state_dir(state_file).join("f76manager-mods") }
/// Where removed mods go: `f76-manager-trash` next to the state file.
pub fn trash_dir(state_file: &Path) -> PathBuf { state_dir(state_file).join("f76-manager-trash") }
fn state_dir(state_file: &Path) -> &Path { state_file.parent().unwrap_or(Path::new(".")) }

fn nanos() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default() }

/// What an operation added to the library, and a line for the status bar.
#[derive(Debug)]
pub struct Added { pub names: Vec<String>, pub message: String }

/// A hidden folder in the library that is removed on drop unless its contents were moved out.
struct Staging(PathBuf);
impl Staging {
    fn new(library: &Path, label: &str) -> Result<Self> {
        fs::create_dir_all(library)?;
        let path = library.join(format!(".{label}-{}", nanos()));
        fs::create_dir(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Self(path))
    }
}
impl Drop for Staging { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

fn ensure_free(target: &Path, name: &str) -> Result<()> {
    anyhow::ensure!(!target.exists(), "a mod named '{name}' already exists");
    Ok(())
}

/// Add finished library entries (already in place at their paths) to the end of the load order, enabled, and save. On a save failure
/// the entries are taken out of the state again and their files removed.
fn register(state: &mut State, state_file: &Path, entries: Vec<(String, PathBuf, Option<String>)>) -> Result<Vec<String>> {
    let previous = state.mods.len();
    let first = state.mods.iter().map(|entry| entry.load_order).max().unwrap_or(0) + 1;
    let names = entries.iter().map(|(name, _, _)| name.clone()).collect();
    let paths: Vec<PathBuf> = entries.iter().map(|(_, path, _)| path.clone()).collect();
    for (offset, (name, source, group)) in entries.into_iter().enumerate() {
        state.mods.push(ModEntry { name, source, enabled: true, load_order: first + offset, group, deploy_name: None, archive_list: ArchiveList::Index });
    }
    let was_pending = state.deployment_pending;
    state.deployment_pending = true;
    if let Err(error) = state.save_to(state_file) {
        state.mods.truncate(previous);
        state.deployment_pending = was_pending;
        for path in &paths { let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }; }
        return Err(error);
    }
    Ok(names)
}

/// Copy every file and folder of `from` into `to`, refusing symlinks (a deploy could not place them safely).
fn copy_without_links(from: &Path, to: &Path) -> Result<()> {
    for item in walkdir::WalkDir::new(from).follow_links(false) {
        let item = item?;
        let relative = item.path().strip_prefix(from)?;
        anyhow::ensure!(!item.file_type().is_symlink(), "the mod contains a symlink ({}); copy the real file into the folder instead", relative.display());
        if relative.as_os_str().is_empty() { continue; }
        let output = to.join(relative);
        if item.file_type().is_dir() { fs::create_dir_all(output)?; }
        else if item.file_type().is_file() { if let Some(parent) = output.parent() { fs::create_dir_all(parent)?; } fs::copy(item.path(), output)?; }
    }
    Ok(())
}

/// Copy a loose-file mod folder into the library under its folder name.
pub fn import_folder(state: &mut State, state_file: &Path, source: &Path) -> Result<Added> {
    let source = source.canonicalize().with_context(|| format!("mod folder not found: {}", source.display()))?;
    anyhow::ensure!(source.is_dir(), "select a mod folder");
    let name = source.file_name().context("the folder has no name")?.to_string_lossy().into_owned();
    let library = mods_dir(state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    let staging = Staging::new(&library, "import")?;
    copy_without_links(&source, &staging.0)?;
    fs::rename(&staging.0, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: format!("Imported {name}. Deploy to apply it.") })
}

/// Unpack a ZIP, 7z or RAR mod archive into the library (see [`archive::import_archive`] for the checks).
pub fn import_archive(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let imported = archive::import_archive(path, &mods_dir(state_file))?;
    let name = imported.name.clone();
    let names = register(state, state_file, vec![(imported.name, imported.target, None)])?;
    Ok(Added { names, message: format!("Imported {name}. Deploy to apply it.") })
}

/// Copy a `.ba2` into the library after checking that it can be read.
pub fn import_ba2(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let source = path.canonicalize().with_context(|| format!("BA2 file not found: {}", path.display()))?;
    anyhow::ensure!(source.is_file() && is_ba2_file(&source), "select a .ba2 file");
    let (kind, entries) = ba2::list(&source)?;
    let name = source.file_name().context("the BA2 file has no name")?.to_string_lossy().into_owned();
    let library = mods_dir(state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    let staging = Staging::new(&library, "import-ba2")?;
    let staged = staging.0.join(&name);
    fs::copy(&source, &staged)?;
    fs::rename(&staged, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: format!("Imported {kind} BA2 {name} ({} entries). Deploy to apply it.", entries.len()) })
}

/// Extract a BA2 into a new loose-file mod called `<archive name> - Extracted`. The paths inside the archive are kept exactly, top
/// folder included, because they are the paths the files need under `Data`.
pub fn extract_ba2(state: &mut State, state_file: &Path, archive: &Path) -> Result<Added> {
    let base = archive.file_stem().context("the BA2 file has no name")?.to_string_lossy().into_owned();
    let name = format!("{base} - Extracted");
    let library = mods_dir(state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    let staging = Staging::new(&library, "extract-ba2")?;
    let (kind, count) = ba2::extract(archive, &staging.0)?;
    fs::rename(&staging.0, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: format!("Extracted {count} {kind} entries as {name}") })
}

/// Build BA2s from the loose-file mod at `index`: one general archive and, when the mod has textures, a separate texture archive
/// (`<name> - Main.ba2` and `<name> - Textures.ba2`; just `<name>.ba2` when there is only one kind). The new archives join the
/// load order at the end, in the same group as the source mod. The source mod is left as it is.
pub fn pack_mod(state: &mut State, state_file: &Path, index: usize) -> Result<Added> {
    let source = state.mods.get(index).context("no mod is selected")?.clone();
    anyhow::ensure!(source.source.is_dir(), "select a loose-file mod folder to build a BA2");
    let root = if source.source.join("Data").is_dir() { source.source.join("Data") } else { source.source.clone() };
    let (has_general, has_textures) = ba2::source_kinds(&root)?;
    let library = mods_dir(state_file);
    let general_name = if has_general && has_textures { format!("{} - Main.ba2", source.name) } else { format!("{}.ba2", source.name) };
    let texture_name = format!("{} - Textures.ba2", source.name);
    let wanted: Vec<String> = [has_general.then_some(general_name.clone()), has_textures.then_some(texture_name.clone())].into_iter().flatten().collect();
    for name in &wanted { ensure_free(&library.join(name), name)?; }
    let staging = Staging::new(&library, "pack-ba2")?;
    let general_temp = has_general.then(|| staging.0.join(&general_name));
    let texture_temp = has_textures.then(|| staging.0.join(&texture_name));
    let (general_count, texture_count) = ba2::pack(&root, general_temp.as_deref(), texture_temp.as_deref())?;
    let mut placed = Vec::new();
    let moved = (|| -> Result<()> {
        for name in &wanted { let target = library.join(name); fs::rename(staging.0.join(name), &target)?; placed.push(target); }
        Ok(())
    })();
    if let Err(error) = moved { for path in &placed { let _ = fs::remove_file(path); } return Err(error); }
    let entries = wanted.iter().zip(placed).map(|(name, path)| (name.clone(), path, source.group.clone())).collect();
    let names = register(state, state_file, entries)?;
    Ok(Added { names, message: format!("Built {}: {general_count} general file(s), {texture_count} texture(s)", wanted.join(" and ")) })
}

/// Move the disabled mod at `index` into the Trash (`<name>-<timestamp>` under [`trash_dir`]) and take it out of the load order.
/// When anything is deployed, a deploy runs first so the mod's files leave the game folder, and again afterwards when BA2s are
/// deployed, because their numbered aliases follow the load order.
pub fn remove_mod(state: &mut State, state_file: &Path, index: usize) -> Result<String> {
    let entry = state.mods.get(index).context("no mod is selected")?.clone();
    anyhow::ensure!(!entry.enabled, "disable {} before moving it to the Trash", entry.name);
    if !state.deployed_files.is_empty() { deploy::deploy(state, state_file)?; }
    let source = entry.source.canonicalize().context("the mod's files are missing from the library")?;
    let library = mods_dir(state_file).canonicalize().context("the mod library is missing")?;
    anyhow::ensure!(source.starts_with(&library) && source != library, "refusing to move a file outside the manager library to the Trash");
    if source.is_dir() {
        let root = if source.join("Data").is_dir() { source.join("Data") } else { source.clone() };
        for item in walkdir::WalkDir::new(&root).follow_links(false) {
            let item = item?;
            if !item.file_type().is_file() { continue; }
            let key = fold_path(item.path().strip_prefix(&root)?);
            anyhow::ensure!(!state.deployed_files.iter().any(|owned| fold_path(&owned.path) == key), "{} may still own deployed files; undeploy first", entry.name);
        }
    }
    let trash_root = trash_dir(state_file);
    fs::create_dir_all(&trash_root)?;
    let trash = trash_root.join(format!("{}-{}", entry.name, nanos()));
    fs::rename(&source, &trash).context("moving the mod into the Trash")?;
    let before = state.mods.clone();
    state.mods.remove(index);
    modorder::renumber(&mut state.mods);
    if let Err(error) = state.save_to(state_file) {
        state.mods = before;
        let _ = fs::rename(&trash, &source);
        return Err(error);
    }
    let message = format!("Moved {} into {}", entry.name, trash.display());
    if state.has_deployed_ba2() { deploy::deploy(state, state_file).context("the mod is in the Trash, but re-numbering the deployed BA2s failed; deploy again")?; }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn setup(label: &str) -> (TempDir, State, PathBuf) {
        let dir = TempDir::new(label);
        let state_file = dir.path().join("state/state.json");
        (dir, State::default(), state_file)
    }
    fn saved(state_file: &Path) -> State { serde_json::from_slice(&fs::read(state_file).unwrap()).unwrap() }
    fn leftovers(state_file: &Path) -> Vec<String> {
        fs::read_dir(mods_dir(state_file)).map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with('.')).collect()).unwrap_or_default()
    }

    #[test]
    fn a_folder_is_copied_into_the_library_at_the_end_of_the_load_order_and_saved() {
        let (dir, mut state, state_file) = setup("lib-folder");
        state.mods.push(ModEntry { name: "Old".into(), source: dir.path().join("old"), enabled: false, load_order: 7, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        dir.write("in/Rocks/Meshes/rock.nif", b"mesh");
        let added = import_folder(&mut state, &state_file, &dir.path().join("in/Rocks")).unwrap();
        assert_eq!(added.names, ["Rocks"]);
        assert_eq!(fs::read(mods_dir(&state_file).join("Rocks/Meshes/rock.nif")).unwrap(), b"mesh");
        let rocks = saved(&state_file).mods.into_iter().find(|entry| entry.name == "Rocks").unwrap();
        assert!(rocks.enabled && rocks.load_order == 8, "after the highest load order, not after the count");
        assert!(state.deployment_pending && leftovers(&state_file).is_empty());
    }

    #[test]
    fn a_folder_with_a_symlink_or_a_taken_name_is_refused_and_leaves_nothing_behind() {
        let (dir, mut state, state_file) = setup("lib-folder-bad");
        dir.write("in/Linked/real.txt", b"x");
        std::os::unix::fs::symlink(dir.path().join("in/Linked/real.txt"), dir.path().join("in/Linked/link.txt")).unwrap();
        let error = import_folder(&mut state, &state_file, &dir.path().join("in/Linked")).unwrap_err().to_string();
        assert!(error.contains("symlink"), "{error}");
        assert!(!mods_dir(&state_file).join("Linked").exists() && leftovers(&state_file).is_empty() && state.mods.is_empty());
        dir.write("in/Rocks/a.txt", b"x");
        import_folder(&mut state, &state_file, &dir.path().join("in/Rocks")).unwrap();
        assert!(import_folder(&mut state, &state_file, &dir.path().join("in/Rocks")).unwrap_err().to_string().contains("already exists"));
        assert_eq!(state.mods.len(), 1);
    }

    #[test]
    fn a_failed_save_takes_the_import_back_out() {
        let (dir, mut state, _) = setup("lib-savefail");
        dir.write("in/Rocks/a.txt", b"x");
        dir.write("blocker", b"a file where the state folder should be");
        let state_file = dir.path().join("blocker/state.json");
        assert!(import_folder(&mut state, &state_file, &dir.path().join("in/Rocks")).is_err());
        assert!(state.mods.is_empty() && !state.deployment_pending);
    }

    #[test]
    fn a_ba2_round_trips_through_pack_extract_and_import_keeping_its_folders() {
        let (dir, mut state, state_file) = setup("lib-ba2");
        dir.write("in/Rocks/Meshes/rock.nif", b"mesh");
        import_folder(&mut state, &state_file, &dir.path().join("in/Rocks")).unwrap();
        state.mods[0].group = Some("Scenery".into());
        let packed = pack_mod(&mut state, &state_file, 0).unwrap();
        assert_eq!(packed.names, ["Rocks.ba2"]);
        let packed_entry = state.mods.iter().find(|entry| entry.name == "Rocks.ba2").unwrap();
        assert_eq!(packed_entry.group.as_deref(), Some("Scenery"), "a packed archive stays in its source mod's group");
        let archive = packed_entry.source.clone();
        assert!(pack_mod(&mut state, &state_file, 0).unwrap_err().to_string().contains("already exists"));

        extract_ba2(&mut state, &state_file, &archive).unwrap();
        let extracted = mods_dir(&state_file).join("Rocks - Extracted");
        assert_eq!(fs::read(extracted.join("meshes/rock.nif")).unwrap(), b"mesh", "the archive's single top folder is kept (BA2 names are lowercase), so the file still deploys to Data/meshes");

        let copy = dir.path().join("elsewhere/Copy.ba2");
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::copy(&archive, &copy).unwrap();
        let imported = import_ba2(&mut state, &state_file, &copy).unwrap();
        assert!(imported.message.contains("GNRL") && imported.message.contains("1 entries"), "{}", imported.message);
        assert_eq!(state.mods.iter().map(|entry| entry.load_order).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(leftovers(&state_file).is_empty());
    }

    #[test]
    fn only_a_ba2_file_can_be_imported_as_one() {
        let (dir, mut state, state_file) = setup("lib-notba2");
        let path = dir.write("in/readme.txt", b"x");
        assert!(import_ba2(&mut state, &state_file, &path).unwrap_err().to_string().contains(".ba2"));
        let fake = dir.write("in/fake.ba2", b"not an archive");
        assert!(import_ba2(&mut state, &state_file, &fake).is_err());
        assert!(state.mods.is_empty() && !mods_dir(&state_file).join("fake.ba2").exists());
    }

    #[test]
    fn removing_moves_a_disabled_mod_to_the_trash_and_closes_the_gap_in_the_load_order() {
        let (dir, mut state, state_file) = setup("lib-remove");
        for name in ["A", "B", "C"] { dir.write(&format!("in/{name}/{name}.txt"), b"x"); import_folder(&mut state, &state_file, &dir.path().join(format!("in/{name}"))).unwrap(); }
        assert!(remove_mod(&mut state, &state_file, 1).unwrap_err().to_string().contains("disable B"));
        state.mods[1].enabled = false;
        let message = remove_mod(&mut state, &state_file, 1).unwrap();
        assert!(message.starts_with("Moved B into "), "{message}");
        assert_eq!(saved(&state_file).mods.iter().map(|entry| (entry.name.as_str(), entry.load_order)).collect::<Vec<_>>(), [("A", 1), ("C", 2)]);
        assert!(!mods_dir(&state_file).join("B").exists());
        let trashed: Vec<_> = fs::read_dir(trash_dir(&state_file)).unwrap().flatten().map(|entry| entry.path()).collect();
        assert!(trashed.len() == 1 && trashed[0].join("B.txt").is_file());
    }

    #[test]
    fn a_mod_outside_the_library_is_never_moved_to_the_trash() {
        let (dir, mut state, state_file) = setup("lib-remove-outside");
        fs::create_dir_all(mods_dir(&state_file)).unwrap();
        dir.write("elsewhere/Keep/file.txt", b"x");
        state.mods.push(ModEntry { name: "Keep".into(), source: dir.path().join("elsewhere/Keep"), enabled: false, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert!(remove_mod(&mut state, &state_file, 0).unwrap_err().to_string().contains("outside the manager library"));
        assert!(dir.path().join("elsewhere/Keep/file.txt").is_file() && state.mods.len() == 1);
    }
}
