//! The mod library: importing a folder, a ZIP/7z/RAR archive or a BA2, extracting a BA2 into a loose-file mod, packing a loose-file
//! mod into BA2s, and moving a mod into the recoverable Trash. These used to be written once per frontend and had started to differ,
//! so both now call these functions and only choose what to show afterwards.
//!
//! Every operation works the same way: files are built in a hidden staging folder inside the library, moved into place only once
//! they are complete, and then the state file is saved. If any step fails, what was added is removed again and the state is left as
//! it was.

use crate::tr;
use crate::{archive, ba2, deploy, fold_path, is_ba2_file, modorder, ArchiveList, ModEntry, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

/// Where imported mods live: `f76manager-mods` next to the state file.
pub fn mods_dir(state_file: &Path) -> PathBuf { state_dir(state_file).join("f76manager-mods") }
/// Where removed mods go: `f76-manager-trash` next to the state file.
pub fn trash_dir(state_file: &Path) -> PathBuf { state_dir(state_file).join("f76-manager-trash") }
fn state_dir(state_file: &Path) -> &Path { state_file.parent().unwrap_or(Path::new(".")) }

fn nanos() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default() }

/// Bytes a mod takes in the library: the file's size for a BA2, the sum of its files for a folder (symlinks are not followed).
pub fn size_on_disk(source: &Path) -> Result<u64> {
    let metadata = fs::metadata(source)?;
    if !metadata.is_dir() { return Ok(metadata.len()); }
    let mut total = 0u64;
    for item in walkdir::WalkDir::new(source).follow_links(false) {
        let item = item?;
        if item.file_type().is_file() { total = total.saturating_add(item.metadata()?.len()); }
    }
    Ok(total)
}

/// A size for people: bytes below 1 KiB, otherwise one decimal in KiB, MiB, GiB or TiB.
pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 { return format!("{bytes} B"); }
    let mut size = bytes as f64;
    let mut unit = "KiB";
    for candidate in ["KiB", "MiB", "GiB", "TiB"] { size /= 1024.0; unit = candidate; if size < 1024.0 { break; } }
    format!("{size:.1} {unit}")
}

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
    let result = import_folder_unlogged(state, state_file, source);
    crate::activity::logged(state_file, "Import", result, |value| value.message.clone())
}
fn import_folder_unlogged(state: &mut State, state_file: &Path, source: &Path) -> Result<Added> {
    let source = source.canonicalize().with_context(|| format!("mod folder not found: {}", source.display()))?;
    anyhow::ensure!(source.is_dir(), "{}", tr!("select a mod folder"));
    let name = source.file_name().context(tr!("the folder has no name"))?.to_string_lossy().into_owned();
    let library = mods_dir(state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    let staging = Staging::new(&library, "import")?;
    copy_without_links(&source, &staging.0)?;
    fs::rename(&staging.0, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: tr!("Imported {name}. Deploy to apply it.", name) })
}

/// Unpack a ZIP, 7z or RAR mod archive into the library (see [`archive::import_archive`] for the checks).
pub fn import_archive(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let result = import_archive_unlogged(state, state_file, path);
    crate::activity::logged(state_file, "Import", result, |value| value.message.clone())
}
fn import_archive_unlogged(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let imported = archive::import_archive_using(path, &mods_dir(state_file), state.seven_zip.as_deref())?;
    let name = imported.name.clone();
    let names = register(state, state_file, vec![(imported.name, imported.target, None)])?;
    Ok(Added { names, message: tr!("Imported {name}. Deploy to apply it.", name) })
}

/// Copy a `.ba2` into the library after checking that it can be read.
pub fn import_ba2(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let result = import_ba2_unlogged(state, state_file, path);
    crate::activity::logged(state_file, "Import", result, |value| value.message.clone())
}
fn import_ba2_unlogged(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let source = path.canonicalize().with_context(|| format!("BA2 file not found: {}", path.display()))?;
    anyhow::ensure!(source.is_file() && is_ba2_file(&source), "{}", tr!("select a .ba2 file"));
    let (kind, entries) = ba2::list(&source)?;
    let name = source.file_name().context(tr!("the BA2 file has no name"))?.to_string_lossy().into_owned();
    let library = mods_dir(state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    let staging = Staging::new(&library, "import-ba2")?;
    let staged = staging.0.join(&name);
    fs::copy(&source, &staged)?;
    fs::rename(&staged, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: tr!("Imported {kind} BA2 {name} ({entries} entries). Deploy to apply it.", kind, name, entries = entries.len()) })
}

/// Import one path by what it is: a folder as a loose-file mod, a `.ba2` as an archive mod, a `.zip`, `.7z` or `.rar` by unpacking it.
pub fn import_any(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let extension = path.extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if path.is_dir() { return import_folder(state, state_file, path); }
    match extension.as_str() {
        "ba2" => import_ba2(state, state_file, path),
        "zip" | "7z" | "rar" => import_archive(state, state_file, path),
        _ => anyhow::bail!("{}", tr!("not a mod folder, .ba2, .zip, .7z or .rar")),
    }
}

/// The result of importing several paths at once, such as files dropped onto the window.
#[derive(Debug)]
pub struct Imports { pub imported: Vec<String>, pub failed: Vec<(String, String)> }
impl Imports {
    pub fn summary(&self) -> String {
        let failed = self.failed.iter().map(|(name, error)| format!("{name}: {error}")).collect::<Vec<_>>().join("; ");
        match (self.imported.len(), self.failed.len()) {
            (0, 0) => "Nothing to import".into(),
            (_, 0) => tr!("Imported {imported}. Deploy to apply.", imported = self.imported.join(", ")),
            (0, _) => format!("Nothing was imported. {failed}"),
            _ => tr!("Imported {imported}. Not imported: {failed}", failed, imported = self.imported.join(", ")),
        }
    }
}

/// Import each path with [`import_any`]. One that fails does not stop the others; each import is complete or not there at all.
pub fn import_paths(state: &mut State, state_file: &Path, paths: &[PathBuf]) -> Imports {
    let mut result = Imports { imported: Vec::new(), failed: Vec::new() };
    for path in paths {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        match import_any(state, state_file, path) {
            Ok(added) => result.imported.extend(added.names),
            Err(error) => result.failed.push((name, format!("{error:#}"))),
        }
    }
    result
}

/// Extract a BA2 into a new loose-file mod called `<archive name> - Extracted`. The paths inside the archive are kept exactly, top
/// folder included, because they are the paths the files need under `Data`.
pub fn extract_ba2(state: &mut State, state_file: &Path, archive: &Path) -> Result<Added> {
    let result = extract_ba2_unlogged(state, state_file, archive);
    crate::activity::logged(state_file, "Extract BA2", result, |value| value.message.clone())
}
fn extract_ba2_unlogged(state: &mut State, state_file: &Path, archive: &Path) -> Result<Added> {
    let base = archive.file_stem().context(tr!("the BA2 file has no name"))?.to_string_lossy().into_owned();
    let name = format!("{base} - Extracted");
    let library = mods_dir(state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    let staging = Staging::new(&library, "extract-ba2")?;
    let (kind, count) = ba2::extract(archive, &staging.0)?;
    fs::rename(&staging.0, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: tr!("Extracted {count} {kind} entries as {name}", count, kind, name) })
}

/// Build BA2s from the loose-file mod at `index`: one general archive and, when the mod has textures, a separate texture archive
/// (`<name> - Main.ba2` and `<name> - Textures.ba2`; just `<name>.ba2` when there is only one kind). The new archives join the
/// load order at the end, in the same group as the source mod. The source mod is left as it is.
pub fn pack_mod(state: &mut State, state_file: &Path, index: usize) -> Result<Added> {
    let result = pack_mod_unlogged(state, state_file, index);
    crate::activity::logged(state_file, "Build BA2", result, |value| value.message.clone())
}
fn pack_mod_unlogged(state: &mut State, state_file: &Path, index: usize) -> Result<Added> {
    let source = state.mods.get(index).context(tr!("no mod is selected"))?.clone();
    anyhow::ensure!(source.source.is_dir(), "{}", tr!("select a loose-file mod folder to build a BA2"));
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
    Ok(Added { names, message: tr!("Built {wanted}: {general_count} general file(s), {texture_count} texture(s)", general_count, texture_count, wanted = wanted.join(" and ")) })
}

/// Allow or forbid a mod to replace files the game shipped. Allowed, a deploy backs the game's file up (tagged with the Steam build
/// id) before putting the mod's in its place, and puts it back when the mod's file goes.
pub fn set_replace_game_files(state: &mut State, state_file: &Path, index: usize, allow: bool) -> Result<String> {
    let result = set_replace_game_files_unlogged(state, state_file, index, allow);
    crate::activity::logged(state_file, "Replace game files", result, |message| message.clone())
}
fn set_replace_game_files_unlogged(state: &mut State, state_file: &Path, index: usize, allow: bool) -> Result<String> {
    let name = state.mods.get(index).context(tr!("no mod is selected"))?.name.clone();
    let before = state.replace_game_files.clone();
    state.replace_game_files.retain(|each| !each.eq_ignore_ascii_case(&name));
    if allow { state.replace_game_files.push(name.clone()); }
    if let Err(error) = state.save_to(state_file) { state.replace_game_files = before; return Err(error); }
    Ok(if allow { tr!("{name} may now replace game files; the game's own files are backed up first and put back when you undeploy", name) } else { tr!("{name} may no longer replace game files; files it already replaced are put back on the next deploy", name) })
}

/// What [`add_files`] did, and a line for the status bar.
#[derive(Debug, PartialEq, Eq)]
pub struct FilesAdded { pub added: usize, pub replaced: usize, pub message: String }

/// Every regular file under `source` (or `source` itself when it is a file) with the path it gets under `into`. Symlinks are refused.
fn files_to_add(source: &Path, into: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    if source.is_file() { return Ok(vec![(source.to_path_buf(), into.join(source.file_name().context(tr!("the file has no name"))?))]); }
    anyhow::ensure!(source.is_dir(), "nothing to add at {}", source.display());
    let mut files = Vec::new();
    for item in walkdir::WalkDir::new(source).follow_links(false) {
        let item = item?;
        let relative = item.path().strip_prefix(source)?;
        anyhow::ensure!(!item.file_type().is_symlink(), "the folder contains a symlink ({}); copy the real file in instead", relative.display());
        if item.file_type().is_file() { files.push((item.path().to_path_buf(), into.join(relative))); }
    }
    anyhow::ensure!(!files.is_empty(), "{} has no files to add", source.display());
    Ok(files)
}

/// Copy files, and every file in the given folders, into the loose-file mod at `index`, under the mod-relative folder `into` (empty for the
/// mod's top level). A file that already exists is replaced, matching its existing spelling when only the letter case differs, so
/// the mod never ends up with two names for one game path. Either every file goes in or, on any failure, the mod is put back exactly
/// as it was.
pub fn add_files(state: &mut State, state_file: &Path, index: usize, sources: &[PathBuf], into: &Path) -> Result<FilesAdded> {
    let result = add_files_unlogged(state, state_file, index, sources, into);
    crate::activity::logged(state_file, "Add files", result, |value| value.message.clone())
}
fn add_files_unlogged(state: &mut State, state_file: &Path, index: usize, sources: &[PathBuf], into: &Path) -> Result<FilesAdded> {
    let entry = state.mods.get(index).context(tr!("no mod is selected"))?.clone();
    anyhow::ensure!(entry.source.is_dir(), "{} is a BA2 archive; files can only be added to a loose-file mod", entry.name);
    if !into.as_os_str().is_empty() { crate::validate_relative(into).context(tr!("the target folder must be a plain path inside the mod"))?; }
    let library = mods_dir(state_file);
    let root = entry.source.canonicalize().context(tr!("the mod's folder is missing from the library"))?;
    anyhow::ensure!(root.starts_with(library.canonicalize().context(tr!("the mod library is missing"))?), tr!("refusing to change a mod outside the manager library"));
    anyhow::ensure!(!sources.is_empty(), "{}", tr!("choose files or a folder to add"));
    // Existing files by case-folded path, so a new file replaces the one the game would see instead of adding a second spelling.
    let mut existing = std::collections::HashMap::new();
    for item in walkdir::WalkDir::new(&root).follow_links(false) {
        let item = item?;
        if item.file_type().is_file() { let relative = item.path().strip_prefix(&root)?.to_path_buf(); existing.insert(fold_path(&relative), relative); }
    }
    let mut seen = std::collections::HashSet::new();
    let mut plan = Vec::new();
    let mut wanted = Vec::new();
    for source in sources {
        let source = source.canonicalize().with_context(|| format!("not found: {}", source.display()))?;
        anyhow::ensure!(!source.starts_with(&root), "the files to add are already inside {}", entry.name);
        wanted.extend(files_to_add(&source, into)?);
    }
    for (from, relative) in wanted {
        let relative = existing.get(&fold_path(&relative)).cloned().unwrap_or(relative);
        anyhow::ensure!(seen.insert(fold_path(&relative)), "two of the files to add differ only by letter case: {}", relative.display());
        plan.push((from, relative));
    }
    // Queue the deploy first: if this save fails nothing has changed, and if a later step fails a queued deploy is harmless.
    if entry.enabled && !state.deployment_pending { state.deployment_pending = true; state.save_to(state_file)?; }
    let staging = Staging::new(&library, "add-files")?;
    let (new_dir, old_dir) = (staging.0.join("new"), staging.0.join("old"));
    for (from, relative) in &plan {
        let staged = new_dir.join(relative);
        if let Some(parent) = staged.parent() { fs::create_dir_all(parent)?; }
        fs::copy(from, &staged).with_context(|| format!("copying {}", from.display()))?;
    }
    // Swap the files in one by one, remembering each step so a failure can be undone in reverse.
    let mut placed: Vec<(PathBuf, bool)> = Vec::new();
    let mut created_dirs: Vec<PathBuf> = Vec::new();
    let swap = (|| -> Result<()> {
        for (_, relative) in &plan {
            let target = root.join(relative);
            if let Some(parent) = target.parent() {
                let mut missing: Vec<PathBuf> = parent.ancestors().take_while(|dir| !dir.exists()).map(Path::to_path_buf).collect();
                fs::create_dir_all(parent)?;
                missing.reverse(); created_dirs.extend(missing);
            }
            let replaced = fs::symlink_metadata(&target).is_ok();
            if replaced { let old = old_dir.join(relative); if let Some(parent) = old.parent() { fs::create_dir_all(parent)?; } fs::rename(&target, &old)?; }
            placed.push((relative.clone(), replaced));
            fs::rename(new_dir.join(relative), &target)?;
        }
        Ok(())
    })();
    if let Err(error) = swap {
        for (relative, replaced) in placed.iter().rev() {
            let target = root.join(relative);
            if fs::symlink_metadata(&target).is_ok() && new_dir.join(relative).symlink_metadata().is_err() { let _ = fs::remove_file(&target); }
            if *replaced { let _ = fs::rename(old_dir.join(relative), &target); }
        }
        for dir in created_dirs.iter().rev() { let _ = fs::remove_dir(dir); }
        return Err(error.context(format!("nothing was changed in {}", entry.name)));
    }
    let replaced = placed.iter().filter(|(_, replaced)| *replaced).count();
    let added = placed.len() - replaced;
    let message = tr!("Added {added} and replaced {replaced} file(s) in {name}{enabled}", added, replaced, name = entry.name, enabled = if entry.enabled { ". Deploy to apply them." } else { "" });
    if crate::bundles::bundle_of(state, &entry.name).is_some() {
        crate::bundles::mark_changed(state, &entry.name);
        state.save_to(state_file).context(tr!("the files were added, but marking the mod's bundle for a rebuild could not be saved"))?;
    }
    Ok(FilesAdded { added, replaced, message })
}

/// Move the disabled mod at `index` into the Trash (`<name>-<timestamp>` under [`trash_dir`]) and take it out of the load order.
/// When anything is deployed, a deploy runs first so the mod's files leave the game folder, and again afterwards when BA2s are
/// deployed, because their numbered aliases follow the load order.
pub fn remove_mod(state: &mut State, state_file: &Path, index: usize) -> Result<String> {
    let result = remove_mod_unlogged(state, state_file, index);
    crate::activity::logged(state_file, "Move to Trash", result, |value| value.clone())
}
fn remove_mod_unlogged(state: &mut State, state_file: &Path, index: usize) -> Result<String> {
    let entry = state.mods.get(index).context(tr!("no mod is selected"))?.clone();
    anyhow::ensure!(!entry.enabled, "disable {} before moving it to the Trash", entry.name);
    if !state.deployed_files.is_empty() { deploy::deploy(state, state_file)?; }
    let source = entry.source.canonicalize().context(tr!("the mod's files are missing from the library"))?;
    let library = mods_dir(state_file).canonicalize().context(tr!("the mod library is missing"))?;
    anyhow::ensure!(source.starts_with(&library) && source != library, "{}", tr!("refusing to move a file outside the manager library to the Trash"));
    if source.is_dir() {
        let root = if source.join("Data").is_dir() { source.join("Data") } else { source.clone() };
        for item in walkdir::WalkDir::new(&root).follow_links(false) {
            let item = item?;
            if !item.file_type().is_file() { continue; }
            let key = fold_path(item.path().strip_prefix(&root)?);
            anyhow::ensure!(!state.deployed_files.iter().any(|owned| fold_path(&owned.path) == key), "{}", tr!("{name} may still own deployed files; undeploy first", name = entry.name));
        }
    }
    let trash_root = trash_dir(state_file);
    fs::create_dir_all(&trash_root)?;
    let trash = trash_root.join(format!("{}-{}", entry.name, nanos()));
    fs::rename(&source, &trash).context(tr!("moving the mod into the Trash"))?;
    let before = (state.mods.clone(), state.bundles.clone());
    state.mods.remove(index);
    modorder::renumber(&mut state.mods);
    // A trashed member leaves its bundle (which then needs a rebuild); a trashed bundle archive is no longer the bundle's.
    for bundle in &mut state.bundles {
        let before_members = bundle.members.len();
        bundle.members.retain(|member| !member.eq_ignore_ascii_case(&entry.name));
        if bundle.members.len() != before_members { bundle.stale = true; }
        bundle.archives.retain(|archive| !archive.eq_ignore_ascii_case(&entry.name));
    }
    if let Err(error) = state.save_to(state_file) {
        (state.mods, state.bundles) = before;
        let _ = fs::rename(&trash, &source);
        return Err(error);
    }
    let message = tr!("Moved {name} into {trash}", name = entry.name, trash = trash.display());
    if state.has_deployed_ba2() { deploy::deploy(state, state_file).context(tr!("the mod is in the Trash, but re-numbering the deployed BA2s failed; deploy again"))?; }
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
    fn several_paths_import_by_kind_and_one_failure_does_not_stop_the_rest() {
        let (dir, mut state, state_file) = setup("lib-import-paths");
        dir.write("drop/Rocks/Meshes/rock.nif", b"mesh");
        let notes = dir.write("drop/notes.txt", b"x");
        import_folder(&mut state, &state_file, &dir.path().join("drop/Rocks")).unwrap();
        pack_mod(&mut state, &state_file, 0).unwrap();
        let archive = dir.path().join("drop/Pack.ba2");
        fs::copy(mods_dir(&state_file).join("Rocks.ba2"), &archive).unwrap();
        dir.write("drop/Trees/tree.nif", b"tree");
        let result = import_paths(&mut state, &state_file, &[dir.path().join("drop/Trees"), notes, archive, dir.path().join("drop/Rocks")]);
        assert_eq!(result.imported, ["Trees", "Pack.ba2"]);
        assert_eq!(result.failed.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["notes.txt", "Rocks"]);
        let summary = result.summary();
        assert!(summary.starts_with("Imported Trees, Pack.ba2. Not imported: notes.txt: not a mod folder") && summary.contains("Rocks: a mod named 'Rocks' already exists"), "{summary}");
        assert_eq!(import_paths(&mut state, &state_file, &[]).summary(), "Nothing to import");
    }

    #[test]
    fn sizes_add_up_a_folder_and_read_well() {
        let (dir, _, _) = setup("lib-size");
        dir.write("m/a.bin", &[0; 1000]);
        dir.write("m/sub/b.bin", &[0; 1048]);
        assert_eq!(size_on_disk(&dir.path().join("m")).unwrap(), 2048);
        assert_eq!(size_on_disk(&dir.path().join("m/a.bin")).unwrap(), 1000);
        assert_eq!([format_size(1023), format_size(2048), format_size(5 * 1024 * 1024), format_size(3 << 40)], ["1023 B", "2.0 KiB", "5.0 MiB", "3.0 TiB"]);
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

    fn loose_mod(dir: &TempDir, state: &mut State, state_file: &Path, name: &str, files: &[(&str, &str)]) {
        for (relative, contents) in files { dir.write(&format!("in/{name}/{relative}"), contents.as_bytes()); }
        import_folder(state, state_file, &dir.path().join(format!("in/{name}"))).unwrap();
    }
    fn read(state_file: &Path, relative: &str) -> String { fs::read_to_string(mods_dir(state_file).join(relative)).unwrap() }

    #[test]
    fn adding_a_folder_merges_it_into_the_mod_and_replaces_files_by_their_game_path() {
        let (dir, mut state, state_file) = setup("lib-add");
        loose_mod(&dir, &mut state, &state_file, "Rocks", &[("Meshes/rock.nif", "old"), ("readme.txt", "keep")]);
        state.deployment_pending = false;
        dir.write("extra/meshes/ROCK.nif", b"new");
        dir.write("extra/Textures/rock.dds", b"tex");
        let result = add_files(&mut state, &state_file, 0, &[dir.path().join("extra")], Path::new("")).unwrap();
        assert_eq!((result.added, result.replaced), (1, 1));
        assert_eq!(read(&state_file, "Rocks/Meshes/rock.nif"), "new", "the existing spelling is kept, so there is still one rock.nif");
        assert!(!mods_dir(&state_file).join("Rocks/meshes").exists());
        assert_eq!(read(&state_file, "Rocks/Textures/rock.dds"), "tex");
        assert_eq!(read(&state_file, "Rocks/readme.txt"), "keep");
        assert!(state.deployment_pending && saved(&state_file).deployment_pending, "an enabled mod that changed needs a deploy");
        assert!(leftovers(&state_file).is_empty());
    }

    #[test]
    fn a_single_file_goes_into_the_named_folder_inside_the_mod() {
        let (dir, mut state, state_file) = setup("lib-add-file");
        loose_mod(&dir, &mut state, &state_file, "Rocks", &[("a.txt", "a")]);
        let file = dir.write("loose/pebble.nif", b"p");
        let result = add_files(&mut state, &state_file, 0, std::slice::from_ref(&file), Path::new("Meshes/Small")).unwrap();
        assert_eq!(result.added, 1);
        assert_eq!(read(&state_file, "Rocks/Meshes/Small/pebble.nif"), "p");
        let twin = dir.write("other/PEBBLE.nif", b"q");
        assert!(add_files(&mut state, &state_file, 0, &[file.clone(), twin], Path::new("x")).unwrap_err().to_string().contains("letter case"));
        assert!(!mods_dir(&state_file).join("Rocks/x").exists(), "a refused add changes nothing");
        for bad in ["../escape", "/abs"] { assert!(add_files(&mut state, &state_file, 0, std::slice::from_ref(&file), Path::new(bad)).is_err(), "{bad}"); }
    }

    #[test]
    fn a_failure_part_way_puts_every_file_back() {
        let (dir, mut state, state_file) = setup("lib-add-rollback");
        loose_mod(&dir, &mut state, &state_file, "Rocks", &[("Meshes/a.nif", "old a"), ("Meshes/b.nif", "old b")]);
        dir.write("extra/Meshes/a.nif", b"new a");
        dir.write("extra/Meshes/b.nif/inner.txt", b"a folder where the mod has a file");
        assert!(add_files(&mut state, &state_file, 0, &[dir.path().join("extra")], Path::new("")).unwrap_err().to_string().contains("nothing was changed"));
        assert_eq!(read(&state_file, "Rocks/Meshes/a.nif"), "old a");
        assert_eq!(read(&state_file, "Rocks/Meshes/b.nif"), "old b");
        assert!(leftovers(&state_file).is_empty());
    }

    #[test]
    fn files_cannot_be_added_to_a_ba2_or_from_inside_the_mod_or_with_links() {
        let (dir, mut state, state_file) = setup("lib-add-refuse");
        let archive = dir.write("in/Pack.ba2", b"x");
        state.mods.push(ModEntry { name: "Pack.ba2".into(), source: archive.clone(), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert!(add_files(&mut state, &state_file, 0, std::slice::from_ref(&archive), Path::new("")).unwrap_err().to_string().contains("loose-file mod"));
        loose_mod(&dir, &mut state, &state_file, "Rocks", &[("a.txt", "a")]);
        assert!(add_files(&mut state, &state_file, 1, &[mods_dir(&state_file).join("Rocks/a.txt")], Path::new("")).unwrap_err().to_string().contains("already inside"));
        dir.write("linked/real.txt", b"x");
        std::os::unix::fs::symlink(dir.path().join("linked/real.txt"), dir.path().join("linked/link.txt")).unwrap();
        assert!(add_files(&mut state, &state_file, 1, &[dir.path().join("linked")], Path::new("")).unwrap_err().to_string().contains("symlink"));
        assert!(!mods_dir(&state_file).join("Rocks/real.txt").exists());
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
    fn trashing_or_changing_a_bundle_member_keeps_the_bundle_in_step() {
        let (dir, mut state, state_file) = setup("lib-bundle-sync");
        for name in ["A", "B"] { dir.write(&format!("in/{name}/Meshes/{name}.nif"), b"x"); import_folder(&mut state, &state_file, &dir.path().join(format!("in/{name}"))).unwrap(); }
        crate::bundles::add_member(&mut state, &state_file, "Pack", 0).unwrap();
        crate::bundles::add_member(&mut state, &state_file, "Pack", 1).unwrap();
        crate::bundles::build(&mut state, &state_file, "Pack").unwrap();
        let extra = dir.write("loose/c.nif", b"c");
        add_files(&mut state, &state_file, 0, &[extra], Path::new("Meshes")).unwrap();
        assert!(state.bundles[0].stale, "changing a member's files means the bundle needs a rebuild");
        crate::bundles::build(&mut state, &state_file, "Pack").unwrap();
        remove_mod(&mut state, &state_file, 1).unwrap();
        assert_eq!((state.bundles[0].members.clone(), state.bundles[0].stale), (vec!["A".to_string()], true));
        let archive = state.mods.iter().position(|entry| entry.name == "Pack - Bundle.ba2").unwrap();
        state.mods[archive].enabled = false;
        remove_mod(&mut state, &state_file, archive).unwrap();
        assert!(state.bundles[0].archives.is_empty() && !state.bundles[0].is_built());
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
