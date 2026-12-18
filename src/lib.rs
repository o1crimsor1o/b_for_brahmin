//! Shared manager model and file operations used by the TUI and desktop frontends.
//!
//! Both frontends open the same state file and hold an exclusive lock while editing it.
//! [startup] prepares the saved state, [library] owns imported files, and [deploy]
//! applies the enabled mods to the active installation. [branches] parks deployment
//! records for each inactive installation while the library and profiles stay shared.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, io::{Read, Write}, path::{Component, Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};
pub mod about;
pub mod activity;
pub mod anim;
pub mod archive;
pub mod attached;
pub mod branches;
pub mod ba2;
pub mod ba2edit;
pub mod conflicts;
pub mod configs;
pub mod in_game;
mod safe_files;
pub mod deploy;
pub mod details;
pub mod downloads;
pub mod features;
pub mod groups;
pub mod health;
pub mod i18n;
pub mod ini_docs;
pub mod launch;
pub mod library;
pub mod merge;
pub mod mesh;
pub mod modlist;
pub mod modorder;
pub mod preview;
pub mod pipboy;
pub mod profiles;
pub mod publisher_export;
pub mod pack_dependencies;
pub mod search;
pub mod theme;
pub mod tweaks;
pub mod updates;
pub mod settings;
pub mod share;
pub mod shared_config;
pub mod startup;
pub mod stats;
pub use shared_config::{bootstrap_ini_mods, clear_managed_archive_list, custom_ini_path, discover_game, discover_prefix, index_file_list_line_chars, index_file_list_line_chars_for_prefix, normalize_game_dir, sync_managed_archive_list, IniBootstrap};

/// A library entry backed by a BA2 file or a directory of loose files.
#[derive(Clone, Serialize, Deserialize)]
pub struct ModEntry {
    /// Name used to refer to this entry from profiles and other state records.
    pub name: String,
    /// Path to the archive or loose-file directory in the library.
    pub source: PathBuf,
    /// Whether the mod is selected for the next deployment.
    pub enabled: bool,
    /// Placement in deployment order. Later entries take precedence.
    #[serde(default)]
    pub load_order: usize,
    /// Optional name of the group that contains this mod.
    #[serde(default)] pub group: Option<String>,
    /// Optional override for the deployed filename.
    #[serde(default)]
    pub deploy_name: Option<String>,
    /// INI archive list used when this entry is a BA2.
    #[serde(default)]
    pub archive_list: ArchiveList,
}

/// The two INI lists for loading BA2 archives.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ArchiveList {
    /// Load through sResourceIndexFileList.
    #[default]
    Index,
    /// Load through sResourceArchive2List.
    Archive2,
}

/// A named snapshot of the enabled mods, their order, and optional game settings.
#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    /// Name used to select the profile in the frontends and publisher.
    pub name: String,
    /// Names of the mods enabled by this profile.
    pub enabled: Vec<String>,
    /// Names of the groups enabled by this profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub groups: Vec<String>,
    /// Saved mod names in load order.
    #[serde(default)]
    pub order: Vec<String>,
    /// Tweak and Pip-Boy values saved with the profile. Absent in profiles made before settings were saved.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub settings: Option<profiles::ProfileSettings>,
    /// The install the profile is for: loading or launching it switches to that branch first. `None` uses whichever is active.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub branch: Option<launch::Branch>,
}

/// Ownership record for a file installed by the manager.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeployedFile {
    /// Path relative to Data, or prefixed with @game/ for an install-root file.
    pub path: PathBuf,
    /// Digest recorded when the manager installed the file.
    pub sha256: String,
    /// Expected target of a deployment made as a symlink.
    #[serde(default)]
    pub symlink_target: Option<PathBuf>,
    /// Canonical source path used to look up a cached digest.
    #[serde(default)]
    pub source_path: Option<PathBuf>,
    /// Source length in bytes when the digest was recorded.
    #[serde(default)]
    pub source_size: Option<u64>,
    /// Source modification time in nanoseconds since the Unix epoch, when available.
    #[serde(default)]
    pub source_mtime_ns: Option<u128>,
    /// A backup of the file that was in the game before the manager deployed this one (a config file it merged onto). It is put
    /// back when the manager's file is removed.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub original: Option<PathBuf>,
    /// For a game file a mod replaced: the Steam build id when it was backed up. The backup is not put back after a game update.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub original_build: Option<String>,
}

/// Built-in theme choices used by the legacy terminal theme setting.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ThemeId {
    /// The legacy default palette.
    #[default]
    Classic,
    /// The warm amber palette.
    Amber,
    /// The blue ocean palette.
    Ocean,
    /// The green forest palette.
    Forest,
    /// The pink rose palette.
    Rose,
    /// The monochrome palette.
    Mono,
}
impl ThemeId {
    /// Advance through the legacy theme choices, wrapping to Classic after Mono.
    pub fn next(self) -> Self { match self { Self::Classic => Self::Amber, Self::Amber => Self::Ocean, Self::Ocean => Self::Forest, Self::Forest => Self::Rose, Self::Rose => Self::Mono, Self::Mono => Self::Classic } }
    /// English display name of the legacy theme.
    pub fn name(self) -> &'static str { match self { Self::Classic => "Classic", Self::Amber => "Amber", Self::Ocean => "Ocean", Self::Forest => "Forest", Self::Rose => "Rose", Self::Mono => "Mono" } }
}

/// Persistent manager state shared by the terminal and desktop frontends.
#[derive(Serialize, Deserialize)]
pub struct State {
    /// Configured Fallout 76 installation for the active branch.
    pub game_dir: Option<PathBuf>,
    /// Configured Wine or Proton prefix for the active branch.
    pub prefix: Option<PathBuf>,
    /// The TUI-only theme setting from before shared themes existed. Kept so old state files load; see [`State::active_theme_id`].
    #[serde(default)] pub theme: ThemeId,
    /// Id of the selected theme (built-in or user). Empty in old state files, which then fall back to `theme`.
    #[serde(default)] pub theme_id: String,
    /// Whether deployment uses managed symlinks for files it can link.
    #[serde(default = "default_virtual_mode")]
    pub virtual_mode: bool,
    /// Whether startup has applied the virtual-mode default migration.
    #[serde(default)]
    pub virtual_mode_configured: bool,
    /// BA2 aliases managed by the last INI synchronization.
    #[serde(default)]
    pub managed_archive_aliases: Vec<String>,
    /// Source archive names tracked for archive-list reconciliation.
    #[serde(default)]
    pub managed_source_archive_names: Vec<String>,
    /// Whether initial import from the existing INI is complete.
    #[serde(default)]
    pub initial_ini_import_done: bool,
    /// Mods registered in the local library.
    #[serde(default)]
    pub mods: Vec<ModEntry>,
    /// Names of the groups configured in the manager.
    #[serde(default)] pub groups: Vec<String>,
    /// Saved configurations available from either frontend.
    #[serde(default)]
    pub profiles: Vec<Profile>,
    /// Ownership records for the active installation.
    #[serde(default)]
    pub deployed_files: Vec<DeployedFile>,
    /// Whether changes are queued for deployment.
    #[serde(default)]
    pub deployment_pending: bool,
    /// The Live or PTS install that is not active, with its own deployment record (see [`branches`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub parked_branches: Vec<branches::Parked>,
    /// The 7-Zip program chosen in Settings; `None` looks for `7zz`, `7z` or `7za` on `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub seven_zip: Option<PathBuf>,
    /// The interface language as a code such as `de-DE` (see [`i18n`]); `None` follows the system.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub language: Option<String>,
    /// Game INI keys set from mods' `Fallout76Custom.ini`/`Fallout76Prefs.ini` snippets, with their previous values (see [`merge`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub ini_merges: Vec<merge::IniMerge>,
    /// Mods allowed to replace files the game shipped (after a backup), by name. Every other mod is refused, as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub replace_game_files: Vec<String>,
    /// The Steam build id of each install (by game folder) at the last deploy or when first seen (see [`updates`]).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")] pub seen_builds: std::collections::BTreeMap<String, String>,
    /// The folder watched for downloaded mod archives. See [`downloads`].
    #[serde(default, skip_serializing_if = "Option::is_none")] pub downloads_dir: Option<PathBuf>,
    /// Downloads already imported or skipped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handled_downloads: Vec<String>,
    /// Override for the attached configuration folder, which defaults to MOD_CONFIGS inside the library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mod_configs_dir: Option<PathBuf>,
    /// Library folder selected in Settings. Older state files use the fallback in [library::mods_dir].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_dir: Option<PathBuf>,
    /// Shared files available to publisher pack drafts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pack_dependencies: Vec<pack_dependencies::Bundle>,
    /// Mod names marked as NSFW for optional inclusion in published packs.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub nsfw_mods: std::collections::BTreeSet<String>,
    /// Loose files attached to mods, keyed by mod name. See [attached].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub attached_files: std::collections::BTreeMap<String, Vec<attached::Attached>>,
    /// The launch setup (a profile name) chosen last; `None` launches the current setup (see [`launch::launch_setup`]).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub launch_setup: Option<String>,
}
fn default_virtual_mode() -> bool { true }
impl State {
    /// True when the mod may replace files the game shipped.
    pub fn may_replace_game_files(&self, mod_name: &str) -> bool { self.replace_game_files.iter().any(|name| name.eq_ignore_ascii_case(mod_name)) }
    /// True when a BA2 symlink or copy is currently deployed, which is when a change of enabled mods needs a re-deploy to take effect.
    pub fn has_deployed_ba2(&self) -> bool { self.deployed_files.iter().any(|file| file.path.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2"))) }
    /// The selected theme id; state files written before shared themes carry only the old `theme` value, which maps to a built-in id.
    /// The old default (Classic) can't be told apart from no choice, so it gets today's default.
    pub fn active_theme_id(&self) -> &str {
        if !self.theme_id.is_empty() { &self.theme_id } else if matches!(self.theme, ThemeId::Classic) { theme::DEFAULT_THEME_ID } else { theme::legacy_id(self.theme) }
    }
}
impl Default for State {
    fn default() -> Self { Self { game_dir: None, prefix: None, theme: ThemeId::default(), theme_id: String::new(), virtual_mode: true, virtual_mode_configured: false, managed_archive_aliases: Vec::new(), managed_source_archive_names: Vec::new(), initial_ini_import_done: false, mods: Vec::new(), groups: Vec::new(), profiles: Vec::new(), deployed_files: Vec::new(), deployment_pending: false, parked_branches: Vec::new(), seven_zip: None, language: None, ini_merges: Vec::new(), replace_game_files: Vec::new(), seen_builds: Default::default(), downloads_dir: None, handled_downloads: Vec::new(), mod_configs_dir: None, library_dir: None, attached_files: Default::default(), nsfw_mods: Default::default(), pack_dependencies: Vec::new(), launch_setup: None } }
}

/// Return the game INI key for an archive list.
pub fn archive_list_key(list: ArchiveList) -> &'static str { match list { ArchiveList::Index => "sResourceIndexFileList", ArchiveList::Archive2 => "sResourceArchive2List" } }
/// Relative path made only of normal components (no `..`, root or prefix), as required for anything written under the game or library.
pub fn validate_relative(path: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(!path.as_os_str().is_empty(), "empty deployment path");
    anyhow::ensure!(path.components().all(|c| matches!(c, Component::Normal(_))), "unsafe deployment path: {}", path.display());
    Ok(())
}

/// The saved state and whether there was one, or a fresh state on a first run. A state file that cannot be read (damaged, edited by
/// hand, or from a newer version) is an error and is left as it is: starting empty and saving would forget every mod, profile and
/// file the manager deployed.
pub fn load_state(path: &Path) -> anyhow::Result<(State, bool)> {
    match fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((State::default(), false)),
        Err(error) => Err(anyhow::anyhow!("{}", tr!("{path} cannot be read: {error}", path = path.display(), error))),
        Ok(bytes) => serde_json::from_slice(&bytes).map(|state| (state, true)).map_err(|error| anyhow::anyhow!("{}", tr!("{path} cannot be read ({error}). Nothing was changed: fix the file, or move it away to start afresh", path = path.display(), error))),
    }
}

/// A path as typed or pasted into the TUI: surrounding spaces and one pair of matching quotes go, and a leading `~` is the home
/// folder (`~/fo76mods`), as in a shell. Anything else is taken as written.
pub fn typed_path(text: &str) -> PathBuf { typed_path_in(text, directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()).as_deref()) }
/// Parse a typed path using the supplied home directory for a leading tilde.
///
/// ```
/// use b_for_brahmin_tui::typed_path_in;
/// use std::path::{Path, PathBuf};
///
/// let home = Path::new("/home/player");
/// assert_eq!(typed_path_in(" '~/mods' ", Some(home)), home.join("mods"));
/// assert_eq!(typed_path_in("~/mods", None), PathBuf::from("~/mods"));
/// ```
pub fn typed_path_in(text: &str, home: Option<&Path>) -> PathBuf {
    let text = text.trim();
    let text = ['"', '\''].iter().find_map(|quote| text.strip_prefix(*quote).and_then(|inner| inner.strip_suffix(*quote))).unwrap_or(text);
    match (text.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_path_buf(),
        (Some(rest), Some(home)) if rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
        _ => PathBuf::from(text),
    }
}

/// Case- and separator-insensitive comparison key for archive/deployment paths.
pub fn fold_path(path: &Path) -> String { path.to_string_lossy().replace('\\', "/").to_lowercase() }

/// Return the filename prefix used for managed aliases in this archive list.
pub fn archive_alias_prefix(list: ArchiveList) -> &'static str { match list { ArchiveList::Index => "f76i", ArchiveList::Archive2 => "f76a" } }
/// True for an existing `.ba2` file (extension match is case-insensitive).
pub fn is_ba2_file(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2"))
}

/// Enabled, existing `.ba2` mods of one archive list, in load order. This is the single source of truth for alias numbering:
/// the INI writer and every UI label must derive their `f76i<N>.ba2` / `f76a<N>.ba2` names from it.
pub fn active_ba2s(mods: &[ModEntry], list: ArchiveList) -> Vec<&ModEntry> {
    let mut active = mods.iter().filter(|entry| entry.enabled && entry.archive_list == list && is_ba2_file(&entry.source)).collect::<Vec<_>>();
    active.sort_by_key(|entry| entry.load_order);
    active
}

/// Return the aliases in INI order for the enabled, present archives in this list.
pub fn ordered_ba2_aliases(mods: &[ModEntry], list: ArchiveList) -> Vec<String> {
    (1..=active_ba2s(mods, list).len()).map(|position| format!("{}{position}.ba2", archive_alias_prefix(list))).collect()
}

/// The alias that `mods[index]` receives in the INI, or `None` when it is disabled, not a `.ba2`, missing on disk or out of range.
pub fn ba2_alias_for(mods: &[ModEntry], index: usize) -> Option<String> {
    let entry = mods.get(index)?;
    let position = active_ba2s(mods, entry.archive_list).iter().position(|item| std::ptr::eq(*item, entry))? + 1;
    Some(format!("{}{position}.ba2", archive_alias_prefix(entry.archive_list)))
}

/// Read the first matching INI value using case-insensitive section and key names.
pub fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let normalized = text.trim_start_matches('\u{feff}').replace('\r', "");
    let mut in_section = false;
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') { in_section = trimmed[1..trimmed.len()-1].trim().eq_ignore_ascii_case(section); continue; }
        if in_section { if let Some((name, value)) = trimmed.split_once('=') { if name.trim().eq_ignore_ascii_case(key) { return Some(value.trim().to_string()); } } }
    }
    None
}

/// Update the first matching key or insert it into the requested section, creating the section when needed.
pub fn set_ini_value(text: &str, section: &str, key: &str, value: &str) -> String {
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = normalized.lines().map(str::to_owned).collect::<Vec<_>>();
    let mut start = None; let mut end = lines.len(); let mut in_section = false;
    for (index, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            if in_section { end = index; break; }
            if line[1..line.len()-1].trim().eq_ignore_ascii_case(section) { in_section = true; start = Some(index + 1); }
        }
    }
    if let Some(start) = start {
        for index in start..end {
            if lines[index].split_once('=').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(key)) { lines[index] = format!("{key}={value}"); return lines.join("\n") + "\n"; }
        }
        let mut at = end;
        while at > start && lines[at - 1].trim().is_empty() { at -= 1; } // keep the blank line that separates this section from the next
        lines.insert(at, format!("{key}={value}"));
    } else { if !lines.is_empty() { lines.push(String::new()); } lines.push(format!("[{section}]")); lines.push(format!("{key}={value}")); }
    lines.join("\n") + "\n"
}

/// Strip a leading BOM, convert line endings to LF, and terminate the last line when text remains.
pub fn normalize_ini(text: &str) -> String {
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let lines = normalized.lines().collect::<Vec<_>>();
    if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" }
}

/// Remove every `key` line from `section` (case-insensitive). Other sections, comments and the rest of the file are untouched.
pub fn remove_ini_value(text: &str, section: &str, key: &str) -> String {
    let normalized = normalize_ini(text);
    let mut kept: Vec<&str> = Vec::new();
    let mut in_section = false;
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') { in_section = trimmed[1..trimmed.len() - 1].trim().eq_ignore_ascii_case(section); kept.push(line); continue; }
        if in_section && line.split_once('=').is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case(key)) { continue; }
        kept.push(line);
    }
    if kept.is_empty() { String::new() } else { kept.join("\n") + "\n" }
}

/// Replace a file through a same-directory temporary file to keep updates atomic.
pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().context("file path has no parent")?;
    fs::create_dir_all(parent)?;
    let filename = path.file_name().unwrap_or_default().to_string_lossy();
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temporary = parent.join(format!(".{filename}.b-for-brahmin-{stamp}.tmp"));
    let operation = (|| -> Result<()> {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?; // data must be on disk before the rename makes it visible, or a crash can leave an empty file
        drop(file);
        if let Ok(metadata) = fs::metadata(path) { fs::set_permissions(&temporary, metadata.permissions())?; }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if operation.is_err() { let _ = fs::remove_file(&temporary); }
    if operation.is_ok() { if let Ok(dir) = fs::File::open(parent) { let _ = dir.sync_all(); } } // make the rename itself durable (best effort)
    operation
}

/// How many backups of each INI file are kept in `Backups/`. Deploy/undeploy backup folders are never pruned.
pub const INI_BACKUPS_KEPT: usize = 50;

/// Copy `ini` into `backups_dir` as `ini-<nanos>-<filename>.bak` (the name the Backups pages look for) and prune old INI backups.
/// Returns the new backup, or `None` when `ini` does not exist yet.
pub fn backup_ini(ini: &Path, backups_dir: &Path) -> Result<Option<PathBuf>> {
    if !ini.is_file() { return Ok(None); }
    fs::create_dir_all(backups_dir)?;
    let name = ini.file_name().context("INI path has no file name")?.to_string_lossy();
    let backup = backups_dir.join(format!("ini-{}-{name}.bak", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()));
    fs::copy(ini, &backup)?;
    let _ = prune_ini_backups(backups_dir, INI_BACKUPS_KEPT); // a failed cleanup must not fail the backup itself
    Ok(Some(backup))
}

/// Keep the newest `keep` backups per INI file name and delete the rest; returns how many were deleted. Only flat
/// `ini-<digits>-<name>.bak` files are considered. Older versions wrote deploy-sync backups without the `.bak` suffix, which hid
/// them from the Backups pages; those are renamed to the current scheme here so they become visible and restorable.
pub fn prune_ini_backups(backups_dir: &Path, keep: usize) -> Result<usize> {
    let mut groups: HashMap<String, Vec<(u128, PathBuf)>> = HashMap::new();
    for entry in fs::read_dir(backups_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() { continue; }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some((stamp, name)) = file_name.strip_prefix("ini-").and_then(|rest| rest.split_once('-')) else { continue };
        let Ok(stamp) = stamp.parse::<u128>() else { continue };
        let mut path = entry.path();
        let target = if let Some(target) = name.strip_suffix(".bak") { target.to_string() }
            else if matches!(name, "Fallout76Custom.ini" | "Fallout76Prefs.ini") {
                let adopted = path.with_file_name(format!("{file_name}.bak"));
                if adopted.exists() { continue; }
                fs::rename(&path, &adopted)?;
                path = adopted;
                name.to_string()
            } else { continue };
        groups.entry(target.to_lowercase()).or_default().push((stamp, path));
    }
    let mut removed = 0;
    for (_, mut files) in groups {
        files.sort_by_key(|file| std::cmp::Reverse(file.0));
        for (_, path) in files.into_iter().skip(keep) { if fs::remove_file(path).is_ok() { removed += 1; } }
    }
    Ok(removed)
}

/// Stream the file into SHA-256 and return the lowercase hexadecimal digest.
pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?; let mut hasher = Sha256::new(); let mut buffer = [0_u8; 64 * 1024];
    loop { let read = file.read(&mut buffer)?; if read == 0 { break; } hasher.update(&buffer[..read]); }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Return the digest, canonical path, length, and modification time for a deployment source.
/// A prior digest can be reused after the source timestamp has settled and its metadata still matches.
pub fn deployment_source_info(source: &Path, previous: &[DeployedFile]) -> Result<(String, PathBuf, u64, Option<u128>)> {
    let metadata = fs::metadata(source)?;
    let canonical = source.canonicalize()?;
    let modified = metadata.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|duration| duration.as_nanos());
    // A file changed in the last few seconds is hashed again even when its size and time match: on filesystems with coarse timestamps
    // a same-size edit right after the last deploy keeps both, and the old hash would then be recorded for the new contents.
    let settled = modified.filter(|mtime| SystemTime::now().duration_since(UNIX_EPOCH).is_ok_and(|now| now.as_nanos().saturating_sub(*mtime) > 3_000_000_000));
    let reusable = settled.and_then(|mtime| previous.iter().find(|entry| entry.source_path.as_ref() == Some(&canonical) && entry.source_size == Some(metadata.len()) && entry.source_mtime_ns == Some(mtime)).map(|entry| entry.sha256.clone()));
    let digest = match reusable { Some(value) => value, None => hash_file(source)? };
    Ok((digest, canonical, metadata.len(), modified))
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::{fs, path::{Path, PathBuf}, sync::atomic::{AtomicU64, Ordering}};

    /// Scratch directory that is removed on drop, even when an assertion panics.
    pub struct TempDir(PathBuf);
    impl TempDir {
        pub fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!("b-for-brahmin-test-{label}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        pub fn path(&self) -> &Path { &self.0 }
        pub fn write(&self, relative: &str, contents: &[u8]) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            path
        }
    }
    impl Drop for TempDir { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    /// The smallest valid DXT1 texture (4x4), so tests can pack real DX10 archives.
    pub fn tiny_dds(fill: u8) -> Vec<u8> {
        let mut header = [0u32; 31];
        header[0] = 124; header[1] = 0x1 | 0x2 | 0x4 | 0x1000 | 0x80000; header[2] = 4; header[3] = 4; header[4] = 8; header[6] = 1;
        header[18] = 32; header[19] = 0x4; header[20] = u32::from_le_bytes(*b"DXT1"); header[26] = 0x1000;
        let mut out = b"DDS ".to_vec();
        out.extend(header.iter().flat_map(|word| word.to_le_bytes()));
        out.extend([fill; 8]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{test_util::TempDir, *};

    const SAMPLE: &str = "\u{feff}[General]\r\nsKey=general\r\n\r\n[Archive]\r\nsResourceIndexFileList = a.ba2, b.ba2 \r\n;sResourceArchive2List=commented.ba2\r\n[Other]\r\nsResourceIndexFileList=wrong\r\n";

    fn entry(source: PathBuf, enabled: bool, load_order: usize, archive_list: ArchiveList) -> ModEntry {
        ModEntry { name: source.file_name().unwrap().to_string_lossy().into_owned(), source, enabled, load_order, group: None, deploy_name: None, archive_list }
    }

    #[test]
    fn ini_value_is_section_scoped_and_case_insensitive_and_tolerates_bom_crlf() {
        assert_eq!(ini_value(SAMPLE, "Archive", "sResourceIndexFileList").as_deref(), Some("a.ba2, b.ba2"));
        assert_eq!(ini_value(SAMPLE, "archive", "SRESOURCEINDEXFILELIST").as_deref(), Some("a.ba2, b.ba2"));
        assert_eq!(ini_value(SAMPLE, "Other", "sResourceIndexFileList").as_deref(), Some("wrong"));
        assert_eq!(ini_value(SAMPLE, "General", "sKey").as_deref(), Some("general"));
    }

    #[test]
    fn ini_value_ignores_commented_missing_and_wrong_section_keys() {
        assert_eq!(ini_value(SAMPLE, "Archive", "sResourceArchive2List"), None);
        assert_eq!(ini_value(SAMPLE, "Missing", "sKey"), None);
        assert_eq!(ini_value(SAMPLE, "General", "sResourceIndexFileList"), None);
    }

    #[test]
    fn set_ini_value_replaces_in_place_and_normalizes_line_endings() {
        let out = set_ini_value(SAMPLE, "Archive", "sResourceIndexFileList", "x.ba2");
        assert!(!out.contains('\r') && !out.starts_with('\u{feff}'));
        assert_eq!(ini_value(&out, "Archive", "sResourceIndexFileList").as_deref(), Some("x.ba2"));
        assert_eq!(ini_value(&out, "Other", "sResourceIndexFileList").as_deref(), Some("wrong"), "same key in another section must not change");
        assert_eq!(ini_value(&out, "General", "sKey").as_deref(), Some("general"));
        assert!(out.contains(";sResourceArchive2List=commented.ba2"), "comments are preserved");
    }

    #[test]
    fn set_ini_value_adds_missing_key_inside_the_existing_section_only() {
        let out = set_ini_value(SAMPLE, "Archive", "sResourceArchive2List", "z.ba2");
        assert_eq!(ini_value(&out, "Archive", "sResourceArchive2List").as_deref(), Some("z.ba2"));
        assert_eq!(ini_value(&out, "Other", "sResourceArchive2List"), None);
        assert_eq!(ini_value(&out, "Archive", "sResourceIndexFileList").as_deref(), Some("a.ba2, b.ba2"));
    }

    #[test]
    fn set_ini_value_appends_missing_section_and_handles_empty_input() {
        assert_eq!(set_ini_value("[A]\nk=v\n", "New", "x", "1"), "[A]\nk=v\n\n[New]\nx=1\n");
        assert_eq!(set_ini_value("", "S", "k", "v"), "[S]\nk=v\n");
        assert_eq!(set_ini_value("[A]\nk=v", "A", "k2", "x"), "[A]\nk=v\nk2=x\n", "section at EOF without trailing newline");
    }

    #[test]
    fn set_ini_value_is_idempotent() {
        let once = set_ini_value(SAMPLE, "Archive", "sResourceArchive2List", "z.ba2");
        assert_eq!(set_ini_value(&once, "Archive", "sResourceArchive2List", "z.ba2"), once);
    }

    fn alias_fixture(dir: &TempDir) -> Vec<ModEntry> {
        vec![
            entry(dir.write("late.ba2", b"x"), true, 5, ArchiveList::Index),     // 0 -> f76i2
            entry(dir.write("early.ba2", b"x"), true, 1, ArchiveList::Index),    // 1 -> f76i1
            entry(dir.write("off.ba2", b"x"), false, 2, ArchiveList::Index),     // 2 -> disabled
            entry(dir.write("tex.BA2", b"x"), true, 3, ArchiveList::Archive2),   // 3 -> f76a1
            entry(dir.write("readme.txt", b"x"), true, 4, ArchiveList::Index),   // 4 -> not a ba2
            entry(dir.path().join("missing.ba2"), true, 6, ArchiveList::Index),  // 5 -> not on disk
        ]
    }

    #[test]
    fn ordered_aliases_count_only_enabled_existing_ba2_files_per_list() {
        let dir = TempDir::new("aliases");
        let mods = alias_fixture(&dir);
        assert_eq!(ordered_ba2_aliases(&mods, ArchiveList::Index), vec!["f76i1.ba2", "f76i2.ba2"]);
        assert_eq!(ordered_ba2_aliases(&mods, ArchiveList::Archive2), vec!["f76a1.ba2"], "extension match is case-insensitive");
        assert!(ordered_ba2_aliases(&[], ArchiveList::Index).is_empty());
    }

    #[test]
    fn ba2_alias_for_numbers_by_load_order_not_by_vector_position() {
        let dir = TempDir::new("alias-for");
        let mods = alias_fixture(&dir);
        let aliases = (0..mods.len()).map(|index| ba2_alias_for(&mods, index)).collect::<Vec<_>>();
        assert_eq!(aliases, vec![Some("f76i2.ba2".into()), Some("f76i1.ba2".into()), None, Some("f76a1.ba2".into()), None, None]);
        assert_eq!(ba2_alias_for(&mods, mods.len()), None, "out-of-range index");
    }

    #[test]
    fn ba2_alias_for_always_agrees_with_the_aliases_written_to_the_ini() {
        let dir = TempDir::new("alias-consistency");
        let mut mods = alias_fixture(&dir);
        mods.push(entry(dir.write("another.ba2", b"x"), true, 0, ArchiveList::Index));
        for list in [ArchiveList::Index, ArchiveList::Archive2] {
            let mut shown = (0..mods.len()).filter(|&i| mods[i].archive_list == list).filter_map(|i| ba2_alias_for(&mods, i)).collect::<Vec<_>>();
            shown.sort();
            let mut written = ordered_ba2_aliases(&mods, list);
            written.sort();
            assert_eq!(shown, written, "UI labels and INI entries must be the same set for {list:?}");
        }
        mods[1].enabled = false;
        assert_eq!(ba2_alias_for(&mods, 0).as_deref(), Some("f76i2.ba2"), "toggling a mod renumbers the ones after it");
        assert_eq!(ba2_alias_for(&mods, 6).as_deref(), Some("f76i1.ba2"));
    }

    #[test]
    fn is_ba2_file_requires_an_existing_file_with_a_ba2_extension() {
        let dir = TempDir::new("is-ba2");
        assert!(is_ba2_file(&dir.write("a.ba2", b"")) && is_ba2_file(&dir.write("B.Ba2", b"")));
        assert!(!is_ba2_file(&dir.write("a.txt", b"")) && !is_ba2_file(&dir.path().join("gone.ba2")) && !is_ba2_file(dir.path()));
    }

    #[test]
    fn hash_file_matches_known_sha256_vector() {
        let dir = TempDir::new("hash");
        let path = dir.write("abc.bin", b"abc");
        assert_eq!(hash_file(&path).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(hash_file(&dir.path().join("nope")).is_err());
    }

    #[test]
    fn an_unreadable_state_file_is_an_error_and_is_left_alone() {
        let dir = TempDir::new("load-state");
        let path = dir.path().join("state.json");
        let (fresh, existed) = load_state(&path).unwrap();
        assert!(!existed && fresh.mods.is_empty(), "a first run starts empty");
        let saved = State { game_dir: Some(PathBuf::from("/games/Fallout76")), ..State::default() };
        saved.save_to(&path).unwrap();
        assert_eq!(load_state(&path).unwrap().0.game_dir, saved.game_dir);
        fs::write(&path, "{\"game_dir\": \"/games\", oops").unwrap();
        let error = load_state(&path).err().expect("an error").to_string();
        assert!(error.contains("cannot be read") && error.contains("Nothing was changed"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"game_dir\": \"/games\", oops", "the damaged file is not replaced");
    }

    #[test]
    fn typed_paths_expand_the_home_folder_and_drop_quotes_and_spaces() {
        let home = Path::new("/home/me");
        assert_eq!(typed_path_in("~/fo76mods", Some(home)), PathBuf::from("/home/me/fo76mods"));
        assert_eq!(typed_path_in("  ~ ", Some(home)), PathBuf::from("/home/me"));
        assert_eq!(typed_path_in("'/mnt/games/My Mods'", Some(home)), PathBuf::from("/mnt/games/My Mods"));
        assert_eq!(typed_path_in("\"~/a b.zip\"", Some(home)), PathBuf::from("/home/me/a b.zip"));
        assert_eq!(typed_path_in("~other/x", Some(home)), PathBuf::from("~other/x"), "another user's ~ is left alone");
        assert_eq!(typed_path_in("~/x", None), PathBuf::from("~/x"));
        assert_eq!(typed_path_in("relative/dir", Some(home)), PathBuf::from("relative/dir"));
    }

    #[test]
    fn deployment_source_info_reuses_cached_hash_only_while_size_and_mtime_match() {
        let dir = TempDir::new("srcinfo");
        let path = dir.write("mod.ba2", b"abc");
        let (digest, canonical, size, mtime) = deployment_source_info(&path, &[]).unwrap();
        assert_eq!(size, 3);
        let cached = DeployedFile { path: PathBuf::from("f76i1.ba2"), sha256: "cached-hash".into(), symlink_target: None, source_path: Some(canonical.clone()), source_size: Some(size), source_mtime_ns: mtime, original: None, original_build: None };
        assert_eq!(deployment_source_info(&path, std::slice::from_ref(&cached)).unwrap().0, digest, "a file changed moments ago is hashed again: a same-size edit may share its timestamp");
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        let mtime = Some(old.duration_since(UNIX_EPOCH).unwrap().as_nanos());
        let cached = DeployedFile { source_mtime_ns: mtime, ..cached };
        assert_eq!(deployment_source_info(&path, std::slice::from_ref(&cached)).unwrap().0, "cached-hash", "a settled file with the same size and time keeps its hash");
        fs::write(&path, b"abcdef").unwrap();
        let (fresh, _, new_size, _) = deployment_source_info(&path, &[cached]).unwrap();
        assert_eq!(new_size, 6);
        assert_ne!(fresh, "cached-hash");
        assert_ne!(fresh, digest);
    }

    #[test]
    fn atomic_write_creates_parents_replaces_content_and_leaves_no_temp_files() {
        let dir = TempDir::new("atomic");
        let path = dir.path().join("nested/deeper/file.ini");
        atomic_write(&path, b"one").unwrap();
        atomic_write(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        let leftovers = fs::read_dir(path.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count();
        assert_eq!(leftovers, 0);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("atomic-perm");
        let path = dir.write("f.ini", b"old");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
    }

    #[test]
    fn state_loads_from_minimal_legacy_json_with_defaults() {
        let state: State = serde_json::from_str(r#"{"game_dir":null,"prefix":null}"#).unwrap();
        assert!(state.virtual_mode && !state.virtual_mode_configured && !state.initial_ini_import_done);
        assert!(state.mods.is_empty() && state.deployed_files.is_empty() && !state.deployment_pending);
        let old_mod: ModEntry = serde_json::from_str(r#"{"name":"m","source":"/x","enabled":true}"#).unwrap();
        assert!(old_mod.archive_list == ArchiveList::Index && old_mod.load_order == 0 && old_mod.group.is_none());
    }

    /// Guards that a state file saved while the Bundles page existed still loads, and that the next save drops the bundle records.
    #[test]
    fn state_with_removed_bundles_field_still_loads() {
        let json = r#"{"game_dir":null,"prefix":null,"mods":[{"name":"Pack - Bundle.ba2","source":"/lib/Pack - Bundle.ba2","enabled":true}],
            "bundles":[{"name":"Pack","members":["A"],"archives":["Pack - Bundle.ba2"],"stale":false}]}"#;
        let state: State = serde_json::from_str(json).unwrap();
        assert_eq!(state.mods[0].name, "Pack - Bundle.ba2", "a built bundle archive stays as an ordinary mod");
        assert!(!serde_json::to_string(&state).unwrap().contains("\"bundles\""));
    }

    #[test]
    fn state_round_trips_through_json() {
        let mut state = State::default();
        state.mods.push(entry(PathBuf::from("/lib/a.ba2"), true, 3, ArchiveList::Archive2));
        state.managed_archive_aliases.push("f76a1.ba2".into());
        let back: State = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(back.mods[0].archive_list == ArchiveList::Archive2 && back.mods[0].load_order == 3);
        assert_eq!(back.managed_archive_aliases, state.managed_archive_aliases);
    }

    #[test]
    fn theme_cycle_visits_every_theme_once() {
        let mut seen = vec![ThemeId::default().name()];
        let mut theme = ThemeId::default().next();
        while theme.name() != ThemeId::default().name() { seen.push(theme.name()); theme = theme.next(); }
        assert_eq!(seen.len(), 6);
    }

    #[test]
    fn set_ini_value_inserts_after_the_last_line_of_the_section_not_after_its_trailing_blank_lines() {
        let out = set_ini_value("[A]\nk=v\n\n\n[B]\nx=1\n", "A", "k2", "y");
        assert_eq!(out, "[A]\nk=v\nk2=y\n\n\n[B]\nx=1\n");
        assert_eq!(set_ini_value("[A]\n\n[B]\nx=1\n", "A", "k", "v"), "[A]\nk=v\n\n[B]\nx=1\n", "empty section");
    }

    fn touch_backup(dir: &TempDir, name: &str) { dir.write(name, name.as_bytes()); }
    fn backup_names(dir: &Path) -> Vec<String> {
        let mut names = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        names.sort();
        names
    }

    #[test]
    fn backup_ini_copies_with_the_bak_name_the_backups_pages_expect_and_skips_missing_files() {
        let dir = TempDir::new("backup-ini");
        let ini = dir.write("Fallout76Custom.ini", b"[Archive]\r\nk=v\r\n");
        let backups = dir.path().join("Backups");
        let made = backup_ini(&ini, &backups).unwrap().unwrap();
        let name = made.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("ini-") && name.ends_with("-Fallout76Custom.ini.bak"), "{name}");
        assert!(name["ini-".len()..name.len() - "-Fallout76Custom.ini.bak".len()].chars().all(|c| c.is_ascii_digit()));
        assert_eq!(fs::read(&made).unwrap(), b"[Archive]\r\nk=v\r\n");
        assert!(backup_ini(&dir.path().join("missing.ini"), &backups).unwrap().is_none());
        assert_eq!(backup_names(&backups).len(), 1);
    }

    #[test]
    fn prune_keeps_the_newest_per_file_by_number_and_leaves_everything_else_alone() {
        let dir = TempDir::new("prune");
        for stamp in [9, 10, 11] { touch_backup(&dir, &format!("ini-{stamp}-Fallout76Custom.ini.bak")); }
        for stamp in [1, 2] { touch_backup(&dir, &format!("ini-{stamp}-Fallout76Prefs.ini.bak")); }
        touch_backup(&dir, "deploy-5/Meshes/a.nif");
        touch_backup(&dir, "ini-abc-Fallout76Custom.ini.bak");
        touch_backup(&dir, "notes.txt");
        assert_eq!(prune_ini_backups(dir.path(), 2).unwrap(), 1);
        assert_eq!(backup_names(dir.path()), vec!["deploy-5", "ini-1-Fallout76Prefs.ini.bak", "ini-10-Fallout76Custom.ini.bak", "ini-11-Fallout76Custom.ini.bak", "ini-2-Fallout76Prefs.ini.bak", "ini-abc-Fallout76Custom.ini.bak", "notes.txt"],
            "9 is older than 10 and 11 (numeric, not lexical order); Prefs backups are counted separately");
        assert!(dir.path().join("deploy-5/Meshes/a.nif").is_file());
    }

    #[test]
    fn prune_adopts_legacy_backup_names_so_they_show_up_in_the_ui() {
        let dir = TempDir::new("prune-legacy");
        touch_backup(&dir, "ini-100-Fallout76Custom.ini");        // written without .bak by older versions
        touch_backup(&dir, "ini-200-Fallout76Custom.ini.bak");
        assert_eq!(prune_ini_backups(dir.path(), 5).unwrap(), 0);
        assert_eq!(backup_names(dir.path()), vec!["ini-100-Fallout76Custom.ini.bak", "ini-200-Fallout76Custom.ini.bak"]);
        assert_eq!(fs::read(dir.path().join("ini-100-Fallout76Custom.ini.bak")).unwrap(), b"ini-100-Fallout76Custom.ini", "contents survive the rename");
        assert_eq!(prune_ini_backups(dir.path(), 5).unwrap(), 0, "second run is a no-op");
    }

    #[test]
    fn backup_ini_prunes_old_backups_beyond_the_limit() {
        let dir = TempDir::new("backup-limit");
        let ini = dir.write("Fallout76Custom.ini", b"x");
        let backups = dir.path().join("Backups");
        for stamp in 1..=(INI_BACKUPS_KEPT as u64 + 5) { touch_backup(&dir, &format!("Backups/ini-{stamp}-Fallout76Custom.ini.bak")); }
        backup_ini(&ini, &backups).unwrap();
        let count = backup_names(&backups).len();
        assert_eq!(count, INI_BACKUPS_KEPT, "the new backup plus the newest {} older ones", INI_BACKUPS_KEPT - 1);
        assert!(!backups.join("ini-1-Fallout76Custom.ini.bak").exists());
    }

    #[test]
    fn atomic_write_survives_repeated_replacement_without_stray_files() {
        let dir = TempDir::new("atomic-many");
        let path = dir.path().join("f.ini");
        for i in 0..20 { atomic_write(&path, format!("v{i}").as_bytes()).unwrap(); }
        assert_eq!(fs::read_to_string(&path).unwrap(), "v19");
        assert_eq!(backup_names(dir.path()), vec!["f.ini"]);
    }

    #[test]
    fn remove_ini_value_only_touches_the_named_section_and_keeps_everything_else() {
        let text = "[A]\nk=1\nK = 2\nother=3\n; k=comment\n\n[B]\nk=keep\n";
        assert_eq!(remove_ini_value(text, "a", "K"), "[A]\nother=3\n; k=comment\n\n[B]\nk=keep\n");
        assert_eq!(remove_ini_value(text, "Missing", "k"), normalize_ini(text));
        assert_eq!(remove_ini_value("", "A", "k"), "");
        assert_eq!(remove_ini_value("[A]\r\nk=1\r\n", "A", "k"), "[A]\n", "CRLF input is normalized");
    }

    #[test]
    fn normalize_ini_strips_bom_and_crlf_and_ends_with_one_newline() {
        assert_eq!(normalize_ini("\u{feff}[A]\r\nk=v"), "[A]\nk=v\n");
        assert_eq!(normalize_ini("[A]\nk=v\n"), "[A]\nk=v\n");
        assert_eq!(normalize_ini(""), "");
    }

    #[test]
    fn old_state_files_keep_their_theme_and_new_choices_win() {
        let old: State = serde_json::from_str(r#"{"game_dir":null,"prefix":null,"theme":"ocean"}"#).unwrap();
        assert_eq!(old.active_theme_id(), "ocean");
        let mut chosen = old;
        chosen.theme_id = "vault-tec".into();
        assert_eq!(chosen.active_theme_id(), "vault-tec");
        assert_eq!(State::default().active_theme_id(), theme::DEFAULT_THEME_ID);
        let unchosen: State = serde_json::from_str(r#"{"game_dir":null,"prefix":null,"theme":"classic"}"#).unwrap();
        assert_eq!(unchosen.active_theme_id(), "brahmin");
        let mut picked_classic = unchosen;
        picked_classic.theme_id = "classic".into();
        assert_eq!(picked_classic.active_theme_id(), "classic");
    }
}
