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

/// Where imported mods live: the folder chosen in Settings (`~/fo76mods` for new installs), or `f76manager-mods` next to the state
/// file for installs from before it could be chosen.
pub fn mods_dir(state: &State, state_file: &Path) -> PathBuf { state.library_dir.clone().unwrap_or_else(|| legacy_mods_dir(state_file)) }
/// The library's old fixed place: `f76manager-mods` next to the state file.
pub fn legacy_mods_dir(state_file: &Path) -> PathBuf { state_dir(state_file).join("f76manager-mods") }
/// The library for a new install: `~/fo76mods`.
pub fn home_library() -> Option<PathBuf> { directories::BaseDirs::new().map(|dirs| dirs.home_dir().join("fo76mods")) }
/// Root scanned by the config editor, with an optional override in Settings.
pub fn mod_configs_dir(state: &State, state_file: &Path) -> PathBuf {
    state.mod_configs_dir.clone().unwrap_or_else(|| mods_dir(state, state_file).join("MOD_CONFIGS"))
}
/// Attachments keep their game-relative paths. Older libraries continue to use their existing Data folder.
pub fn attached_root(state: &State, state_file: &Path) -> PathBuf {
    let library = mods_dir(state, state_file);
    let legacy = library.join("Data");
    if legacy.is_dir() { legacy } else { library.join("MOD_CONFIGS") }
}
/// Where removed mods go: `f76-manager-trash` next to the state file.
pub fn trash_dir(state_file: &Path) -> PathBuf { state_dir(state_file).join("f76-manager-trash") }
fn state_dir(state_file: &Path) -> &Path { state_file.parent().unwrap_or(Path::new(".")) }

fn nanos() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default() }

/// Visit the regular files of a source without following links inside its folders.
pub(crate) fn visit_files(source: &Path, mut visit: impl FnMut(&Path, u64) -> Result<()>) -> Result<()> {
    let metadata = fs::metadata(source)?;
    if metadata.is_file() { return visit(source, metadata.len()); }
    anyhow::ensure!(metadata.is_dir(), "{} is not a regular file or directory", source.display());
    for item in walkdir::WalkDir::new(source).follow_links(false) {
        let item = item?;
        if item.file_type().is_file() { visit(item.path(), item.metadata()?.len())?; }
    }
    Ok(())
}

/// Exact file lengths in bytes, summed for a loose-file directory.
pub fn size_on_disk(source: &Path) -> Result<u64> {
    let mut total = 0u64;
    visit_files(source, |_, bytes| {
        total = total.checked_add(bytes).context("file sizes overflow u64")?;
        Ok(())
    })?;
    Ok(total)
}

pub(crate) fn mod_sources<'a>(state: &'a State, entry: &'a ModEntry) -> impl Iterator<Item = &'a Path> {
    std::iter::once(entry.source.as_path()).chain(crate::attached::of(state, &entry.name).iter().map(|file| file.source.as_path()))
}

/// Reuse a cached directory total this long if its modification time matches.
pub const MOD_SIZE_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// Read file lengths directly. Briefly cache directory totals to avoid walking loose mods every frame.
#[derive(Debug, Default)]
pub struct SizeCache(std::collections::HashMap<PathBuf, (Option<SystemTime>, std::time::Instant, Option<u64>)>);
impl SizeCache {
    /// Return the cached size in bytes, refreshing the entry when due.
    pub fn get(&mut self, source: &Path) -> Option<u64> {
        let metadata = fs::metadata(source).ok()?;
        if metadata.is_file() { return Some(metadata.len()); }
        if !metadata.is_dir() { return None; }
        let modified = metadata.modified().ok();
        if let Some((stamp, measured, size)) = self.0.get(source) {
            if *stamp == modified && measured.elapsed() < MOD_SIZE_REFRESH_INTERVAL {
                return *size;
            }
        }
        let size = size_on_disk(source).ok();
        self.0.insert(source.to_path_buf(), (modified, std::time::Instant::now(), size));
        size
    }

    /// Report the mod size including the relevant attached files.
    pub fn mod_size(&mut self, state: &State, entry: &ModEntry) -> Option<u64> {
        mod_sources(state, entry).try_fold(0u64, |total, source| total.checked_add(self.get(source)?))
    }

    /// Invalidate all cached sizes.
    pub fn clear(&mut self) { self.0.clear(); }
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
pub struct Added {
    /// Names of the newly registered entries.
    pub names: Vec<String>,
    /// Message describing the import result.
    pub message: String,
}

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

/// Names a mod in the library cannot have: `Data` holds the attached files, and hidden names are the library's own staging folders.
pub fn is_reserved_name(name: &str) -> bool { (name.eq_ignore_ascii_case("Data") || name.eq_ignore_ascii_case("MOD_CONFIGS")) || name.starts_with('.') }
fn ensure_free(target: &Path, name: &str) -> Result<()> {
    anyhow::ensure!(!is_reserved_name(name), "{}", tr!("a mod cannot be called {name}: the library keeps attached files in its attachment folder and its own work in hidden folders", name));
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
    let library = mods_dir(state, state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    // copying a folder that holds the library would copy the copy into itself without end
    anyhow::ensure!(!library.canonicalize().unwrap_or_else(|_| library.clone()).starts_with(&source), "{}", tr!("{path} holds the mod library itself; choose the mod's own folder", path = source.display()));
    let staging = Staging::new(&library, "import")?;
    copy_without_links(&source, &staging.0)?;
    fs::rename(&staging.0, &target)?;
    match split_package(state, state_file, &target, &name) {
        Ok(Some(added)) => return Ok(added),
        Ok(None) => {}
        Err(error) => { let _ = fs::remove_dir_all(&target); return Err(error); }
    }
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: tr!("Imported {name}. Deploy to apply it.", name) })
}

/// Import one independent file or folder. The library entry contains a Data tree with the original name intact.
pub fn import_standalone(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let result = import_standalone_unlogged(state, state_file, path);
    crate::activity::logged(state_file, "Import", result, |value| value.message.clone())
}

fn import_standalone_unlogged(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let basename = path.file_name().context(tr!("the file has no name"))?;
    let metadata = fs::symlink_metadata(path)?;
    anyhow::ensure!(metadata.is_file() || metadata.is_dir(), "select a regular file or folder: {}", path.display());
    let source = path.canonicalize()?;
    let name = format!("{} - Loose", basename.to_string_lossy());
    let library = mods_dir(state, state_file);
    let target = library.join(&name);
    ensure_free(&target, &name)?;
    fs::create_dir_all(&library)?;
    anyhow::ensure!(!library.canonicalize()?.starts_with(&source), "{}", tr!("{path} holds the mod library itself; choose the mod's own folder", path = source.display()));

    let staging = Staging::new(&library, "import-loose")?;
    let data = staging.0.join("Data");
    fs::create_dir(&data)?;
    let staged = data.join(basename);
    if metadata.is_dir() {
        fs::create_dir(&staged)?;
        copy_without_links(&source, &staged)?;
    } else {
        fs::copy(&source, &staged)?;
    }
    fs::rename(&staging.0, &target)?;
    let names = register(state, state_file, vec![(name.clone(), target, None)])?;
    Ok(Added { names, message: tr!("Imported {name}. Deploy to apply it.", name) })
}

/// A mod package (an unpacked archive or a copied folder, already at `folder` in the library) that holds BA2 archives is split: each
/// BA2 becomes an archive mod, and the other files (INI and JSON configs, loose assets) go to the library's attachment folder, attached to
/// the main archive (the first one not named for textures). A leading `Data/` in the package is dropped and `Root/` goes to the install
/// folder, as for loose mods; documents at the top of the package (readme, images) are left out. `None` when there is no BA2: the
/// package stays a loose-file mod. Nothing is moved unless every piece has a free place.
fn split_package(state: &mut State, state_file: &Path, folder: &Path, package: &str) -> Result<Option<Added>> {
    let (mut archives, mut others) = (Vec::new(), Vec::new());
    for item in walkdir::WalkDir::new(folder).follow_links(false).sort_by_file_name() {
        let item = item?;
        if !item.file_type().is_file() { continue; }
        if is_ba2_file(item.path()) { archives.push(item.path().to_path_buf()); } else { others.push(item.path().strip_prefix(folder)?.to_path_buf()); }
    }
    if archives.is_empty() { return Ok(None); }
    let library = mods_dir(state, state_file);
    let root = attached_root(state, state_file);
    let mut moves: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut names = Vec::new();
    for archive in &archives {
        let name = archive.file_name().context(tr!("the BA2 file has no name"))?.to_string_lossy().into_owned();
        anyhow::ensure!(!names.iter().any(|known: &String| known.eq_ignore_ascii_case(&name)), "{}", tr!("{package} holds two archives named {name}", package, name));
        ensure_free(&library.join(&name), &name)?;
        moves.push((archive.clone(), library.join(&name)));
        names.push(name);
    }
    let (mut files, mut left_out) = (Vec::new(), Vec::new());
    for relative in others {
        let mut parts: Vec<String> = relative.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
        if parts.len() == 1 && relative.extension().is_some_and(|ext| deploy::DOCUMENT_EXTENSIONS.iter().any(|doc| ext.eq_ignore_ascii_case(doc))) { left_out.push(parts.remove(0)); continue; }
        if parts.len() > 1 && parts[0].eq_ignore_ascii_case("Data") { parts.remove(0); }
        else if parts.len() > 1 && parts[0].eq_ignore_ascii_case("Root") { parts[0] = deploy::GAME_ROOT.into(); }
        let path: PathBuf = parts.iter().collect();
        crate::validate_relative(&path)?;
        let destination = root.join(&path);
        anyhow::ensure!(!destination.exists(), "{}", tr!("{path} is already in the library's attachment folder; move it away or attach it by hand", path = path.display()));
        moves.push((folder.join(&relative), destination));
        files.push(crate::attached::Attached { source: root.join(&path), path });
    }
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let undo = |done: &[(PathBuf, PathBuf)]| for (from, to) in done.iter().rev() { let _ = fs::rename(to, from); };
    for (from, to) in &moves {
        let moved = to.parent().map_or(Ok(()), fs::create_dir_all).and_then(|_| fs::rename(from, to).or_else(|_| fs::copy(from, to).and_then(|_| fs::remove_file(from))));
        if let Err(error) = moved { undo(&done); return Err(error.into()); }
        done.push((from.clone(), to.clone()));
    }
    let main = names.iter().find(|name| !name.to_lowercase().contains("texture")).unwrap_or(&names[0]).clone();
    if !files.is_empty() { state.attached_files.insert(main.clone(), files.clone()); }
    let registered = register(state, state_file, names.iter().map(|name| (name.clone(), library.join(name), None)).collect());
    let registered = match registered { Ok(registered) => registered, Err(error) => { state.attached_files.remove(&main); undo(&done); return Err(error); } };
    let _ = fs::remove_dir_all(folder);
    let mut message = if files.is_empty() { tr!("Imported {archives} from {package}. Deploy to apply it.", archives = registered.join(", "), package).to_string() }
        else { tr!("Imported {archives} from {package}, with {count} file(s) attached to {main}. Deploy to apply it.", archives = registered.join(", "), package, count = files.len(), main).to_string() };
    if !left_out.is_empty() { message += &format!(" {}", tr!("Left out: {files}", files = left_out.join(", "))); }
    Ok(Some(Added { names: registered, message }))
}

/// Unpack a ZIP, 7z or RAR mod archive into the library (see [`archive::import_archive`] for the checks).
pub fn import_archive(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let result = import_archive_unlogged(state, state_file, path);
    crate::activity::logged(state_file, "Import", result, |value| value.message.clone())
}
fn import_archive_unlogged(state: &mut State, state_file: &Path, path: &Path) -> Result<Added> {
    let imported = archive::import_archive_using(path, &mods_dir(state, state_file), state.seven_zip.as_deref())?;
    match split_package(state, state_file, &imported.target, &imported.name) {
        Ok(Some(added)) => return Ok(added),
        Ok(None) => {}
        Err(error) => { let _ = fs::remove_dir_all(&imported.target); return Err(error); }
    }
    let name = imported.name.clone();
    let names = register(state, state_file, vec![(imported.name, imported.target, None)])?;
    Ok(Added { names, message: tr!("Imported {name}. Deploy to apply it.", name) })
}

/// Move the whole library to `to` (an empty or new folder) and point everything at it: each mod's source, bundle archives and the
/// manager's symlinks in the game (rewritten in place, so nothing needs to be deployed again and the INI lists stay as they are).
/// A rename when both are on one filesystem, else a copy that removes the old folder only once everything is in place.
pub fn move_library(state: &mut State, state_file: &Path, to: &Path) -> Result<String> {
    let result = move_library_unlogged(state, state_file, to);
    crate::activity::logged(state_file, "Move library", result, |message| message.clone())
}
fn move_library_unlogged(state: &mut State, state_file: &Path, to: &Path) -> Result<String> {
    let from = mods_dir(state, state_file);
    fs::create_dir_all(&from)?;
    let from = from.canonicalize()?;
    anyhow::ensure!(to.is_absolute(), "{}", tr!("give the library folder as a full path"));
    if to.exists() {
        let to = to.canonicalize()?;
        if to == from { return Ok(tr!("The mod library is already {path}", path = to.display())); }
        anyhow::ensure!(to.is_dir() && fs::read_dir(&to)?.next().is_none(), "{}", tr!("{path} is not empty; choose a new or empty folder", path = to.display()));
    }
    let parent = to.parent().context(tr!("the library folder needs a parent folder"))?;
    fs::create_dir_all(parent)?;
    let target = parent.canonicalize()?.join(to.file_name().context(tr!("the library folder has no name"))?);
    anyhow::ensure!(!target.starts_with(&from) && !from.starts_with(&target), "{}", tr!("the new library folder cannot be inside the old one, or the other way round"));
    let before: State = serde_json::from_value(serde_json::to_value(&*state)?)?;
    if target.is_dir() { fs::remove_dir(&target)?; }
    let copied = match fs::rename(&from, &target) {
        Ok(()) => false,
        Err(_) => { deploy::copy_tree(&from, &target)?; true }
    };
    let moved = |path: &Path| path.strip_prefix(&from).ok().map(|rest| target.join(rest));
    let mut relinked = Vec::new();
    let operation = (|| -> Result<()> {
        for entry in &mut state.mods {
            if let Some(path) = moved(&entry.source) { entry.source = path; }
        }
        for file in state.attached_files.values_mut().flatten() {
            if let Some(path) = moved(&file.source) { file.source = path; }
        }
        if let Some(path) = state.mod_configs_dir.as_deref().and_then(&moved) {
            state.mod_configs_dir = Some(path);
        }
        // Use each branch's own Data path so the inactive installation follows the move too.
        let active_data = state.data_dir().ok();
        let active = std::iter::once((active_data, &mut state.deployed_files));
        let parked = state.parked_branches.iter_mut().map(|branch| {
            let data = branch.game_dir.as_deref().and_then(crate::normalize_game_dir).map(|game| game.join("Data"));
            (data, &mut branch.deployed_files)
        });
        for (data, files) in active.chain(parked) {
            let Some(data) = data else { continue };
            for owned in files {
                let Some(old_source) = &owned.symlink_target else { continue };
                let Some(new_source) = moved(old_source) else { continue };
                let link = deploy::target_of(&data, &owned.path);
                if fs::symlink_metadata(&link).is_ok_and(|meta| meta.file_type().is_symlink()) {
                    deploy::verify_deployed(&data, owned)?;
                    deploy::install_source(&new_source, &link, true)?;
                    relinked.push((link, old_source.clone()));
                }
                owned.symlink_target = Some(new_source.clone());
                owned.source_path = Some(new_source);
            }
        }
        state.library_dir = Some(target.clone());
        state.save_to(state_file)
    })();
    if let Err(error) = operation {
        // Restore the old source directory before recreating links that depend on it.
        *state = before;
        let mut rollback_errors = Vec::new();
        if !copied {
            if let Err(rollback) = fs::rename(&target, &from) {
                rollback_errors.push(rollback.to_string());
            }
        }
        for (link, old_source) in relinked.into_iter().rev() {
            if let Err(rollback) = deploy::install_source(&old_source, &link, true) {
                rollback_errors.push(rollback.to_string());
            }
        }
        // Keep the copied library if any link could still depend on it.
        if copied && rollback_errors.is_empty() {
            if let Err(rollback) = fs::remove_dir_all(&target) {
                rollback_errors.push(rollback.to_string());
            }
        }
        if rollback_errors.is_empty() { return Err(error); }
        return Err(error.context(format!("Could not fully roll back the library move: {}", rollback_errors.join("; "))));
    }
    if copied { fs::remove_dir_all(&from)?; }
    Ok(tr!("Moved the mod library to {path} ({mods} mod(s), {links} game link(s) updated)", path = target.display(), mods = state.mods.len(), links = relinked.len()))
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
    let library = mods_dir(state, state_file);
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
pub struct Imports {
    /// Names of the successfully imported mods.
    pub imported: Vec<String>,
    /// Source names and error messages for imports that failed.
    pub failed: Vec<(String, String)>,
}
impl Imports {
    /// Summarize successes and failures from the batch.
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
    let library = mods_dir(state, state_file);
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
    let library = mods_dir(state, state_file);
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
pub struct FilesAdded {
    /// Number of new files placed in the mod.
    pub added: usize,
    /// Number of existing files replaced.
    pub replaced: usize,
    /// Message describing the changes to the mod.
    pub message: String,
}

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
    let library = mods_dir(state, state_file);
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

/// Move the mod at `index` and the files attached to it into the Trash as one folder, `<name>-<timestamp>` under [`trash_dir`]: the
/// mod keeps its file or folder name inside it and attached files go under `Data/`. The mod leaves the load order. An enabled mod is
/// disabled first. When anything is deployed, a deploy runs first so the mod's files leave the game folder, and again afterwards when
/// BA2s are deployed, because their numbered aliases follow the load order. Nothing is deleted here; emptying the Trash does that.
pub fn remove_mod(state: &mut State, state_file: &Path, index: usize) -> Result<String> {
    let result = remove_mod_unlogged(state, state_file, index);
    crate::activity::logged(state_file, "Move to Trash", result, |value| value.clone())
}
/// Rename `from` to `to`, or copy and remove when they are on different drives.
/// Rename `from` to `to`, or copy and remove when they are on different drives. A removal that fails part way puts the copy back,
/// so `from` is whole again and `to` gone.
fn move_path(from: &Path, to: &Path) -> Result<()> {
    if fs::rename(from, to).is_ok() { return Ok(()); }
    if from.is_dir() {
        deploy::copy_tree(from, to)?;
        if let Err(error) = fs::remove_dir_all(from) { deploy::copy_tree(to, from)?; let _ = fs::remove_dir_all(to); return Err(error.into()); }
    } else {
        fs::copy(from, to)?;
        if let Err(error) = fs::remove_file(from) { let _ = fs::remove_file(to); return Err(error.into()); }
    }
    Ok(())
}
fn remove_mod_unlogged(state: &mut State, state_file: &Path, index: usize) -> Result<String> {
    let entry = state.mods.get(index).context(tr!("no mod is selected"))?.clone();
    let source = entry.source.canonicalize().context(tr!("the mod's files are missing from the library"))?;
    let library = mods_dir(state, state_file).canonicalize().context(tr!("the mod library is missing"))?;
    anyhow::ensure!(source.starts_with(&library) && source != library, "{}", tr!("refusing to move a file outside the manager library to the Trash"));
    let source_name = source.file_name().context(tr!("the mod's files are missing from the library"))?.to_owned();
    // attached files that are gone are only forgotten; one that is a link or lies outside the library's attachment folder stops the removal
    let attached_root = attached_root(state, state_file).canonicalize().ok();
    let mut attached = Vec::new();
    for file in crate::attached::of(state, &entry.name) {
        let Ok(metadata) = fs::symlink_metadata(&file.source) else { continue };
        let inside = attached_root.as_ref().is_some_and(|root| file.source.canonicalize().is_ok_and(|path| path.starts_with(root)));
        anyhow::ensure!(metadata.is_file() && inside && crate::validate_relative(&file.path).is_ok(), "{}", tr!("refusing to move the attached file {path} to the Trash: it is not a file in the library's attachment folder", path = file.path.display()));
        attached.push(file.clone());
    }
    let trash_root = trash_dir(state_file);
    fs::create_dir_all(&trash_root)?;
    let deployed_before = !state.deployed_files.is_empty();
    if entry.enabled {
        state.mods[index].enabled = false;
        let applied = if deployed_before { deploy::deploy(state, state_file).map(|_| ()) } else { state.save_to(state_file) };
        if let Err(error) = applied {
            state.mods[index].enabled = true;
            let _ = state.save_to(state_file);
            return Err(error.context(tr!("could not take {name} out of the game", name = entry.name)));
        }
    } else if deployed_before { deploy::deploy(state, state_file)?; }
    let result = trash_mod(state, state_file, index, &entry, &source, &source_name, &attached, &trash_root);
    // a removal that did not happen must not leave the mod switched off and out of the game
    if let (Err(error), true) = (&result, entry.enabled) {
        if let Some(at) = state.mods.iter().position(|each| each.name == entry.name) { state.mods[at].enabled = true; }
        let back = if deployed_before { deploy::deploy(state, state_file).map(|_| ()) } else { state.save_to(state_file) };
        let note = match back { Ok(()) => tr!("nothing was moved; {name} is enabled again", name = entry.name), Err(again) => tr!("nothing was moved, and turning {name} back on failed too ({again}); enable it and deploy", name = entry.name, again = format!("{again:#}")) };
        return Err(anyhow::anyhow!("{error:#}").context(note));
    }
    result
}

/// The part of [`remove_mod`] after the mod is out of the game: check nothing deployed still comes from it, move it and its attached
/// files into one Trash folder, and take it out of the state.
#[allow(clippy::too_many_arguments)]
fn trash_mod(state: &mut State, state_file: &Path, index: usize, entry: &ModEntry, source: &Path, source_name: &std::ffi::OsStr, attached: &[crate::attached::Attached], trash_root: &Path) -> Result<String> {
    // a deployed file still comes from this mod when it was copied or linked from it; records from before sources were kept are
    // matched by path instead
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let attached_sources: Vec<PathBuf> = attached.iter().map(|file| canonical(&file.source)).collect();
    let mut by_path = Vec::new();
    for owned in &state.deployed_files {
        match owned.source_path.as_ref().or(owned.symlink_target.as_ref()).map(|from| canonical(from)) {
            Some(from) => anyhow::ensure!(!from.starts_with(source) && !attached_sources.contains(&from), "{}", tr!("{name} may still own deployed files; undeploy first", name = entry.name)),
            None => by_path.push(fold_path(&owned.path)),
        }
    }
    if source.is_dir() && !by_path.is_empty() {
        let root = if source.join("Data").is_dir() { source.join("Data") } else { source.to_path_buf() };
        for item in walkdir::WalkDir::new(&root).follow_links(false) {
            let item = item?;
            if !item.file_type().is_file() { continue; }
            let key = fold_path(item.path().strip_prefix(&root)?);
            anyhow::ensure!(!by_path.contains(&key), "{}", tr!("{name} may still own deployed files; undeploy first", name = entry.name));
        }
    }
    let trash = trash_root.join(format!("{}-{}", entry.name, nanos()));
    fs::create_dir_all(&trash)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let put_back = |moved: &[(PathBuf, PathBuf)]| {
        let all_back = moved.iter().rev().fold(true, |ok, (from, to)| move_path(to, from).is_ok() && ok);
        if all_back { let _ = fs::remove_dir_all(&trash); }
    };
    let pieces = std::iter::once((source.to_path_buf(), trash.join(source_name))).chain(attached.iter().map(|file| (file.source.clone(), trash.join("Data").join(&file.path))));
    for (from, to) in pieces {
        let result = to.parent().map_or(Ok(()), fs::create_dir_all).map_err(anyhow::Error::from).and_then(|()| move_path(&from, &to));
        if let Err(error) = result { put_back(&moved); return Err(error.context(tr!("moving {path} into the Trash", path = from.display()))); }
        moved.push((from, to));
    }
    let before = (state.mods.clone(), state.bundles.clone(), state.attached_files.clone(), state.replace_game_files.clone());
    state.mods.remove(index);
    // its permission to replace game files goes too, so a later mod of the same name does not inherit it
    state.attached_files.remove(&entry.name);
    state.replace_game_files.retain(|name| !name.eq_ignore_ascii_case(&entry.name));
    modorder::renumber(&mut state.mods);
    // A trashed member leaves its bundle (which then needs a rebuild); a trashed bundle archive is no longer the bundle's.
    for bundle in &mut state.bundles {
        let before_members = bundle.members.len();
        bundle.members.retain(|member| !member.eq_ignore_ascii_case(&entry.name));
        if bundle.members.len() != before_members { bundle.stale = true; }
        bundle.archives.retain(|archive| !archive.eq_ignore_ascii_case(&entry.name));
    }
    // a bundle left with no members goes too; its archives stay, as ordinary mods
    state.bundles.retain(|bundle| !bundle.members.is_empty());
    if let Err(error) = state.save_to(state_file) {
        (state.mods, state.bundles, state.attached_files, state.replace_game_files) = before;
        put_back(&moved);
        return Err(error);
    }
    let message = if attached.is_empty() { tr!("Moved {name} into {trash}", name = entry.name, trash = trash.display()) }
        else { tr!("Moved {name} and {count} attached file(s) into {trash}", name = entry.name, count = attached.len(), trash = trash.display()) };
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
        fs::read_dir(legacy_mods_dir(state_file)).map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with('.')).collect()).unwrap_or_default()
    }

    #[cfg(unix)]
    #[test]
    fn standalone_files_and_folders_deploy_independently_with_their_original_paths() {
        let (dir, mut state, state_file) = setup("lib-standalone");
        dir.write("game/Data/.keep", b"");
        dir.write("game/Fallout76.exe", b"MZ");
        state.game_dir = Some(dir.path().join("game"));
        state.virtual_mode = true;
        let loose_file = dir.write("downloads/Settings.json", b"{}");
        let loose_nested = dir.write("downloads/Root/presets/base.xml", b"<preset/>");
        let folder = dir.path().join("downloads/Root");

        import_standalone(&mut state, &state_file, &loose_file).unwrap();
        import_standalone(&mut state, &state_file, &folder).unwrap();
        let mut state = saved(&state_file);
        assert!(state.attached_files.is_empty());
        assert!(state.deployment_pending);
        deploy::deploy(&mut state, &state_file).unwrap();
        let data = dir.path().join("game/Data");
        let linked_file = data.join("Settings.json");
        let linked_nested = data.join("Root/presets/base.xml");
        assert_eq!(fs::read_link(&linked_file).unwrap(), state.mods[0].source.join("Data/Settings.json").canonicalize().unwrap());
        assert_eq!(fs::read_link(&linked_nested).unwrap(), state.mods[1].source.join("Data/Root/presets/base.xml").canonicalize().unwrap());

        state.mods[1].enabled = false;
        deploy::deploy(&mut state, &state_file).unwrap();
        assert!(!linked_nested.exists());
        assert!(linked_file.exists() && loose_file.exists() && loose_nested.exists());
    }

    #[test]
    fn a_package_with_archives_and_configs_becomes_archive_mods_with_the_configs_attached() {
        let (dir, mut state, state_file) = setup("lib-split");
        let zip_path = dir.path().join("drop/Foo.zip");
        fs::create_dir_all(zip_path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(&zip_path).unwrap());
        for (name, contents) in [("Foo/Foo - Main.ba2", "BTDX main"), ("Foo/Foo - Textures.ba2", "BTDX tex"), ("Foo/Data/MCM/Config/Foo/settings.ini", "[Main]\n"), ("Foo/Foo.json", "{}"), ("Foo/readme.txt", "read me")] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut zip, contents.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let added = import_archive(&mut state, &state_file, &zip_path).unwrap();
        assert_eq!(added.names, ["Foo - Main.ba2", "Foo - Textures.ba2"]);
        assert!(added.message.contains("2 file(s) attached to Foo - Main.ba2") && added.message.contains("Left out: readme.txt"), "{}", added.message);
        let library = legacy_mods_dir(&state_file);
        assert!(library.join("Foo - Main.ba2").is_file() && !library.join("Foo").exists(), "the package folder is gone");
        assert!(library.join("MOD_CONFIGS/MCM/Config/Foo/settings.ini").is_file() && library.join("MOD_CONFIGS/Foo.json").is_file(), "a leading Data/ is dropped");
        let attached: Vec<PathBuf> = crate::attached::of(&state, "Foo - Main.ba2").iter().map(|file| file.path.clone()).collect();
        assert_eq!(attached, [PathBuf::from("MCM/Config/Foo/settings.ini"), PathBuf::from("Foo.json")]);
        assert!(state.mods.iter().all(|entry| entry.source.is_file()), "no loose-file mod was made of the package");
        // importing it again is refused before anything moves: the archives and the configs are already there
        fs::rename(library.join("Foo - Main.ba2"), dir.path().join("aside.ba2")).unwrap();
        assert!(import_archive(&mut state, &state_file, &zip_path).unwrap_err().to_string().contains("already"));
        assert!(!library.join("Foo - Main.ba2").exists() && !library.join("Foo").exists(), "nothing half-imported is left");
    }

    #[test]
    fn moving_the_library_moves_every_mod_and_repoints_the_games_links() {
        let (dir, mut state, state_file) = setup("lib-move");
        dir.write("game/Data/.keep", b"");
        dir.write("game/Fallout76.exe", b"MZ");
        state.game_dir = Some(dir.path().join("game"));
        state.virtual_mode = true;
        dir.write("drop/Rocks/Meshes/rock.nif", b"mesh");
        import_folder(&mut state, &state_file, &dir.path().join("drop/Rocks")).unwrap();
        deploy::deploy(&mut state, &state_file).unwrap();
        let link = dir.path().join("game/Data/Meshes/rock.nif");
        assert!(fs::read_link(&link).unwrap().starts_with(legacy_mods_dir(&state_file).canonicalize().unwrap()));
        let to = dir.path().join("home/fo76mods");
        let message = move_library(&mut state, &state_file, &to).unwrap();
        assert!(message.contains("1 game link(s)"), "{message}");
        assert!(!legacy_mods_dir(&state_file).exists() && to.join("Rocks/Meshes/rock.nif").is_file());
        assert_eq!(mods_dir(&state, &state_file), to.canonicalize().unwrap());
        assert!(state.mods[0].source.starts_with(to.canonicalize().unwrap()));
        assert_eq!(fs::read_to_string(&link).unwrap(), "mesh", "the game's link follows the move");
        assert!(fs::read_link(&link).unwrap().starts_with(to.canonicalize().unwrap()));
        assert!(deploy::preview(&state).unwrap().is_empty(), "nothing needs deploying again");
        assert_eq!(saved(&state_file).library_dir, state.library_dir);
        // a folder that already holds something is refused, and moving to the same place changes nothing
        dir.write("busy/file.txt", b"x");
        assert!(move_library(&mut state, &state_file, &dir.path().join("busy")).unwrap_err().to_string().contains("not empty"));
        assert!(move_library(&mut state, &state_file, &to.join("inner")).is_err(), "not inside itself");
        assert!(move_library(&mut state, &state_file, &to).unwrap().contains("already"));
    }

    #[test]
    fn failed_library_move_restores_the_original_directory_and_deployed_link() {
        let (dir, mut state, state_file) = setup("lib-move-save-fails");
        state.game_dir = Some(dir.path().join("game"));
        dir.write("game/Data/.keep", b"");
        dir.write("drop/Rocks/Meshes/rock.nif", b"mesh");
        import_folder(&mut state, &state_file, &dir.path().join("drop/Rocks")).unwrap();
        deploy::deploy(&mut state, &state_file).unwrap();
        let link = dir.path().join("game/Data/Meshes/rock.nif");
        let original = fs::read_link(&link).unwrap();
        let target = dir.path().join("new-library");
        // A directory at the state path makes the atomic save fail after relinking.
        fs::remove_file(&state_file).unwrap();
        fs::create_dir(&state_file).unwrap();

        assert!(move_library(&mut state, &state_file, &target).is_err());
        assert_eq!(fs::read_link(&link).unwrap(), original);
        assert_eq!(fs::read(&link).unwrap(), b"mesh");
        assert_eq!(state.mods[0].source, legacy_mods_dir(&state_file).join("Rocks"));
        assert_eq!(state.deployed_files[0].symlink_target.as_ref(), Some(&original));
        assert!(!target.exists());
    }

    #[test]
    fn several_paths_import_by_kind_and_one_failure_does_not_stop_the_rest() {
        let (dir, mut state, state_file) = setup("lib-import-paths");
        dir.write("drop/Rocks/Meshes/rock.nif", b"mesh");
        let notes = dir.write("drop/notes.txt", b"x");
        import_folder(&mut state, &state_file, &dir.path().join("drop/Rocks")).unwrap();
        pack_mod(&mut state, &state_file, 0).unwrap();
        let archive = dir.path().join("drop/Pack.ba2");
        fs::copy(legacy_mods_dir(&state_file).join("Rocks.ba2"), &archive).unwrap();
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
        assert_eq!(fs::read(legacy_mods_dir(&state_file).join("Rocks/Meshes/rock.nif")).unwrap(), b"mesh");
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
        assert!(!legacy_mods_dir(&state_file).join("Linked").exists() && leftovers(&state_file).is_empty() && state.mods.is_empty());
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
        let extracted = legacy_mods_dir(&state_file).join("Rocks - Extracted");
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
        assert!(state.mods.is_empty() && !legacy_mods_dir(&state_file).join("fake.ba2").exists());
    }

    fn loose_mod(dir: &TempDir, state: &mut State, state_file: &Path, name: &str, files: &[(&str, &str)]) {
        for (relative, contents) in files { dir.write(&format!("in/{name}/{relative}"), contents.as_bytes()); }
        import_folder(state, state_file, &dir.path().join(format!("in/{name}"))).unwrap();
    }
    fn read(state_file: &Path, relative: &str) -> String { fs::read_to_string(legacy_mods_dir(state_file).join(relative)).unwrap() }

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
        assert!(!legacy_mods_dir(&state_file).join("Rocks/meshes").exists());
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
        assert!(!legacy_mods_dir(&state_file).join("Rocks/x").exists(), "a refused add changes nothing");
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
        assert!(add_files(&mut state, &state_file, 1, &[legacy_mods_dir(&state_file).join("Rocks/a.txt")], Path::new("")).unwrap_err().to_string().contains("already inside"));
        dir.write("linked/real.txt", b"x");
        std::os::unix::fs::symlink(dir.path().join("linked/real.txt"), dir.path().join("linked/link.txt")).unwrap();
        assert!(add_files(&mut state, &state_file, 1, &[dir.path().join("linked")], Path::new("")).unwrap_err().to_string().contains("symlink"));
        assert!(!legacy_mods_dir(&state_file).join("Rocks/real.txt").exists());
    }

    #[test]
    fn removing_moves_a_disabled_mod_to_the_trash_and_closes_the_gap_in_the_load_order() {
        let (dir, mut state, state_file) = setup("lib-remove");
        for name in ["A", "B", "C"] { dir.write(&format!("in/{name}/{name}.txt"), b"x"); import_folder(&mut state, &state_file, &dir.path().join(format!("in/{name}"))).unwrap(); }
        set_replace_game_files(&mut state, &state_file, 1, true).unwrap();
        assert!(state.mods[1].enabled, "an enabled mod can be removed; it is disabled on the way");
        let message = remove_mod(&mut state, &state_file, 1).unwrap();
        assert!(message.starts_with("Moved B into "), "{message}");
        assert!(!state.may_replace_game_files("B"), "a later mod named B does not inherit the permission");
        assert_eq!(saved(&state_file).mods.iter().map(|entry| (entry.name.as_str(), entry.load_order)).collect::<Vec<_>>(), [("A", 1), ("C", 2)]);
        assert!(!legacy_mods_dir(&state_file).join("B").exists());
        let trashed: Vec<_> = fs::read_dir(trash_dir(&state_file)).unwrap().flatten().map(|entry| entry.path()).collect();
        assert!(trashed.len() == 1 && trashed[0].join("B/B.txt").is_file());
    }

    #[test]
    fn removing_one_of_two_mods_that_ship_the_same_file_works_while_the_other_stays_deployed() {
        let (dir, mut state, state_file) = setup("lib-remove-shared");
        fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        state.game_dir = Some(dir.path().join("game"));
        for name in ["A", "B"] { dir.write(&format!("in/{name}/Interface/shared.swf"), name.as_bytes()); import_folder(&mut state, &state_file, &dir.path().join(format!("in/{name}"))).unwrap(); }
        deploy::deploy(&mut state, &state_file).unwrap();
        remove_mod(&mut state, &state_file, 0).unwrap();
        assert_eq!(state.mods.iter().map(|entry| entry.name.as_str()).collect::<Vec<_>>(), ["B"]);
        assert_eq!(fs::read(dir.path().join("game/Data/Interface/shared.swf")).unwrap(), b"B", "the other mod's copy stays in the game");
    }

    #[test]
    fn a_removal_that_cannot_finish_turns_the_mod_back_on() {
        let (dir, mut state, state_file) = setup("lib-remove-restore");
        dir.write("in/A/Interface/a.swf", b"a");
        import_folder(&mut state, &state_file, &dir.path().join("in/A")).unwrap();
        fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        state.game_dir = Some(dir.path().join("game"));
        deploy::deploy(&mut state, &state_file).unwrap();
        // the Trash cannot take anything, so the move fails after the mod was taken out of the game
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(trash_dir(&state_file)).unwrap();
        fs::set_permissions(trash_dir(&state_file), fs::Permissions::from_mode(0o500)).unwrap();
        let error = remove_mod(&mut state, &state_file, 0).unwrap_err();
        assert!(format!("{error:#}").contains("A is enabled again"), "{error:#}");
        fs::set_permissions(trash_dir(&state_file), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(state.mods[0].enabled && saved(&state_file).mods[0].enabled && legacy_mods_dir(&state_file).join("A/Interface/a.swf").is_file());
        assert!(dir.path().join("game/Data/Interface/a.swf").exists(), "it is deployed again");
    }

    #[test]
    fn trashing_the_last_member_of_a_bundle_removes_the_bundle() {
        let (dir, mut state, state_file) = setup("lib-remove-bundle");
        dir.write("in/A/Meshes/a.nif", b"x");
        import_folder(&mut state, &state_file, &dir.path().join("in/A")).unwrap();
        crate::bundles::add_member(&mut state, &state_file, "Pack", 0).unwrap();
        remove_mod(&mut state, &state_file, 0).unwrap();
        assert!(state.bundles.is_empty() && saved(&state_file).bundles.is_empty());
    }

    #[test]
    fn removing_a_mod_takes_its_attached_files_into_the_same_trash_folder() {
        let (dir, mut state, state_file) = setup("lib-remove-attached");
        dir.write("in/A/a.txt", b"x");
        import_folder(&mut state, &state_file, &dir.path().join("in/A")).unwrap();
        let root = attached_root(&state, &state_file);
        for path in ["MCM/Settings/a.ini", "keep.ini"] { fs::create_dir_all(root.join(path).parent().unwrap()).unwrap(); fs::write(root.join(path), "x").unwrap(); }
        crate::attached::set(&mut state, &state_file, 0, &[PathBuf::from("MCM/Settings/a.ini")]).unwrap();
        let message = remove_mod(&mut state, &state_file, 0).unwrap();
        assert!(message.contains("1 attached file(s)"), "{message}");
        let trashed: Vec<_> = fs::read_dir(trash_dir(&state_file)).unwrap().flatten().map(|entry| entry.path()).collect();
        assert!(trashed.len() == 1 && trashed[0].join("A/a.txt").is_file() && trashed[0].join("Data/MCM/Settings/a.ini").is_file(), "{trashed:?}");
        assert!(!root.join("MCM/Settings/a.ini").exists() && root.join("keep.ini").is_file(), "only the mod's own attached files go");
        assert!(saved(&state_file).mods.is_empty() && saved(&state_file).attached_files.is_empty());
    }

    #[test]
    fn an_attached_link_stops_the_removal_and_nothing_moves() {
        let (dir, mut state, state_file) = setup("lib-remove-attached-link");
        dir.write("in/A/a.txt", b"x");
        import_folder(&mut state, &state_file, &dir.path().join("in/A")).unwrap();
        let root = attached_root(&state, &state_file);
        fs::create_dir_all(&root).unwrap();
        let outside = dir.write("secret.ini", b"x");
        std::os::unix::fs::symlink(&outside, root.join("link.ini")).unwrap();
        state.attached_files.insert("A".into(), vec![crate::attached::Attached { source: root.join("link.ini"), path: PathBuf::from("link.ini") }]);
        assert!(remove_mod(&mut state, &state_file, 0).unwrap_err().to_string().contains("not a file in the library's attachment folder"));
        assert!(outside.is_file() && root.join("link.ini").exists() && legacy_mods_dir(&state_file).join("A/a.txt").is_file() && state.mods.len() == 1);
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
    fn the_size_cache_measures_again_when_the_mod_changes() {
        let dir = TempDir::new("lib-size-cache");
        let archive = dir.write("A.ba2", b"1234");
        let mut cache = SizeCache::default();
        assert_eq!(cache.get(&archive), Some(4));
        let modified = fs::metadata(&archive).unwrap().modified().unwrap();
        fs::write(&archive, b"123456789").unwrap();
        fs::File::options().write(true).open(&archive).unwrap().set_modified(modified + std::time::Duration::from_secs(1)).unwrap();
        assert_eq!(cache.get(&archive), Some(9), "a repacked archive shows its new size");
        assert_eq!(cache.get(&dir.path().join("missing")), None);
    }

    #[test]
    fn a_folder_named_data_or_one_that_holds_the_library_is_not_imported() {
        let (dir, mut state, state_file) = setup("lib-reserved");
        dir.write("in/Data/Interface/x.swf", b"x");
        assert!(import_folder(&mut state, &state_file, &dir.path().join("in/Data")).unwrap_err().to_string().contains("cannot be called Data"));
        fs::create_dir_all(legacy_mods_dir(&state_file)).unwrap();
        assert!(import_folder(&mut state, &state_file, dir.path()).unwrap_err().to_string().contains("holds the mod library itself"));
        assert!(state.mods.is_empty() && leftovers(&state_file).is_empty());
    }

    #[test]
    fn a_mod_outside_the_library_is_never_moved_to_the_trash() {
        let (dir, mut state, state_file) = setup("lib-remove-outside");
        fs::create_dir_all(legacy_mods_dir(&state_file)).unwrap();
        dir.write("elsewhere/Keep/file.txt", b"x");
        state.mods.push(ModEntry { name: "Keep".into(), source: dir.path().join("elsewhere/Keep"), enabled: false, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert!(remove_mod(&mut state, &state_file, 0).unwrap_err().to_string().contains("outside the manager library"));
        assert!(dir.path().join("elsewhere/Keep/file.txt").is_file() && state.mods.len() == 1);
    }
}
