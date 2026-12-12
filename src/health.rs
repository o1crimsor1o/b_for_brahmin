//! The health check shown on both Dashboards. Every check lives here and returns plain findings, so the TUI and the GUI always report
//! the same things; the interfaces only choose colors and layout. A finding can name the page where the problem is fixed.

use crate::tr;
use crate::{archive, archive_list_key, ba2, custom_ini_path, deploy, features::Feature, ini_docs::{IniDocs, IniTarget}, ordered_ba2_aliases, validate_relative, ArchiveList, DeployedFile, State};
use std::{collections::HashSet, fs, io, path::Path};

/// Severity of one health finding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Check completed successfully.
    Ok,
    /// Informational finding.
    Info,
    /// Condition that deserves attention.
    Warn,
    /// Problem counted as a health-check error.
    Error,
}
impl Level {
    /// All severity levels in ascending order.
    pub const ALL: [Level; 4] = [Level::Ok, Level::Info, Level::Warn, Level::Error];
    /// Return the short severity label used in output.
    pub fn label(self) -> &'static str { match self { Self::Ok => "OK", Self::Info => "INFO", Self::Warn => "WARN", Self::Error => "ERROR" } }
}

/// Diagnostic result from one manager health check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// Severity of the result.
    pub level: Level,
    /// Short name of the check or issue.
    pub title: String,
    /// Details describing the observed result.
    pub detail: String,
    /// The page where this is looked at or fixed, if there is one.
    pub goto: Option<Feature>,
}
impl Finding {
    pub(crate) fn new(level: Level, title: &str, detail: impl Into<String>) -> Self { Self { level, title: title.to_string(), detail: detail.into(), goto: None } }
    fn go(mut self, feature: Feature) -> Self { self.goto = Some(feature); self }
}

/// How much to check. `Cheap` skips the slow parts (reading every BA2 and comparing archive contents for conflicts), so it can run after
/// every deploy; `Full` is what startup and the refresh button use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan {
    /// Include checks that may read or hash deployed content.
    Full,
    /// Use the lower-cost checks for recurring UI updates.
    Cheap,
}

const MIB: u64 = 1024 * 1024;
const LARGE_BA2_BYTES: u64 = 128 * MIB;
const MAX_BA2_BYTES: u64 = 4 * 1024 * MIB;

/// Return the number of errors and warnings, in that order.
pub fn counts(findings: &[Finding]) -> (usize, usize) {
    (findings.iter().filter(|item| item.level == Level::Error).count(), findings.iter().filter(|item| item.level == Level::Warn).count())
}
/// Format the error and warning totals for display.
pub fn summary(findings: &[Finding]) -> String { let (errors, warnings) = counts(findings); tr!("{errors} error(s), {warnings} warning(s)", errors, warnings) }

/// The findings as text, one per line, and an exit status for scripts: 1 when any is an error, else 0.
pub fn report(findings: &[Finding]) -> (String, i32) {
    let text: String = findings.iter().map(|finding| format!("[{}] {}: {}\n", finding.level.label(), finding.title, finding.detail)).collect();
    let errors = findings.iter().filter(|finding| finding.level == Level::Error).count();
    (text + &summary(findings) + "\n", i32::from(errors > 0))
}

/// Collect health findings for the requested scan depth.
pub fn check(state: &State, state_file: &Path, scan: Scan) -> Vec<Finding> {
    let mut findings = Vec::new();
    environment(state, &mut findings);
    if state.library_dir.is_none() { findings.push(Finding::new(Level::Info, tr!("Library folder"), tr!("Your mods are in {path}, a hidden folder. Settings can move them somewhere easier, such as ~/fo76mods", path = crate::library::mods_dir(state, state_file).display())).go(Feature::Settings)); }
    let waiting = crate::downloads::pending(state);
    if !waiting.is_empty() { findings.push(Finding::new(Level::Info, tr!("Downloads"), crate::downloads::summary(&waiting)).go(Feature::Mods)); }
    if let Some(update) = crate::updates::pending(state) { findings.push(Finding::new(Level::Warn, tr!("Game update"), update.message()).go(Feature::Mods)); }
    mod_library(state, scan, &mut findings);
    deployment(state, &mut findings);
    deployment_sync(state, &mut findings);
    ini_archive_lists(state, &mut findings);
    ini_structure(state, &mut findings);
    profiles(state, &mut findings);
    bundles(state, &mut findings);
    conflicts(state, scan, &mut findings);
    backups(state_file, &mut findings);
    if archive::find_archive_tool().is_none() { findings.push(Finding::new(Level::Info, tr!("7z/RAR imports"), "Optional support unavailable; install 7zz, 7z, or 7za to import these formats")); }
    findings
}

fn environment(state: &State, out: &mut Vec<Finding>) {
    let data = state.data_dir().ok();
    match (&state.game_dir, &data) {
        (None, _) => out.push(Finding::new(Level::Error, tr!("Game install"), "Not found; choose the install folder (--game-dir or FALLOUT76_GAME_DIR in the TUI)")),
        (Some(game), Some(data_dir)) if data_dir.is_dir() => {
            out.push(Finding::new(Level::Ok, tr!("Game Data"), data_dir.display().to_string()));
            let exe = if game.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Data")) { game.parent().unwrap_or(game).join("Fallout76.exe") } else { game.join("Fallout76.exe") };
            if exe.is_file() { out.push(Finding::new(Level::Ok, tr!("Game executable"), "Fallout76.exe is present")); }
            else { out.push(Finding::new(Level::Warn, tr!("Game executable"), format!("Not found at {}; verify the selected install path", exe.display()))); }
        }
        (Some(game), _) => out.push(Finding::new(Level::Error, tr!("Game Data"), format!("Missing under {}", game.display()))),
    }
    match &state.prefix {
        Some(prefix) if prefix.join("drive_c").is_dir() || prefix.join("Documents").is_dir() || prefix.join("My Documents").is_dir() => {
            out.push(Finding::new(Level::Ok, tr!("Wine/Proton prefix"), prefix.display().to_string()));
            let dir = custom_ini_path(prefix).parent().map(Path::to_path_buf).unwrap_or_else(|| prefix.clone());
            let (custom, prefs) = (dir.join("Fallout76Custom.ini").is_file(), dir.join("Fallout76Prefs.ini").is_file());
            if custom || prefs {
                let present = [custom.then_some("Custom.ini"), prefs.then_some("Prefs.ini")].into_iter().flatten().collect::<Vec<_>>().join(" and ");
                out.push(Finding::new(Level::Ok, tr!("INI files"), format!("{present} present in {}", dir.display())).go(Feature::IniEditor));
            } else { out.push(Finding::new(Level::Info, tr!("INI files"), format!("None created yet; expected under {}", dir.display())).go(Feature::IniEditor)); }
        }
        Some(prefix) => out.push(Finding::new(Level::Error, tr!("Wine/Proton prefix"), format!("Prefix is missing drive_c: {}", prefix.display()))),
        None => out.push(Finding::new(Level::Warn, tr!("Wine/Proton prefix"), "Not found; choose a prefix (--prefix or WINEPREFIX in the TUI) to enable INI management")),
    }
}

fn mod_library(state: &State, scan: Scan, out: &mut Vec<Finding>) {
    let (mut missing, mut empty, mut linked, mut invalid) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut large, mut loose_files) = (0usize, 0usize);
    for entry in &state.mods {
        if !entry.source.exists() { missing.push(entry.name.clone()); continue; }
        if entry.source.is_file() {
            if !entry.source.extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("ba2")) { missing.push(format!("{} (unsupported file source)", entry.name)); continue; }
            match fs::metadata(&entry.source) {
                Ok(metadata) if metadata.len() > MAX_BA2_BYTES => invalid.push(tr!("{name} (over 4 GiB safety limit)", name = entry.name)),
                Ok(metadata) if metadata.len() > LARGE_BA2_BYTES => large += 1,
                Ok(_) if scan == Scan::Cheap => {}
                Ok(_) => if ba2::list(&entry.source).is_err() { invalid.push(entry.name.clone()); },
                Err(_) => invalid.push(entry.name.clone()),
            }
            continue;
        }
        if !entry.source.is_dir() { missing.push(tr!("{name} (not a file or directory)", name = entry.name)); continue; }
        let root = if entry.source.join("Data").is_dir() { entry.source.join("Data") } else { entry.source.clone() };
        let mut files = 0usize;
        for walked in walkdir::WalkDir::new(&root).follow_links(false) {
            match walked {
                Ok(file) if file.file_type().is_symlink() => { linked.push(entry.name.clone()); break; }
                Ok(file) if file.file_type().is_file() => files += 1,
                Ok(_) => {}
                Err(_) => { linked.push(entry.name.clone()); break; }
            }
        }
        if files == 0 && !linked.contains(&entry.name) { empty.push(entry.name.clone()); }
        loose_files += files;
    }
    if missing.is_empty() { out.push(Finding::new(Level::Ok, tr!("Mod sources"), format!("{} mod(s) found; {loose_files} loose file(s)", state.mods.len())).go(Feature::Mods)); }
    else { out.push(Finding::new(Level::Error, tr!("Mod sources"), format!("Missing or unsupported: {}", missing.join(", "))).go(Feature::Mods)); }
    if !invalid.is_empty() { out.push(Finding::new(Level::Error, tr!("BA2 archives"), format!("Unreadable/invalid: {}", invalid.join(", "))).go(Feature::Mods)); }
    if large > 0 { out.push(Finding::new(Level::Info, tr!("BA2 archives"), format!("{large} large archive(s) were size-checked but not fully parsed during the quick health refresh")).go(Feature::Mods)); }
    if scan == Scan::Cheap { out.push(Finding::new(Level::Info, tr!("BA2 archives"), "Archive contents were not re-read in this quick check; refresh the health check for a full scan").go(Feature::Mods)); }
    if !empty.is_empty() { out.push(Finding::new(Level::Warn, tr!("Empty mods"), empty.join(", ")).go(Feature::Mods)); }
    if !linked.is_empty() { out.push(Finding::new(Level::Error, tr!("Mod links or scan errors"), linked.join(", ")).go(Feature::Mods)); }
    if state.mods.is_empty() { out.push(Finding::new(Level::Info, tr!("Mod library"), "No mods imported yet")); }
    else if state.mods.iter().all(|entry| !entry.enabled) { out.push(Finding::new(Level::Info, tr!("Enabled mods"), "All mods are disabled").go(Feature::Mods)); }
    let mut orders = HashSet::new();
    let duplicates = state.mods.iter().filter(|entry| !orders.insert(entry.load_order)).count();
    if duplicates > 0 { out.push(Finding::new(Level::Warn, tr!("Load order"), format!("{duplicates} duplicate position(s) detected")).go(Feature::Mods)); }
}

/// Are the files the manager deployed still there and untouched?
fn deployment(state: &State, out: &mut Vec<Finding>) {
    if state.deployed_files.is_empty() { out.push(Finding::new(Level::Info, tr!("Deployment"), tr!("No manager-owned files are currently tracked"))); return; }
    let Some(data_dir) = state.data_dir().ok().filter(|dir| dir.is_dir()) else {
        out.push(Finding::new(Level::Warn, tr!("Deployment"), tr!("Cannot check deployed files until the game Data directory is available")));
        return;
    };
    let (mut missing, mut modified) = (0usize, 0usize);
    for deployed in &state.deployed_files {
        if validate_relative(&deployed.path).is_err() { modified += 1; continue; }
        match fs::symlink_metadata(deploy::target_of(&data_dir, &deployed.path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing += 1,
            Err(_) => modified += 1,
            Ok(_) if deploy::verify_deployed(&data_dir, deployed).is_err() => modified += 1,
            Ok(_) => {}
        }
    }
    // a linked file whose library copy changed since it was deployed: something (a game update, "verify files", another tool) wrote
    // through the link into the library
    let written: Vec<&DeployedFile> = state.deployed_files.iter().filter(|deployed| deployed.symlink_target.as_deref().is_some_and(|source| deploy::source_changed(source, deployed) && !state.attached_files.values().flatten().any(|file| file.source.canonicalize().ok().as_deref() == Some(source)))).collect();
    if let Some(first) = written.first() {
        out.push(Finding::new(Level::Warn, tr!("Library files"), tr!("{count} library file(s) changed while linked into the game, such as {path}. If you did not edit them, a game update or another program wrote through the link; reinstall that mod", count = written.len(), path = first.path.display())).go(Feature::Mods));
    }
    if missing == 0 && modified == 0 { out.push(Finding::new(Level::Ok, tr!("Deployment"), tr!("{deployed_files} tracked file(s) present and unchanged", deployed_files = state.deployed_files.len())).go(Feature::Mods)); }
    else { out.push(Finding::new(Level::Error, tr!("Deployment"), tr!("{missing} missing and {modified} changed/unsafe file(s); undeploy will protect changed files", missing, modified)).go(Feature::Mods)); }
}

/// Does the game's Data folder match what the enabled mods ask for? (A dry run of deploy.)
fn deployment_sync(state: &State, out: &mut Vec<Finding>) {
    if state.deployed_files.is_empty() && state.mods.iter().all(|entry| !entry.enabled) { return; }
    match deploy::preview(state) {
        Err(error) => out.push(Finding::new(Level::Warn, tr!("Deployment sync"), format!("Could not compare the mods with the game folder: {error:#}")).go(Feature::Mods)),
        Ok(preview) if preview.is_empty() && !state.deployment_pending => out.push(Finding::new(Level::Ok, tr!("Deployment sync"), format!("The game Data folder matches the enabled mods ({} file(s))", state.deployed_files.len())).go(Feature::Mods)),
        Ok(preview) if preview.is_empty() => out.push(Finding::new(Level::Warn, tr!("Deployment sync"), "Changes are queued; deploy to apply them").go(Feature::Mods)),
        Ok(preview) => out.push(Finding::new(Level::Warn, tr!("Deployment sync"), format!("Deploy needed: {}", preview.summary())).go(Feature::Mods)),
    }
}

fn is_manager_alias(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.strip_suffix(".ba2").and_then(|stem| stem.strip_prefix("f76i").or_else(|| stem.strip_prefix("f76a"))).is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}
fn list_entries(value: Option<String>) -> Vec<String> { value.map(|text| text.split(',').map(|part| part.trim().trim_matches('"').to_string()).filter(|part| !part.is_empty()).collect()).unwrap_or_default() }
fn contains_ignoring_case(list: &[String], name: &str) -> bool { list.iter().any(|entry| entry.eq_ignore_ascii_case(name)) }

/// Do the INI archive lists name exactly the archives the enabled mods should register?
fn ini_archive_lists(state: &State, out: &mut Vec<Finding>) {
    let Some(prefix) = state.prefix.as_deref() else { return };
    let docs = IniDocs::load(prefix);
    let (mut missing, mut stale, mut direct) = (Vec::new(), Vec::new(), Vec::new());
    let mut expected_total = 0usize;
    for list in [ArchiveList::Index, ArchiveList::Archive2] {
        let key = archive_list_key(list);
        let entries = list_entries(docs.get(IniTarget::Custom, "Archive", key));
        let expected = ordered_ba2_aliases(&state.mods, list);
        expected_total += expected.len();
        for alias in &expected { if !contains_ignoring_case(&entries, alias) { missing.push(format!("{alias} ({key})")); } }
        for entry in &entries {
            let ours = is_manager_alias(entry) || contains_ignoring_case(&state.managed_archive_aliases, entry);
            if ours && !contains_ignoring_case(&expected, entry) { stale.push(format!("{entry} ({key})")); }
            if contains_ignoring_case(&state.managed_source_archive_names, entry) { direct.push(entry.clone()); }
        }
    }
    let go = |finding: Finding| finding.go(Feature::Mods);
    if !missing.is_empty() { out.push(go(Finding::new(Level::Warn, tr!("INI archive lists"), format!("Enabled archives are not registered in Fallout76Custom.ini: {}. Deploy to add them", missing.join(", "))))); }
    if !stale.is_empty() { out.push(go(Finding::new(Level::Warn, tr!("INI archive lists"), format!("Fallout76Custom.ini still lists archives that are no longer enabled: {}. Deploy to remove them", stale.join(", "))))); }
    if !direct.is_empty() { out.push(go(Finding::new(Level::Info, tr!("INI archive lists"), format!("Library file names are listed directly: {}. Deploy replaces them with the numbered aliases", direct.join(", "))))); }
    if missing.is_empty() && stale.is_empty() && direct.is_empty() {
        let detail = if expected_total == 0 { tr!("No managed archives are listed").to_string() } else { tr!("The INI lists all {expected_total} enabled archive alias(es) and nothing stale", expected_total) };
        out.push(go(Finding::new(Level::Ok, tr!("INI archive lists"), detail)));
    }
}

/// Problems in INI text that make this manager's edits silently not apply: it edits the first section and the first key it finds.
pub fn ini_problems(text: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut sections: Vec<(String, usize)> = Vec::new();
    let mut keys: std::collections::HashMap<(usize, String), usize> = std::collections::HashMap::new();
    for (index, raw) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let (number, line) = (index + 1, raw.trim());
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') { continue; }
        if line.starts_with('[') {
            if !line.ends_with(']') { problems.push(format!("line {number} has a section header without a closing bracket")); continue; }
            let name = line[1..line.len() - 1].trim().to_string();
            if let Some((_, first)) = sections.iter().find(|(existing, _)| existing.eq_ignore_ascii_case(&name)) { problems.push(format!("[{name}] appears twice (lines {first} and {number}); only the first is edited")); }
            sections.push((name, number));
            continue;
        }
        let Some((key, _)) = line.split_once('=') else { problems.push(format!("line {number} is not a key=value line")); continue };
        let Some(section) = sections.len().checked_sub(1) else { problems.push(tr!("line {number} is before the first section and is ignored", number)); continue };
        let key = key.trim().to_ascii_lowercase();
        if let Some(first) = keys.insert((section, key.clone()), number) { problems.push(tr!("{key} is set twice in [{section}] (lines {first} and {number}); only the first is edited", key, first, number, section = sections[section].0)); }
    }
    problems
}

/// Is each INI file readable text, and free of the structure problems above?
fn ini_structure(state: &State, out: &mut Vec<Finding>) {
    let Some(prefix) = state.prefix.as_deref() else { return };
    let mut found = Vec::new();
    let mut checked = 0usize;
    for name in ["Fallout76Custom.ini", "Fallout76Prefs.ini"] {
        let path = custom_ini_path(prefix).with_file_name(name);
        let Ok(bytes) = fs::read(&path) else { continue };
        checked += 1;
        match String::from_utf8(bytes) {
            Err(_) => found.push((Level::Error, tr!("{name} is not valid UTF-8 text; changes to it are refused so it is not overwritten", name))),
            Ok(text) => {
                let problems = ini_problems(&text);
                for problem in problems.iter().take(3) { found.push((Level::Warn, format!("{name}: {problem}"))); }
                if problems.len() > 3 { found.push((Level::Warn, tr!("{name}: and {problems} more", name, problems = problems.len() - 3))); }
            }
        }
    }
    if checked == 0 { return; }
    if found.is_empty() { out.push(Finding::new(Level::Ok, tr!("INI structure"), format!("{checked} INI file(s) parse cleanly")).go(Feature::IniEditor)); return; }
    let level = if found.iter().any(|(level, _)| *level == Level::Error) { Level::Error } else { Level::Warn };
    out.push(Finding::new(level, tr!("INI structure"), found.into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("; ")).go(Feature::IniEditor));
}

fn bundles(state: &State, out: &mut Vec<Finding>) {
    if state.bundles.is_empty() { return; }
    let problems = crate::bundles::problems(state);
    if problems.is_empty() { out.push(Finding::new(Level::Ok, tr!("Bundles"), tr!("{bundles} bundle(s), all up to date", bundles = state.bundles.len()))); }
    for problem in problems { out.push(Finding::new(Level::Warn, tr!("Bundles"), problem).go(Feature::Bundles)); }
}

fn profiles(state: &State, out: &mut Vec<Finding>) {
    let known = state.mods.iter().map(|entry| entry.name.as_str()).collect::<HashSet<_>>();
    let stale = state.profiles.iter().filter(|profile| profile.enabled.iter().any(|name| !known.contains(name.as_str()))).count();
    if stale > 0 { out.push(Finding::new(Level::Warn, tr!("Profiles"), tr!("{stale} profile(s) refer to removed mods", stale)).go(Feature::Profiles)); }
}

fn conflicts(state: &State, scan: Scan, out: &mut Vec<Finding>) {
    if scan == Scan::Cheap { return; }
    let large = state.mods.iter().filter(|entry| entry.enabled && entry.source.is_file()).any(|entry| fs::metadata(&entry.source).map(|metadata| metadata.len() > LARGE_BA2_BYTES).unwrap_or(false));
    if large { out.push(Finding::new(Level::Info, tr!("Conflict scan"), "Skipped BA2-contained path comparison for large archive(s); use the Conflicts page for a full scan").go(Feature::Conflicts)); return; }
    match deploy::analyze_conflicts(&state.mods) {
        Ok(found) => {
            let (real, harmless) = deploy::conflict_counts(&found);
            let finding = match (real, harmless) {
                (0, 0) => Finding::new(Level::Ok, tr!("Conflicts"), tr!("No overlapping enabled mod paths detected")),
                (0, harmless) => Finding::new(Level::Ok, tr!("Conflicts"), tr!("No conflicts; {harmless} overlapping path(s) hold identical copies, which is harmless", harmless)),
                (real, 0) => Finding::new(Level::Warn, tr!("Conflicts"), tr!("{real} overlapping path(s) with different contents; inspect the Conflicts page", real)),
                (real, harmless) => Finding::new(Level::Warn, tr!("Conflicts"), tr!("{real} overlapping path(s) with different contents ({harmless} more are identical and harmless); inspect the Conflicts page", real, harmless)),
            };
            out.push(finding.go(Feature::Conflicts));
        }
        Err(error) => out.push(Finding::new(Level::Warn, tr!("Conflict scan"), format!("Could not complete: {error:#}")).go(Feature::Conflicts)),
    }
}

fn backups(state_file: &Path, out: &mut Vec<Finding>) {
    let count = state_file.parent().map(|parent| parent.join("Backups")).filter(|path| path.is_dir())
        .map(|path| walkdir::WalkDir::new(path).follow_links(false).into_iter().filter_map(|entry| entry.ok()).filter(|entry| entry.file_type().is_file()).count()).unwrap_or(0);
    let usage = deploy::backup_usage(state_file);
    let parts = usage.parts.iter().map(|(kind, size)| format!("{kind} {}", crate::library::format_size(*size))).collect::<Vec<_>>().join(", ");
    if usage.total > deploy::BACKUP_WARNING_BYTES {
        out.push(Finding::new(Level::Warn, tr!("Backups"), tr!("{count} backup file(s) use {size} ({parts}), over the 60 GB limit; delete old ones on the Backups page", count, size = crate::library::format_size(usage.total), parts)).go(Feature::Backups));
    } else {
        out.push(Finding::new(Level::Info, tr!("Backups"), tr!("{count} backup file(s), {size}", count, size = crate::library::format_size(usage.total))).go(Feature::Backups));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ModEntry};
    use std::path::PathBuf;

    struct Env { dir: TempDir, state: State, state_file: PathBuf }
    fn env() -> Env {
        let dir = TempDir::new("health");
        fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        fs::write(dir.path().join("game/Fallout76.exe"), b"MZ").unwrap();
        fs::create_dir_all(dir.path().join("prefix/drive_c")).unwrap();
        let state = State { game_dir: Some(dir.path().join("game")), prefix: Some(dir.path().join("prefix")), ..State::default() };
        let state_file = dir.path().join("state/state.json");
        Env { dir, state, state_file }
    }
    impl Env {
        fn check(&self, scan: Scan) -> Vec<Finding> { check(&self.state, &self.state_file, scan) }
        fn full(&self) -> Vec<Finding> { self.check(Scan::Full) }
        fn loose(&mut self, name: &str, files: &[(&str, &str)]) {
            for (relative, contents) in files { self.dir.write(&format!("lib/{name}/{relative}"), contents.as_bytes()); }
            let order = self.state.mods.len() + 1;
            self.state.mods.push(ModEntry { name: name.into(), source: self.dir.path().join("lib").join(name), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        fn ba2_bytes(&mut self, name: &str, bytes: &[u8]) {
            let source = self.dir.write(&format!("lib/{name}.ba2"), bytes);
            let order = self.state.mods.len() + 1;
            self.state.mods.push(ModEntry { name: format!("{name}.ba2"), source, enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        fn real_ba2(&mut self, name: &str, inner: &str) {
            self.dir.write(&format!("pack-{name}/{inner}"), name.as_bytes());
            fs::create_dir_all(self.dir.path().join("lib")).unwrap();
            ba2::pack(&self.dir.path().join(format!("pack-{name}")), Some(&self.dir.path().join(format!("lib/{name}.ba2"))), None).unwrap();
            let order = self.state.mods.len() + 1;
            self.state.mods.push(ModEntry { name: format!("{name}.ba2"), source: self.dir.path().join(format!("lib/{name}.ba2")), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        fn deploy(&mut self) { deploy::deploy(&mut self.state, &self.state_file).unwrap(); }
        fn ini(&self, name: &str, text: &str) { let path = custom_ini_path(self.state.prefix.as_ref().unwrap()).with_file_name(name); fs::create_dir_all(path.parent().unwrap()).unwrap(); fs::write(path, text).unwrap(); }
    }
    fn titled<'a>(findings: &'a [Finding], title: &str) -> Vec<&'a Finding> { findings.iter().filter(|item| item.title == title).collect() }
    fn one<'a>(findings: &'a [Finding], title: &str) -> &'a Finding { let found = titled(findings, title); assert_eq!(found.len(), 1, "expected one '{title}' finding in {findings:#?}"); found[0] }

    // ---- basics

    #[test]
    fn levels_have_labels_and_the_summary_counts_errors_and_warnings() {
        assert_eq!(Level::ALL.map(Level::label), ["OK", "INFO", "WARN", "ERROR"]);
        let findings = vec![Finding::new(Level::Error, "a", ""), Finding::new(Level::Warn, "b", ""), Finding::new(Level::Warn, "c", ""), Finding::new(Level::Ok, "d", ""), Finding::new(Level::Info, "e", "")];
        assert_eq!(counts(&findings), (1, 2));
        assert_eq!(summary(&findings), "1 error(s), 2 warning(s)");
        assert_eq!(summary(&[]), "0 error(s), 0 warning(s)");
    }

    #[test]
    fn an_empty_default_state_is_checked_without_trouble_and_reports_what_is_missing() {
        let dir = TempDir::new("health-empty");
        let findings = check(&State::default(), &dir.path().join("state/state.json"), Scan::Full);
        assert_eq!(one(&findings, "Game install").level, Level::Error);
        assert_eq!(one(&findings, "Wine/Proton prefix").level, Level::Warn);
        assert_eq!(one(&findings, "Mod library").level, Level::Info);
        assert!(titled(&findings, "Deployment sync").is_empty() && titled(&findings, "INI archive lists").is_empty() && titled(&findings, "INI structure").is_empty(), "nothing to compare yet");
    }

    // ---- environment

    #[test]
    fn a_healthy_setup_reports_ok_for_the_game_and_the_prefix() {
        let f = env();
        f.ini("Fallout76Custom.ini", "[Archive]\r\n");
        let findings = f.full();
        for title in ["Game Data", "Game executable", "Wine/Proton prefix", "INI files"] { assert_eq!(one(&findings, title).level, Level::Ok, "{title}"); }
        assert!(one(&findings, "INI files").detail.contains("Custom.ini present"));
        assert_eq!(one(&findings, "INI files").goto, Some(Feature::IniEditor));
    }

    #[test]
    fn game_and_prefix_problems_are_reported_at_the_right_level() {
        let mut f = env();
        fs::remove_file(f.dir.path().join("game/Fallout76.exe")).unwrap();
        assert_eq!(one(&f.full(), "Game executable").level, Level::Warn);
        f.state.game_dir = Some(f.dir.path().join("nowhere"));
        assert_eq!(one(&f.full(), "Game Data").level, Level::Error);
        f.state.game_dir = Some(f.dir.path().join("game/Data"));
        fs::write(f.dir.path().join("game/Fallout76.exe"), b"MZ").unwrap();
        assert_eq!(one(&f.full(), "Game executable").level, Level::Ok, "choosing the Data folder itself still finds the exe next to it");
        f.state.prefix = Some(f.dir.path().join("not-a-prefix"));
        assert_eq!(one(&f.full(), "Wine/Proton prefix").level, Level::Error);
        assert_eq!(one(&env().full(), "INI files").level, Level::Info, "no INI files yet is not a problem");
    }

    // ---- mod library

    #[test]
    fn mod_sources_are_checked_for_missing_empty_and_linked_mods() {
        let mut f = env();
        f.loose("Good", &[("a.txt", "a")]);
        assert_eq!(one(&f.full(), "Mod sources").level, Level::Ok);
        f.state.mods.push(ModEntry { name: "Gone".into(), source: f.dir.path().join("lib/Gone"), enabled: true, load_order: 2, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        let findings = f.full();
        assert_eq!(one(&findings, "Mod sources").level, Level::Error);
        assert!(one(&findings, "Mod sources").detail.contains("Gone"));
        fs::create_dir_all(f.dir.path().join("lib/Hollow")).unwrap();
        f.state.mods.push(ModEntry { name: "Hollow".into(), source: f.dir.path().join("lib/Hollow"), enabled: true, load_order: 3, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert_eq!(one(&f.full(), "Empty mods").detail, "Hollow");
        #[cfg(unix)]
        {
            f.loose("Linked", &[("real.txt", "r")]);
            std::os::unix::fs::symlink("/etc/hostname", f.dir.path().join("lib/Linked/evil")).unwrap();
            assert!(one(&f.full(), "Mod links or scan errors").detail.contains("Linked"));
        }
    }

    #[test]
    fn a_library_file_written_through_its_game_link_is_reported() {
        let mut f = env();
        f.state.virtual_mode = true;
        f.loose("Rocks", &[("Meshes/rock.nif", "mesh")]);
        f.deploy();
        assert!(titled(&f.full(), "Library files").is_empty());
        // something opens the game's file for writing: the write lands in the library copy
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(f.dir.path().join("game/Data/Meshes/rock.nif"), "patched by an update").unwrap();
        let findings = f.full(); let found = one(&findings, "Library files");
        assert!(found.level == Level::Warn && found.detail.contains("Meshes/rock.nif"), "{found:?}");
    }

    #[test]
    fn the_report_for_scripts_lists_every_finding_and_fails_only_on_errors() {
        let ok = vec![Finding::new(Level::Ok, "Game Data", "/games/Data"), Finding::new(Level::Warn, "Downloads", "2 new")];
        let (text, status) = report(&ok);
        assert!(text.contains("[OK] Game Data: /games/Data\n") && text.contains("[WARN] Downloads: 2 new") && text.ends_with("0 error(s), 1 warning(s)\n"), "{text}");
        assert_eq!(status, 0, "warnings do not fail");
        assert_eq!(report(&[Finding::new(Level::Error, "Game install", "Not found")]).1, 1);
    }

    #[test]
    fn archives_are_validated_in_a_full_scan_and_only_size_checked_in_a_quick_one() {
        let mut f = env();
        f.real_ba2("good", "Interface/a.txt");
        f.ba2_bytes("broken", b"this is not a BA2 archive");
        let full = f.full();
        assert!(one(&full, "BA2 archives").detail.contains("broken.ba2") && !one(&full, "BA2 archives").detail.contains("good.ba2"));
        assert_eq!(one(&full, "BA2 archives").level, Level::Error);
        let cheap = f.check(Scan::Cheap);
        assert!(titled(&cheap, "BA2 archives").iter().all(|item| item.level == Level::Info), "a quick check does not parse archives: {cheap:#?}");
        assert!(titled(&cheap, "BA2 archives").iter().any(|item| item.detail.contains("not re-read")));
    }

    #[test]
    fn library_state_and_duplicate_load_orders_are_noticed() {
        let mut f = env();
        f.loose("A", &[("a.txt", "a")]);
        f.loose("B", &[("b.txt", "b")]);
        f.state.mods[1].load_order = 1;
        assert!(one(&f.full(), "Load order").detail.contains("1 duplicate"));
        for entry in &mut f.state.mods { entry.enabled = false; }
        assert_eq!(one(&f.full(), "Enabled mods").level, Level::Info);
    }

    // ---- deployment and sync

    #[test]
    fn tracked_files_are_verified_and_a_hand_edit_is_an_error() {
        let mut f = env();
        f.state.virtual_mode = false;
        f.loose("A", &[("a.txt", "original")]);
        assert_eq!(one(&f.full(), "Deployment").level, Level::Info, "nothing deployed yet");
        f.deploy();
        assert_eq!(one(&f.full(), "Deployment").level, Level::Ok);
        fs::write(f.dir.path().join("game/Data/a.txt"), "edited").unwrap();
        let findings = f.full();
        assert_eq!(one(&findings, "Deployment").level, Level::Error);
        assert!(one(&findings, "Deployment").detail.contains("1 changed"));
        fs::remove_file(f.dir.path().join("game/Data/a.txt")).unwrap();
        assert!(one(&f.full(), "Deployment").detail.contains("1 missing"));
    }

    #[test]
    fn deployment_sync_says_when_a_deploy_is_needed_and_when_everything_matches() {
        let mut f = env();
        f.loose("A", &[("a.txt", "a")]);
        let before = f.full();
        assert_eq!(one(&before, "Deployment sync").level, Level::Warn);
        assert!(one(&before, "Deployment sync").detail.contains("1 to add"), "{:?}", one(&before, "Deployment sync"));
        assert_eq!(one(&before, "Deployment sync").goto, Some(Feature::Mods));
        f.deploy();
        assert_eq!(one(&f.full(), "Deployment sync").level, Level::Ok);
        f.state.mods[0].enabled = false;
        assert!(one(&f.full(), "Deployment sync").detail.contains("1 to remove"));
        f.state.mods[0].enabled = true;
        f.state.deployment_pending = true;
        assert_eq!(one(&f.full(), "Deployment sync").detail, "Changes are queued; deploy to apply them");
    }

    #[test]
    fn deployment_sync_reports_a_mod_it_cannot_plan_instead_of_failing() {
        let mut f = env();
        f.loose("A", &[("a.txt", "a")]);
        fs::remove_dir_all(f.dir.path().join("lib/A")).unwrap();
        let findings = f.full();
        assert!(one(&findings, "Deployment sync").detail.starts_with("Could not compare"), "{:?}", one(&findings, "Deployment sync"));
    }

    // ---- INI archive lists

    #[test]
    fn the_ini_archive_lists_are_compared_with_the_aliases_the_enabled_archives_need() {
        let mut f = env();
        f.real_ba2("one", "a.txt");
        f.real_ba2("two", "b.txt");
        let before = f.full();
        assert_eq!(one(&before, "INI archive lists").level, Level::Warn);
        assert!(one(&before, "INI archive lists").detail.contains("f76i1.ba2 (sResourceIndexFileList)") && one(&before, "INI archive lists").detail.contains("f76i2.ba2"), "{:?}", one(&before, "INI archive lists"));
        f.deploy();
        let after = f.full();
        assert_eq!(one(&after, "INI archive lists").level, Level::Ok);
        assert!(one(&after, "INI archive lists").detail.contains("all 2 enabled archive alias"));
        f.state.mods[1].enabled = false;
        let stale = f.full();
        assert_eq!(one(&stale, "INI archive lists").level, Level::Warn);
        assert!(one(&stale, "INI archive lists").detail.contains("no longer enabled: f76i2.ba2"), "{:?}", one(&stale, "INI archive lists"));
    }

    #[test]
    fn library_file_names_listed_directly_are_only_a_note_and_a_missing_prefix_skips_the_check() {
        let mut f = env();
        f.real_ba2("one", "a.txt");
        f.deploy();
        f.ini("Fallout76Custom.ini", "[Archive]\r\nsResourceIndexFileList=f76i1.ba2,one.ba2\r\n");
        let findings = f.full();
        let direct = titled(&findings, "INI archive lists").into_iter().find(|item| item.level == Level::Info).expect("a note");
        assert!(direct.detail.contains("one.ba2"));
        f.state.prefix = None;
        assert!(titled(&f.full(), "INI archive lists").is_empty());
    }

    #[test]
    fn manager_alias_names_are_recognised_exactly() {
        for yes in ["f76i1.ba2", "F76A12.BA2", "f76i100.ba2"] { assert!(is_manager_alias(yes), "{yes}"); }
        for no in ["f76i.ba2", "f76x1.ba2", "f76i1.esp", "mymod.ba2", "f76i1a.ba2"] { assert!(!is_manager_alias(no), "{no}"); }
    }

    // ---- INI structure

    #[test]
    fn ini_problems_finds_the_mistakes_that_make_edits_not_apply() {
        assert!(ini_problems("[A]\nk=v\n; comment\n# another\n\n[B]\nk=v\n").is_empty(), "the same key in different sections is fine");
        assert!(ini_problems("\u{feff}[A]\r\nk=v\r\n").is_empty(), "BOM and CRLF are fine");
        let problems = ini_problems("stray=1\n[A]\nk=1\nK = 2\njunk line\n[Broken\n[a]\nz=1\n");
        assert_eq!(problems.len(), 5, "{problems:#?}");
        assert!(problems[0].contains("line 1") && problems[0].contains("before the first section"));
        assert!(problems.iter().any(|p| p.contains("k is set twice in [A]") && p.contains("lines 3 and 4")));
        assert!(problems.iter().any(|p| p.contains("line 5 is not a key=value line")));
        assert!(problems.iter().any(|p| p.contains("line 6") && p.contains("closing bracket")));
        assert!(problems.iter().any(|p| p.contains("[a] appears twice") && p.contains("lines 2 and 7")));
    }

    #[test]
    fn the_ini_structure_finding_covers_clean_messy_and_unreadable_files() {
        let f = env();
        assert!(titled(&f.full(), "INI structure").is_empty(), "no INI files, nothing to check");
        f.ini("Fallout76Custom.ini", "[Display]\r\nfGamma=1\r\n");
        assert_eq!(one(&f.full(), "INI structure").level, Level::Ok);
        f.ini("Fallout76Prefs.ini", "[Display]\r\nfGamma=1\r\nfGamma=2\r\n[Display]\r\n");
        let messy = f.full();
        assert_eq!(one(&messy, "INI structure").level, Level::Warn);
        assert!(one(&messy, "INI structure").detail.contains("Fallout76Prefs.ini: fgamma is set twice"), "{:?}", one(&messy, "INI structure"));
        let path = custom_ini_path(f.state.prefix.as_ref().unwrap()).with_file_name("Fallout76Custom.ini");
        fs::write(path, b"[Display]\r\n; caf\xe9\r\n").unwrap();
        let unreadable = f.full();
        assert_eq!(one(&unreadable, "INI structure").level, Level::Error);
        assert!(one(&unreadable, "INI structure").detail.contains("not valid UTF-8"));
        assert_eq!(one(&unreadable, "INI structure").goto, Some(Feature::IniEditor));
    }

    #[test]
    fn long_problem_lists_are_trimmed() {
        let f = env();
        let text = (0..8).map(|i| format!("[S{i}]\nk=1\nk=2\n")).collect::<String>();
        f.ini("Fallout76Custom.ini", &text);
        let detail = one(&f.full(), "INI structure").detail.clone();
        assert!(detail.contains("and 5 more"), "{detail}");
    }

    // ---- profiles, conflicts, backups

    #[test]
    fn profiles_naming_removed_mods_are_flagged() {
        let mut f = env();
        f.loose("A", &[("a.txt", "a")]);
        f.state.profiles.push(crate::Profile { name: "Ok".into(), enabled: vec!["A".into()], groups: Vec::new(), order: vec![], settings: None, branch: None });
        assert!(titled(&f.full(), "Profiles").is_empty());
        f.state.profiles.push(crate::Profile { name: "Stale".into(), enabled: vec!["Removed".into()], groups: Vec::new(), order: vec![], settings: None, branch: None });
        let findings = f.full();
        assert!(one(&findings, "Profiles").detail.starts_with("1 profile(s)"));
        assert_eq!(one(&findings, "Profiles").goto, Some(Feature::Profiles));
    }

    #[test]
    fn conflicts_are_only_scanned_in_a_full_check() {
        let mut f = env();
        f.loose("A", &[("Meshes/Rock.nif", "a")]);
        f.loose("B", &[("meshes/rock.nif", "b")]);
        let full = f.full();
        assert_eq!(one(&full, "Conflicts").level, Level::Warn);
        assert_eq!(one(&full, "Conflicts").goto, Some(Feature::Conflicts));
        assert!(titled(&f.check(Scan::Cheap), "Conflicts").is_empty());
        f.state.mods[1].enabled = false;
        assert_eq!(one(&f.full(), "Conflicts").level, Level::Ok);
    }

    #[test]
    fn identical_copies_do_not_warn_but_real_conflicts_say_how_many_are_harmless() {
        let mut f = env();
        f.loose("A", &[("Meshes/Rock.nif", "same")]);
        f.loose("B", &[("meshes/rock.nif", "same")]);
        let quiet = f.full();
        assert_eq!(one(&quiet, "Conflicts").level, Level::Ok, "byte-identical overlaps are harmless");
        assert!(one(&quiet, "Conflicts").detail.contains("identical") && one(&quiet, "Conflicts").detail.contains("harmless"), "{}", one(&quiet, "Conflicts").detail);
        f.loose("C", &[("Meshes/Rock.nif", "different")]);
        let loud = f.full();
        assert_eq!(one(&loud, "Conflicts").level, Level::Warn);
        assert!(one(&loud, "Conflicts").detail.contains("different contents"), "{}", one(&loud, "Conflicts").detail);
    }

    #[test]
    fn the_backup_count_comes_from_the_state_folder() {
        let f = env();
        assert_eq!(one(&f.full(), "Backups").detail, "0 backup file(s), 0 B");
        f.dir.write("state/Backups/ini-1-Fallout76Custom.ini.bak", b"x");
        f.dir.write("state/Backups/deploy-2/a.txt", b"x");
        assert_eq!(one(&f.full(), "Backups").detail, "2 backup file(s), 2 B");
        assert_eq!(one(&f.full(), "Backups").goto, Some(Feature::Backups));
    }

    #[test]
    fn a_quick_check_is_the_full_check_minus_the_slow_findings() {
        let mut f = env();
        f.real_ba2("one", "a.txt");
        f.loose("L", &[("x.txt", "x")]);
        f.deploy();
        let titles = |findings: &[Finding]| findings.iter().map(|item| item.title.clone()).collect::<HashSet<_>>();
        let (full, cheap) = (titles(&f.full()), titles(&f.check(Scan::Cheap)));
        assert!(cheap.is_subset(&full) || cheap.difference(&full).all(|title| title == "BA2 archives"));
        for kept in ["Game Data", "Deployment", "Deployment sync", "INI archive lists", "INI structure", "Mod sources"] { assert!(cheap.contains(kept), "{kept}"); }
        assert!(full.contains("Conflicts") && !cheap.contains("Conflicts"));
    }
}
