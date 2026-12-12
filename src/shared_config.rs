//! Prefix/game discovery and `Fallout76Custom.ini` archive-list management shared by the TUI and GUI.

use crate::tr;
use crate::{atomic_write, backup_ini, ini_value, is_ba2_file, ordered_ba2_aliases, set_ini_value, ArchiveList, ModEntry, State};
use anyhow::{Context, Result};
use directories::BaseDirs;
use std::{collections::{HashMap, HashSet}, ffi::OsString, fs, path::{Path, PathBuf}};

/// The length of the prefix's `sResourceIndexFileList` line (0 when there is no prefix or no Custom.ini), for the Mods page.
pub fn index_file_list_line_chars_for_prefix(prefix: Option<&Path>) -> usize { prefix.and_then(|prefix| fs::read_to_string(custom_ini_path(prefix)).ok()).map_or(0, |contents| index_file_list_line_chars(&contents)) }
/// Count characters on the `sResourceIndexFileList=` line inside `[Archive]`, or return zero when absent.
pub fn index_file_list_line_chars(text: &str) -> usize {
    let mut in_archive = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') { in_archive = trimmed[1..trimmed.len() - 1].trim().eq_ignore_ascii_case("Archive"); continue; }
        if in_archive && trimmed.split_once('=').is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("sResourceIndexFileList")) { return line.chars().count(); }
    }
    0
}

/// Resolve `Fallout76Custom.ini` inside a Wine/Proton prefix; falls back to the default location when none exists yet.
pub fn custom_ini_path(prefix: &Path) -> PathBuf {
    let direct = [prefix.join("Documents/My Games/Fallout 76/Fallout76Custom.ini"), prefix.join("My Documents/My Games/Fallout 76/Fallout76Custom.ini"), prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout 76/Fallout76Custom.ini"), prefix.join("drive_c/users/steamuser/My Documents/My Games/Fallout 76/Fallout76Custom.ini")];
    if let Some(path) = direct.iter().find(|path| path.is_file()) { return path.clone(); }
    let users = prefix.join("drive_c/users");
    if let Ok(entries) = fs::read_dir(&users) { for entry in entries.flatten() { for docs in ["Documents/My Games/Fallout 76", "My Documents/My Games/Fallout 76"] { let candidate = entry.path().join(docs).join("Fallout76Custom.ini"); if candidate.is_file() { return candidate; } } } }
    direct[0].clone()
}

/// Changes recorded while reconciling the initial game archive list with manager state.
#[derive(Default)]
pub struct IniBootstrap {
    /// Number of entries imported from the game INI.
    pub imported: usize,
    /// Number of additional archives discovered on disk.
    pub discovered: usize,
    /// Number of stale entries removed.
    pub removed: usize,
    /// Archive names referenced by the INI that could not be found.
    pub missing: Vec<String>,
}
/// Import archive entries from the active installation and reconcile them with files on disk.
pub fn bootstrap_ini_mods(state: &mut State, data_dir: &Path) -> Result<IniBootstrap> {
    let was_done = state.initial_ini_import_done;
    let mut result = IniBootstrap::default();
    let mods_dir = state.library_dir.clone().unwrap_or_else(|| data_dir.join("f76manager-mods"));
    // A library that is missing at start (an unmounted drive) says nothing about which mods were deleted.
    let library_existed = mods_dir.is_dir();
    fs::create_dir_all(&mods_dir)?;
    let mut entries = Vec::new();
    for candidate in [mods_dir.clone(), data_dir.join("f76manager-mod")] {
        if let Ok(read_dir) = fs::read_dir(candidate) { entries.extend(read_dir.filter_map(|entry| entry.ok())); }
    }
    let library_roots = [library_existed.then(|| mods_dir.clone()), Some(data_dir.join("f76manager-mod"))].into_iter().flatten().filter_map(|root| root.canonicalize().ok()).collect::<Vec<_>>();
    let mut removed_source_names = HashSet::new();
    state.mods.retain(|entry| {
        let missing_library_source = !entry.source.exists() && library_roots.iter().any(|root| entry.source.starts_with(root));
        if missing_library_source { removed_source_names.insert(entry.source.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default()); }
        !missing_library_source
    });
    if !removed_source_names.is_empty() {
        result.removed = removed_source_names.len();
        state.deployment_pending = true;
        state.mods.sort_by_key(|entry| entry.load_order);
        for (index, entry) in state.mods.iter_mut().enumerate() { entry.load_order = index + 1; }
    }
    let mut source_names = state.managed_source_archive_names.clone();
    let mut seen_ini_files = HashSet::new();
    let mut ini_order = Vec::new();
    let mut has_ini = false;
    if let Some(prefix) = state.prefix.as_deref() {
        let ini_path = custom_ini_path(prefix);
        if ini_path.is_file() {
            has_ini = true;
            let contents = fs::read_to_string(&ini_path).with_context(|| format!("reading {}", ini_path.display()))?;
            let requests = [
                (ArchiveList::Index, ini_value(&contents, "Archive", "sResourceIndexFileList").unwrap_or_default()),
                (ArchiveList::Archive2, ini_value(&contents, "Archive", "sResourceArchive2List").unwrap_or_default()),
            ];
            for (list, value) in requests {
                for raw in value.split(',') {
                    let requested = raw.trim().trim_matches('"').trim_matches('\'').trim();
                    if requested.is_empty() || !Path::new(requested).extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2")) { continue; }
                    let requested_file = Path::new(requested).file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_else(|| requested.to_string());
                    let Some(file) = entries.iter().find(|entry| entry.file_name().to_string_lossy().eq_ignore_ascii_case(&requested_file) && entry.metadata().map(|metadata| metadata.is_file()).unwrap_or(false)) else { if !was_done { result.missing.push(requested.to_string()); } continue; };
                    let source = file.path().canonicalize()?;
                    let source_name = source.file_name().context("BA2 source filename missing")?.to_string_lossy().to_string();
                    if !seen_ini_files.insert(source_name.to_lowercase()) { continue; }
                    ini_order.push(source_name.to_lowercase());
                    if !source_names.iter().any(|name| name.eq_ignore_ascii_case(&source_name)) { source_names.push(source_name.clone()); }
                    let existing = state.mods.iter().position(|entry| entry.source.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&source_name)));
                    if let Some(index) = existing {
                        if !was_done { state.mods[index].enabled = true; state.mods[index].archive_list = list; }
                        if !state.mods[index].source.is_file() { state.mods[index].source = source; }
                    } else {
                        let load_order = state.mods.iter().map(|entry| entry.load_order).max().unwrap_or(0) + 1;
                        state.mods.push(ModEntry { name: source_name, source, enabled: true, load_order, group: None, deploy_name: None, archive_list: list });
                        result.imported += 1;
                    }
                }
            }
        }
    }
    let mut known = state.mods.iter().filter_map(|entry| entry.source.file_name().map(|name| name.to_string_lossy().to_lowercase())).collect::<HashSet<_>>();
    for item in entries {
        let name = item.file_name().to_string_lossy().to_string();
        // Skip staging and shared attachment/config folders.
        if crate::library::is_reserved_name(&name) || state.mod_configs_dir.as_deref() == Some(item.path().as_path()) { continue; }
        let kind = item.metadata()?;
        let is_ba2 = kind.is_file() && Path::new(&name).extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2"));
        if !is_ba2 && !kind.is_dir() { continue; }
        if !known.insert(name.to_lowercase()) { continue; }
        let source = item.path().canonicalize()?;
        let load_order = state.mods.iter().map(|entry| entry.load_order).max().unwrap_or(0) + 1;
        state.mods.push(ModEntry { name, source, enabled: false, load_order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        result.discovered += 1;
    }
    if !was_done && !ini_order.is_empty() {
        let order = ini_order.iter().enumerate().map(|(index, name)| (name.clone(), index)).collect::<HashMap<_, _>>();
        state.mods.sort_by_key(|entry| { let source_name = entry.source.file_name().map(|name| name.to_string_lossy().to_lowercase()); source_name.and_then(|name| order.get(&name).copied()).map(|rank| (0usize, rank, entry.load_order)).unwrap_or((1, usize::MAX, entry.load_order)) });
        for (index, entry) in state.mods.iter_mut().enumerate() { entry.load_order = index + 1; }
    }
    state.managed_source_archive_names = source_names;
    if has_ini { state.initial_ini_import_done = true; }
    Ok(result)
}

fn managed_source_names(mods: &[ModEntry]) -> Vec<String> {
    let mut names = mods.iter().filter(|entry| is_ba2_file(&entry.source)).filter_map(|entry| entry.source.file_name().map(|name| name.to_string_lossy().to_string())).collect::<Vec<_>>();
    names.sort_by_key(|name| name.to_lowercase()); names.dedup_by(|a, b| a.eq_ignore_ascii_case(b)); names
}
/// `text` (a Fallout76Custom.ini) with both archive lists naming `index` and `archive2` at their ends, in that order: names the
/// manager wrote before (aliases or source file names, see [`State::managed_archive_aliases`]) are taken out and every other entry
/// (the game's own, or ones added by hand) keeps its place. Deploy passes the aliases; the sharing export the real file names.
pub fn with_archive_lists(state: &State, text: &str, index: &[String], archive2: &[String]) -> String {
    let current_sources = managed_source_names(&state.mods);
    let old_names = state.managed_archive_aliases.iter().chain(&state.managed_source_archive_names).chain(&current_sources).cloned().collect::<Vec<_>>();
    let update_list = |text: &str, key: &str, desired: &[String]| {
        let mut names = ini_value(text, "Archive", key).unwrap_or_default().split(',').map(str::trim).filter(|name| !name.is_empty() && !old_names.iter().any(|old| old.eq_ignore_ascii_case(name))).map(str::to_string).collect::<Vec<_>>();
        names.retain(|name| !desired.iter().any(|wanted| wanted.eq_ignore_ascii_case(name)));
        names.extend(desired.iter().cloned());
        set_ini_value(text, "Archive", key, &names.join(","))
    };
    update_list(&update_list(text, "sResourceIndexFileList", index), "sResourceArchive2List", archive2)
}
/// Update the manager's archive-list entries and track the names written.
pub fn sync_managed_archive_list(state: &mut State, state_file: &Path) -> Result<()> {
    let index_aliases = ordered_ba2_aliases(&state.mods, ArchiveList::Index);
    let archive2_aliases = ordered_ba2_aliases(&state.mods, ArchiveList::Archive2);
    let aliases = index_aliases.iter().chain(&archive2_aliases).cloned().collect::<Vec<_>>();
    let current_sources = managed_source_names(&state.mods);
    if aliases.is_empty() && state.managed_archive_aliases.is_empty() && current_sources.is_empty() && state.managed_source_archive_names.is_empty() { return Ok(()); }
    let Some(prefix) = state.prefix.as_deref() else { state.managed_archive_aliases = aliases; state.managed_source_archive_names = current_sources; return Ok(()); };
    let path = custom_ini_path(prefix);
    // a Custom.ini that exists but cannot be read as text is never replaced by one holding only the archive lists
    let original = match fs::read(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => anyhow::bail!("{}", tr!("{path} cannot be read ({error}), so its archive lists were not updated", path = path.display(), error)),
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{}", tr!("{path} is not UTF-8 text, so its archive lists were not updated; fix or remove the non-text bytes", path = path.display())))?,
    };
    let updated = with_archive_lists(state, &original, &index_aliases, &archive2_aliases);
    // set_ini_value returns BOM-less, LF-normalized text, so compare against the normalized original;
    // otherwise every CRLF INI (the Proton default) looks "changed" and gets rewritten + backed up on each sync.
    let normalized_original = original.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    if updated != normalized_original {
        backup_ini(&path, &state_file.parent().context("state directory missing")?.join("Backups"))?;
        let normalized = updated.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n"); atomic_write(&path, normalized.as_bytes())?;
    }
    state.managed_archive_aliases = aliases;
    state.managed_source_archive_names = current_sources;
    Ok(())
}

/// Clear the manager's archive-list entries from the active prefix.
pub fn clear_managed_archive_list(state: &mut State, state_file: &Path) -> Result<()> {
    let enabled = state.mods.iter().map(|entry| entry.enabled).collect::<Vec<_>>();
    for entry in &mut state.mods { if is_ba2_file(&entry.source) { entry.enabled = false; } }
    let result = sync_managed_archive_list(state, state_file);
    for (entry, was_enabled) in state.mods.iter_mut().zip(enabled) { entry.enabled = was_enabled; }
    result
}

/// Environment lookup used by discovery; the real one is `std::env::var_os`, tests pass a fixed map.
pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// Find the game installation using the current home directory and process environment.
pub fn discover_game() -> Option<PathBuf> { discover_game_in(BaseDirs::new()?.home_dir(), &|name| std::env::var_os(name)) }

/// Find the game installation using an injected home directory and environment lookup.
pub fn discover_game_in(home: &Path, var: EnvLookup) -> Option<PathBuf> {
    if let Some(value) = var("FALLOUT76_GAME_DIR").or_else(|| var("F76_GAME_DIR")) {
        let path = PathBuf::from(value);
        if let Some(game) = normalize_game_dir(&path) { return Some(game); }
    }
    if let Some((game, _)) = steam_install_in(home, var, LIVE_APP_ID) { return Some(game); }
    let mut candidates = Vec::new();
    for root in steam_roots(home, var) {
        candidates.extend([root.join("steamapps/common/Fallout76"), root.join("steamapps/common/Fallout 76")]);
        for vdf in [root.join("steamapps/libraryfolders.vdf"), root.join("config/libraryfolders.vdf")] {
            if let Ok(text) = fs::read_to_string(vdf) {
                for library in steam_library_paths(&text) { candidates.extend([library.join("steamapps/common/Fallout76"), library.join("steamapps/common/Fallout 76")]); }
            }
        }
    }
    candidates.extend(lutris_game_paths(home));
    candidates.extend(heroic_game_paths(home));
    candidates.extend([home.join("Games/Fallout 76"), home.join("Games/Fallout76"), home.join("Games/Heroic/Fallout 76"), home.join("Games/Heroic/Fallout76"), home.join("Heroic/Fallout 76")]);
    candidates.into_iter().find_map(|path| normalize_game_dir(&path))
}
/// Find the game prefix using the current home directory and process environment.
pub fn discover_prefix() -> Option<PathBuf> { discover_prefix_in(BaseDirs::new()?.home_dir(), &|name| std::env::var_os(name)) }

/// Find the game prefix using an injected home directory and environment lookup.
pub fn discover_prefix_in(home: &Path, var: EnvLookup) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = var("STEAM_COMPAT_DATA_PATH") { candidates.push(normalize_prefix(&PathBuf::from(path))); }
    for env_name in ["WINEPREFIX", "PROTON_PREFIX", "FALLOUT76_PREFIX", "F76_PREFIX"] {
        if let Some(path) = var(env_name) { candidates.push(PathBuf::from(path)); }
    }
    if let Some((_, Some(prefix))) = steam_install_in(home, var, LIVE_APP_ID) { candidates.push(prefix); }
    for root in steam_roots(home, var) { candidates.push(root.join("steamapps/compatdata/1151340/pfx")); }
    for base in heroic_config_roots(home) {
        for parent in [base.join("Prefixes/default"), base.join("Prefixes")] {
            if let Ok(entries) = fs::read_dir(parent) { candidates.extend(entries.filter_map(|entry| entry.ok().map(|e| e.path()))); }
        }
    }
    candidates.extend(heroic_prefixes(home));
    candidates.extend(lutris_prefixes(home));
    for bottles in [home.join(".local/share/bottles/bottles"), home.join(".var/app/com.usebottles.bottles/data/bottles/bottles")] {
        if let Ok(entries) = fs::read_dir(bottles) { candidates.extend(entries.filter_map(|entry| entry.ok().map(|e| e.path()))); }
    }
    candidates.push(home.join(".wine"));
    let mut seen = HashSet::new();
    let candidates = candidates.into_iter().map(|p| normalize_prefix(&p)).filter(|p| seen.insert(p.clone())).collect::<Vec<_>>();
    if let Some(found) = candidates.iter().find(|path| has_fallout_ini_dir(path)).cloned() { return Some(found); }
    candidates.into_iter().find(|path| path.join("drive_c").is_dir())
}
/// Normalize a candidate path to the installation directory if it looks like a game install.
pub fn normalize_game_dir(path: &Path) -> Option<PathBuf> {
    if path.is_file() && path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Fallout76.exe")) { return path.parent().map(Path::to_path_buf); }
    if path.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Data")) && path.is_dir() { return Some(path.to_path_buf()); }
    if path.join("Fallout76.exe").is_file() || path.join("Data").is_dir() { return Some(path.to_path_buf()); }
    None
}
fn normalize_prefix(path: &Path) -> PathBuf {
    if path.join("pfx/drive_c").is_dir() { return path.join("pfx"); }
    path.to_path_buf()
}
fn has_fallout_ini_dir(prefix: &Path) -> bool {
    if prefix.join("Documents/My Games/Fallout 76").is_dir() || prefix.join("drive_c/users/steamuser/Documents/My Games/Fallout 76").is_dir() { return true; }
    fs::read_dir(prefix.join("drive_c/users")).ok().into_iter().flatten().flatten().any(|user| {
        ["Documents/My Games/Fallout 76", "My Documents/My Games/Fallout 76"].iter().any(|suffix| user.path().join(suffix).is_dir())
    })
}
const LIVE_APP_ID: u32 = 1151340;

/// Every Steam library folder: the Steam roots and the libraries their `libraryfolders.vdf` lists, without duplicates.
fn steam_libraries(home: &Path, var: EnvLookup) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    for root in steam_roots(home, var) {
        libraries.push(root.clone());
        for vdf in [root.join("steamapps/libraryfolders.vdf"), root.join("config/libraryfolders.vdf")] {
            if let Ok(text) = fs::read_to_string(vdf) { libraries.extend(steam_library_paths(&text)); }
        }
    }
    // Resolved, because `~/.steam/steam` is usually a symlink and `safe_files` refuses any link in a config path.
    let mut seen = HashSet::new();
    libraries.into_iter().map(|path| path.canonicalize().unwrap_or(path)).filter(|path| seen.insert(path.clone())).collect()
}

/// The `installdir` named in a Steam app manifest (`appmanifest_<id>.acf`), if it names one.
pub(crate) fn manifest_install_dir(manifest: &Path) -> Option<String> { manifest_field(manifest, "installdir") }

/// A top-level `"key" "value"` field of a Steam app manifest, such as `installdir` or `buildid`.
pub(crate) fn manifest_field(manifest: &Path, field: &str) -> Option<String> {
    let text = fs::read_to_string(manifest).ok()?;
    text.lines().find_map(|line| match vdf_quoted_fields(line).as_slice() { [key, value] if key.eq_ignore_ascii_case(field) => Some(value.clone()), _ => None })
}

/// Where Steam installed app `app_id`, found through its app manifest, with its Proton prefix when that exists. The prefix lives in
/// the same library as the game.
pub fn steam_install(app_id: u32) -> Option<(PathBuf, Option<PathBuf>)> { steam_install_in(BaseDirs::new()?.home_dir(), &|name| std::env::var_os(name), app_id) }

/// Find a Steam installation and its optional compatibility prefix for an application ID.
pub fn steam_install_in(home: &Path, var: EnvLookup, app_id: u32) -> Option<(PathBuf, Option<PathBuf>)> {
    steam_libraries(home, var).into_iter().find_map(|library| {
        let steamapps = library.join("steamapps");
        let installdir = manifest_install_dir(&steamapps.join(format!("appmanifest_{app_id}.acf")))?;
        let game = normalize_game_dir(&steamapps.join("common").join(installdir))?;
        let prefix = steamapps.join(format!("compatdata/{app_id}/pfx"));
        Some((game, prefix.join("drive_c").is_dir().then_some(prefix)))
    })
}

fn steam_roots(home: &Path, var: EnvLookup) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for env_name in ["STEAM_DIR", "STEAM_COMPAT_CLIENT_INSTALL_PATH"] {
        if let Some(value) = var(env_name) { roots.push(PathBuf::from(value)); }
    }
    roots.extend([
        home.join(".steam/steam"), home.join(".steam/root"), home.join(".steam/debian-installation"),
        home.join(".local/share/Steam"), home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        home.join("snap/steam/common/.local/share/Steam"), home.join("Steam"),
    ]);
    let mut seen = HashSet::new();
    roots.into_iter().filter(|path| seen.insert(path.clone())).collect()
}
fn steam_library_paths(text: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in text.lines() {
        let fields = vdf_quoted_fields(line);
        if fields.len() < 2 { continue; }
        if fields[0].eq_ignore_ascii_case("path") || (fields[0].parse::<u32>().is_ok() && Path::new(&fields[1]).is_absolute()) {
            let path = PathBuf::from(&fields[1]);
            if path.is_absolute() { paths.push(path); }
        }
    }
    paths
}
pub(crate) fn vdf_quoted_fields(line: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '"' { continue; }
        let mut value = String::new();
        while let Some(next) = chars.next() {
            match next {
                '"' => break,
                '\\' => match chars.next() {
                    Some('\\') => value.push('\\'),
                    Some('"') => value.push('"'),
                    Some(other) => { value.push('\\'); value.push(other); },
                    None => value.push('\\'),
                },
                other => value.push(other),
            }
        }
        result.push(value);
    }
    result
}
fn lutris_config_files(home: &Path) -> Vec<PathBuf> {
    let roots = [home.join(".config/lutris/games"), home.join(".local/share/lutris/games"), home.join(".var/app/net.lutris.Lutris/config/lutris/games")];
    roots.iter().filter_map(|root| fs::read_dir(root).ok()).flatten().filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("yml") || ext.to_string_lossy().eq_ignore_ascii_case("yaml"))).collect()
}
fn yaml_path_value(line: &str, key: &str) -> Option<PathBuf> {
    let (name, value) = line.trim().split_once(':')?;
    if !name.trim().eq_ignore_ascii_case(key) { return None; }
    let value = value.trim().trim_matches(|ch| ch == '\'' || ch == '"');
    if value.is_empty() || value.starts_with('$') || value.starts_with('%') { return None; }
    Some(PathBuf::from(value))
}
fn lutris_game_paths(home: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for config in lutris_config_files(home) {
        let Ok(text) = fs::read_to_string(&config) else { continue };
        if !text.to_lowercase().contains("fallout76") { continue; }
        for line in text.lines() {
            for key in ["exe", "executable"] {
                if let Some(path) = yaml_path_value(line, key) { paths.push(path); }
            }
        }
    }
    paths
}
fn lutris_prefixes(home: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for config in lutris_config_files(home) {
        let Ok(text) = fs::read_to_string(&config) else { continue };
        if !text.to_lowercase().contains("fallout76") { continue; }
        for line in text.lines() { if let Some(path) = yaml_path_value(line, "prefix") { paths.push(path); } }
    }
    paths
}
fn heroic_config_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".config/heroic"), home.join(".config/legendary"),
        home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic"),
        home.join(".var/app/com.heroicgameslauncher.hgl/config/legendary"),
    ]
}
fn json_strings(value: &serde_json::Value, key: &str, strings: &mut Vec<(String, String)>) {
    match value {
        serde_json::Value::Object(object) => for (name, value) in object { json_strings(value, name, strings); },
        serde_json::Value::Array(values) => for value in values { json_strings(value, key, strings); },
        serde_json::Value::String(value) => strings.push((key.to_string(), value.clone())),
        _ => {}
    }
}
fn heroic_json_files(home: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in heroic_config_roots(home) {
        if !root.is_dir() { continue; }
        for entry in walkdir::WalkDir::new(root).max_depth(5).follow_links(false).into_iter().filter_map(|entry| entry.ok()) {
            if entry.file_type().is_file() && entry.path().extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("json")) { files.push(entry.path().to_path_buf()); }
        }
    }
    files
}
fn heroic_game_paths(home: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for file in heroic_json_files(home) {
        if fs::metadata(&file).map(|metadata| metadata.len() > 16 * 1024 * 1024).unwrap_or(true) { continue; }
        let Ok(bytes) = fs::read(&file) else { continue };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
        let mut strings = Vec::new();
        json_strings(&value, "", &mut strings);
        for (_, value) in strings {
            let path = PathBuf::from(value);
            if let Some(game) = normalize_game_dir(&path) { paths.push(game); }
            else if path.is_dir() {
                if let Some(game) = normalize_game_dir(&path.join("Fallout76.exe")) { paths.push(game); }
                if let Some(game) = normalize_game_dir(&path.join("Fallout 76")) { paths.push(game); }
            }
        }
    }
    paths
}
fn heroic_prefixes(home: &Path) -> Vec<PathBuf> {
    let mut prefixes = Vec::new();
    for file in heroic_json_files(home) {
        if fs::metadata(&file).map(|metadata| metadata.len() > 16 * 1024 * 1024).unwrap_or(true) { continue; }
        let Ok(bytes) = fs::read(file) else { continue };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
        let mut strings = Vec::new();
        json_strings(&value, "", &mut strings);
        prefixes.extend(strings.into_iter().filter(|(key, _)| key.to_lowercase().contains("prefix")).map(|(_, value)| PathBuf::from(value)));
    }
    prefixes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    const INI_REL: &str = "Documents/My Games/Fallout 76/Fallout76Custom.ini";

    fn mod_entry(source: PathBuf, enabled: bool, load_order: usize, archive_list: ArchiveList) -> ModEntry {
        ModEntry { name: source.file_name().unwrap().to_string_lossy().into_owned(), source, enabled, load_order, group: None, deploy_name: None, archive_list }
    }
    fn read_lists(prefix: &Path) -> (Option<String>, Option<String>) {
        let text = fs::read_to_string(custom_ini_path(prefix)).unwrap();
        (ini_value(&text, "Archive", "sResourceIndexFileList"), ini_value(&text, "Archive", "sResourceArchive2List"))
    }
    fn backups(state_file: &Path) -> Vec<PathBuf> {
        fs::read_dir(state_file.parent().unwrap().join("Backups")).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default()
    }

    // ---- custom_ini_path / index_file_list_line_chars / normalize_game_dir

    #[test]
    fn custom_ini_path_falls_back_to_the_default_location_when_nothing_exists() {
        let dir = TempDir::new("ini-default");
        assert_eq!(custom_ini_path(dir.path()), dir.path().join(INI_REL));
    }

    #[test]
    fn custom_ini_path_prefers_direct_documents_then_scans_any_wine_user() {
        let dir = TempDir::new("ini-scan");
        let nested = dir.write("drive_c/users/someuser/Documents/My Games/Fallout 76/Fallout76Custom.ini", b"");
        assert_eq!(custom_ini_path(dir.path()), nested, "non-steamuser wine accounts are found");
        let direct = dir.write(INI_REL, b"");
        assert_eq!(custom_ini_path(dir.path()), direct, "direct Documents wins over the scan");
    }

    #[test]
    fn index_file_list_line_chars_counts_characters_not_bytes() {
        let text = "[Archive]\nsResourceIndexFileList=héllo.ba2\n";
        let line = "sResourceIndexFileList=héllo.ba2";
        assert_eq!(index_file_list_line_chars(text), line.chars().count());
        assert_ne!(index_file_list_line_chars(text), line.len());
        assert_eq!(index_file_list_line_chars("[Archive]\nSRESOURCEINDEXFILELIST=x"), "SRESOURCEINDEXFILELIST=x".len(), "key match is case-insensitive");
        assert_eq!(index_file_list_line_chars("[Archive]\nsResourceArchive2List=x\n"), 0);
    }

    #[test]
    fn normalize_game_dir_accepts_install_dir_data_dir_and_exe_but_not_empty_dirs() {
        let dir = TempDir::new("gamedir");
        let install = dir.path().join("Fallout 76");
        fs::create_dir_all(install.join("Data")).unwrap();
        assert_eq!(normalize_game_dir(&install), Some(install.clone()));
        assert_eq!(normalize_game_dir(&install.join("Data")), Some(install.join("Data")));
        let exe = dir.write("Other/Fallout76.exe", b"MZ");
        assert_eq!(normalize_game_dir(&exe), Some(dir.path().join("Other")));
        let empty = dir.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        assert_eq!(normalize_game_dir(&empty), None);
    }

    // ---- bootstrap_ini_mods

    struct Bootstrap { dir: TempDir, data: PathBuf, prefix: PathBuf, state: State }
    fn bootstrap_fixture(ini: &str) -> Bootstrap {
        let dir = TempDir::new("bootstrap");
        let data = dir.path().join("data");
        let prefix = dir.path().join("prefix");
        for name in ["a.ba2", "b.ba2", "c.ba2"] { dir.write(&format!("data/f76manager-mods/{name}"), b"x"); }
        fs::create_dir_all(data.join("f76manager-mods/modx")).unwrap();
        dir.write(&format!("prefix/{INI_REL}"), ini.as_bytes());
        let state = State { prefix: Some(prefix.clone()), ..State::default() };
        Bootstrap { dir, data, prefix, state }
    }
    fn names(state: &State) -> Vec<String> { state.mods.iter().map(|m| m.name.clone()).collect() }

    #[test]
    fn bootstrap_imports_ini_membership_list_assignment_and_order_on_first_run() {
        let mut f = bootstrap_fixture("[Archive]\r\nsResourceIndexFileList=c.ba2, d.ba2,\"a.ba2\"\r\nsResourceArchive2List=B.BA2\r\n");
        let result = bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        assert_eq!((result.imported, result.discovered, result.removed), (3, 1, 0));
        assert_eq!(result.missing, vec!["d.ba2"], "entries without a library file are reported once");
        assert_eq!(names(&f.state), vec!["c.ba2", "a.ba2", "b.ba2", "modx"], "INI order first, undiscovered library entries last");
        assert_eq!(f.state.mods.iter().map(|m| m.load_order).collect::<Vec<_>>(), vec![1, 2, 3, 4]);
        assert_eq!(f.state.mods.iter().map(|m| m.enabled).collect::<Vec<_>>(), vec![true, true, true, false]);
        let lists = f.state.mods.iter().map(|m| m.archive_list).collect::<Vec<_>>();
        assert!(lists == vec![ArchiveList::Index, ArchiveList::Index, ArchiveList::Archive2, ArchiveList::Index], "b.ba2 matched case-insensitively and kept in the Archive2 list");
        assert!(f.state.initial_ini_import_done);
        assert_eq!(f.state.managed_source_archive_names, vec!["c.ba2", "a.ba2", "b.ba2"]);
        let _ = (&f.dir, &f.prefix);
    }

    #[test]
    fn bootstrap_is_idempotent_and_respects_later_user_choices() {
        let mut f = bootstrap_fixture("[Archive]\nsResourceIndexFileList=c.ba2,d.ba2,a.ba2\nsResourceArchive2List=b.ba2\n");
        bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        f.state.mods.iter_mut().find(|m| m.name == "a.ba2").unwrap().enabled = false;
        let second = bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        assert_eq!((second.imported, second.discovered, second.removed, second.missing.len()), (0, 0, 0, 0));
        assert!(!f.state.mods.iter().find(|m| m.name == "a.ba2").unwrap().enabled, "re-running must not re-enable a mod the user disabled");
        assert_eq!(f.state.mods.len(), 4);
    }

    #[test]
    fn bootstrap_drops_mods_whose_library_file_vanished_and_renumbers() {
        let mut f = bootstrap_fixture("[Archive]\nsResourceIndexFileList=c.ba2,a.ba2\nsResourceArchive2List=b.ba2\n");
        bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        fs::remove_file(f.data.join("f76manager-mods/a.ba2")).unwrap();
        let result = bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        assert_eq!(result.removed, 1);
        assert!(f.state.deployment_pending);
        assert_eq!(names(&f.state), vec!["c.ba2", "b.ba2", "modx"]);
        assert_eq!(f.state.mods.iter().map(|m| m.load_order).collect::<Vec<_>>(), vec![1, 2, 3]);
    }

    #[test]
    fn bootstrap_keeps_every_mod_while_the_library_folder_is_missing() {
        let mut f = bootstrap_fixture("[Archive]\nsResourceIndexFileList=c.ba2,a.ba2\nsResourceArchive2List=b.ba2\n");
        bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        let before = names(&f.state);
        let library = f.data.join("f76manager-mods");
        fs::rename(&library, f.dir.path().join("unmounted")).unwrap();
        let result = bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        assert_eq!(result.removed, 0, "an unmounted library drive must not erase the mod list");
        assert_eq!(names(&f.state), before);
    }

    #[test]
    fn bootstrap_without_prefix_still_discovers_library_entries_and_leaves_import_flag_unset() {
        let mut f = bootstrap_fixture("");
        f.state.prefix = None;
        let result = bootstrap_ini_mods(&mut f.state, &f.data).unwrap();
        assert_eq!((result.imported, result.discovered), (0, 4));
        assert!(f.state.mods.iter().all(|m| !m.enabled));
        assert!(!f.state.initial_ini_import_done, "INI import must be retried once a prefix is known");
    }

    // ---- sync_managed_archive_list / clear_managed_archive_list

    struct Sync { dir: TempDir, prefix: PathBuf, state_file: PathBuf, state: State }
    fn sync_fixture(ini: &str) -> Sync {
        let dir = TempDir::new("sync");
        let prefix = dir.path().join("prefix");
        dir.write(&format!("prefix/{INI_REL}"), ini.as_bytes());
        let state_file = dir.path().join("state/state.json");
        let mods = vec![
            mod_entry(dir.write("lib/a.ba2", b"a"), true, 1, ArchiveList::Index),
            mod_entry(dir.write("lib/b.ba2", b"b"), true, 2, ArchiveList::Archive2),
            mod_entry(dir.write("lib/x.ba2", b"x"), false, 3, ArchiveList::Index),
        ];
        let state = State { prefix: Some(prefix.clone()), mods, ..State::default() };
        Sync { dir, prefix, state_file, state }
    }

    #[test]
    fn sync_replaces_managed_source_names_with_aliases_and_keeps_unmanaged_entries_first() {
        let mut f = sync_fixture("[Archive]\r\nsResourceIndexFileList=Vanilla.ba2,a.ba2,Other.ba2\r\n");
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        let (index, archive2) = read_lists(&f.prefix);
        assert_eq!(index.as_deref(), Some("Vanilla.ba2,Other.ba2,f76i1.ba2"));
        assert_eq!(archive2.as_deref(), Some("f76a1.ba2"));
        assert_eq!(f.state.managed_archive_aliases, vec!["f76i1.ba2", "f76a1.ba2"]);
        assert_eq!(f.state.managed_source_archive_names, vec!["a.ba2", "b.ba2", "x.ba2"]);
        let raw = fs::read_to_string(custom_ini_path(&f.prefix)).unwrap();
        assert!(raw.replace("\r\n", "").find(['\r', '\n']).is_none(), "INI must be written with CRLF only");
        let saved = backups(&f.state_file);
        assert_eq!(saved.len(), 1);
        let backup_name = saved[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(backup_name.starts_with("ini-") && backup_name.ends_with("-Fallout76Custom.ini.bak"), "must use the name the Backups pages list: {backup_name}");
        assert!(fs::read_to_string(&saved[0]).unwrap().contains("Vanilla.ba2,a.ba2,Other.ba2"), "backup holds the pre-change INI");
        let _ = &f.dir;
    }

    #[test]
    fn sync_is_a_no_op_when_the_ini_already_matches_even_for_crlf_files() {
        let mut f = sync_fixture("[Archive]\r\nsResourceIndexFileList=Vanilla.ba2\r\n");
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        let after_first = fs::read(custom_ini_path(&f.prefix)).unwrap();
        assert_eq!(backups(&f.state_file).len(), 1);
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        assert_eq!(fs::read(custom_ini_path(&f.prefix)).unwrap(), after_first);
        assert_eq!(backups(&f.state_file).len(), 1, "unchanged syncs must not create more backups");
    }

    #[test]
    fn sync_follows_enable_toggles_and_clear_removes_aliases_but_restores_enabled_flags() {
        let mut f = sync_fixture("[Archive]\nsResourceIndexFileList=Vanilla.ba2\n");
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        f.state.mods[2].enabled = true;
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        assert_eq!(read_lists(&f.prefix).0.as_deref(), Some("Vanilla.ba2,f76i1.ba2,f76i2.ba2"));

        let enabled_before = f.state.mods.iter().map(|m| m.enabled).collect::<Vec<_>>();
        clear_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        let (index, archive2) = read_lists(&f.prefix);
        assert_eq!(index.as_deref(), Some("Vanilla.ba2"));
        assert_eq!(archive2.as_deref(), Some(""));
        assert_eq!(f.state.mods.iter().map(|m| m.enabled).collect::<Vec<_>>(), enabled_before);
        assert!(f.state.managed_archive_aliases.is_empty());

        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        assert_eq!(read_lists(&f.prefix).0.as_deref(), Some("Vanilla.ba2,f76i1.ba2,f76i2.ba2"), "re-deploy restores aliases");
    }

    #[test]
    fn a_custom_ini_that_is_not_text_is_never_replaced_by_the_archive_lists() {
        let mut f = sync_fixture("[Archive]\nsResourceIndexFileList=Vanilla.ba2\n");
        let ini = f.dir.path().join(format!("prefix/{INI_REL}"));
        let bytes = b"[Display]\r\nfGamma=1.0\r\nname=\xff\xfe\r\n[Archive]\r\nsResourceIndexFileList=Vanilla.ba2\r\n".to_vec();
        fs::write(&ini, &bytes).unwrap();
        let error = sync_managed_archive_list(&mut f.state, &f.state_file).unwrap_err().to_string();
        assert!(error.contains("not UTF-8") && error.contains("not updated"), "{error}");
        assert_eq!(fs::read(&ini).unwrap(), bytes, "the file is left exactly as it was");
        assert!(backups(&f.state_file).is_empty());
    }

    #[test]
    fn sync_creates_no_ini_when_nothing_is_managed_and_does_not_touch_disk_without_a_prefix() {
        let dir = TempDir::new("sync-noop");
        let state_file = dir.path().join("state/state.json");
        let prefix = dir.path().join("prefix");
        let mut empty = State { prefix: Some(prefix.clone()), ..State::default() };
        sync_managed_archive_list(&mut empty, &state_file).unwrap();
        assert!(!custom_ini_path(&prefix).exists() && backups(&state_file).is_empty());

        let mut f = sync_fixture("[Archive]\nsResourceIndexFileList=Vanilla.ba2\n");
        f.state.prefix = None;
        sync_managed_archive_list(&mut f.state, &f.state_file).unwrap();
        assert_eq!(f.state.managed_archive_aliases, vec!["f76i1.ba2", "f76a1.ba2"], "aliases are still recorded");
        assert_eq!(fs::read_to_string(f.dir.path().join(format!("prefix/{INI_REL}"))).unwrap(), "[Archive]\nsResourceIndexFileList=Vanilla.ba2\n");
        assert!(backups(&f.state_file).is_empty());
    }

    // ---- section-scoped character count, backup naming

    #[test]
    fn index_file_list_line_chars_only_looks_inside_the_archive_section() {
        let text = "\u{feff}[General]\r\nsResourceIndexFileList=not-this-one.ba2\r\n[Archive]\r\nsResourceIndexFileList=a.ba2\r\n";
        assert_eq!(index_file_list_line_chars(text), "sResourceIndexFileList=a.ba2".len());
        assert_eq!(index_file_list_line_chars("[Other]\nsResourceIndexFileList=x.ba2\n"), 0);
        assert_eq!(index_file_list_line_chars("[archive]\nSRESOURCEINDEXFILELIST=x.ba2\n"), "SRESOURCEINDEXFILELIST=x.ba2".len());
    }

    // ---- discovery with a fake home and a fake environment

    fn env(pairs: &[(&str, &Path)]) -> impl Fn(&str) -> Option<OsString> {
        let map = pairs.iter().map(|(k, v)| (k.to_string(), v.as_os_str().to_owned())).collect::<HashMap<_, _>>();
        move |name| map.get(name).cloned()
    }
    fn make_game(root: &Path) -> PathBuf {
        fs::create_dir_all(root.join("Data")).unwrap();
        fs::write(root.join("Fallout76.exe"), b"MZ").unwrap();
        root.to_path_buf()
    }
    fn make_prefix(root: &Path, with_fallout_docs: bool) -> PathBuf {
        fs::create_dir_all(root.join("drive_c")).unwrap();
        if with_fallout_docs { fs::create_dir_all(root.join("Documents/My Games/Fallout 76")).unwrap(); }
        root.to_path_buf()
    }

    #[test]
    fn game_is_found_in_the_default_steam_library() {
        let home = TempDir::new("game-steam");
        let game = make_game(&home.path().join(".local/share/Steam/steamapps/common/Fallout 76"));
        assert_eq!(discover_game_in(home.path(), &env(&[])), Some(game));
    }

    fn manifest(library: &Path, app_id: u32, installdir: &str) {
        let path = library.join(format!("steamapps/appmanifest_{app_id}.acf"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"{app_id}\"\n\t\"installdir\"\t\t\"{installdir}\"\n}}\n")).unwrap();
    }

    #[test]
    fn the_install_folder_comes_from_the_steam_manifest_even_next_to_an_empty_fallout_76_folder() {
        let home = TempDir::new("game-manifest");
        let steam = home.path().join(".local/share/Steam");
        fs::create_dir_all(steam.join("steamapps/common/Fallout 76")).unwrap();
        let live = make_game(&steam.join("steamapps/common/Fallout76"));
        manifest(&steam, 1151340, "Fallout76");
        fs::create_dir_all(steam.join("steamapps/compatdata/1151340/pfx/drive_c")).unwrap();
        assert_eq!(discover_game_in(home.path(), &env(&[])), Some(live.clone()));
        assert_eq!(steam_install_in(home.path(), &env(&[]), 1151340), Some((live, Some(steam.join("steamapps/compatdata/1151340/pfx")))));
        assert_eq!(steam_install_in(home.path(), &env(&[]), 1836200), None, "no PTS manifest, no PTS install");
    }

    #[test]
    fn a_symlinked_steam_root_yields_paths_without_the_link() {
        let home = TempDir::new("game-steam-link");
        let steam = home.path().join(".local/share/Steam");
        let live = make_game(&steam.join("steamapps/common/Fallout76"));
        manifest(&steam, 1151340, "Fallout76");
        fs::create_dir_all(home.path().join(".steam")).unwrap();
        std::os::unix::fs::symlink(&steam, home.path().join(".steam/steam")).unwrap();
        let (game, _) = steam_install_in(home.path(), &env(&[]), 1151340).unwrap();
        assert_eq!(game, live.canonicalize().unwrap());
        crate::safe_files::Folder::open(&game, false).expect("config access needs a path without links");
    }

    #[test]
    fn the_pts_is_found_in_another_library_with_its_own_prefix() {
        let home = TempDir::new("game-manifest-pts");
        let library = home.path().join("mnt/games/SteamLibrary");
        home.write(".steam/steam/steamapps/libraryfolders.vdf", format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n", library.display()).as_bytes());
        let pts = make_game(&library.join("steamapps/common/Fallout 76 Playtest"));
        manifest(&library, 1836200, "Fallout 76 Playtest");
        assert_eq!(steam_install_in(home.path(), &env(&[]), 1836200), Some((pts, None)), "no prefix until the PTS has been started once");
    }

    #[test]
    fn a_fallout76_folder_is_found_even_without_a_manifest() {
        let home = TempDir::new("game-nospace");
        let live = make_game(&home.path().join(".local/share/Steam/steamapps/common/Fallout76"));
        assert_eq!(discover_game_in(home.path(), &env(&[])), Some(live));
    }

    #[test]
    fn game_is_found_through_libraryfolders_vdf_on_another_drive() {
        let home = TempDir::new("game-vdf");
        let library = home.path().join("mnt/games/SteamLibrary");
        let game = make_game(&library.join("steamapps/common/Fallout 76"));
        home.write(".steam/steam/steamapps/libraryfolders.vdf", format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n", library.display()).as_bytes());
        assert_eq!(discover_game_in(home.path(), &env(&[])), Some(game));
    }

    #[test]
    fn game_env_var_wins_but_an_invalid_one_falls_through() {
        let home = TempDir::new("game-env");
        let steam = make_game(&home.path().join(".local/share/Steam/steamapps/common/Fallout 76"));
        let custom = make_game(&home.path().join("elsewhere/F76"));
        assert_eq!(discover_game_in(home.path(), &env(&[("FALLOUT76_GAME_DIR", &custom)])), Some(custom.clone()));
        assert_eq!(discover_game_in(home.path(), &env(&[("F76_GAME_DIR", &custom)])), Some(custom));
        let bogus = home.path().join("does/not/exist");
        assert_eq!(discover_game_in(home.path(), &env(&[("FALLOUT76_GAME_DIR", &bogus)])), Some(steam));
    }

    #[test]
    fn game_is_found_from_a_lutris_config_and_from_the_games_folder_fallback() {
        let home = TempDir::new("game-lutris");
        let game = make_game(&home.path().join("somewhere/Fallout76"));
        home.write(".config/lutris/games/fallout76-1.yml", format!("name: Fallout 76\ngame:\n  exe: {}/Fallout76.exe\n", game.display()).as_bytes());
        assert_eq!(discover_game_in(home.path(), &env(&[])), Some(game));

        let other = TempDir::new("game-games-dir");
        let fallback = make_game(&other.path().join("Games/Fallout 76"));
        assert_eq!(discover_game_in(other.path(), &env(&[])), Some(fallback));
        assert_eq!(discover_game_in(TempDir::new("game-none").path(), &env(&[])), None);
    }

    #[test]
    fn prefix_is_found_in_the_steam_compatdata_folder() {
        let home = TempDir::new("prefix-steam");
        let prefix = make_prefix(&home.path().join(".local/share/Steam/steamapps/compatdata/1151340/pfx"), true);
        assert_eq!(discover_prefix_in(home.path(), &env(&[])), Some(prefix));
    }

    #[test]
    fn prefix_from_steam_compat_data_path_is_normalized_to_its_pfx_folder() {
        let home = TempDir::new("prefix-compat");
        let compat = home.path().join("compat");
        let pfx = make_prefix(&compat.join("pfx"), true);
        assert_eq!(discover_prefix_in(home.path(), &env(&[("STEAM_COMPAT_DATA_PATH", &compat)])), Some(pfx));
    }

    #[test]
    fn prefix_with_fallout_documents_beats_an_earlier_candidate_that_only_has_drive_c() {
        let home = TempDir::new("prefix-prefer");
        let bare = make_prefix(&home.path().join("bare"), false);
        let real = make_prefix(&home.path().join(".local/share/Steam/steamapps/compatdata/1151340/pfx"), true);
        assert_eq!(discover_prefix_in(home.path(), &env(&[("WINEPREFIX", &bare)])), Some(real));
        let only = TempDir::new("prefix-bare-only");
        let bare = make_prefix(&only.path().join("bare"), false);
        assert_eq!(discover_prefix_in(only.path(), &env(&[("WINEPREFIX", &bare)])), Some(bare), "no candidate has the Fallout folder: first one with drive_c");
    }

    #[test]
    fn prefix_is_found_in_bottles_lutris_and_the_default_wine_prefix() {
        let bottles = TempDir::new("prefix-bottles");
        let bottle = make_prefix(&bottles.path().join(".local/share/bottles/bottles/Fallout"), true);
        assert_eq!(discover_prefix_in(bottles.path(), &env(&[])), Some(bottle));

        let lutris = TempDir::new("prefix-lutris");
        let prefix = make_prefix(&lutris.path().join("games/f76-prefix"), true);
        lutris.write(".config/lutris/games/fallout76-2.yml", format!("name: Fallout76\ngame:\n  prefix: {}\n", prefix.display()).as_bytes());
        assert_eq!(discover_prefix_in(lutris.path(), &env(&[])), Some(prefix));

        let wine = TempDir::new("prefix-wine");
        let default = make_prefix(&wine.path().join(".wine"), false);
        assert_eq!(discover_prefix_in(wine.path(), &env(&[])), Some(default));
        assert_eq!(discover_prefix_in(TempDir::new("prefix-none").path(), &env(&[])), None);
    }

    #[test]
    fn steam_roots_put_environment_overrides_first_and_drop_duplicates() {
        let home = Path::new("/home/test");
        let custom = PathBuf::from("/opt/steam");
        let roots = steam_roots(home, &env(&[("STEAM_DIR", &custom), ("STEAM_COMPAT_CLIENT_INSTALL_PATH", &home.join(".steam/steam"))]));
        assert_eq!(roots[0], custom);
        assert_eq!(roots.iter().filter(|r| **r == home.join(".steam/steam")).count(), 1);
    }

    #[test]
    fn vdf_and_yaml_helpers_parse_the_formats_the_launchers_write() {
        assert_eq!(vdf_quoted_fields("\t\t\"path\"\t\t\"/mnt/a b/Steam\""), vec!["path", "/mnt/a b/Steam"]);
        assert_eq!(vdf_quoted_fields("\"k\" \"C:\\\\Games \\\"x\\\"\""), vec!["k", "C:\\Games \"x\""], "escapes are decoded");
        let vdf = "\"libraryfolders\"\n{\n \"0\"\n {\n  \"path\" \"/a\"\n }\n \"1\"\t\"/b\"\n \"path\" \"relative\"\n}\n";
        assert_eq!(steam_library_paths(vdf), vec![PathBuf::from("/a"), PathBuf::from("/b")], "old numbered format works, relative paths are ignored");
        assert_eq!(yaml_path_value("  exe: '/games/F76/Fallout76.exe'", "exe"), Some(PathBuf::from("/games/F76/Fallout76.exe")));
        assert_eq!(yaml_path_value("  EXE: /x", "exe"), Some(PathBuf::from("/x")));
        assert_eq!(yaml_path_value("  exe: $HOME/x", "exe"), None);
        assert_eq!(yaml_path_value("  exe: ", "exe"), None);
        assert_eq!(yaml_path_value("  prefix: /x", "exe"), None);
    }
}
