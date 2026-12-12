//! Deploying enabled mods into the game's Data folder, undeploying them, listing and restoring backups, and finding conflicts.
//! Everything here works on a [`State`] and a state-file path and knows nothing about either interface, so the TUI and the GUI deploy
//! identically and the whole flow can be tested against a temporary directory.

use crate::tr;
use crate::{
    ini_docs::{IniDocs, IniTarget}, merge,
    archive::validate_archive_path, atomic_write, backup_ini, ba2, clear_managed_archive_list, custom_ini_path, deployment_source_info, fold_path, hash_file, sync_managed_archive_list,
    validate_relative, ArchiveList, DeployedFile, ModEntry, State,
};
use anyhow::{Context, Result};
use std::{collections::{BTreeMap, HashMap, HashSet}, fs, io, path::{Component, Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

fn nanos() -> Result<u128> { Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()) }

impl State {
    /// The game's `Data` folder: the configured game directory plus `Data`, unless it already points at `Data`.
    pub fn data_dir(&self) -> Result<PathBuf> {
        let game = self.game_dir.as_ref().context(tr!("the game directory is not set; choose the Fallout 76 install folder first"))?;
        Ok(if game.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Data")) { game.clone() } else { game.join("Data") })
    }
    /// Write the state file atomically (creating its folder if needed).
    pub fn save_to(&self, path: &Path) -> Result<()> { atomic_write(path, &serde_json::to_vec_pretty(self)?) }
}

fn backups_root(state_file: &Path) -> Result<PathBuf> { Ok(state_file.parent().context(tr!("the state file has no folder"))?.join("Backups")) }

/// First component of a deployed path that goes to the game's install folder (next to `Fallout76.exe`) instead of `Data`.
pub const GAME_ROOT: &str = "@game";

/// The folder a deployed path is relative to (`Data`, or the install folder for `@game/…`) and the rest of the path.
fn split_root(data: &Path, relative: &Path) -> (PathBuf, PathBuf) {
    let mut parts = relative.components();
    match parts.next() {
        Some(Component::Normal(first)) if first == GAME_ROOT => (data.parent().map(Path::to_path_buf).unwrap_or_else(|| data.to_path_buf()), parts.as_path().to_path_buf()),
        _ => (data.to_path_buf(), relative.to_path_buf()),
    }
}
/// Where a deployed path is on disk.
pub fn target_of(data: &Path, relative: &Path) -> PathBuf { let (base, rest) = split_root(data, relative); base.join(rest) }
/// [`ensure_safe_parent`] for a deployed path, under `Data` or the install folder. An install-folder path may not reach into `Data`.
fn ensure_safe(data: &Path, relative: &Path) -> Result<()> {
    validate_relative(relative)?;
    let (base, rest) = split_root(data, relative);
    if base != data { anyhow::ensure!(rest.components().next().is_some_and(|first| !first.as_os_str().eq_ignore_ascii_case("Data")), "{}", tr!("a file for the install folder cannot go into Data: {path}", path = relative.display())); }
    ensure_safe_parent(&base, &rest)
}

/// Write `contents` to `target` through a temporary file and a rename.
fn write_file(target: &Path, contents: &[u8]) -> Result<()> {
    let parent = target.parent().context(tr!("target has no parent"))?;
    let temporary = parent.join(format!(".b-for-brahmin-install-{}", nanos()?));
    fs::write(&temporary, contents)?;
    if let Err(error) = fs::rename(&temporary, target) { let _ = fs::remove_file(&temporary); return Err(error.into()); }
    Ok(())
}

/// The merged contents of a config file: the original game file (if the manager merged onto one) with each mod's copy on top.
fn merged_content(format: merge::Format, base: Option<&Path>, layers: &[(String, PathBuf)]) -> Result<Vec<u8>> {
    let base = base.map(fs::read).transpose().context(tr!("reading the original game file"))?;
    let layers = layers.iter().map(|(owner, path)| Ok((owner.clone(), fs::read(path).with_context(|| format!("reading {}", path.display()))?))).collect::<Result<Vec<_>>>()?;
    merge::merge(format, base.as_deref(), &layers)
}
/// The manager's copy was overwritten by the game itself: it replaced a game file, and the game's build changed since the backup.
fn replaced_by_update(owned: &DeployedFile, build: &Option<String>) -> bool { owned.original_build.as_ref().is_some_and(|backed_up| Some(backed_up) != build.as_ref()) }

/// Take away the manager's file at `target`: put the game's own file back (a merged config file's original, or a game file a mod
/// replaced), or remove it. A replaced game file is not put back after a game update, since the backup is from an older build.
fn put_back(owned: &DeployedFile, target: &Path, build: &Option<String>, restore: bool, notes: &mut Vec<String>) -> Result<()> {
    match owned.original.as_deref().filter(|original| restore && original.is_file()) {
        Some(_) if replaced_by_update(owned, build) => {
            fs::remove_file(target)?;
            notes.push(tr!("{path} was not put back because the game was updated since it was backed up; verify the game files in Steam to get the current version", path = owned.path.display()));
        }
        Some(original) => write_file(target, &fs::read(original)?)?,
        None => fs::remove_file(target)?,
    }
    Ok(())
}
fn sha256_hex(bytes: &[u8]) -> String { use sha2::{Digest, Sha256}; format!("{:x}", Sha256::digest(bytes)) }

// ---------------------------------------------------------------------------------------------------------------------------
// Safety checks on the game folder
// ---------------------------------------------------------------------------------------------------------------------------

/// Reject a target whose parent folders include a symlink or a file, so a deployment can never be redirected out of `Data`.
pub fn ensure_safe_parent(root: &Path, relative: &Path) -> Result<()> {
    validate_relative(relative)?;
    let root_meta = fs::symlink_metadata(root).context(tr!("game Data directory is missing"))?;
    anyhow::ensure!(!root_meta.file_type().is_symlink() && root_meta.is_dir(), tr!("game Data directory must be a real directory"));
    let mut current = root.to_path_buf();
    let components = relative.components().collect::<Vec<_>>();
    for component in components.iter().take(components.len().saturating_sub(1)) {
        current.push(component.as_os_str());
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                anyhow::ensure!(!metadata.file_type().is_symlink(), "refusing to follow a symlink in target path: {}", current.display());
                anyhow::ensure!(metadata.is_dir(), "target path component is not a directory: {}", current.display());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// Check that a file the manager deployed is still exactly what it deployed (same symlink target, or same contents).
pub fn verify_deployed(root: &Path, owned: &DeployedFile) -> Result<()> {
    ensure_safe(root, &owned.path)?;
    let target = target_of(root, &owned.path);
    let metadata = fs::symlink_metadata(&target)?;
    if metadata.file_type().is_symlink() {
        let expected = owned.symlink_target.as_ref().context(tr!("unexpected symlink replaced a manager-owned regular file"))?;
        anyhow::ensure!(fs::read_link(&target)? == *expected, "managed symlink target changed: {}", target.display());
        return Ok(());
    }
    anyhow::ensure!(owned.symlink_target.is_none(), "manager-owned symlink was replaced: {}", target.display());
    anyhow::ensure!(metadata.is_file(), "managed target is not a regular file: {}", target.display());
    anyhow::ensure!(hash_file(&target)? == owned.sha256, "managed file contents changed: {}", target.display());
    Ok(())
}

#[cfg(unix)]
fn create_symlink(source: &Path, target: &Path) -> Result<()> { std::os::unix::fs::symlink(source, target)?; Ok(()) }
#[cfg(not(unix))]
fn create_symlink(_source: &Path, _target: &Path) -> Result<()> { anyhow::bail!("{}", tr!("virtual deployment requires a Unix filesystem")) }

/// Restore a symlink's exact target text, even if the linked file is now absent.
fn restore_symlink(source: &Path, target: &Path) -> Result<()> {
    let temporary = target.with_file_name(format!(".b-for-brahmin-restore-link-{}", nanos()?));
    create_symlink(source, &temporary)?;
    if let Err(error) = fs::rename(&temporary, target) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

/// Put `source` at `target` through a temporary name and a rename, as a symlink (virtual mode) or a copy. Returns the symlink target.
pub(crate) fn install_source(source: &Path, target: &Path, virtual_mode: bool) -> Result<Option<PathBuf>> {
    let parent = target.parent().context(tr!("deployment target has no parent"))?;
    let temporary = parent.join(format!(".b-for-brahmin-install-{}", nanos()?));
    let symlink_target = if virtual_mode {
        let canonical = source.canonicalize().context(tr!("mod source is missing"))?;
        create_symlink(&canonical, &temporary)?;
        Some(canonical)
    } else {
        fs::copy(source, &temporary)?;
        None
    };
    if let Err(error) = fs::rename(&temporary, target) { let _ = fs::remove_file(&temporary); return Err(error.into()); }
    Ok(symlink_target)
}

/// True when both paths are the same file on disk. Matters on case-insensitive filesystems, where `A.nif` and `a.nif` are one file.
#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((fs::symlink_metadata(a), fs::symlink_metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
}
#[cfg(not(unix))]
fn same_file(_a: &Path, _b: &Path) -> bool { false }

#[cfg(test)]
thread_local! { static FAIL_AFTER_INSTALLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) }; }
/// Test hook: fail the deploy after this many files were installed, to exercise the rollback.
#[cfg(test)]
fn check_fault() -> Result<()> {
    FAIL_AFTER_INSTALLS.with(|cell| match cell.get() { Some(0) => { cell.set(None); anyhow::bail!("injected failure") } Some(left) => { cell.set(Some(left - 1)); Ok(()) } None => Ok(()) })
}

// ---------------------------------------------------------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------------------------------------------------------

/// One file that should exist after a deploy: where it goes (under `Data`, or the install folder for `@game/…`), where it comes from
/// and which mod supplies it, and every enabled mod's copy in load order (more than one only for a config file several mods ship,
/// which is merged rather than replaced).
struct Wanted { relative: PathBuf, source: PathBuf, owner: String, layers: Vec<(String, PathBuf)> }

/// What a deploy should do: the files keyed by case-folded path (sorted, so installs are deterministic), a note for each file more
/// than one mod ships, and the game INI snippets of enabled mods in load order.
struct Plan { wanted: BTreeMap<String, Wanted>, conflicts: Vec<String>, snippets: Vec<(String, IniTarget, PathBuf)> }

/// Files next to a mod's `Data` folder that are documentation, not game files.
pub(crate) const DOCUMENT_EXTENSIONS: [&str; 10] = ["txt", "md", "pdf", "url", "html", "htm", "png", "jpg", "jpeg", "rtf"];

fn top_level_snippets(dir: &Path) -> Vec<(IniTarget, PathBuf)> {
    fs::read_dir(dir).into_iter().flatten().flatten().filter(|entry| entry.path().is_file())
        .filter_map(|entry| merge::game_ini_target(&entry.file_name().to_string_lossy()).map(|target| (target, entry.path()))).collect()
}
fn is_snippet_name(relative: &Path) -> bool { relative.components().count() == 1 && merge::game_ini_target(&relative.to_string_lossy()).is_some() }

/// Decide what the game folder should contain: enabled mods in load order, later mods winning (config files merged instead), BA2
/// files under their `f76i<N>`/`f76a<N>` aliases. A loose mod's `Data` folder (or the mod itself when it has none) goes to `Data`; the
/// other files next to its `Data` folder, and a `Root` folder, go to the install folder. `Fallout76Custom.ini` and
/// `Fallout76Prefs.ini` at the top are game INI snippets, not files.
fn plan(mods: &[ModEntry], attached: &BTreeMap<String, Vec<crate::attached::Attached>>) -> Result<Plan> {
    let mut wanted: BTreeMap<String, Wanted> = BTreeMap::new();
    let mut conflicts = Vec::new();
    let mut snippets = Vec::new();
    let (mut index_count, mut archive2_count) = (0usize, 0usize);
    let mut enabled = mods.iter().filter(|entry| entry.enabled).collect::<Vec<_>>();
    enabled.sort_by_key(|entry| entry.load_order);
    for entry in enabled {
        let mut add = |relative: PathBuf, source: PathBuf| -> Result<()> {
            validate_relative(&relative)?;
            let key = fold_path(&relative);
            let layer = (entry.name.clone(), source.clone());
            match wanted.get_mut(&key) {
                Some(previous) if merge::format_of(&relative).is_some() => {
                    conflicts.push(format!("{}: merged {} with {}", relative.display(), previous.owner, entry.name));
                    previous.layers.push(layer);
                    (previous.relative, previous.source, previous.owner) = (relative, source, entry.name.clone());
                }
                Some(previous) => {
                    conflicts.push(format!("{}: {} -> {}", relative.display(), previous.owner, entry.name));
                    *previous = Wanted { relative, source, owner: entry.name.clone(), layers: vec![layer] };
                }
                None => { wanted.insert(key, Wanted { relative, source, owner: entry.name.clone(), layers: vec![layer] }); }
            }
            Ok(())
        };
        if entry.source.is_file() {
            anyhow::ensure!(entry.source.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2")), "only BA2 files can be deployed as archive mods: {}", entry.source.display());
            let relative = match entry.archive_list {
                ArchiveList::Index => { index_count += 1; PathBuf::from(format!("f76i{index_count}.ba2")) }
                ArchiveList::Archive2 => { archive2_count += 1; PathBuf::from(format!("f76a{archive2_count}.ba2")) }
            };
            add(relative, entry.source.clone())?;
            for file in attached.get(&entry.name).into_iter().flatten() {
                anyhow::ensure!(file.source.is_file(), "{}", tr!("{path}, attached to {name}, is missing from the library", path = file.source.display(), name = entry.name));
                add(file.path.clone(), file.source.clone())?;
            }
            continue;
        }
        let has_data = entry.source.join("Data").is_dir();
        let root = if has_data { entry.source.join("Data") } else { entry.source.clone() };
        let mut found = top_level_snippets(&entry.source);
        if has_data { found.extend(top_level_snippets(&root)); }
        snippets.extend(found.into_iter().map(|(target, path)| (entry.name.clone(), target, path)));
        let walk = |dir: &Path, add: &mut dyn FnMut(PathBuf, PathBuf) -> Result<()>, map: &dyn Fn(&Path) -> Option<PathBuf>| -> Result<()> {
            for file in walkdir::WalkDir::new(dir).follow_links(false) {
                let file = file?;
                anyhow::ensure!(!file.file_type().is_symlink(), "mod '{}' contains a symlink; refusing to deploy it", entry.name);
                if !file.file_type().is_file() { continue; }
                if let Some(relative) = map(file.path().strip_prefix(dir)?) { add(relative, file.path().to_path_buf())?; }
            }
            Ok(())
        };
        let to_game = |relative: &Path| PathBuf::from(GAME_ROOT).join(relative);
        let is_root_folder = |relative: &Path| relative.components().next().is_some_and(|first| first.as_os_str().eq_ignore_ascii_case("Root"));
        walk(&root, &mut add, &|relative| (!is_snippet_name(relative) && (has_data || !is_root_folder(relative))).then(|| relative.to_path_buf()))?;
        if has_data {
            walk(&entry.source, &mut add, &|relative| {
                let first = relative.components().next()?.as_os_str().to_string_lossy().into_owned();
                if first.eq_ignore_ascii_case("Data") || is_snippet_name(relative) { return None; }
                let top_document = relative.components().count() == 1 && relative.extension().is_some_and(|ext| DOCUMENT_EXTENSIONS.iter().any(|doc| ext.eq_ignore_ascii_case(doc)));
                if top_document { return None; }
                Some(if is_root_folder(relative) { to_game(relative.strip_prefix(relative.components().next()?.as_os_str()).ok()?) } else { to_game(relative) })
            })?;
        } else if let Some(root_folder) = fs::read_dir(&entry.source)?.flatten().find(|item| item.file_name().eq_ignore_ascii_case("Root") && item.path().is_dir()) {
            walk(&root_folder.path(), &mut add, &|relative| Some(to_game(relative)))?;
        }
        for file in attached.get(&entry.name).into_iter().flatten() {
            anyhow::ensure!(file.source.is_file(), "{}", tr!("{path}, attached to {name}, is missing from the library", path = file.source.display(), name = entry.name));
            add(file.path.clone(), file.source.clone())?;
        }
    }
    Ok(Plan { wanted, conflicts, snippets })
}

/// Reuse deployment's layout rules for a single mod, keeping original archive filenames.
pub(crate) fn profile_export_files(entry: &ModEntry, attached: &BTreeMap<String, Vec<crate::attached::Attached>>) -> Result<Vec<(PathBuf, PathBuf)>> {
    export_files(entry, attached, false)
}

pub(crate) fn pack_export_files(entry: &ModEntry, attached: &BTreeMap<String, Vec<crate::attached::Attached>>) -> Result<Vec<(PathBuf, PathBuf)>> {
    export_files(entry, attached, true)
}

fn export_files(entry: &ModEntry, attached: &BTreeMap<String, Vec<crate::attached::Attached>>, include_game_root: bool) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut enabled = entry.clone();
    enabled.enabled = true;
    let planned = plan(std::slice::from_ref(&enabled), attached)?;
    let mut files = Vec::new();
    for item in planned.wanted.into_values() {
        if (!include_game_root && item.relative.starts_with(GAME_ROOT)) || is_snippet_name(&item.relative) { continue; }
        let archive = entry.source.is_file() && item.source == entry.source;
        let destination = if archive {
            PathBuf::from(entry.source.file_name().context("archive has no filename")?)
        } else {
            item.relative
        };
        files.push((item.source, destination));
    }
    Ok(files)
}

/// [`plan`] for `state`, without the game files of mods that may no longer replace them: those drop out of the plan, so the deploy
/// removes the mod's copy and puts the backed-up game file back, as when the mod is disabled.
fn planned(state: &State) -> Result<Plan> {
    let mut plan = plan(&state.mods, &state.attached_files)?;
    let replaced: HashSet<String> = state.deployed_files.iter().filter(|owned| owned.original_build.is_some()).map(|owned| fold_path(&owned.path)).collect();
    plan.wanted.retain(|key, item| !replaced.contains(key) || state.may_replace_game_files(&item.owner));
    Ok(plan)
}

/// Set the game INI keys from the enabled mods' snippets in the prefix's INI files, after undoing the previous deploy's (see
/// [`merge::apply_game_ini`]). Notes about keys left alone are added to `notes`.
fn sync_game_ini(state: &mut State, state_file: &Path, snippets: &[(String, IniTarget, PathBuf)], notes: &mut Vec<String>) -> Result<()> {
    if snippets.is_empty() && state.ini_merges.is_empty() { return Ok(()); }
    let who = snippets.first().map_or("a mod", |(owner, _, _)| owner.as_str());
    let prefix = state.prefix.clone().with_context(|| format!("{who} ships game INI settings (Fallout76Custom.ini or Fallout76Prefs.ini), but no Proton/Wine prefix is set"))?;
    let texts = snippets.iter().map(|(owner, target, path)| Ok(merge::Snippet { owner: owner.clone(), target: *target, text: fs::read_to_string(path).with_context(|| format!("{owner}: {} is not UTF-8 text", path.display()))? })).collect::<Result<Vec<_>>>()?;
    let mut docs = IniDocs::load(&prefix);
    let (records, more) = merge::apply_game_ini(&mut docs, &state.ini_merges, &texts);
    if docs.is_dirty() { docs.save(&backups_root(state_file)?)?; }
    state.ini_merges = records;
    notes.extend(more);
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------------
// Deploy / undeploy
// ---------------------------------------------------------------------------------------------------------------------------

/// The result of applying the enabled mods and synchronizing the game INIs.
#[derive(Debug)]
pub struct DeployReport {
    /// Number of files owned by the manager after this deploy.
    pub files: usize,
    /// The active installation's Data directory.
    pub data: PathBuf,
    /// Descriptions of overlapping files resolved by load order or config merging.
    pub conflicts: Vec<String>,
    /// Number of game INI keys tracked as merged from mods.
    pub ini_settings: usize,
    /// Additional messages, such as how edited configs were handled.
    pub notes: Vec<String>,
}
impl DeployReport {
    /// Summarize the deployment for the status display and activity log.
    pub fn summary(&self) -> String {
        let (merged, conflicts): (Vec<&String>, Vec<&String>) = self.conflicts.iter().partition(|note| note.contains(": merged "));
        let mut text = if conflicts.is_empty() { format!("Deployed {} files into {}", self.files, self.data.display()) }
            else { format!("Deployed {} files; {} conflicts resolved by load order (later mod wins): {}", self.files, conflicts.len(), conflicts.iter().take(3).map(|note| note.as_str()).collect::<Vec<_>>().join("; ")) };
        if !merged.is_empty() { text += &format!("; {} config file(s) merged from several mods", merged.len()); }
        if self.ini_settings > 0 { text += &format!("; {} game INI setting(s) from mods", self.ini_settings); }
        for note in &self.notes { text += &format!("; {note}"); }
        text
    }
}

/// Attached config files whose link the game or a mod replaced with its own file (mods such as Perk Loadout Manager save settings
/// that way). Without this, the manager would refuse to deploy or undeploy because "its" file changed. A file still attached to an
/// enabled mod keeps the game's newer settings: they go into the library (the previous library copy is backed up under
/// `Backups/configs-<stamp>/`) and, when `relink`, the link is put back. A file that is no longer attached, or whose mod is off, is
/// let go: its record is dropped and the game's file is left exactly as it is, since the mod now manages it.
fn reclaim_saved_configs(state: &mut State, state_file: &Path, data: &Path, relink: bool) -> Result<Vec<String>> {
    let Ok(root) = crate::library::attached_root(state, state_file).canonicalize() else { return Ok(Vec::new()) };
    let wanted: HashSet<String> = state.mods.iter().filter(|entry| entry.enabled).flat_map(|entry| crate::attached::of(state, &entry.name)).map(|file| fold_path(&file.path)).collect();
    let (mut notes, mut released) = (Vec::new(), Vec::new());
    for owned in &state.deployed_files {
        let Some(source) = owned.symlink_target.as_deref().filter(|source| source.starts_with(&root)) else { continue };
        ensure_safe(data, &owned.path)?;
        let target = target_of(data, &owned.path);
        if !fs::symlink_metadata(&target).is_ok_and(|meta| meta.file_type().is_file()) { continue; }
        if !wanted.contains(&fold_path(&owned.path)) {
            released.push(owned.path.clone());
            notes.push(tr!("left {path} to the game: it is no longer attached and the game keeps its own copy", path = owned.path.display()).to_string());
            continue;
        }
        let backup = backups_root(state_file)?.join(format!("configs-{}", nanos()?)).join(source.strip_prefix(&root)?);
        if let Some(parent) = backup.parent() { fs::create_dir_all(parent)?; }
        if source.is_file() { fs::copy(source, &backup)?; }
        crate::atomic_write(source, &fs::read(&target)?)?;
        if relink {
            let temporary = target.with_file_name(format!(".b-for-brahmin-relink-{}", nanos()?));
            create_symlink(source, &temporary)?;
            fs::rename(&temporary, &target)?;
        } else { released.push(owned.path.clone()); }
        notes.push(tr!("kept the settings the game saved in {path} (the previous library copy is in {backup})", path = owned.path.display(), backup = backup.display()).to_string());
    }
    if !released.is_empty() {
        state.deployed_files.retain(|owned| !released.contains(&owned.path));
        state.save_to(state_file)?;
    }
    Ok(notes)
}

/// Make the game's `Data` folder match the enabled mods. Nothing the manager did not put there is ever overwritten or removed, a file
/// that changed since the last deploy stops the run and replaced files are backed up.
/// File installation and state save failures attempt to restore touched files and INIs. If INI synchronization fails after
/// installing the files and ownership can still be saved, deployment stays pending so synchronization can be retried.
pub fn deploy(state: &mut State, state_file: &Path) -> Result<DeployReport> {
    let planned = preview(state).ok();
    let result = deploy_unlogged(state, state_file);
    crate::activity::logged_with(state_file, "Deploy", result, |value| (value.summary(), planned.map(|planned| planned.items()).unwrap_or_default()))
}
fn deploy_unlogged(state: &mut State, state_file: &Path) -> Result<DeployReport> {
    deploy_with_save(state, state_file, State::save_to)
}

enum IniBeforeDeploy {
    Absent,
    File(Vec<u8>),
    Symlink(PathBuf),
}

/// Apply the deployment and commit its ownership records. The save callback is injectable for rollback tests.
fn deploy_with_save(
    state: &mut State,
    state_file: &Path,
    save: impl FnOnce(&State, &Path) -> Result<()>,
) -> Result<DeployReport> {
    let data = state.data_dir()?;
    anyhow::ensure!(data.is_dir(), "game Data directory does not exist: {}", data.display());
    let reclaimed = reclaim_saved_configs(state, state_file, &data, true)?;
    let Plan { wanted, conflicts, snippets } = planned(state)?;
    let previous: HashMap<String, DeployedFile> = state.deployed_files.iter().map(|file| (fold_path(&file.path), file.clone())).collect();
    // Never overwrite files this manager did not deploy, or files that changed since the last deployment. The one exception is a
    // config file, which is merged onto instead (after a backup that is put back when the manager's file goes).
    // A mod allowed to replace game files may do so after a backup tagged with the Steam build id. A replaced file the game itself
    // overwrote since (an update) is taken as the new original instead of being treated as tampering.
    let build = data.parent().and_then(crate::launch::build_id);
    let mut unmanaged_configs: Vec<String> = Vec::new();
    let mut game_files: Vec<String> = Vec::new();
    let mut updated_by_game: HashSet<String> = HashSet::new();
    for (key, item) in &wanted {
        ensure_safe(&data, &item.relative)?;
        let target = target_of(&data, &item.relative);
        match fs::symlink_metadata(&target) {
            Ok(metadata) => match previous.get(key) {
                Some(owned) => if let Err(error) = verify_deployed(&data, owned) {
                    if replaced_by_update(owned, &build) && metadata.is_file() { updated_by_game.insert(key.clone()); }
                    else { return Err(error.context(format!("managed file was modified outside the manager: {}; refusing to replace it", target.display()))); }
                },
                None if merge::format_of(&item.relative).is_some() && metadata.is_file() => unmanaged_configs.push(key.clone()),
                None if state.may_replace_game_files(&item.owner) && metadata.is_file() => game_files.push(key.clone()),
                None => anyhow::bail!("{} already exists in the game and is not managed by B for Brahmin. To let {} replace it (after a backup), allow it to replace game files on the Mods page", target.display(), item.owner),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for (key, owned) in &previous {
        ensure_safe(&data, &owned.path)?;
        let target = target_of(&data, &owned.path);
        match fs::symlink_metadata(&target) {
            Ok(_) => if let Err(error) = verify_deployed(&data, owned) {
                if replaced_by_update(owned, &build) { updated_by_game.insert(key.clone()); }
                else { return Err(error.context(format!("managed file was modified outside the manager: {}; refusing to replace or remove it", target.display()))); }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let mut notes = reclaimed;
    let stamp = nanos()?;
    let backup_dir = backups_root(state_file)?.join(format!("deploy-{stamp}"));
    let originals_dir = backups_root(state_file)?.join(format!("originals-{stamp}"));
    let vanilla_dir = backups_root(state_file)?.join(format!("vanilla-{}-{stamp}", build.as_deref().unwrap_or("unknown")));
    let mut taken: HashMap<String, (PathBuf, Option<String>)> = HashMap::new();
    let mut next = Vec::new();
    let mut touched: Vec<PathBuf> = Vec::new();
    let mut missing = HashSet::new();
    let mut ini_rollback = Vec::new();
    let operation = (|| -> Result<Option<anyhow::Error>> {
        for owned in &state.deployed_files {
            let target = target_of(&data, &owned.path);
            if fs::symlink_metadata(&target).is_ok() && owned.symlink_target.is_none() && !updated_by_game.contains(&fold_path(&owned.path)) {
                let backup = backup_dir.join(&owned.path);
                if let Some(parent) = backup.parent() { fs::create_dir_all(parent)?; }
                fs::copy(&target, &backup)?;
            }
        }
        let game_updates: Vec<&String> = updated_by_game.iter().filter(|key| wanted.contains_key(*key)).collect();
        for (key, dir, tagged) in unmanaged_configs.iter().map(|key| (key, &originals_dir, false)).chain(game_files.iter().chain(game_updates).map(|key| (key, &vanilla_dir, true))) {
            let relative = &wanted[key].relative;
            let backup = dir.join(relative);
            if let Some(parent) = backup.parent() { fs::create_dir_all(parent)?; }
            fs::copy(target_of(&data, relative), &backup)?;
            taken.insert(key.clone(), (backup, if tagged { Some(build.clone().unwrap_or_else(|| "unknown".into())) } else { None }));
        }
        for (key, item) in &wanted {
            #[cfg(test)] check_fault()?;
            let target = target_of(&data, &item.relative);
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            if !target.exists() && !target.is_symlink() { missing.insert(item.relative.clone()); }
            if !touched.contains(&item.relative) { touched.push(item.relative.clone()); }
            let (original, original_build) = match taken.get(key) { Some((path, build)) => (Some(path.clone()), build.clone()), None => previous.get(key).map_or((None, None), |owned| (owned.original.clone(), owned.original_build.clone())) };
            match merge::format_of(&item.relative).filter(|_| item.layers.len() > 1 || original.is_some()) {
                Some(format) => {
                    let contents = merged_content(format, original.as_deref(), &item.layers)?;
                    write_file(&target, &contents)?;
                    next.push(DeployedFile { path: item.relative.clone(), sha256: sha256_hex(&contents), symlink_target: None, source_path: None, source_size: None, source_mtime_ns: None, original, original_build: None });
                }
                None => {
                    let (sha256, source_path, source_size, source_mtime_ns) = deployment_source_info(&item.source, &state.deployed_files)?;
                    let symlink_target = install_source(&item.source, &target, links(state, original_build.as_ref()))?;
                    next.push(DeployedFile { path: item.relative.clone(), sha256, symlink_target, source_path: Some(source_path), source_size: Some(source_size), source_mtime_ns, original, original_build });
                }
            }
        }
        for owned in &state.deployed_files {
            // Remove what is no longer wanted, putting back the game's own file where the manager had merged onto one. A path that
            // differs only in letter case from its replacement is stale too, unless the filesystem ignores case and both names are
            // one file (then removing it would delete the file just installed).
            let replacement = wanted.get(&fold_path(&owned.path)).map(|item| &item.relative);
            let stale = match replacement { None => true, Some(path) => path != &owned.path && !same_file(&target_of(&data, path), &target_of(&data, &owned.path)) };
            if stale {
                let target = target_of(&data, &owned.path);
                if fs::symlink_metadata(&target).is_ok() && !updated_by_game.contains(&fold_path(&owned.path)) {
                    if !touched.contains(&owned.path) { touched.push(owned.path.clone()); }
                    put_back(owned, &target, &build, replacement.is_none(), &mut notes)?;
                }
            }
        }
        // INI synchronization can make partial progress. Keep that progress on a
        // successful state save, but restore the original INIs if the save fails.
        if let Some(prefix) = &state.prefix {
            let custom = custom_ini_path(prefix);
            for path in [custom.with_file_name("Fallout76Prefs.ini"), custom] {
                if let Ok(source) = fs::read_link(&path) {
                    ini_rollback.push((path, IniBeforeDeploy::Symlink(source)));
                    continue;
                }
                match fs::read(&path) {
                    Ok(bytes) => ini_rollback.push((path, IniBeforeDeploy::File(bytes))),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => ini_rollback.push((path, IniBeforeDeploy::Absent)),
                    // The sync functions refuse to overwrite an unreadable INI.
                    Err(_) => {}
                }
            }
        }
        let old_files = std::mem::replace(&mut state.deployed_files, next);
        let old_merges = state.ini_merges.clone();
        let old_aliases = state.managed_archive_aliases.clone();
        let old_source_names = state.managed_source_archive_names.clone();
        let old_pending = state.deployment_pending;
        let old_builds = state.seen_builds.clone();
        let sync = sync_game_ini(state, state_file, &snippets, &mut notes)
            .and_then(|()| sync_managed_archive_list(state, state_file));
        state.deployment_pending = sync.is_err();
        if sync.is_ok() { crate::updates::acknowledge(state); }
        if let Err(error) = save(state, state_file) {
            state.deployed_files = old_files;
            state.ini_merges = old_merges;
            state.managed_archive_aliases = old_aliases;
            state.managed_source_archive_names = old_source_names;
            state.deployment_pending = old_pending;
            state.seen_builds = old_builds;
            return Err(error.context("saving deployment ownership"));
        }
        Ok(sync.err())
    })();
    match operation {
        Ok(Some(sync_error)) => return Err(sync_error),
        Ok(None) => {}
        Err(error) => {
            let mut rollback_errors = Vec::new();
            for (path, original) in ini_rollback {
                let restored = match original {
                    IniBeforeDeploy::File(bytes) if fs::read(&path).ok().as_ref() != Some(&bytes) => atomic_write(&path, &bytes),
                    IniBeforeDeploy::Symlink(source) if fs::read_link(&path).ok().as_ref() != Some(&source) => restore_symlink(&source, &path),
                    IniBeforeDeploy::Absent => remove_if_present(&path),
                    _ => Ok(()),
                };
                if let Err(error) = restored { rollback_errors.push(format!("{}: {error}", path.display())); }
            }
            for relative in touched.iter().rev() {
                let target = target_of(&data, relative);
                let backup = backup_dir.join(relative);
                let prior = state.deployed_files.iter().find(|owned| owned.path == *relative);
                let restored = if missing.contains(relative) {
                    remove_if_present(&target)
                } else if let Some(source) = prior.and_then(|owned| owned.symlink_target.as_deref()) {
                    restore_symlink(source, &target)
                } else if backup.is_file() {
                    install_source(&backup, &target, false).map(|_| ())
                } else if let Some((original, _)) = taken.get(&fold_path(relative)) {
                    install_source(original, &target, false).map(|_| ())
                } else {
                    remove_if_present(&target)
                };
                if let Err(error) = restored { rollback_errors.push(format!("{}: {error}", target.display())); }
            }
            if rollback_errors.is_empty() { return Err(error); }
            return Err(error.context(format!("Could not fully roll back the deployment: {}", rollback_errors.join("; "))));
        }
    }
    Ok(DeployReport { files: state.deployed_files.len(), data, conflicts, ini_settings: state.ini_merges.len(), notes })
}

/// Remove a newly installed file during rollback, accepting a path that is already absent.
fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => Ok(result?),
    }
}

/// The result of removing the manager's active deployment.
#[derive(Debug)]
pub struct UndeployReport {
    /// Directory for the snapshot of removed regular files.
    pub backup_dir: PathBuf,
    /// Additional messages about files or settings handled during undeploy.
    pub notes: Vec<String>,
}
impl UndeployReport {
    /// Summarize the removal and where regular files were backed up.
    pub fn summary(&self) -> String {
        let mut text = format!("Undeployed manager-owned files. Regular files were backed up under {}; symlinked files were skipped", self.backup_dir.display());
        for note in &self.notes { text += &format!("; {note}"); }
        text
    }
}

/// Remove every file the manager deployed (backing up regular files first) and clear its archive-list entries.
pub fn undeploy(state: &mut State, state_file: &Path) -> Result<UndeployReport> {
    let removed: Vec<String> = state.deployed_files.iter().map(|owned| tr!("removed {path}", path = owned.path.display()).to_string()).collect();
    let result = undeploy_unlogged(state, state_file);
    crate::activity::logged_with(state_file, "Undeploy", result, |value| (value.summary(), removed))
}
fn undeploy_unlogged(state: &mut State, state_file: &Path) -> Result<UndeployReport> {
    let data = state.data_dir()?;
    let reclaimed = reclaim_saved_configs(state, state_file, &data, false)?;
    let build = data.parent().and_then(crate::launch::build_id);
    let mut updated_by_game: HashSet<PathBuf> = HashSet::new();
    // Validate the complete set before removing anything.
    for owned in &state.deployed_files {
        ensure_safe(&data, &owned.path)?;
        let target = target_of(&data, &owned.path);
        match fs::symlink_metadata(&target) {
            Ok(_) => if let Err(error) = verify_deployed(&data, owned) {
                if replaced_by_update(owned, &build) { updated_by_game.insert(owned.path.clone()); }
                else { return Err(error.context(format!("managed file was modified outside the manager: {}; refusing to remove it", target.display()))); }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let backup_dir = backups_root(state_file)?.join(format!("undeploy-{}", nanos()?));
    let mut notes = reclaimed;
    for owned in &state.deployed_files {
        let target = target_of(&data, &owned.path);
        if fs::symlink_metadata(&target).is_err() || updated_by_game.contains(&owned.path) { continue; }
        let backup = backup_dir.join(&owned.path);
        if let Some(parent) = backup.parent() { fs::create_dir_all(parent)?; }
        if owned.symlink_target.is_none() { fs::copy(&target, &backup)?; }
        put_back(owned, &target, &build, true, &mut notes)?;
    }
    state.deployed_files.clear();
    if let Err(error) = sync_game_ini(state, state_file, &[], &mut notes) { state.save_to(state_file)?; return Err(error); }
    state.deployment_pending = false;
    if let Err(error) = clear_managed_archive_list(state, state_file) { state.save_to(state_file)?; return Err(error); }
    state.save_to(state_file)?;
    Ok(UndeployReport { backup_dir, notes })
}

// ---------------------------------------------------------------------------------------------------------------------------
// Preview (a dry run of deploy)
// ---------------------------------------------------------------------------------------------------------------------------

/// What a deploy would do right now, without touching the game folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Preview {
    /// Paths that the deployment would add.
    pub add: Vec<PathBuf>,
    /// Previously managed paths that the deployment would remove.
    pub remove: Vec<PathBuf>,
    /// Managed paths whose contents or symlink targets would change.
    pub update: Vec<PathBuf>,
}
impl Preview {
    /// One line per file, for the activity log.
    pub fn items(&self) -> Vec<String> {
        self.add.iter().map(|path| tr!("added {path}", path = path.display()).to_string())
            .chain(self.update.iter().map(|path| tr!("updated {path}", path = path.display()).to_string()))
            .chain(self.remove.iter().map(|path| tr!("removed {path}", path = path.display()).to_string())).collect()
    }
    /// Whether the preview contains any file changes.
    pub fn is_empty(&self) -> bool { self.add.is_empty() && self.remove.is_empty() && self.update.is_empty() }
    /// Format the count of additions, removals, and updates.
    pub fn summary(&self) -> String { format!("{} to add, {} to remove, {} to update", self.add.len(), self.remove.len(), self.update.len()) }
}

/// True when the library file no longer matches what was recorded at the last deploy (size or modification time), or was never recorded.
/// Whether a file is deployed as a symlink: in virtual mode, except a game file a mod replaces (one with a build-tagged backup). Steam
/// updates and "verify files" rewrite game files, and writing through a link would change the mod's file in the library instead.
fn links(state: &State, original_build: Option<&String>) -> bool { state.virtual_mode && original_build.is_none() }

/// Whether a deployed file's library source differs (size or modification time) from when it was deployed.
pub(crate) fn source_changed(source: &Path, owned: &DeployedFile) -> bool {
    let Ok(metadata) = fs::metadata(source) else { return true };
    let modified = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|duration| duration.as_nanos());
    owned.source_size != Some(metadata.len()) || owned.source_mtime_ns != modified
}

/// Compare what the enabled mods want in `Data` with what the manager deployed last time. A file counts as "to update" when its library
/// source changed, its spelling changed, or it was deployed in the other mode (symlink versus copy). Fails the way a deploy would when a
/// mod cannot be planned (a missing source, a symlink inside a mod).
pub fn preview(state: &State) -> Result<Preview> {
    let Plan { wanted, snippets, .. } = planned(state)?;
    let previous: HashMap<String, &DeployedFile> = state.deployed_files.iter().map(|file| (fold_path(&file.path), file)).collect();
    let mut result = Preview::default();
    for (key, item) in &wanted {
        match previous.get(key) {
            None => result.add.push(item.relative.clone()),
            Some(owned) => {
                let merged = merge::format_of(&item.relative).filter(|_| item.layers.len() > 1 || owned.original.is_some());
                let changed = match merged {
                    Some(format) => owned.symlink_target.is_some() || owned.path != item.relative || merged_content(format, owned.original.as_deref(), &item.layers).map_or(true, |contents| sha256_hex(&contents) != owned.sha256),
                    None => owned.symlink_target.is_some() != links(state, owned.original_build.as_ref()) || owned.path != item.relative || (source_changed(&item.source, owned) && !crate::attached::is_attached(state, &item.source)),
                };
                if changed { result.update.push(item.relative.clone()); }
            }
        }
    }
    for owned in &state.deployed_files { if !wanted.contains_key(&fold_path(&owned.path)) { result.remove.push(owned.path.clone()); } }
    let texts: Vec<merge::Snippet> = snippets.iter().filter_map(|(owner, target, path)| fs::read_to_string(path).ok().map(|text| merge::Snippet { owner: owner.clone(), target: *target, text })).collect();
    let recorded: Vec<(String, String, String, String)> = state.ini_merges.iter().map(|merge| (merge.file.clone(), merge.section.clone(), merge.key.clone(), merge.value.clone())).collect();
    if merge::wanted_settings(&texts) != recorded { result.update.push(PathBuf::from("game INI settings from mods")); }
    result.add.sort(); result.remove.sort(); result.update.sort();
    Ok(result)
}

// ---------------------------------------------------------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------------------------------------------------------

/// Determines which restore procedure applies to a backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupKind {
    /// Snapshot of a game INI in the active prefix.
    Ini,
    /// Snapshot of a file affected by deployment.
    Deployment,
}

/// A backup shown to the user with enough information to locate its restore destination.
#[derive(Clone, Debug)]
pub struct BackupEntry {
    /// Local path to the saved copy.
    pub path: PathBuf,
    /// Display text used to identify the backup.
    pub label: String,
    /// Which restore procedure this copy uses.
    pub kind: BackupKind,
    /// For INI backups, the file it restores to (needs a prefix to be known).
    pub target: Option<PathBuf>,
    /// For deployment backups, the path inside `Data` it restores to.
    pub relative: Option<PathBuf>,
}

/// Every INI and deployment backup, newest first.
pub fn list_backups(state_file: &Path, prefix: Option<&Path>) -> Result<Vec<BackupEntry>> {
    let root = backups_root(state_file)?;
    let mut backups = Vec::new();
    if root.is_dir() {
        for result in walkdir::WalkDir::new(&root).follow_links(false) {
            let entry = result?;
            if !entry.file_type().is_file() { continue; }
            let path = entry.path().to_path_buf();
            let relative = path.strip_prefix(&root)?.to_path_buf();
            let filename = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if relative.components().count() == 1 {
                if let Some(name) = ["Fallout76Custom.ini", "Fallout76Prefs.ini"].iter().find(|name| filename.starts_with("ini-") && filename.ends_with(&format!("-{name}.bak"))) {
                    let target = prefix.map(|prefix| custom_ini_path(prefix).with_file_name(*name));
                    backups.push(BackupEntry { path, label: format!("INI  {filename}"), kind: BackupKind::Ini, target, relative: None });
                }
                continue;
            }
            let bucket = relative.components().next().and_then(|component| component.as_os_str().to_str()).unwrap_or_default();
            if !(bucket.starts_with("deploy-") || bucket.starts_with("undeploy-") || bucket.starts_with("restore-")) { continue; }
            let content_path = relative.strip_prefix(bucket)?;
            validate_relative(content_path)?;
            backups.push(BackupEntry { path, label: format!("{bucket}  {}", content_path.display()), kind: BackupKind::Deployment, target: None, relative: Some(content_path.to_path_buf()) });
        }
    }
    backups.sort_by(|a, b| b.path.cmp(&a.path));
    Ok(backups)
}

/// The health check warns when the Backups folder grows past this (60 GB).
pub const BACKUP_WARNING_BYTES: u64 = 60_000_000_000;

/// How much space the Backups folder takes, in total and by kind (largest first).
#[derive(Debug, Default)]
pub struct BackupUsage {
    /// Total size of the scanned backup files in bytes.
    pub total: u64,
    /// Display label and size in bytes for each backup category.
    pub parts: Vec<(&'static str, u64)>,
}
/// Estimate backup sizes without following symlinks. Unreadable entries may be omitted.
pub fn backup_usage(state_file: &Path) -> BackupUsage {
    let Ok(root) = backups_root(state_file) else { return BackupUsage::default() };
    let mut parts: Vec<(&'static str, u64)> = Vec::new();
    for item in walkdir::WalkDir::new(&root).follow_links(false).into_iter().flatten().filter(|item| item.file_type().is_file()) {
        let size = item.metadata().map(|meta| meta.len()).unwrap_or(0);
        let bucket = item.path().strip_prefix(&root).ok().and_then(|relative| relative.components().next()).map(|first| first.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        let kind = if bucket.starts_with("deploy-") || bucket.starts_with("undeploy-") || bucket.starts_with("restore-") { tr!("deployment snapshots") }
            else if bucket.starts_with("vanilla-") || bucket.starts_with("originals-") { tr!("game and config originals") }
            else if bucket.starts_with("configs-") { tr!("edited configs") } else { "INI" };
        match parts.iter_mut().find(|(name, _)| *name == kind) { Some((_, total)) => *total += size, None => parts.push((kind, size)) }
    }
    parts.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    BackupUsage { total: parts.iter().map(|(_, size)| size).sum(), parts }
}

/// Delete the given backups (paths from [`list_backups`]; anything else is refused, so the originals that undeploy puts back can never
/// be removed here). Folders left empty go too.
pub fn delete_backups(state_file: &Path, paths: &[PathBuf]) -> Result<String> {
    let result = delete_backups_unlogged(state_file, paths);
    crate::activity::logged(state_file, "Delete backups", result, |message| message.clone())
}
fn delete_backups_unlogged(state_file: &Path, paths: &[PathBuf]) -> Result<String> {
    anyhow::ensure!(!paths.is_empty(), "{}", tr!("no backups are selected"));
    let root = backups_root(state_file)?;
    let listed: HashSet<PathBuf> = list_backups(state_file, None)?.into_iter().map(|entry| entry.path).collect();
    for path in paths { anyhow::ensure!(listed.contains(path), "{}", tr!("{path} is not a backup listed on the Backups page", path = path.display())); }
    let mut freed = 0;
    for path in paths {
        freed += fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        fs::remove_file(path)?;
        let mut folder = path.parent();
        while let Some(dir) = folder.filter(|dir| *dir != root && dir.starts_with(&root)) {
            if fs::remove_dir(dir).is_err() { break; }
            folder = dir.parent();
        }
    }
    Ok(tr!("Deleted {count} backup(s), freeing {size}", count = paths.len(), size = crate::library::format_size(freed)))
}

/// Result of restoring a backup.
#[derive(Debug)]
pub struct Restored {
    /// Status message describing the restored file.
    pub message: String,
    /// Set when an INI file was restored, so an open editor can reload it.
    pub ini_target: Option<PathBuf>,
}

/// Restore one backup. INI backups go back to the prefix's INI (the current file is backed up first); deployment backups go back into
/// `Data` only where the manager already owns the file, and the replaced file is saved under `restore-<stamp>`.
pub fn restore_backup(state: &mut State, state_file: &Path, selected: &BackupEntry) -> Result<Restored> {
    let result = restore_backup_unlogged(state, state_file, selected);
    crate::activity::logged(state_file, "Restore backup", result, |value| value.message.clone())
}
fn restore_backup_unlogged(state: &mut State, state_file: &Path, selected: &BackupEntry) -> Result<Restored> {
    let backup_root = backups_root(state_file)?.canonicalize()?;
    let backup = selected.path.canonicalize().context("selected backup no longer exists")?;
    anyhow::ensure!(backup.starts_with(&backup_root), "refusing to restore a file outside the backup directory");
    match selected.kind {
        BackupKind::Ini => {
            let target = selected.target.as_ref().context("set the Proton/Wine prefix before restoring INI backups")?;
            let suffix = format!("-{}.bak", target.file_name().context("INI filename missing")?.to_string_lossy());
            anyhow::ensure!(backup.file_name().is_some_and(|name| name.to_string_lossy().ends_with(&suffix)), "backup does not match the selected INI file");
            let rollback = backup_ini(target, &backup_root)?;
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            let temporary = target.with_extension("b-for-brahmin.restore.tmp");
            fs::copy(&backup, &temporary)?;
            if let Err(error) = fs::rename(&temporary, target) { let _ = fs::remove_file(&temporary); return Err(error.into()); }
            let message = match &rollback { Some(rollback) => format!("Restored {}. Previous contents saved as {}", backup.display(), rollback.display()), None => format!("Restored {}", backup.display()) };
            Ok(Restored { message, ini_target: Some(target.clone()) })
        }
        BackupKind::Deployment => {
            let relative = selected.relative.as_ref().context("deployment backup has no relative path")?;
            let data = state.data_dir()?;
            ensure_safe(&data, relative)?;
            let target = target_of(&data, relative);
            let digest = hash_file(&backup)?;
            let rollback = backup_root.join(format!("restore-{}", nanos()?)).join(relative);
            let current = state.deployed_files.iter().find(|file| fold_path(&file.path) == fold_path(relative)).cloned();
            let had_previous = match fs::symlink_metadata(&target) {
                Ok(_) => { verify_deployed(&data, current.as_ref().context("refusing to overwrite an unmanaged game file")?)?; true }
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error.into()),
            };
            if had_previous { if let Some(parent) = rollback.parent() { fs::create_dir_all(parent)?; } fs::copy(&target, &rollback)?; }
            let parent = target.parent().context("game file has no parent")?;
            fs::create_dir_all(parent)?;
            let temporary = parent.join(format!(".b-for-brahmin-restore-{}", nanos()?));
            fs::copy(&backup, &temporary)?;
            if let Err(error) = fs::rename(&temporary, &target) { let _ = fs::remove_file(&temporary); return Err(error.into()); }
            let previous = state.deployed_files.clone();
            let mut restored = DeployedFile { path: relative.clone(), sha256: digest, symlink_target: None, source_path: None, source_size: None, source_mtime_ns: None, original: None, original_build: None };
            // the backup of the game's own file (a merged config, or a game file a mod replaced) stays with the record, so it is
            // still put back when the manager's file goes
            match state.deployed_files.iter_mut().find(|file| fold_path(&file.path) == fold_path(relative)) {
                Some(managed) => { (restored.original, restored.original_build) = (managed.original.clone(), managed.original_build.clone()); *managed = restored }
                None => state.deployed_files.push(restored),
            }
            if let Err(error) = state.save_to(state_file) {
                state.deployed_files = previous;
                let _ = fs::remove_file(&target);
                if had_previous {
                    if let Some(source) = current.as_ref().and_then(|file| file.symlink_target.as_deref()) { let _ = create_symlink(source, &target); } else { let _ = fs::copy(&rollback, &target); }
                }
                return Err(error);
            }
            Ok(Restored { message: format!("Restored {} to {}{}", backup.display(), target.display(), if had_previous { format!("; previous contents saved at {}", rollback.display()) } else { String::new() }), ini_target: None })
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------------
// Conflicts and library copying
// ---------------------------------------------------------------------------------------------------------------------------

/// How the copies of one overlapping path compare. Identical copies are harmless: load order does not change what the game sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictStatus {
    /// The contents differ, so the mod that loads last (or the game's own rules for archives) decides what you get.
    Differs,
    /// Every copy has the same size and SHA-256.
    Identical,
    /// Could not be compared, for example a texture inside a BA2 against a loose `.dds`, or an unreadable file.
    Unknown,
}

impl ConflictStatus {
    /// Localized label for the comparison result.
    pub fn label(self) -> &'static str { match self { Self::Differs => tr!("Differs"), Self::Identical => tr!("Identical"), Self::Unknown => tr!("Unknown") } }
    /// Identical copies are the only ones that never need attention.
    pub fn is_harmless(self) -> bool { self == Self::Identical }
}

/// An overlapping path provided by multiple mods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The conflicting path displayed by the conflict browser.
    pub path: String,
    /// Every mod that provides the path, in load order.
    pub mods: Vec<String>,
    /// Description of how the overlap is resolved.
    pub resolution: String,
    /// Result of comparing the competing copies.
    pub status: ConflictStatus,
    /// The mod that wins by load order when the copies are loose files. `None` when a BA2 is involved and the game decides.
    pub winner: Option<String>,
}

impl Conflict {
    /// Mods that would have to load below the others for `candidate` to win, in other words everything but the candidate.
    /// `None` when the candidate does not take part or load order does not decide this overlap.
    pub fn others_than(&self, candidate: &str) -> Option<Vec<String>> {
        if self.winner.is_none() || !self.mods.iter().any(|name| name == candidate) { return None; }
        Some(self.mods.iter().filter(|name| name.as_str() != candidate).cloned().collect())
    }
}

/// Where the bytes of one copy live.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Source { File(PathBuf), Entry { archive: PathBuf, name: String } }

struct Owner { order: usize, name: String, is_ba2: bool, source: Source }
type ConflictMap = HashMap<String, (String, Vec<Owner>)>;
fn add_conflict_source(map: &mut ConflictMap, path: &Path, entry: &ModEntry, source: Source) {
    let is_ba2 = entry.source.is_file();
    let group = map.entry(fold_path(path)).or_insert_with(|| (path.to_string_lossy().replace('\\', "/"), Vec::new()));
    if !group.1.iter().any(|owner| owner.name == entry.name) {
        group.1.push(Owner { order: entry.load_order, name: entry.name.clone(), is_ba2, source });
        group.1.sort_by_key(|owner| owner.order);
    }
}

/// Size and hash of every copy that sits in more than one mod. Files are measured first and only hashed when the sizes agree,
/// so a texture pack with a thousand real differences never reads most of its data.
#[derive(Default)]
struct Probe { sizes: HashMap<Source, (u64, bool)>, hashes: HashMap<Source, String> }

impl Probe {
    fn measure(&mut self, groups: &[&Vec<Owner>]) {
        let mut by_archive: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        for owner in groups.iter().flat_map(|owners| owners.iter()) {
            match &owner.source {
                Source::File(path) => if let Ok(metadata) = fs::metadata(path) { self.sizes.insert(owner.source.clone(), (metadata.len(), false)); },
                Source::Entry { archive, name } => { by_archive.entry(archive.clone()).or_default().insert(name.clone()); }
            }
        }
        for (archive, wanted) in by_archive {
            if let Ok(found) = ba2::entry_info(&archive, &wanted, false) {
                for (name, info) in found { self.sizes.insert(Source::Entry { archive: archive.clone(), name }, (info.size, info.texture)); }
            }
        }
    }

    fn hash(&mut self, sources: &[&Source]) {
        let mut by_archive: HashMap<PathBuf, HashSet<String>> = HashMap::new();
        for source in sources {
            match source {
                Source::File(path) => if let Ok(digest) = hash_file(path) { self.hashes.insert((*source).clone(), digest); },
                Source::Entry { archive, name } => { by_archive.entry(archive.clone()).or_default().insert(name.clone()); }
            }
        }
        for (archive, wanted) in by_archive {
            if let Ok(found) = ba2::entry_info(&archive, &wanted, true) {
                for (name, info) in found { if let Some(digest) = info.sha256 { self.hashes.insert(Source::Entry { archive: archive.clone(), name }, digest); } }
            }
        }
    }
}

fn is_dds(source: &Source) -> bool {
    let name = match source { Source::File(path) => path.to_string_lossy().to_lowercase(), Source::Entry { name, .. } => name.to_lowercase() };
    name.ends_with(".dds")
}

/// Different sizes mean different contents. Equal sizes are compared by hash. A BA2 texture against a loose `.dds` is not
/// comparable (the archive stores it split into chunks), so it stays unknown.
fn classify(owners: &[Owner], probe: &Probe) -> ConflictStatus {
    let measured = owners.iter().map(|owner| probe.sizes.get(&owner.source)).collect::<Vec<_>>();
    let texture = measured.iter().any(|entry| entry.is_some_and(|(_, texture)| *texture));
    let loose_dds = owners.iter().any(|owner| matches!(owner.source, Source::File(_)) && is_dds(&owner.source));
    if texture && loose_dds { return ConflictStatus::Unknown; }
    let sizes = measured.iter().filter_map(|entry| entry.map(|(size, _)| *size)).collect::<HashSet<_>>();
    if sizes.len() > 1 { return ConflictStatus::Differs; }
    if measured.iter().any(Option::is_none) { return ConflictStatus::Unknown; }
    let digests = owners.iter().filter_map(|owner| probe.hashes.get(&owner.source)).collect::<HashSet<_>>();
    if owners.iter().any(|owner| !probe.hashes.contains_key(&owner.source)) { return ConflictStatus::Unknown; }
    if digests.len() == 1 { ConflictStatus::Identical } else { ConflictStatus::Differs }
}

/// Files provided by more than one enabled mod: the deployed paths themselves, and the assets inside BA2 archives. Each overlap
/// is classified as identical, different or unknown by comparing the real contents.
pub fn analyze_conflicts(mods: &[ModEntry]) -> Result<Vec<Conflict>> {
    let mut deployed_paths = ConflictMap::new();
    let mut asset_paths = ConflictMap::new();
    let mut enabled = mods.iter().filter(|entry| entry.enabled).collect::<Vec<_>>();
    enabled.sort_by_key(|entry| entry.load_order);
    for entry in enabled {
        if entry.source.is_file() {
            anyhow::ensure!(entry.source.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2")), "unsupported file mod: {}", entry.source.display());
            let filename = PathBuf::from(entry.source.file_name().unwrap_or_default().to_string_lossy().to_string());
            add_conflict_source(&mut deployed_paths, &filename, entry, Source::File(entry.source.clone()));
            let (_, names) = ba2::list(&entry.source).with_context(|| format!("analyzing BA2 mod {}", entry.name))?;
            for name in names {
                let relative = PathBuf::from(name.replace('\\', "/"));
                validate_archive_path(&relative).with_context(|| format!("unsafe asset path in {}", entry.name))?;
                let source = Source::Entry { archive: entry.source.clone(), name: fold_path(&relative) };
                add_conflict_source(&mut asset_paths, &relative, entry, source);
            }
        } else {
            let root = if entry.source.join("Data").is_dir() { entry.source.join("Data") } else { entry.source.clone() };
            for result in walkdir::WalkDir::new(&root).follow_links(false) {
                let file = result?;
                anyhow::ensure!(!file.file_type().is_symlink(), "mod '{}' contains a symlink", entry.name);
                if !file.file_type().is_file() { continue; }
                let relative = file.path().strip_prefix(&root)?.to_path_buf();
                validate_relative(&relative)?;
                add_conflict_source(&mut deployed_paths, &relative, entry, Source::File(file.path().to_path_buf()));
                add_conflict_source(&mut asset_paths, &relative, entry, Source::File(file.path().to_path_buf()));
            }
        }
    }
    let scopes = [("Data files", deployed_paths), ("Contained assets", asset_paths)];
    let overlaps = scopes.iter().flat_map(|(_, groups)| groups.values()).filter(|(_, owners)| owners.len() > 1).map(|(_, owners)| owners).collect::<Vec<_>>();
    let mut probe = Probe::default();
    probe.measure(&overlaps);
    // Hash only the groups whose sizes agree and that can be compared at all.
    let mut to_hash = Vec::new();
    for owners in &overlaps {
        let sizes = owners.iter().filter_map(|owner| probe.sizes.get(&owner.source).map(|(size, _)| *size)).collect::<HashSet<_>>();
        if sizes.len() == 1 && owners.iter().all(|owner| probe.sizes.contains_key(&owner.source)) { to_hash.extend(owners.iter().map(|owner| &owner.source)); }
    }
    probe.hash(&to_hash);
    let mut found = Vec::new();
    for (scope, groups) in scopes {
        for (_, (path, owners)) in groups {
            if owners.len() < 2 { continue; }
            let status = classify(&owners, &probe);
            let any_ba2 = owners.iter().any(|owner| owner.is_ba2);
            let all_ba2 = owners.iter().all(|owner| owner.is_ba2);
            let last = owners.last().map(|owner| owner.name.clone()).unwrap_or_else(|| "unknown".into());
            let by_load_order = scope == "Data files" || !any_ba2;
            let merged = scope == "Data files" && !any_ba2 && merge::format_of(Path::new(&path)).is_some();
            let resolution = if status.is_harmless() { "Identical copies; load order does not matter".to_string() }
                else if merged { "Merged on deploy: each mod's settings are layered on in load order".to_string() }
                else if by_load_order { format!("Winner: {last} (later load order during deployment)") }
                else if all_ba2 { "Game precedence depends on BA2 loading rules and archive names".to_string() }
                else { "Loose-file versus BA2 precedence depends on game loading rules".to_string() };
            let winner = (by_load_order && !merged && !status.is_harmless()).then(|| last.clone());
            found.push(Conflict { path: format!("{scope}: {path}"), mods: owners.into_iter().map(|owner| owner.name).collect(), resolution, status, winner });
        }
    }
    found.sort_by_key(|a| a.path.to_lowercase());
    Ok(found)
}

/// Counts for display: overlaps that need a look, and identical ones that do not.
pub fn conflict_counts(conflicts: &[Conflict]) -> (usize, usize) {
    let harmless = conflicts.iter().filter(|conflict| conflict.status.is_harmless()).count();
    (conflicts.len() - harmless, harmless)
}

/// Copy a folder's files into the mod library. Symlinks are not followed or copied.
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry?;
        let relative = entry.path().strip_prefix(from)?;
        if relative.as_os_str().is_empty() { continue; }
        let destination = to.join(relative);
        if entry.file_type().is_dir() { fs::create_dir_all(destination)?; }
        else if entry.file_type().is_file() {
            if let Some(parent) = destination.parent() { fs::create_dir_all(parent)?; }
            fs::copy(entry.path(), &destination)?;
            // keep the time: a deploy compares it to tell whether a mod's file changed, so a copied library is not "all new"
            if let Ok(modified) = entry.metadata()?.modified() { fs::File::options().write(true).open(&destination)?.set_modified(modified)?; }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    struct Fixture { dir: TempDir, state: State, state_file: PathBuf }
    fn fixture() -> Fixture {
        let dir = TempDir::new("deploy");
        fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        let state = State { game_dir: Some(dir.path().join("game")), ..State::default() };
        let state_file = dir.path().join("state/state.json");
        Fixture { dir, state, state_file }
    }
    impl Fixture {
        fn data(&self) -> PathBuf { self.dir.path().join("game/Data") }
        fn add_loose(&mut self, name: &str, files: &[(&str, &str)]) {
            for (relative, contents) in files { self.dir.write(&format!("lib/{name}/{relative}"), contents.as_bytes()); }
            let order = self.state.mods.len() + 1;
            self.state.mods.push(ModEntry { name: name.into(), source: self.dir.path().join("lib").join(name), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        fn add_ba2(&mut self, name: &str, list: ArchiveList, bytes: &[u8]) {
            let source = self.dir.write(&format!("lib/{name}.ba2"), bytes);
            let order = self.state.mods.len() + 1;
            self.state.mods.push(ModEntry { name: format!("{name}.ba2"), source, enabled: true, load_order: order, group: None, deploy_name: None, archive_list: list });
        }
        fn deploy(&mut self) -> Result<DeployReport> { deploy(&mut self.state, &self.state_file) }
        fn read(&self, relative: &str) -> String { fs::read_to_string(self.data().join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}")) }
        fn files(&self) -> Vec<String> { files_under(&self.data()) }
        fn enable(&mut self, name: &str, on: bool) { self.state.mods.iter_mut().find(|m| m.name == name).unwrap().enabled = on; }
        fn virtual_off(&mut self) { self.state.virtual_mode = false; }
    }
    // ---- config merging, game INI snippets and the install folder

    #[test]
    fn failed_deployment_save_restores_game_files_inis_and_ownership() {
        let mut f = fixture();
        f.virtual_off();
        let prefix = f.dir.path().join("prefix");
        let custom = custom_ini_path(&prefix);
        fs::create_dir_all(custom.parent().unwrap()).unwrap();
        let original_ini = b"[Display]\r\nKeep=original\r\n";
        fs::write(&custom, original_ini).unwrap();
        f.state.prefix = Some(prefix);
        f.add_loose("Old", &[("Meshes/old.nif", "old"), ("Meshes/shared.nif", "original")]);
        f.deploy().unwrap();
        f.enable("Old", false);
        f.add_loose("New", &[
            ("Meshes/shared.nif", "replacement"),
            ("Meshes/new.nif", "new"),
            ("Fallout76Custom.ini", "[Display]\nKeep=modified\n"),
            ("Fallout76Prefs.ini", "[Display]\nNewKey=1\n"),
        ]);
        f.state.deployment_pending = true;
        f.state.save_to(&f.state_file).unwrap();
        let persisted = fs::read(&f.state_file).unwrap();
        let data = f.data();
        let prefs = custom.with_file_name("Fallout76Prefs.ini");

        let result = deploy_with_save(&mut f.state, &f.state_file, |state, _| {
            assert_eq!(state.deployed_files.len(), 2);
            assert_eq!(fs::read(data.join("Meshes/shared.nif")).unwrap(), b"replacement");
            assert!(!data.join("Meshes/old.nif").exists());
            assert!(prefs.is_file());
            anyhow::bail!("injected state save failure");
        });

        assert!(format!("{:#}", result.unwrap_err()).contains("injected state save failure"));
        assert_eq!(fs::read(&f.state_file).unwrap(), persisted);
        assert_eq!(serde_json::to_vec_pretty(&f.state).unwrap(), persisted);
        assert_eq!(f.read("Meshes/old.nif"), "old");
        assert_eq!(f.read("Meshes/shared.nif"), "original");
        assert!(!data.join("Meshes/new.nif").exists());
        assert_eq!(fs::read(&custom).unwrap(), original_ini);
        assert!(!prefs.exists());
        f.deploy().unwrap();
    }

    #[test]
    fn a_config_file_already_in_the_game_is_merged_onto_and_put_back_on_undeploy() {
        let mut f = fixture();
        f.dir.write("game/Data/Interface/Chat.ini", b"[Chat]\r\nfontSize=12\r\nkeep=yes\r\n");
        f.add_loose("BigChat", &[("Interface/Chat.ini", "[Chat]\nfontSize=18\n")]);
        f.deploy().unwrap();
        assert_eq!(f.read("Interface/Chat.ini"), "[Chat]\r\nfontSize=18\r\nkeep=yes\r\n");
        let owned = &f.state.deployed_files[0];
        assert!(owned.symlink_target.is_none() && owned.original.as_ref().is_some_and(|path| path.is_file()), "a merged file is a real file with the original kept");
        assert!(preview(&f.state).unwrap().is_empty(), "a merged file that is in step is not reported as needing a deploy");
        f.deploy().unwrap();
        assert_eq!(f.read("Interface/Chat.ini"), "[Chat]\r\nfontSize=18\r\nkeep=yes\r\n", "deploying again merges onto the original, not onto the merge");
        undeploy(&mut f.state, &f.state_file).unwrap();
        assert_eq!(f.read("Interface/Chat.ini"), "[Chat]\r\nfontSize=12\r\nkeep=yes\r\n", "the game's own file is back");
    }

    #[test]
    fn several_mods_shipping_one_config_file_are_merged_and_disabling_one_rebuilds_it() {
        let mut f = fixture();
        f.add_loose("A", &[("Interface/list.json", r#"{"items":{"a":1}}"#)]);
        f.add_loose("B", &[("Interface/LIST.json", r#"{"items":{"b":2}}"#)]);
        let report = f.deploy().unwrap();
        assert!(report.summary().contains("1 config file(s) merged from several mods"), "{}", report.summary());
        let merged: serde_json::Value = serde_json::from_str(&f.read("Interface/LIST.json")).unwrap();
        assert_eq!(merged, serde_json::json!({"items": {"a": 1, "b": 2}}));
        f.enable("B", false);
        assert!(!preview(&f.state).unwrap().is_empty());
        f.deploy().unwrap();
        assert_eq!(f.files(), ["Interface/list.json"]);
        assert!(fs::symlink_metadata(f.data().join("Interface/list.json")).unwrap().file_type().is_symlink(), "one mod again: a plain managed link");
    }

    #[test]
    fn a_file_that_is_not_config_is_still_never_overwritten_and_a_failed_merge_puts_the_original_back() {
        let mut f = fixture();
        f.dir.write("game/Data/Meshes/vanilla.nif", b"vanilla");
        f.add_loose("Rocks", &[("Meshes/vanilla.nif", "mod")]);
        assert!(f.deploy().unwrap_err().to_string().contains("not managed by B for Brahmin"));
        assert_eq!(f.read("Meshes/vanilla.nif"), "vanilla");
        let mut f = fixture();
        f.dir.write("game/Data/Interface/a.json", b"{\"keep\":true}");
        f.add_loose("Broken", &[("Interface/a.json", "{not json")]);
        assert!(f.deploy().unwrap_err().to_string().contains("Broken is not valid JSON"));
        assert_eq!(f.read("Interface/a.json"), "{\"keep\":true}");
        assert!(f.state.deployed_files.is_empty());
    }

    #[test]
    fn game_ini_snippets_set_keys_in_the_prefix_and_are_undone() {
        let mut f = fixture();
        let custom = "prefix/Documents/My Games/Fallout 76/Fallout76Custom.ini";
        f.dir.write(custom, b"[Display]\r\nfGamma=1.0\r\n");
        f.state.prefix = Some(f.dir.path().join("prefix"));
        f.add_loose("Bright", &[("Fallout76Custom.ini", "[Display]\nfGamma=1.4\n"), ("Data/Meshes/a.nif", "a")]);
        let report = f.deploy().unwrap();
        assert!(report.summary().contains("1 game INI setting(s) from mods"), "{}", report.summary());
        assert_eq!(f.files(), ["Meshes/a.nif"], "the snippet is not copied into Data");
        let ini_path = f.dir.path().join(custom);
        let ini = || fs::read_to_string(&ini_path).unwrap();
        assert!(ini().contains("fGamma=1.4"));
        assert!(preview(&f.state).unwrap().is_empty());
        f.enable("Bright", false);
        assert!(preview(&f.state).unwrap().update.iter().any(|path| path == Path::new("game INI settings from mods")));
        f.deploy().unwrap();
        assert!(ini().contains("fGamma=1.0") && f.state.ini_merges.is_empty());
        f.enable("Bright", true);
        f.deploy().unwrap();
        undeploy(&mut f.state, &f.state_file).unwrap();
        assert!(ini().contains("fGamma=1.0"), "undeploy undoes the settings too");
    }

    #[test]
    fn a_snippet_needs_a_prefix() {
        let mut f = fixture();
        f.add_loose("Bright", &[("Fallout76Prefs.ini", "[Display]\nfGamma=1.4\n")]);
        assert!(f.deploy().unwrap_err().to_string().contains("no Proton/Wine prefix is set"));
    }

    #[test]
    fn files_next_to_data_and_in_a_root_folder_go_to_the_install_folder_but_readmes_do_not() {
        let mut f = fixture();
        f.add_loose("Shader", &[("dxgi.dll", "dll"), ("readme.txt", "docs"), ("reshade-shaders/a.fx", "fx"), ("Data/Meshes/a.nif", "a")]);
        f.add_loose("Plugin", &[("Root/plugin.dll", "p"), ("Interface/x.swf", "x")]);
        f.deploy().unwrap();
        let game = f.dir.path().join("game");
        assert_eq!(files_under(&game), ["Data/Interface/x.swf", "Data/Meshes/a.nif", "dxgi.dll", "plugin.dll", "reshade-shaders/a.fx"]);
        assert!(f.state.deployed_files.iter().any(|owned| owned.path == Path::new("@game/dxgi.dll")));
        f.dir.write("game/dinput8.dll", b"someone else's");
        f.add_loose("Clash", &[("Root/dinput8.dll", "mine")]);
        assert!(f.deploy().unwrap_err().to_string().contains("not managed by B for Brahmin"), "an install-folder file the manager did not put there is never replaced");
        f.enable("Clash", false);
        let findings = crate::health::check(&f.state, &f.state_file, crate::health::Scan::Cheap);
        assert!(findings.iter().any(|finding| finding.title == "Deployment" && finding.detail.contains("present and unchanged")), "install-folder files are checked where they are");
        undeploy(&mut f.state, &f.state_file).unwrap();
        assert_eq!(files_under(&game), ["dinput8.dll"]);
    }

    #[test]
    fn config_files_several_mods_ship_are_shown_as_merged_with_no_winner_to_pick() {
        let mut f = fixture();
        f.add_loose("A", &[("Interface/a.ini", "[S]\nk=1\n"), ("Meshes/m.nif", "1")]);
        f.add_loose("B", &[("Interface/a.ini", "[S]\nk=2\n"), ("Meshes/m.nif", "2")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        let config = conflicts.iter().find(|c| c.path == "Data files: Interface/a.ini").unwrap();
        assert_eq!((config.winner.as_deref(), config.resolution.as_str()), (None, "Merged on deploy: each mod's settings are layered on in load order"));
        assert_eq!(conflicts.iter().find(|c| c.path == "Data files: Meshes/m.nif").unwrap().winner.as_deref(), Some("B"));
    }

    // ---- replacing game files

    /// A Steam-style install (`steamapps/common/Fallout76`) whose manifest says build `build`.
    fn steam_fixture(build: &str) -> Fixture {
        let dir = TempDir::new("deploy-vanilla");
        fs::create_dir_all(dir.path().join("steamapps/common/Fallout76/Data")).unwrap();
        set_build(&dir, build);
        let state = State { game_dir: Some(dir.path().join("steamapps/common/Fallout76")), ..State::default() };
        let state_file = dir.path().join("state/state.json");
        Fixture { dir, state, state_file }
    }
    fn set_build(dir: &TempDir, build: &str) { dir.write("steamapps/appmanifest_1151340.acf", format!("\"AppState\"\n{{\n\t\"installdir\"\t\t\"Fallout76\"\n\t\"buildid\"\t\t\"{build}\"\n}}\n").as_bytes()); }
    fn game_file(f: &Fixture) -> PathBuf { f.dir.path().join("steamapps/common/Fallout76/Data/Meshes/vanilla.nif") }

    #[test]
    fn an_allowed_mod_replaces_a_game_file_after_a_backup_and_undeploy_puts_it_back() {
        let mut f = steam_fixture("100");
        f.dir.write("steamapps/common/Fallout76/Data/Meshes/vanilla.nif", b"vanilla");
        f.add_loose("Better", &[("Meshes/vanilla.nif", "better")]);
        let refused = f.deploy().unwrap_err().to_string();
        assert!(refused.contains("allow it to replace game files on the Mods page"), "{refused}");
        crate::library::set_replace_game_files(&mut f.state, &f.state_file, 0, true).unwrap();
        f.deploy().unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "better");
        let owned = &f.state.deployed_files[0];
        assert_eq!(owned.original_build.as_deref(), Some("100"));
        assert!(owned.original.as_ref().is_some_and(|path| path.is_file() && path.to_string_lossy().contains("vanilla-100-")));
        assert!(preview(&f.state).unwrap().is_empty());
        f.enable("Better", false);
        f.deploy().unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "vanilla", "disabling the mod puts the game's file back");
        f.enable("Better", true);
        f.deploy().unwrap();
        undeploy(&mut f.state, &f.state_file).unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "vanilla", "so does undeploying");
        f.deploy().unwrap();
        crate::library::set_replace_game_files(&mut f.state, &f.state_file, 0, false).unwrap();
        assert_eq!(preview(&f.state).unwrap().remove, [PathBuf::from("Meshes/vanilla.nif")], "taking the permission back queues the file's return");
        f.deploy().unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "vanilla", "and the next deploy puts the game's file back while the mod stays enabled");
        assert!(f.state.deployed_files.is_empty() && f.state.mods[0].enabled);
    }

    #[test]
    fn a_replaced_game_file_is_copied_even_in_virtual_mode_so_an_update_cannot_write_into_the_library() {
        let mut f = steam_fixture("100");
        f.dir.write("steamapps/common/Fallout76/Data/Meshes/vanilla.nif", b"vanilla");
        f.add_loose("Better", &[("Meshes/vanilla.nif", "better"), ("Meshes/new.nif", "new")]);
        crate::library::set_replace_game_files(&mut f.state, &f.state_file, 0, true).unwrap();
        assert!(f.state.virtual_mode);
        f.deploy().unwrap();
        assert!(!fs::symlink_metadata(game_file(&f)).unwrap().file_type().is_symlink(), "the game's own file is replaced by a copy");
        assert!(fs::symlink_metadata(game_file(&f).with_file_name("new.nif")).unwrap().file_type().is_symlink(), "a file the game does not have is still linked");
        assert!(preview(&f.state).unwrap().is_empty(), "and that counts as up to date");
        // the game update writes its file in place: the library copy stays the mod's
        set_build(&f.dir, "101");
        fs::write(game_file(&f), "vanilla v101").unwrap();
        assert_eq!(fs::read_to_string(f.dir.path().join("lib/Better/Meshes/vanilla.nif")).unwrap(), "better");
        f.deploy().unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "better");
    }

    #[test]
    fn after_a_game_update_the_new_game_file_becomes_the_original_and_an_old_backup_is_not_put_back() {
        let mut f = steam_fixture("100");
        f.dir.write("steamapps/common/Fallout76/Data/Meshes/vanilla.nif", b"vanilla v100");
        f.add_loose("Better", &[("Meshes/vanilla.nif", "better")]);
        crate::library::set_replace_game_files(&mut f.state, &f.state_file, 0, true).unwrap();
        f.virtual_off();
        f.deploy().unwrap();
        // Steam updates the game and puts its own new file back over the mod's.
        set_build(&f.dir, "101");
        fs::write(game_file(&f), "vanilla v101").unwrap();
        f.deploy().unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "better", "the mod's file is deployed again");
        assert_eq!(f.state.deployed_files[0].original_build.as_deref(), Some("101"));
        undeploy(&mut f.state, &f.state_file).unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "vanilla v101", "the newer game file is the one put back");

        // An update that left the mod's file in place: the old backup would be a downgrade, so it is not put back.
        f.deploy().unwrap();
        set_build(&f.dir, "102");
        let report = undeploy(&mut f.state, &f.state_file).unwrap();
        assert!(report.summary().contains("was not put back because the game was updated"), "{}", report.summary());
        assert!(!game_file(&f).exists());
    }

    fn files_under(root: &Path) -> Vec<String> {
        let mut found = walkdir::WalkDir::new(root).follow_links(false).into_iter().flatten()
            .filter(|e| e.file_type().is_file() || e.file_type().is_symlink()).map(|e| e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).collect::<Vec<_>>();
        found.sort();
        found
    }
    fn modes() -> [bool; 2] { [true, false] }

    // ---- data folder and state file

    #[test]
    fn data_dir_is_the_game_folders_data_folder_unless_the_data_folder_itself_was_chosen() {
        let mut state = State::default();
        assert!(state.data_dir().unwrap_err().to_string().contains("game directory is not set"));
        state.game_dir = Some(PathBuf::from("/games/Fallout76"));
        assert_eq!(state.data_dir().unwrap(), PathBuf::from("/games/Fallout76/Data"));
        state.game_dir = Some(PathBuf::from("/games/Fallout76/data"));
        assert_eq!(state.data_dir().unwrap(), PathBuf::from("/games/Fallout76/data"), "case-insensitive");
    }

    #[test]
    fn save_to_creates_the_folder_and_round_trips() {
        let dir = TempDir::new("save-to");
        let state = State { deployment_pending: true, ..State::default() };
        let path = dir.path().join("nested/state.json");
        state.save_to(&path).unwrap();
        let back: State = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(back.deployment_pending);
    }

    // ---- deploying

    #[test]
    fn loose_files_are_installed_as_symlinks_in_virtual_mode_and_as_copies_otherwise() {
        for virtual_mode in modes() {
            let mut f = fixture();
            f.state.virtual_mode = virtual_mode;
            f.add_loose("Rocks", &[("Data/Meshes/rock.nif", "mesh"), ("Data/Textures/rock.dds", "tex")]);
            let report = f.deploy().unwrap();
            assert_eq!(report.files, 2);
            assert_eq!(f.files(), vec!["Meshes/rock.nif", "Textures/rock.dds"], "the mod's own Data folder is the root");
            assert_eq!(f.read("Meshes/rock.nif"), "mesh");
            let target = f.data().join("Meshes/rock.nif");
            assert_eq!(fs::symlink_metadata(&target).unwrap().file_type().is_symlink(), virtual_mode);
            let owned = f.state.deployed_files.iter().find(|file| file.path == Path::new("Meshes/rock.nif")).unwrap();
            assert_eq!(owned.symlink_target.is_some(), virtual_mode);
            assert_eq!(owned.sha256, hash_file(&f.dir.path().join("lib/Rocks/Data/Meshes/rock.nif")).unwrap());
            assert!(!f.state.deployment_pending);
            let saved: State = serde_json::from_slice(&fs::read(&f.state_file).unwrap()).unwrap();
            assert_eq!(saved.deployed_files.len(), 2, "the state file is written");
        }
    }

    #[test]
    fn a_mod_without_a_data_folder_deploys_from_its_root() {
        let mut f = fixture();
        f.add_loose("Flat", &[("Meshes/a.nif", "a")]);
        f.deploy().unwrap();
        assert_eq!(f.files(), vec!["Meshes/a.nif"]);
    }

    #[test]
    fn the_later_mod_wins_a_conflict_even_when_only_the_letter_case_differs_and_it_is_reported() {
        let mut f = fixture();
        f.add_loose("First", &[("Meshes/Rock.nif", "first"), ("only_first.txt", "1")]);
        f.add_loose("Second", &[("meshes/rock.nif", "second")]);
        let report = f.deploy().unwrap();
        assert_eq!(f.files(), vec!["meshes/rock.nif", "only_first.txt"]);
        assert_eq!(f.read("meshes/rock.nif"), "second");
        assert_eq!(report.conflicts, vec!["meshes/rock.nif: First -> Second"]);
        assert!(report.summary().contains("1 conflicts resolved by load order (later mod wins)"));
        f.state.mods[0].load_order = 3;
        f.deploy().unwrap();
        assert_eq!(f.read("Meshes/Rock.nif"), "first", "swapping the load order swaps the winner");
        assert_eq!(f.files(), vec!["Meshes/Rock.nif", "only_first.txt"]);
    }

    #[test]
    fn deploying_with_no_conflicts_reports_the_plain_summary() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a")]);
        let report = f.deploy().unwrap();
        assert!(report.summary().starts_with("Deployed 1 files into ") && report.conflicts.is_empty());
    }

    #[test]
    fn ba2_mods_get_numbered_aliases_per_list_and_the_ini_lists_are_synced() {
        let mut f = fixture();
        f.state.prefix = Some(f.dir.path().join("prefix"));
        f.add_ba2("one", ArchiveList::Index, b"1");
        f.add_ba2("two", ArchiveList::Index, b"2");
        f.add_ba2("tex", ArchiveList::Archive2, b"3");
        f.deploy().unwrap();
        assert_eq!(f.files(), vec!["f76a1.ba2", "f76i1.ba2", "f76i2.ba2"]);
        assert_eq!(f.read("f76i2.ba2"), "2");
        let custom = fs::read_to_string(custom_ini_path(f.state.prefix.as_ref().unwrap())).unwrap();
        assert!(custom.contains("sResourceIndexFileList=f76i1.ba2,f76i2.ba2") && custom.contains("sResourceArchive2List=f76a1.ba2"), "{custom}");
        assert_eq!(f.state.managed_archive_aliases, vec!["f76i1.ba2", "f76i2.ba2", "f76a1.ba2"]);
    }

    #[test]
    fn only_ba2_files_can_be_archive_mods() {
        let mut f = fixture();
        let source = f.dir.write("lib/readme.txt", b"x");
        f.state.mods.push(ModEntry { name: "readme".into(), source, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert!(f.deploy().unwrap_err().to_string().contains("only BA2 files"));
        assert!(f.files().is_empty());
    }

    // ---- refusing to touch what the manager does not own

    #[test]
    fn a_file_the_manager_did_not_deploy_is_never_overwritten() {
        let mut f = fixture();
        f.dir.write("game/Data/Meshes/rock.nif", b"the user's own file");
        f.add_loose("Rocks", &[("Meshes/rock.nif", "mod"), ("other.txt", "o")]);
        let error = f.deploy().unwrap_err().to_string();
        assert!(error.contains("not managed by B for Brahmin"), "{error}");
        assert_eq!(f.read("Meshes/rock.nif"), "the user's own file");
        assert_eq!(f.files(), vec!["Meshes/rock.nif"], "nothing else was installed either");
        assert!(f.state.deployed_files.is_empty());
    }

    #[test]
    fn a_managed_file_changed_behind_the_managers_back_stops_both_deploy_and_undeploy() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("a.txt", "original")]);
        f.deploy().unwrap();
        fs::write(f.data().join("a.txt"), "edited by hand").unwrap();
        assert!(f.deploy().unwrap_err().to_string().contains("modified outside the manager"));
        assert!(undeploy(&mut f.state, &f.state_file).unwrap_err().to_string().contains("modified outside the manager"));
        assert_eq!(f.read("a.txt"), "edited by hand", "the hand-edited file is left alone");
        assert_eq!(f.state.deployed_files.len(), 1, "state still tracks it");
    }

    #[cfg(unix)]
    #[test]
    fn a_managed_symlink_that_was_retargeted_or_replaced_is_detected() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a")]);
        f.deploy().unwrap();
        let target = f.data().join("a.txt");
        fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", &target).unwrap();
        assert!(f.deploy().unwrap_err().to_string().contains("modified outside"));
        fs::remove_file(&target).unwrap();
        fs::write(&target, "a regular file now").unwrap();
        assert!(f.deploy().is_err(), "a regular file replacing the managed symlink is detected");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_inside_a_mod_is_refused_and_so_is_a_symlinked_game_folder_path() {
        let mut f = fixture();
        f.add_loose("Bad", &[("real.txt", "r")]);
        std::os::unix::fs::symlink("/etc/passwd", f.dir.path().join("lib/Bad/evil")).unwrap();
        assert!(f.deploy().unwrap_err().to_string().contains("contains a symlink"));
        assert!(f.files().is_empty());
        let mut g = fixture();
        g.add_loose("Mod", &[("Meshes/a.nif", "a")]);
        fs::create_dir_all(g.dir.path().join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(g.dir.path().join("elsewhere"), g.data().join("Meshes")).unwrap();
        assert!(g.deploy().unwrap_err().to_string().contains("symlink in target path"));
        assert!(files_under(&g.dir.path().join("elsewhere")).is_empty(), "nothing was written through the symlink");
    }

    #[test]
    fn deploying_needs_a_game_folder_with_a_data_directory() {
        let mut f = fixture();
        f.state.game_dir = None;
        assert!(f.deploy().unwrap_err().to_string().contains("game directory is not set"));
        f.state.game_dir = Some(f.dir.path().join("nowhere"));
        assert!(f.deploy().unwrap_err().to_string().contains("does not exist"));
    }

    // ---- redeploying

    #[test]
    fn disabling_a_mod_removes_only_its_files_and_enabling_it_again_restores_them() {
        for virtual_mode in modes() {
            let mut f = fixture();
            f.state.virtual_mode = virtual_mode;
            f.dir.write("game/Data/Fallout76.esm", b"vanilla");
            f.add_loose("A", &[("a.txt", "a")]);
            f.add_loose("B", &[("Meshes/b.nif", "b")]);
            f.deploy().unwrap();
            assert_eq!(f.files(), vec!["Fallout76.esm", "Meshes/b.nif", "a.txt"]);
            f.enable("B", false);
            f.deploy().unwrap();
            assert_eq!(f.files(), vec!["Fallout76.esm", "a.txt"], "B's file is gone, the game's own file is untouched");
            assert_eq!(f.state.deployed_files.len(), 1);
            f.enable("B", true);
            f.deploy().unwrap();
            assert_eq!(f.files(), vec!["Fallout76.esm", "Meshes/b.nif", "a.txt"]);
            assert_eq!(fs::read_to_string(f.data().join("Fallout76.esm")).unwrap(), "vanilla");
        }
    }

    #[test]
    fn redeploying_unchanged_mods_changes_nothing_and_a_changed_source_is_picked_up() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("a.txt", "v1")]);
        f.deploy().unwrap();
        let first = f.state.deployed_files.clone();
        f.deploy().unwrap();
        assert_eq!(f.state.deployed_files.len(), first.len());
        assert_eq!(f.state.deployed_files[0].sha256, first[0].sha256);
        fs::write(f.dir.path().join("lib/A/a.txt"), "version two").unwrap();
        f.deploy().unwrap();
        assert_eq!(f.read("a.txt"), "version two");
        assert_ne!(f.state.deployed_files[0].sha256, first[0].sha256);
    }

    #[test]
    fn a_file_that_only_changes_letter_case_does_not_leave_an_orphan_in_the_game_folder() {
        for virtual_mode in modes() {
            let mut f = fixture();
            f.state.virtual_mode = virtual_mode;
            f.add_loose("M", &[("Meshes/Rock.nif", "rock")]);
            f.deploy().unwrap();
            fs::rename(f.dir.path().join("lib/M/Meshes/Rock.nif"), f.dir.path().join("lib/M/Meshes/rock.nif")).unwrap();
            f.deploy().unwrap();
            assert_eq!(f.files(), vec!["Meshes/rock.nif"], "the old spelling was removed, not orphaned");
            assert_eq!(f.state.deployed_files.iter().map(|file| file.path.clone()).collect::<Vec<_>>(), vec![PathBuf::from("Meshes/rock.nif")]);
            f.enable("M", false);
            f.deploy().unwrap();
            assert!(f.files().is_empty(), "and nothing is left behind once the mod is disabled");
        }
    }

    #[cfg(unix)]
    #[test]
    fn same_file_tells_hard_links_from_distinct_files() {
        let dir = TempDir::new("same-file");
        let original = dir.write("A.nif", b"x");
        fs::hard_link(&original, dir.path().join("a.nif")).unwrap();
        dir.write("other.nif", b"x");
        assert!(same_file(&original, &dir.path().join("a.nif")), "two names for one file (a case-insensitive filesystem) must not be deleted as stale");
        assert!(!same_file(&original, &dir.path().join("other.nif")));
        assert!(!same_file(&original, &dir.path().join("missing")));
    }

    #[test]
    fn a_failure_part_way_restores_everything_the_run_touched() {
        for virtual_mode in modes() {
            let mut f = fixture();
            f.state.virtual_mode = virtual_mode;
            f.add_loose("A", &[("a1.txt", "a1"), ("a2.txt", "a2")]);
            f.deploy().unwrap();
            let files_before = f.files();
            let deployed_before = f.state.deployed_files.clone();
            f.add_loose("B", &[("b1.txt", "b1"), ("b2.txt", "b2"), ("b3.txt", "b3")]);
            f.enable("A", false);
            FAIL_AFTER_INSTALLS.with(|cell| cell.set(Some(1)));
            let error = f.deploy().unwrap_err().to_string();
            assert!(error.contains("injected failure"), "{error}");
            assert_eq!(f.files(), files_before, "A's files are back and B's partial install is gone (virtual: {virtual_mode})");
            assert_eq!(f.read("a1.txt"), "a1");
            assert_eq!(f.state.deployed_files.len(), deployed_before.len(), "the recorded state still matches the game folder");
            assert_eq!(f.state.deployed_files[0].path, deployed_before[0].path);
            f.deploy().unwrap();
            assert_eq!(f.files(), vec!["b1.txt", "b2.txt", "b3.txt"], "a retry after the failure succeeds");
        }
    }

    #[test]
    fn a_state_file_that_cannot_be_written_is_an_error_not_silently_ignored() {
        let mut f = fixture();
        let blocker = f.dir.write("blocker", b"a file, not a folder");
        f.state_file = blocker.join("state.json");
        f.add_loose("A", &[("a.txt", "a")]);
        assert!(f.deploy().is_err());
    }

    // ---- undeploying

    #[test]
    fn undeploy_removes_managed_files_backs_up_copies_and_clears_the_archive_lists() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.state.prefix = Some(f.dir.path().join("prefix"));
        f.dir.write("game/Data/Fallout76.esm", b"vanilla");
        f.add_loose("A", &[("Meshes/a.nif", "a")]);
        f.add_ba2("arch", ArchiveList::Index, b"ba2");
        f.deploy().unwrap();
        let report = undeploy(&mut f.state, &f.state_file).unwrap();
        assert_eq!(f.files(), vec!["Fallout76.esm"], "only the game's own file remains");
        assert!(f.state.deployed_files.is_empty() && !f.state.deployment_pending);
        assert_eq!(files_under(&report.backup_dir), vec!["Meshes/a.nif", "f76i1.ba2"], "regular files are backed up");
        assert_eq!(fs::read_to_string(report.backup_dir.join("Meshes/a.nif")).unwrap(), "a");
        assert!(report.summary().contains("were backed up under"));
        let custom = fs::read_to_string(custom_ini_path(f.state.prefix.as_ref().unwrap())).unwrap();
        assert!(!custom.contains("f76i1.ba2"), "the manager's aliases are removed from the INI: {custom}");
        let saved: State = serde_json::from_slice(&fs::read(&f.state_file).unwrap()).unwrap();
        assert!(saved.deployed_files.is_empty());
    }

    #[test]
    fn undeploying_symlinked_files_removes_the_links_but_backs_nothing_up() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a")]);
        f.deploy().unwrap();
        let report = undeploy(&mut f.state, &f.state_file).unwrap();
        assert!(f.files().is_empty());
        assert!(files_under(&report.backup_dir).is_empty());
        assert!(f.dir.path().join("lib/A/a.txt").is_file(), "the library source is untouched");
    }

    #[test]
    fn undeploy_tolerates_files_that_were_already_removed() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a"), ("b.txt", "b")]);
        f.deploy().unwrap();
        fs::remove_file(f.data().join("a.txt")).unwrap();
        undeploy(&mut f.state, &f.state_file).unwrap();
        assert!(f.files().is_empty() && f.state.deployed_files.is_empty());
    }

    // ---- backups

    fn backup_names(entries: &[BackupEntry]) -> Vec<String> { entries.iter().map(|e| e.label.clone()).collect() }

    #[test]
    fn list_backups_finds_ini_and_deployment_backups_newest_first_and_ignores_everything_else() {
        let dir = TempDir::new("list-backups");
        let state_file = dir.path().join("state/state.json");
        for name in ["ini-5-Fallout76Custom.ini.bak", "ini-9-Fallout76Prefs.ini.bak", "deploy-1/Meshes/a.nif", "undeploy-2/b.nif", "restore-3/c.nif", "other/x.txt", "notes.txt", "ini-7-Other.ini.bak", "ini-3-Fallout76Custom.ini"] {
            dir.write(&format!("state/Backups/{name}"), b"x");
        }
        let prefix = dir.path().join("prefix");
        let entries = list_backups(&state_file, Some(&prefix)).unwrap();
        assert_eq!(backup_names(&entries), ["undeploy-2  b.nif", "restore-3  c.nif", "INI  ini-9-Fallout76Prefs.ini.bak", "INI  ini-5-Fallout76Custom.ini.bak", "deploy-1  Meshes/a.nif"]);
        assert_eq!(entries.len(), 5);
        let custom = entries.iter().find(|e| e.label.contains("Custom")).unwrap();
        assert_eq!(custom.target.as_deref(), Some(custom_ini_path(&prefix).as_path()));
        let prefs = entries.iter().find(|e| e.label.contains("Prefs")).unwrap();
        assert_eq!(prefs.target.as_deref(), Some(custom_ini_path(&prefix).with_file_name("Fallout76Prefs.ini").as_path()));
        let deployment = entries.iter().find(|e| e.label.contains("deploy-1")).unwrap();
        assert_eq!((deployment.kind, deployment.relative.as_deref()), (BackupKind::Deployment, Some(Path::new("Meshes/a.nif"))));
        assert!(entries.windows(2).all(|pair| pair[0].path > pair[1].path), "newest (largest path) first");
        assert!(list_backups(&state_file, None).unwrap().iter().filter(|e| e.kind == BackupKind::Ini).all(|e| e.target.is_none()), "without a prefix INI backups are listed but have no target");
        assert!(list_backups(&dir.path().join("elsewhere/state.json"), None).unwrap().is_empty(), "no Backups folder means no backups");
    }

    #[test]
    fn restoring_a_backup_over_a_replaced_game_file_still_puts_the_game_file_back_later() {
        let mut f = steam_fixture("100");
        f.dir.write("steamapps/common/Fallout76/Data/Meshes/vanilla.nif", b"vanilla");
        f.add_loose("Better", &[("Meshes/vanilla.nif", "better")]);
        crate::library::set_replace_game_files(&mut f.state, &f.state_file, 0, true).unwrap();
        f.deploy().unwrap();
        f.dir.write("lib/Better/Meshes/vanilla.nif", b"better, version two");
        f.deploy().unwrap();
        let entry = list_backups(&f.state_file, None).unwrap().into_iter().find(|e| e.kind == BackupKind::Deployment).expect("the redeploy backed up the first version");
        restore_backup(&mut f.state, &f.state_file, &entry).unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "better");
        assert_eq!(f.state.deployed_files[0].original_build.as_deref(), Some("100"), "the record of the game's file survives the restore");
        f.enable("Better", false);
        f.deploy().unwrap();
        assert_eq!(fs::read_to_string(game_file(&f)).unwrap(), "vanilla");
    }

    #[test]
    fn a_deployment_backup_can_be_restored_over_a_managed_file_and_the_replaced_file_is_kept() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("a.txt", "version one")]);
        f.deploy().unwrap();
        // the same size and the same timestamp, as on a filesystem with coarse timestamps (this failed on GitHub's runners)
        let source = f.dir.path().join("lib/A/a.txt");
        let stamp = fs::metadata(&source).unwrap().modified().unwrap();
        fs::write(&source, "version two").unwrap();
        fs::File::options().write(true).open(&source).unwrap().set_modified(stamp).unwrap();
        f.deploy().unwrap();
        assert_eq!(f.read("a.txt"), "version two");
        let backups = list_backups(&f.state_file, None).unwrap();
        let entry = backups.iter().find(|e| e.kind == BackupKind::Deployment).expect("the redeploy backed up version one");
        let restored = restore_backup(&mut f.state, &f.state_file, entry).unwrap();
        assert_eq!(f.read("a.txt"), "version one");
        assert!(restored.message.contains("previous contents saved at") && restored.ini_target.is_none(), "{}", restored.message);
        let owned = &f.state.deployed_files[0];
        assert_eq!(owned.sha256, hash_file(&f.data().join("a.txt")).unwrap());
        assert!(owned.symlink_target.is_none() && owned.source_path.is_none());
        let saved: State = serde_json::from_slice(&fs::read(&f.state_file).unwrap()).unwrap();
        assert_eq!(saved.deployed_files[0].sha256, owned.sha256, "the state file was updated");
        let kept = list_backups(&f.state_file, None).unwrap().into_iter().filter(|e| e.label.starts_with("restore-")).collect::<Vec<_>>();
        assert_eq!(kept.len(), 1, "the file that was replaced is saved under restore-<stamp>");
        assert_eq!(fs::read_to_string(&kept[0].path).unwrap(), "version two");
    }

    #[test]
    fn listed_backups_can_be_deleted_together_but_originals_never_and_usage_is_counted_by_kind() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("a.txt", "one"), ("b.txt", "bee")]);
        f.deploy().unwrap();
        fs::write(f.dir.path().join("lib/A/a.txt"), "one more").unwrap();
        fs::write(f.dir.path().join("lib/A/b.txt"), "bee more").unwrap();
        f.deploy().unwrap();
        let root = backups_root(&f.state_file).unwrap();
        let original = root.join("vanilla-100-1/Meshes/vanilla.nif");
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::write(&original, "vanilla").unwrap();
        let listed: Vec<PathBuf> = list_backups(&f.state_file, None).unwrap().into_iter().map(|entry| entry.path).collect();
        assert_eq!(listed.len(), 2, "the two snapshot files, not the original");
        let usage = backup_usage(&f.state_file);
        assert_eq!(usage.total, 3 + 3 + 7);
        assert_eq!(usage.parts, [("game and config originals", 7), ("deployment snapshots", 6)]);
        assert!(delete_backups(&f.state_file, std::slice::from_ref(&original)).unwrap_err().to_string().contains("not a backup listed"));
        assert!(original.is_file());
        let message = delete_backups(&f.state_file, &listed).unwrap();
        assert_eq!(message, "Deleted 2 backup(s), freeing 6 B");
        assert!(list_backups(&f.state_file, None).unwrap().is_empty() && fs::read_dir(&root).unwrap().count() == 1, "the emptied snapshot folder went too");
        // past 60 GB the health check warns (a sparse file takes no real space)
        let big = root.join("deploy-9/huge.ba2");
        fs::create_dir_all(big.parent().unwrap()).unwrap();
        fs::File::create(&big).unwrap().set_len(61_000_000_000).unwrap();
        let findings = crate::health::check(&f.state, &f.state_file, crate::health::Scan::Cheap);
        let backups = findings.iter().find(|finding| finding.title == "Backups").unwrap();
        assert!(backups.level == crate::health::Level::Warn && backups.detail.contains("over the 60 GB limit") && backups.detail.contains("deployment snapshots"), "{backups:?}");
    }

    #[test]
    fn restoring_onto_an_unmanaged_file_or_outside_the_backup_folder_is_refused() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("a.txt", "one")]);
        f.deploy().unwrap();
        fs::write(f.dir.path().join("lib/A/a.txt"), "two").unwrap();
        f.deploy().unwrap();
        let entry = list_backups(&f.state_file, None).unwrap().into_iter().find(|e| e.kind == BackupKind::Deployment).unwrap();
        f.state.deployed_files.clear(); // the manager no longer owns a.txt
        assert!(restore_backup(&mut f.state, &f.state_file, &entry).unwrap_err().to_string().contains("unmanaged game file"));
        assert_eq!(f.read("a.txt"), "two");
        let outside = f.dir.write("outside.txt", b"nope");
        let escaping = BackupEntry { path: outside, label: "x".into(), kind: BackupKind::Deployment, target: None, relative: Some(PathBuf::from("a.txt")) };
        assert!(restore_backup(&mut f.state, &f.state_file, &escaping).unwrap_err().to_string().contains("outside the backup directory"));
        let traversal = BackupEntry { relative: Some(PathBuf::from("../escape.txt")), ..entry };
        assert!(restore_backup(&mut f.state, &f.state_file, &traversal).is_err());
        assert!(!f.dir.path().join("game/escape.txt").exists());
    }

    #[test]
    fn a_deployment_backup_can_be_restored_where_nothing_exists_any_more() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("Meshes/a.nif", "keep me")]);
        f.deploy().unwrap();
        let report = undeploy(&mut f.state, &f.state_file).unwrap();
        assert!(f.files().is_empty());
        let entry = list_backups(&f.state_file, None).unwrap().into_iter().find(|e| e.path.starts_with(&report.backup_dir)).unwrap();
        let restored = restore_backup(&mut f.state, &f.state_file, &entry).unwrap();
        assert_eq!(f.read("Meshes/a.nif"), "keep me");
        assert!(!restored.message.contains("previous contents"));
        assert_eq!(f.state.deployed_files.len(), 1, "the restored file is tracked, so a later undeploy removes it again");
    }

    #[test]
    fn an_ini_backup_restores_to_the_prefix_and_saves_the_file_it_replaces() {
        let dir = TempDir::new("restore-ini");
        let prefix = dir.path().join("prefix");
        let ini = custom_ini_path(&prefix);
        fs::create_dir_all(ini.parent().unwrap()).unwrap();
        fs::write(&ini, "[Archive]\r\nk=original\r\n").unwrap();
        let state_file = dir.path().join("state/state.json");
        backup_ini(&ini, &state_file.parent().unwrap().join("Backups")).unwrap();
        fs::write(&ini, "[Archive]\r\nk=edited\r\n").unwrap();
        let mut state = State { prefix: Some(prefix.clone()), ..State::default() };
        let entry = list_backups(&state_file, Some(&prefix)).unwrap().into_iter().next().unwrap();
        let restored = restore_backup(&mut state, &state_file, &entry).unwrap();
        assert_eq!(fs::read_to_string(&ini).unwrap(), "[Archive]\r\nk=original\r\n");
        assert_eq!(restored.ini_target.as_deref(), Some(ini.as_path()));
        assert!(restored.message.contains("Previous contents saved as"), "{}", restored.message);
        let after = list_backups(&state_file, Some(&prefix)).unwrap();
        assert_eq!(after.len(), 2, "the edited file was backed up before being replaced");
        let edited = after.iter().find(|e| fs::read_to_string(&e.path).unwrap().contains("edited")).expect("the edited version is recoverable");
        restore_backup(&mut state, &state_file, edited).unwrap();
        assert!(fs::read_to_string(&ini).unwrap().contains("k=edited"), "restoring is reversible");
    }

    #[test]
    fn restoring_an_ini_backup_needs_a_prefix_and_the_matching_file() {
        let dir = TempDir::new("restore-ini-errors");
        let prefix = dir.path().join("prefix");
        let state_file = dir.path().join("state/state.json");
        dir.write("state/Backups/ini-5-Fallout76Custom.ini.bak", b"x");
        let mut state = State::default();
        let unresolved = list_backups(&state_file, None).unwrap().remove(0);
        assert!(restore_backup(&mut state, &state_file, &unresolved).unwrap_err().to_string().contains("prefix"));
        let wrong = BackupEntry { target: Some(custom_ini_path(&prefix).with_file_name("Fallout76Prefs.ini")), ..unresolved };
        assert!(restore_backup(&mut state, &state_file, &wrong).unwrap_err().to_string().contains("does not match"));
        assert!(!custom_ini_path(&prefix).exists());
    }

    // ---- conflicts

    #[test]
    fn loose_file_conflicts_ignore_case_list_every_owner_and_name_the_winner() {
        let mut f = fixture();
        f.add_loose("A", &[("Meshes/Rock.nif", "a"), ("only_a.txt", "a")]);
        f.add_loose("B", &[("meshes/rock.nif", "b")]);
        f.add_loose("C", &[("MESHES/ROCK.NIF", "c")]);
        f.add_loose("Off", &[("meshes/rock.nif", "off"), ("off_only.txt", "x")]);
        f.enable("Off", false);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(conflicts.len(), 2, "one for the deployed path and one for the asset: {conflicts:?}");
        assert_eq!(conflicts[0].path, "Contained assets: Meshes/Rock.nif");
        assert_eq!(conflicts[1].path, "Data files: Meshes/Rock.nif");
        assert_eq!(conflicts[1].mods, vec!["A", "B", "C"]);
        assert_eq!(conflicts[1].resolution, "Winner: C (later load order during deployment)");
        assert!(conflicts.iter().all(|c| !c.mods.contains(&"Off".to_string())), "disabled mods are ignored");
    }

    use crate::test_util::tiny_dds;

    fn status_of(conflicts: &[Conflict], path: &str) -> ConflictStatus { conflicts.iter().find(|c| c.path == path).unwrap_or_else(|| panic!("no {path} in {conflicts:?}")).status }

    #[test]
    fn identical_loose_copies_are_harmless_and_have_no_winner_to_pick() {
        let mut f = fixture();
        f.add_loose("A", &[("Meshes/same.nif", "same bytes")]);
        f.add_loose("B", &[("meshes/SAME.NIF", "same bytes")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(conflicts.len(), 2);
        for conflict in &conflicts {
            assert_eq!(conflict.status, ConflictStatus::Identical, "{conflict:?}");
            assert_eq!(conflict.winner, None);
            assert_eq!(conflict.resolution, "Identical copies; load order does not matter");
        }
        assert_eq!(conflict_counts(&conflicts), (0, 2));
    }

    #[test]
    fn different_size_or_same_size_different_bytes_is_a_real_conflict() {
        let mut f = fixture();
        f.add_loose("A", &[("big.nif", "longer text"), ("swap.nif", "aaaa"), ("same.nif", "same")]);
        f.add_loose("B", &[("big.nif", "short"), ("swap.nif", "bbbb"), ("same.nif", "same")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&conflicts, "Data files: big.nif"), ConflictStatus::Differs, "sizes differ");
        assert_eq!(status_of(&conflicts, "Data files: swap.nif"), ConflictStatus::Differs, "same size, different hash");
        assert_eq!(status_of(&conflicts, "Data files: same.nif"), ConflictStatus::Identical);
        let swap = conflicts.iter().find(|c| c.path == "Data files: swap.nif").unwrap();
        assert_eq!(swap.winner.as_deref(), Some("B"));
        assert_eq!(swap.others_than("A").unwrap(), vec!["B"]);
        assert_eq!(swap.others_than("Nobody"), None);
        assert_eq!(conflict_counts(&conflicts), (4, 2), "two scopes per path");
    }

    #[test]
    fn all_copies_must_match_for_a_group_to_be_identical() {
        let mut f = fixture();
        f.add_loose("A", &[("x.nif", "1111")]);
        f.add_loose("B", &[("x.nif", "1111")]);
        f.add_loose("C", &[("x.nif", "2222")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&conflicts, "Data files: x.nif"), ConflictStatus::Differs);
        assert_eq!(conflicts.iter().find(|c| c.path == "Data files: x.nif").unwrap().winner.as_deref(), Some("C"));
    }

    #[test]
    fn assets_inside_archives_are_compared_by_content() {
        let mut f = fixture();
        fs::create_dir_all(f.dir.path().join("lib")).unwrap();
        // "one" and "two" are the same size, so only the hash can tell them apart; "twin" matches "one" exactly.
        for (name, body) in [("one", "one"), ("two", "two"), ("twin", "one")] {
            f.dir.write(&format!("pack-{name}/Interface/shared.txt"), body.as_bytes());
            ba2::pack(&f.dir.path().join(format!("pack-{name}")), Some(&f.dir.path().join(format!("lib/{name}.ba2"))), None).unwrap();
        }
        let add = |f: &mut Fixture, name: &str, order: usize| f.state.mods.push(ModEntry { name: format!("{name}.ba2"), source: f.dir.path().join(format!("lib/{name}.ba2")), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        add(&mut f, "one", 1);
        add(&mut f, "twin", 2);
        let same = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&same, "Contained assets: interface/shared.txt"), ConflictStatus::Identical);
        assert_eq!(same[0].winner, None);
        add(&mut f, "two", 3);
        let differ = analyze_conflicts(&f.state.mods).unwrap();
        let asset = differ.iter().find(|c| c.path == "Contained assets: interface/shared.txt").unwrap();
        assert_eq!(asset.status, ConflictStatus::Differs);
        assert_eq!(asset.winner, None, "the game decides between archives, so there is no load-order winner to pick");
        assert_eq!(asset.resolution, "Game precedence depends on BA2 loading rules and archive names");
    }

    #[test]
    fn a_loose_file_is_compared_with_the_same_asset_inside_an_archive() {
        let mut f = fixture();
        fs::create_dir_all(f.dir.path().join("lib")).unwrap();
        f.dir.write("pack/Interface/shared.txt", b"shared");
        ba2::pack(&f.dir.path().join("pack"), Some(&f.dir.path().join("lib/pack.ba2")), None).unwrap();
        f.state.mods.push(ModEntry { name: "pack.ba2".into(), source: f.dir.path().join("lib/pack.ba2"), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        f.add_loose("Loose", &[("Interface/shared.txt", "shared")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&conflicts, "Contained assets: interface/shared.txt"), ConflictStatus::Identical);
        f.dir.write("lib/Loose/Interface/shared.txt", b"edited!");
        assert_eq!(status_of(&analyze_conflicts(&f.state.mods).unwrap(), "Contained assets: interface/shared.txt"), ConflictStatus::Differs);
    }

    #[test]
    fn a_texture_in_an_archive_against_a_loose_dds_is_unknown_not_a_guess() {
        let mut f = fixture();
        fs::create_dir_all(f.dir.path().join("lib")).unwrap();
        f.dir.write("pack/Textures/a.dds", &tiny_dds(0x11));
        ba2::pack(&f.dir.path().join("pack"), None, Some(&f.dir.path().join("lib/tex.ba2"))).unwrap();
        f.state.mods.push(ModEntry { name: "tex.ba2".into(), source: f.dir.path().join("lib/tex.ba2"), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        f.dir.write("lib/Loose/Textures/a.dds", &tiny_dds(0x11));
        f.state.mods.push(ModEntry { name: "Loose".into(), source: f.dir.path().join("lib/Loose"), enabled: true, load_order: 2, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&conflicts, "Contained assets: textures/a.dds"), ConflictStatus::Unknown);
        assert!(!ConflictStatus::Unknown.is_harmless(), "unknown must stay visible");
    }

    #[test]
    fn two_texture_archives_with_the_same_texture_are_identical_and_different_ones_differ() {
        let mut f = fixture();
        fs::create_dir_all(f.dir.path().join("lib")).unwrap();
        for (name, fill) in [("t1", 0x11), ("t2", 0x11), ("t3", 0x22)] {
            f.dir.write(&format!("pack-{name}/Textures/a.dds"), &tiny_dds(fill));
            ba2::pack(&f.dir.path().join(format!("pack-{name}")), None, Some(&f.dir.path().join(format!("lib/{name}.ba2")))).unwrap();
        }
        for (i, name) in ["t1", "t2"].iter().enumerate() {
            f.state.mods.push(ModEntry { name: format!("{name}.ba2"), source: f.dir.path().join(format!("lib/{name}.ba2")), enabled: true, load_order: i + 1, group: None, deploy_name: None, archive_list: ArchiveList::Archive2 });
        }
        assert_eq!(status_of(&analyze_conflicts(&f.state.mods).unwrap(), "Contained assets: textures/a.dds"), ConflictStatus::Identical);
        f.state.mods.push(ModEntry { name: "t3.ba2".into(), source: f.dir.path().join("lib/t3.ba2"), enabled: true, load_order: 3, group: None, deploy_name: None, archive_list: ArchiveList::Archive2 });
        assert_eq!(status_of(&analyze_conflicts(&f.state.mods).unwrap(), "Contained assets: textures/a.dds"), ConflictStatus::Differs);
    }

    #[test]
    fn archive_conflicts_look_inside_the_ba2_files_and_explain_precedence() {
        let mut f = fixture();
        fs::create_dir_all(f.dir.path().join("lib")).unwrap();
        for (name, extra) in [("one", "only_one.txt"), ("two", "only_two.txt")] {
            f.dir.write(&format!("pack-{name}/Interface/shared.txt"), name.as_bytes());
            f.dir.write(&format!("pack-{name}/{extra}"), b"x");
            ba2::pack(&f.dir.path().join(format!("pack-{name}")), Some(&f.dir.path().join(format!("lib/{name}.ba2"))), None).unwrap();
        }
        for (name, order) in [("one", 1), ("two", 2)] {
            f.state.mods.push(ModEntry { name: format!("{name}.ba2"), source: f.dir.path().join(format!("lib/{name}.ba2")), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].path, "Contained assets: interface/shared.txt");
        assert_eq!(conflicts[0].resolution, "Game precedence depends on BA2 loading rules and archive names");
        f.add_loose("Loose", &[("Interface/shared.txt", "loose")]);
        let mixed = analyze_conflicts(&f.state.mods).unwrap();
        let asset = mixed.iter().find(|c| c.path.starts_with("Contained assets")).unwrap();
        assert_eq!(asset.mods.len(), 3);
        assert_eq!(asset.resolution, "Loose-file versus BA2 precedence depends on game loading rules");
    }

    #[test]
    fn conflict_analysis_rejects_symlinks_and_non_ba2_file_mods() {
        let mut f = fixture();
        let source = f.dir.write("lib/notes.txt", b"x");
        f.state.mods.push(ModEntry { name: "notes".into(), source, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert!(analyze_conflicts(&f.state.mods).unwrap_err().to_string().contains("unsupported file mod"));
        assert!(analyze_conflicts(&[]).unwrap().is_empty());
    }

    // ---- library copying

    #[test]
    fn copy_tree_copies_files_and_empty_folders_but_not_symlinks() {
        let dir = TempDir::new("copy-tree");
        dir.write("src/Meshes/deep/a.nif", b"a");
        dir.write("src/top.txt", b"t");
        fs::create_dir_all(dir.path().join("src/empty")).unwrap();
        #[cfg(unix)] std::os::unix::fs::symlink("/etc/hostname", dir.path().join("src/link")).unwrap();
        copy_tree(&dir.path().join("src"), &dir.path().join("dest")).unwrap();
        assert_eq!(files_under(&dir.path().join("dest")), vec!["Meshes/deep/a.nif", "top.txt"]);
        assert!(dir.path().join("dest/empty").is_dir());
        assert_eq!(fs::read(dir.path().join("dest/Meshes/deep/a.nif")).unwrap(), b"a");
        let time = |path: &str| fs::metadata(dir.path().join(path)).unwrap().modified().unwrap();
        assert_eq!(time("dest/Meshes/deep/a.nif"), time("src/Meshes/deep/a.nif"), "the copy keeps the file's time");
    }

    #[cfg(unix)]
    #[test]
    fn virtual_deployment_tracks_and_checks_the_symlink_target() {
        let dir = TempDir::new("symlink-ownership");
        let data = dir.path().join("Data");
        fs::create_dir_all(&data).unwrap();
        let source = dir.write("Mods/mesh.nif", b"mod asset");
        let target = data.join("mesh.nif");
        let link_target = install_source(&source, &target, true).unwrap().unwrap();
        let record = DeployedFile { path: PathBuf::from("mesh.nif"), sha256: hash_file(&source).unwrap(), symlink_target: Some(link_target), source_path: None, source_size: None, source_mtime_ns: None, original: None, original_build: None };
        assert!(fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        assert!(verify_deployed(&data, &record).is_ok());
        let other = dir.write("Mods/other.nif", b"different");
        fs::remove_file(&target).unwrap();
        create_symlink(&other, &target).unwrap();
        assert!(verify_deployed(&data, &record).is_err(), "a symlink pointing somewhere else is not the one the manager made");
    }

    #[test]
    fn install_can_replace_a_managed_symlink_with_a_copy() {
        let dir = TempDir::new("mode-switch-primitive");
        let data = dir.path().join("Data");
        fs::create_dir_all(&data).unwrap();
        let source = dir.write("Mods/shared.ba2", b"archive bytes");
        let target = data.join("short.ba2");
        let old_link = install_source(&source, &target, true).unwrap().unwrap();
        let previous = DeployedFile { path: PathBuf::from("short.ba2"), sha256: hash_file(&source).unwrap(), symlink_target: Some(old_link), source_path: None, source_size: None, source_mtime_ns: None, original: None, original_build: None };
        verify_deployed(&data, &previous).unwrap();
        assert!(install_source(&source, &target, false).unwrap().is_none());
        let copied = DeployedFile { symlink_target: None, ..previous };
        assert!(!fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        verify_deployed(&data, &copied).unwrap();
    }

    #[test]
    fn switching_between_virtual_and_copy_mode_redeploys_cleanly_in_both_directions() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a")]);
        f.add_ba2("arch", ArchiveList::Index, b"ba2");
        for virtual_mode in [true, false, true] {
            f.state.virtual_mode = virtual_mode;
            f.deploy().unwrap();
            for owned in &f.state.deployed_files { assert_eq!(owned.symlink_target.is_some(), virtual_mode, "{:?}", owned.path); }
            for name in ["a.txt", "f76i1.ba2"] { assert_eq!(fs::symlink_metadata(f.data().join(name)).unwrap().file_type().is_symlink(), virtual_mode); }
            assert_eq!(f.files(), vec!["a.txt", "f76i1.ba2"]);
        }
    }

    // ---- preview

    #[test]
    fn preview_lists_what_a_deploy_would_add_remove_and_update_without_touching_anything() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a")]);
        f.add_loose("B", &[("b.txt", "b")]);
        let first = preview(&f.state).unwrap();
        assert_eq!((first.add.len(), first.remove.len(), first.update.len()), (2, 0, 0));
        assert!(f.files().is_empty(), "a preview never writes to the game folder");
        f.deploy().unwrap();
        assert!(preview(&f.state).unwrap().is_empty(), "right after a deploy there is nothing left to do");
        f.enable("B", false);
        f.add_loose("C", &[("c.txt", "c")]);
        let next = preview(&f.state).unwrap();
        assert_eq!(next.summary(), "1 to add, 1 to remove, 0 to update");
        assert_eq!((next.add, next.remove), (vec![PathBuf::from("c.txt")], vec![PathBuf::from("b.txt")]));
    }

    #[test]
    fn preview_notices_a_changed_library_file_a_mode_switch_and_a_spelling_change() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("Meshes/Rock.nif", "one")]);
        f.deploy().unwrap();
        assert!(preview(&f.state).unwrap().is_empty());
        std::thread::sleep(std::time::Duration::from_millis(15));
        fs::write(f.dir.path().join("lib/A/Meshes/Rock.nif"), "changed contents").unwrap();
        assert_eq!(preview(&f.state).unwrap().update, vec![PathBuf::from("Meshes/Rock.nif")], "the library file changed");
        f.deploy().unwrap();
        f.state.virtual_mode = true;
        assert_eq!(preview(&f.state).unwrap().update.len(), 1, "copy to symlink counts as an update");
        f.deploy().unwrap();
        fs::rename(f.dir.path().join("lib/A/Meshes/Rock.nif"), f.dir.path().join("lib/A/Meshes/rock.nif")).unwrap();
        assert_eq!(preview(&f.state).unwrap().update, vec![PathBuf::from("Meshes/rock.nif")], "a case-only rename is an update, not an add and a remove");
    }

    #[test]
    fn preview_fails_the_way_a_deploy_would_for_an_unplannable_mod() {
        let mut f = fixture();
        f.add_loose("A", &[("a.txt", "a")]);
        fs::remove_dir_all(f.dir.path().join("lib/A")).unwrap();
        assert!(preview(&f.state).is_err());
        f.enable("A", false);
        assert!(preview(&f.state).unwrap().is_empty(), "a disabled mod is not planned, so its missing files do not matter");
    }
}
