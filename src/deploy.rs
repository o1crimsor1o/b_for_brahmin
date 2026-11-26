//! Deploying enabled mods into the game's Data folder, undeploying them, listing and restoring backups, and finding conflicts.
//! Everything here works on a [`State`] and a state-file path and knows nothing about either interface, so the TUI and the GUI deploy
//! identically and the whole flow can be tested against a temporary directory.

use crate::{
    archive::validate_archive_path, atomic_write, backup_ini, ba2, clear_managed_archive_list, custom_ini_path, deployment_source_info, fold_path, hash_file, sync_managed_archive_list,
    validate_relative, ArchiveList, DeployedFile, ModEntry, State,
};
use anyhow::{Context, Result};
use std::{collections::{BTreeMap, HashMap, HashSet}, fs, io, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

fn nanos() -> Result<u128> { Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()) }

impl State {
    /// The game's `Data` folder: the configured game directory plus `Data`, unless it already points at `Data`.
    pub fn data_dir(&self) -> Result<PathBuf> {
        let game = self.game_dir.as_ref().context("the game directory is not set; choose the Fallout 76 install folder first")?;
        Ok(if game.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Data")) { game.clone() } else { game.join("Data") })
    }
    /// Write the state file atomically (creating its folder if needed).
    pub fn save_to(&self, path: &Path) -> Result<()> { atomic_write(path, &serde_json::to_vec_pretty(self)?) }
}

fn backups_root(state_file: &Path) -> Result<PathBuf> { Ok(state_file.parent().context("the state file has no folder")?.join("Backups")) }

// ---------------------------------------------------------------------------------------------------------------------------
// Safety checks on the game folder
// ---------------------------------------------------------------------------------------------------------------------------

/// Reject a target whose parent folders include a symlink or a file, so a deployment can never be redirected out of `Data`.
pub fn ensure_safe_parent(root: &Path, relative: &Path) -> Result<()> {
    validate_relative(relative)?;
    let root_meta = fs::symlink_metadata(root).context("game Data directory is missing")?;
    anyhow::ensure!(!root_meta.file_type().is_symlink() && root_meta.is_dir(), "game Data directory must be a real directory");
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
    ensure_safe_parent(root, &owned.path)?;
    let target = root.join(&owned.path);
    let metadata = fs::symlink_metadata(&target)?;
    if metadata.file_type().is_symlink() {
        let expected = owned.symlink_target.as_ref().context("unexpected symlink replaced a manager-owned regular file")?;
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
fn create_symlink(_source: &Path, _target: &Path) -> Result<()> { anyhow::bail!("virtual deployment requires a Unix filesystem") }

/// Put `source` at `target` through a temporary name and a rename, as a symlink (virtual mode) or a copy. Returns the symlink target.
fn install_source(source: &Path, target: &Path, virtual_mode: bool) -> Result<Option<PathBuf>> {
    let parent = target.parent().context("deployment target has no parent")?;
    let temporary = parent.join(format!(".f76manager-install-{}", nanos()?));
    let symlink_target = if virtual_mode {
        let canonical = source.canonicalize().context("mod source is missing")?;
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

/// One file that should exist in `Data` after a deploy: where it goes, where it comes from, and which mod supplies it.
struct Wanted { relative: PathBuf, source: PathBuf, owner: String }

/// Decide what `Data` should contain: enabled mods in load order, later mods winning, BA2 files under their `f76i<N>`/`f76a<N>` aliases.
/// Returns the files keyed by case-folded path (sorted, so installs are deterministic) and a note for each overwritten file.
fn plan(mods: &[ModEntry]) -> Result<(BTreeMap<String, Wanted>, Vec<String>)> {
    let mut wanted: BTreeMap<String, Wanted> = BTreeMap::new();
    let mut conflicts = Vec::new();
    let (mut index_count, mut archive2_count) = (0usize, 0usize);
    let mut enabled = mods.iter().filter(|entry| entry.enabled).collect::<Vec<_>>();
    enabled.sort_by_key(|entry| entry.load_order);
    for entry in enabled {
        let mut add = |relative: PathBuf, source: PathBuf| {
            let key = fold_path(&relative);
            if let Some(previous) = wanted.get(&key) { conflicts.push(format!("{}: {} -> {}", relative.display(), previous.owner, entry.name)); }
            wanted.insert(key, Wanted { relative, source, owner: entry.name.clone() });
        };
        if entry.source.is_file() {
            anyhow::ensure!(entry.source.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2")), "only BA2 files can be deployed as archive mods: {}", entry.source.display());
            let relative = match entry.archive_list {
                ArchiveList::Index => { index_count += 1; PathBuf::from(format!("f76i{index_count}.ba2")) }
                ArchiveList::Archive2 => { archive2_count += 1; PathBuf::from(format!("f76a{archive2_count}.ba2")) }
            };
            validate_relative(&relative)?;
            add(relative, entry.source.clone());
            continue;
        }
        let root = if entry.source.join("Data").is_dir() { entry.source.join("Data") } else { entry.source.clone() };
        for file in walkdir::WalkDir::new(&root).follow_links(false) {
            let file = file?;
            anyhow::ensure!(!file.file_type().is_symlink(), "mod '{}' contains a symlink; refusing to deploy it", entry.name);
            if !file.file_type().is_file() { continue; }
            let relative = file.path().strip_prefix(&root)?.to_path_buf();
            validate_relative(&relative)?;
            add(relative, file.path().to_path_buf());
        }
    }
    Ok((wanted, conflicts))
}

// ---------------------------------------------------------------------------------------------------------------------------
// Deploy / undeploy
// ---------------------------------------------------------------------------------------------------------------------------

#[derive(Debug)]
pub struct DeployReport { pub files: usize, pub data: PathBuf, pub conflicts: Vec<String> }
impl DeployReport {
    pub fn summary(&self) -> String {
        if self.conflicts.is_empty() { return format!("Deployed {} files into {}", self.files, self.data.display()); }
        format!("Deployed {} files; {} conflicts resolved by load order (later mod wins): {}", self.files, self.conflicts.len(), self.conflicts.iter().take(3).cloned().collect::<Vec<_>>().join("; "))
    }
}

/// Make the game's `Data` folder match the enabled mods. Nothing the manager did not put there is ever overwritten or removed, a file
/// that changed since the last deploy stops the run, replaced files are backed up, and a failure part-way restores what was touched.
pub fn deploy(state: &mut State, state_file: &Path) -> Result<DeployReport> {
    let result = deploy_unlogged(state, state_file);
    crate::activity::logged(state_file, "Deploy", result, |value| value.summary())
}
fn deploy_unlogged(state: &mut State, state_file: &Path) -> Result<DeployReport> {
    let data = state.data_dir()?;
    anyhow::ensure!(data.is_dir(), "game Data directory does not exist: {}", data.display());
    let (wanted, conflicts) = plan(&state.mods)?;
    let previous: HashMap<String, DeployedFile> = state.deployed_files.iter().map(|file| (fold_path(&file.path), file.clone())).collect();
    // Never overwrite files this manager did not deploy, or files that changed since the last deployment.
    for (key, item) in &wanted {
        ensure_safe_parent(&data, &item.relative)?;
        let target = data.join(&item.relative);
        match fs::symlink_metadata(&target) {
            Ok(_) => {
                let owned = previous.get(key).with_context(|| format!("{} already exists in the game and is not managed by F76 Manager", target.display()))?;
                verify_deployed(&data, owned).with_context(|| format!("managed file was modified outside the manager: {}; refusing to replace it", target.display()))?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    for owned in previous.values() {
        validate_relative(&owned.path)?;
        ensure_safe_parent(&data, &owned.path)?;
        let target = data.join(&owned.path);
        match fs::symlink_metadata(&target) {
            Ok(_) => verify_deployed(&data, owned).with_context(|| format!("managed file was modified outside the manager: {}; refusing to replace or remove it", target.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let backup_dir = backups_root(state_file)?.join(format!("deploy-{}", nanos()?));
    let mut next = Vec::new();
    let mut touched: Vec<PathBuf> = Vec::new();
    let operation = (|| -> Result<()> {
        for owned in &state.deployed_files {
            let target = data.join(&owned.path);
            if fs::symlink_metadata(&target).is_ok() && owned.symlink_target.is_none() {
                let backup = backup_dir.join(&owned.path);
                if let Some(parent) = backup.parent() { fs::create_dir_all(parent)?; }
                fs::copy(&target, &backup)?;
            }
        }
        for item in wanted.values() {
            #[cfg(test)] check_fault()?;
            let target = data.join(&item.relative);
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            if !touched.contains(&item.relative) { touched.push(item.relative.clone()); }
            let (sha256, source_path, source_size, source_mtime_ns) = deployment_source_info(&item.source, &state.deployed_files)?;
            let symlink_target = install_source(&item.source, &target, state.virtual_mode)?;
            next.push(DeployedFile { path: item.relative.clone(), sha256, symlink_target, source_path: Some(source_path), source_size: Some(source_size), source_mtime_ns });
        }
        for owned in &state.deployed_files {
            // Remove what is no longer wanted. A path that differs only in letter case from its replacement is stale too, unless the
            // filesystem ignores case and both names are one file (then removing it would delete the file just installed).
            let replacement = wanted.get(&fold_path(&owned.path)).map(|item| &item.relative);
            let stale = match replacement { None => true, Some(path) => path != &owned.path && !same_file(&data.join(path), &data.join(&owned.path)) };
            if stale {
                let target = data.join(&owned.path);
                if fs::symlink_metadata(&target).is_ok() {
                    if !touched.contains(&owned.path) { touched.push(owned.path.clone()); }
                    fs::remove_file(target)?;
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = operation {
        for relative in &touched {
            let target = data.join(relative);
            let backup = backup_dir.join(relative);
            let prior = state.deployed_files.iter().find(|owned| owned.path == *relative);
            if let Some(source) = prior.and_then(|owned| owned.symlink_target.as_deref()) { let _ = fs::remove_file(&target); let _ = create_symlink(source, &target); }
            else if backup.is_file() { let _ = fs::remove_file(&target); let _ = fs::copy(&backup, &target); }
            else { let _ = fs::remove_file(&target); }
        }
        return Err(error);
    }
    state.deployed_files = next;
    if let Err(error) = sync_managed_archive_list(state, state_file) { state.deployment_pending = true; state.save_to(state_file)?; return Err(error); }
    state.deployment_pending = false;
    state.save_to(state_file)?;
    Ok(DeployReport { files: state.deployed_files.len(), data, conflicts })
}

#[derive(Debug)]
pub struct UndeployReport { pub backup_dir: PathBuf }
impl UndeployReport {
    pub fn summary(&self) -> String { format!("Undeployed manager-owned files. Regular files were backed up under {}; symlinked files were skipped", self.backup_dir.display()) }
}

/// Remove every file the manager deployed (backing up regular files first) and clear its archive-list entries.
pub fn undeploy(state: &mut State, state_file: &Path) -> Result<UndeployReport> {
    let result = undeploy_unlogged(state, state_file);
    crate::activity::logged(state_file, "Undeploy", result, |value| value.summary())
}
fn undeploy_unlogged(state: &mut State, state_file: &Path) -> Result<UndeployReport> {
    let data = state.data_dir()?;
    // Validate the complete set before removing anything.
    for owned in &state.deployed_files {
        validate_relative(&owned.path)?;
        ensure_safe_parent(&data, &owned.path)?;
        let target = data.join(&owned.path);
        match fs::symlink_metadata(&target) {
            Ok(_) => verify_deployed(&data, owned).with_context(|| format!("managed file was modified outside the manager: {}; refusing to remove it", target.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    let backup_dir = backups_root(state_file)?.join(format!("undeploy-{}", nanos()?));
    for owned in &state.deployed_files {
        let target = data.join(&owned.path);
        if fs::symlink_metadata(&target).is_err() { continue; }
        let backup = backup_dir.join(&owned.path);
        if let Some(parent) = backup.parent() { fs::create_dir_all(parent)?; }
        if owned.symlink_target.is_none() { fs::copy(&target, &backup)?; }
        fs::remove_file(target)?;
    }
    state.deployed_files.clear();
    state.deployment_pending = false;
    if let Err(error) = clear_managed_archive_list(state, state_file) { state.save_to(state_file)?; return Err(error); }
    state.save_to(state_file)?;
    Ok(UndeployReport { backup_dir })
}

// ---------------------------------------------------------------------------------------------------------------------------
// Preview (a dry run of deploy)
// ---------------------------------------------------------------------------------------------------------------------------

/// What a deploy would do right now, without touching the game folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Preview { pub add: Vec<PathBuf>, pub remove: Vec<PathBuf>, pub update: Vec<PathBuf> }
impl Preview {
    pub fn is_empty(&self) -> bool { self.add.is_empty() && self.remove.is_empty() && self.update.is_empty() }
    pub fn summary(&self) -> String { format!("{} to add, {} to remove, {} to update", self.add.len(), self.remove.len(), self.update.len()) }
}

/// True when the library file no longer matches what was recorded at the last deploy (size or modification time), or was never recorded.
fn source_changed(source: &Path, owned: &DeployedFile) -> bool {
    let Ok(metadata) = fs::metadata(source) else { return true };
    let modified = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|duration| duration.as_nanos());
    owned.source_size != Some(metadata.len()) || owned.source_mtime_ns != modified
}

/// Compare what the enabled mods want in `Data` with what the manager deployed last time. A file counts as "to update" when its library
/// source changed, its spelling changed, or it was deployed in the other mode (symlink versus copy). Fails the way a deploy would when a
/// mod cannot be planned (a missing source, a symlink inside a mod).
pub fn preview(state: &State) -> Result<Preview> {
    let (wanted, _) = plan(&state.mods)?;
    let previous: HashMap<String, &DeployedFile> = state.deployed_files.iter().map(|file| (fold_path(&file.path), file)).collect();
    let mut result = Preview::default();
    for (key, item) in &wanted {
        match previous.get(key) {
            None => result.add.push(item.relative.clone()),
            Some(owned) => {
                if owned.symlink_target.is_some() != state.virtual_mode || owned.path != item.relative || source_changed(&item.source, owned) { result.update.push(item.relative.clone()); }
            }
        }
    }
    for owned in &state.deployed_files { if !wanted.contains_key(&fold_path(&owned.path)) { result.remove.push(owned.path.clone()); } }
    result.add.sort(); result.remove.sort(); result.update.sort();
    Ok(result)
}

// ---------------------------------------------------------------------------------------------------------------------------
// Backups
// ---------------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupKind { Ini, Deployment }

#[derive(Clone, Debug)]
pub struct BackupEntry {
    pub path: PathBuf,
    pub label: String,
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

#[derive(Debug)]
pub struct Restored {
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
            let temporary = target.with_extension("f76manager.restore.tmp");
            fs::copy(&backup, &temporary)?;
            if let Err(error) = fs::rename(&temporary, target) { let _ = fs::remove_file(&temporary); return Err(error.into()); }
            let message = match &rollback { Some(rollback) => format!("Restored {}. Previous contents saved as {}", backup.display(), rollback.display()), None => format!("Restored {}", backup.display()) };
            Ok(Restored { message, ini_target: Some(target.clone()) })
        }
        BackupKind::Deployment => {
            let relative = selected.relative.as_ref().context("deployment backup has no relative path")?;
            validate_relative(relative)?;
            let data = state.data_dir()?;
            ensure_safe_parent(&data, relative)?;
            let target = data.join(relative);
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
            let temporary = parent.join(format!(".f76manager-restore-{}", nanos()?));
            fs::copy(&backup, &temporary)?;
            if let Err(error) = fs::rename(&temporary, &target) { let _ = fs::remove_file(&temporary); return Err(error.into()); }
            let previous = state.deployed_files.clone();
            let restored = DeployedFile { path: relative.clone(), sha256: digest, symlink_target: None, source_path: None, source_size: None, source_mtime_ns: None };
            match state.deployed_files.iter_mut().find(|file| fold_path(&file.path) == fold_path(relative)) { Some(managed) => *managed = restored, None => state.deployed_files.push(restored) }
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
    pub fn label(self) -> &'static str { match self { Self::Differs => "Differs", Self::Identical => "Identical", Self::Unknown => "Unknown" } }
    /// Identical copies are the only ones that never need attention.
    pub fn is_harmless(self) -> bool { self == Self::Identical }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub path: String,
    /// Every mod that provides the path, in load order.
    pub mods: Vec<String>,
    pub resolution: String,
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
            let resolution = if status.is_harmless() { "Identical copies; load order does not matter".to_string() }
                else if by_load_order { format!("Winner: {last} (later load order during deployment)") }
                else if all_ba2 { "Game precedence depends on BA2 loading rules and archive names".to_string() }
                else { "Loose-file versus BA2 precedence depends on game loading rules".to_string() };
            let winner = (by_load_order && !status.is_harmless()).then(|| last.clone());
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
            fs::copy(entry.path(), destination)?;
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
        assert!(error.contains("not managed by F76 Manager"), "{error}");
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
    fn a_deployment_backup_can_be_restored_over_a_managed_file_and_the_replaced_file_is_kept() {
        let mut f = fixture();
        f.state.virtual_mode = false;
        f.add_loose("A", &[("a.txt", "version one")]);
        f.deploy().unwrap();
        fs::write(f.dir.path().join("lib/A/a.txt"), "version two").unwrap();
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

    fn tiny_dds(fill: u8) -> Vec<u8> {
        let mut header = [0u32; 31];
        header[0] = 124; header[1] = 0x1 | 0x2 | 0x4 | 0x1000 | 0x80000; header[2] = 4; header[3] = 4; header[4] = 8; header[6] = 1;
        header[18] = 32; header[19] = 0x4; header[20] = u32::from_le_bytes(*b"DXT1"); header[26] = 0x1000;
        let mut out = b"DDS ".to_vec();
        out.extend(header.iter().flat_map(|word| word.to_le_bytes()));
        out.extend([fill; 8]);
        out
    }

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
        f.add_loose("A", &[("big.txt", "longer text"), ("swap.txt", "aaaa"), ("same.txt", "same")]);
        f.add_loose("B", &[("big.txt", "short"), ("swap.txt", "bbbb"), ("same.txt", "same")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&conflicts, "Data files: big.txt"), ConflictStatus::Differs, "sizes differ");
        assert_eq!(status_of(&conflicts, "Data files: swap.txt"), ConflictStatus::Differs, "same size, different hash");
        assert_eq!(status_of(&conflicts, "Data files: same.txt"), ConflictStatus::Identical);
        let swap = conflicts.iter().find(|c| c.path == "Data files: swap.txt").unwrap();
        assert_eq!(swap.winner.as_deref(), Some("B"));
        assert_eq!(swap.others_than("A").unwrap(), vec!["B"]);
        assert_eq!(swap.others_than("Nobody"), None);
        assert_eq!(conflict_counts(&conflicts), (4, 2), "two scopes per path");
    }

    #[test]
    fn all_copies_must_match_for_a_group_to_be_identical() {
        let mut f = fixture();
        f.add_loose("A", &[("x.txt", "1111")]);
        f.add_loose("B", &[("x.txt", "1111")]);
        f.add_loose("C", &[("x.txt", "2222")]);
        let conflicts = analyze_conflicts(&f.state.mods).unwrap();
        assert_eq!(status_of(&conflicts, "Data files: x.txt"), ConflictStatus::Differs);
        assert_eq!(conflicts.iter().find(|c| c.path == "Data files: x.txt").unwrap().winner.as_deref(), Some("C"));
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
        let record = DeployedFile { path: PathBuf::from("mesh.nif"), sha256: hash_file(&source).unwrap(), symlink_target: Some(link_target), source_path: None, source_size: None, source_mtime_ns: None };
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
        let previous = DeployedFile { path: PathBuf::from("short.ba2"), sha256: hash_file(&source).unwrap(), symlink_target: Some(old_link), source_path: None, source_size: None, source_mtime_ns: None };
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
