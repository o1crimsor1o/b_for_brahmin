//! Terminal frontend for the shared mod manager.
//! Owns terminal input, page selection, and rendering. The library owns deployment and persistence.

use anyhow::{Context, Result};
use clap::Parser;
use crossterm::{event::{self, Event, KeyCode, KeyEventKind, KeyModifiers}, execute, terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen}};
use fs2::FileExt;
use b_for_brahmin_tui::tr;
use b_for_brahmin_tui::{atomic_write, ini_docs, load_state, typed_path, ba2_alias_for, custom_ini_path, discover_game, discover_prefix, index_file_list_line_chars_for_prefix, is_ba2_file, normalize_game_dir, archive_list_key, set_ini_value, ArchiveList, State};
use b_for_brahmin_tui::{activity, anim, i18n, ba2, startup, downloads, details, attached, configs, in_game, deploy::{self, BackupEntry, BackupKind}, branches, groups, bundles, ba2edit, health, launch, library, mesh, modlist, preview, search, settings::{self, Setting}, share, stats, about};
use b_for_brahmin_tui::{conflicts::ConflictBrowser, features::{Feature, Frontend, Section}, pipboy::{self, Channel, PipboySession, Rgb, Target}, modorder::{self, OrderAction}, profiles::{self, Action, ActionKind}, theme::{self, Role, Theme}, tweaks::{self, Category, TweakSession}};
use ratatui::{prelude::*, widgets::*};
use std::{cell::RefCell, fs, io::{self}, path::{Path, PathBuf}, process::Command, time::{Duration, SystemTime, UNIX_EPOCH}};
#[derive(Parser)]
#[command(version, about = env!("CARGO_PKG_DESCRIPTION"))]
struct Args {
    /// Fallout 76 install directory (the folder containing Fallout76.exe or Data/)
    #[arg(long)] game_dir: Option<PathBuf>,
    /// Fallout 76 Proton prefix (optional; used to locate INI files)
    #[arg(long)] prefix: Option<PathBuf>,
    /// Run the full health check, print the findings and exit: status 1 when there are errors, 0 otherwise. Works while the
    /// manager is open and changes nothing.
    #[arg(long)] check: bool,
}
#[derive(Clone, Copy)]
struct UiTheme { background: Color, panel: Color, accent: Color, border: Color, select_fg: Color, select_bg: Color, text: Color, muted: Color, warn: Color, ok: Color, error: Color }

/// A theme color for the terminal: exact 24-bit when the terminal advertises it, otherwise the closest 256-color entry.
fn tui_color(color: theme::Color, behind: theme::Color, truecolor: bool) -> Color {
    let flat = color.over(behind);
    if truecolor { Color::Rgb(flat.r, flat.g, flat.b) } else { Color::Indexed(flat.ansi256()) }
}
fn rgb_color(color: Rgb, truecolor: bool) -> Color { if truecolor { Color::Rgb(color.r, color.g, color.b) } else { Color::Indexed(color.ansi256()) } }
fn ui_theme(theme: &Theme, truecolor: bool) -> UiTheme {
    // text colors a theme would make unreadable become black or white (see Theme::with_readable_text)
    let theme = &theme.with_readable_text();
    let paint = |color: theme::Color, behind: theme::Color| tui_color(color, behind, truecolor);
    UiTheme {
        background: paint(theme.background, theme.background), panel: paint(theme.surface, theme.background), accent: paint(theme.primary_as_text(), theme.surface), border: paint(theme.border, theme.surface),
        select_fg: paint(theme.on_primary, theme.primary), select_bg: paint(theme.primary, theme.surface), text: paint(theme.text, theme.surface), muted: paint(theme.text_muted, theme.surface),
        warn: paint(theme.warning, theme.surface), ok: paint(theme.success, theme.surface), error: paint(theme.danger, theme.surface),
    }
}
/// The attach-files picker on the Mods page.
struct Picker { index: usize, choices: Vec<attached::Choice>, selected: usize }
enum MembershipTarget { Group(String), Profile(String) }
struct MembershipPicker {
    target: MembershipTarget,
    rows: Vec<(String, String)>,
    checked: std::collections::BTreeSet<String>,
    selected: usize,
}

#[derive(Clone, Copy)] enum InputMode { ModSearch, PublisherProfile, PackDraft, PackDependency, ShareExport, Ba2Search, BundleSearch, SettingPath, BundleName, BundleFiles, ImportStandalone, ImportFolder, ImportArchive, ImportBa2, AddFiles, ExportList, ImportList, EditIni, SetModGroup, CreateGroup, RenameGroup, PipboyHex, ImportTheme, CopyTheme, EditTheme, SaveProfile, RenameProfile }
struct App { state: State, state_file: PathBuf, page: Feature, selected: usize, notice: String, input: Option<String>, input_mode: InputMode, ini_file: Option<ini_docs::OpenedIni>, ini_content: String, backups: Vec<BackupEntry>, backup_selected: usize, pending_remove: Option<usize>, pending_restore: Option<BackupEntry>, ba2_path: Option<PathBuf>, ba2_type: String, ba2_entries: Vec<String>, ba2_selected: usize, conflicts: ConflictBrowser, health: Vec<health::Finding>, health_selected: usize, mod_sizes: RefCell<library::SizeCache>, activity: Vec<activity::Entry>, settings: Vec<(Setting, String)>, editing_setting: Option<Setting>, pending_setting: Option<Setting>, pending_dissolve: Option<String>, ba2_filter: search::Filter, bundle_filter: search::Filter, mod_search_origin: usize, mod_search_query: String,
    tweaks: Option<TweakSession>, tweak_prefix: Option<PathBuf>, tweak_category: Category,
    /// When the INI files were last checked for outside edits.
    ini_checked: std::time::Instant,
    pipboy: Option<PipboySession>, pipboy_prefix: Option<PathBuf>, pipboy_target: Target, pipboy_channel: Channel,
    themes: Vec<Theme>, theme_warnings: Vec<String>, /// New archives waiting in the downloads folder, counted with each health check.
    downloads: usize, /// What the selected mod contains and overrides (Enter on Mods); shown while that mod stays selected.
    mod_details: Option<details::Details>,
    /// `c` on Mods: the files of the library's attachment folder offered to a mod, with the ticks and the highlighted row; and an edit of one
    /// of them that could not be saved yet (its path and text), kept so the next edit starts from it.
    picker: Option<Picker>, unsaved_edit: Option<(PathBuf, String)>,
    /// Backups marked for deletion (Space on Backups), and whether `D` is waiting for y.
    backup_marked: std::collections::BTreeSet<usize>, pending_delete_backups: bool, /// The Backups folder's size, read with the list.
    backup_total: u64,
    /// `G` with saved profiles: the launch setup chooser (0 is the current setup, then each profile).
    mascot_started: std::time::Instant,
    pending_profile_group: Option<String>,
    membership: Option<MembershipPicker>,
    pending_config_restore: Option<in_game::Editor>,
    in_game_draft: Option<in_game::Editor>,
    /// The ? box: open, scrolled down this many lines.
    help_scroll: Option<u16>,
    launch_pick: Option<usize>, pending_delete_theme: Option<String>, pending_delete_profile: Option<String>, truecolor: bool,
    /// The decoded texture shown beside the BA2 entries, how it is shown, the sound playing and its entry name.
    ba2_preview: Option<preview::Image>, ba2_mesh: Option<(mesh::Mesh, mesh::Camera)>,
    /// The previewed animation, its camera, when playback started and the moment it was paused at.
    ba2_anim: Option<(anim::Animation, mesh::Camera, std::time::Instant, Option<f32>)>, preview_view: preview::View, audio: preview::AudioPlayer, playing: Option<String> }
fn main() -> Result<()> {
    let args = Args::parse();
    let dirs = startup::project_dirs().context(tr!("cannot determine data directory"))?;
    fs::create_dir_all(dirs.data_dir())?;
    let state_file = dirs.data_dir().join("state.json");
    if args.check {
        let (mut state, _) = load_state(&state_file)?;
        if let Some(game_dir) = args.game_dir { state.game_dir = Some(game_dir); } else if state.game_dir.as_ref().and_then(|path| normalize_game_dir(path)).is_none() { state.game_dir = discover_game(); }
        if let Some(prefix) = args.prefix { state.prefix = Some(prefix); } else if state.prefix.is_none() { state.prefix = discover_prefix(); }
        i18n::apply(&state);
        let (text, status) = health::report(&health::check(&state, &state_file, health::Scan::Full));
        print!("{text}");
        std::process::exit(status);
    }
    let lock_file = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dirs.data_dir().join("manager.lock"))?;
    lock_file.try_lock_exclusive().context(tr!("B for Brahmin is already open; close the other GUI/TUI instance before starting this one"))?;
    let (mut state, existed) = load_state(&state_file)?;
    let started = startup::prepare(&mut state, &state_file, existed, args.game_dir, args.prefix);
    let mut app = App::new(state, state_file);
    app.refresh_health();
    if let Some(notice) = started.notice { app.notice = notice; }
    run(&mut app)
}
impl App {
    fn new(state: State, state_file: PathBuf) -> Self {
        let (themes, theme_warnings) = theme::load_all(&theme::themes_dir(&state_file));
        App { state, state_file, page: Feature::Dashboard, selected: 0, notice: tr!("B for Brahmin - Linux TUI, press ? for keys").into(), input: None, input_mode: InputMode::ImportFolder, ini_file: None, ini_content: String::new(),
            backups: Vec::new(), backup_selected: 0, pending_remove: None, pending_restore: None, ba2_path: None, ba2_type: String::new(), ba2_entries: Vec::new(), ba2_selected: 0, ba2_filter: search::Filter::default(), bundle_filter: search::Filter::default(), mod_search_origin: 0, mod_search_query: String::new(), conflicts: ConflictBrowser::default(),
            health: Vec::new(), health_selected: 0, mod_sizes: RefCell::new(library::SizeCache::default()), activity: Vec::new(), settings: Vec::new(), editing_setting: None, pending_setting: None, pending_dissolve: None,
            tweaks: None, tweak_prefix: None, tweak_category: Category::Performance, ini_checked: std::time::Instant::now(), pipboy: None, pipboy_prefix: None, pipboy_target: Target::Pipboy, pipboy_channel: Channel::Red,
            themes, theme_warnings, downloads: 0, mod_details: None, picker: None, unsaved_edit: None, backup_marked: Default::default(), pending_delete_backups: false, backup_total: 0, mascot_started: std::time::Instant::now(), pending_profile_group: None, membership: None, pending_config_restore: None, in_game_draft: None, help_scroll: None, launch_pick: None, pending_delete_theme: None, pending_delete_profile: None, truecolor: theme::truecolor_supported(&|name| std::env::var_os(name)), ba2_preview: None, ba2_mesh: None, ba2_anim: None, preview_view: preview::View::Color, audio: preview::AudioPlayer::default(), playing: None }
    }
    fn save(&self) -> Result<()> {
        atomic_write(&self.state_file, &serde_json::to_vec_pretty(&self.state)?)
    }
    fn import_folder(&mut self, source: &Path) -> Result<()> { let added = library::import_folder(&mut self.state, &self.state_file, source)?; self.after_add(added); Ok(()) }
    fn import_archive(&mut self, path: &Path) -> Result<()> { let added = library::import_archive(&mut self.state, &self.state_file, path)?; self.after_add(added); Ok(()) }
    /// Switch between the Live and PTS installs (see [`branches`]). INI editors re-read the other prefix's files.
    fn switch_branch(&mut self) -> Result<()> {
        let to = branches::other(branches::active(&self.state).context(tr!("switching branches needs a Steam install of Fallout 76 as the game folder"))?);
        self.notice = branches::switch_here(&mut self.state, &self.state_file, to)?;
        self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None; self.ini_file = None; self.ini_content.clear();
        self.refresh_health_quietly();
        Ok(())
    }
    /// The text the Bundles search looks in: each bundle's name and its members.
    fn bundle_search_rows(&self) -> Vec<String> { self.state.bundles.iter().map(|bundle| format!("{} {}", bundle.name, bundle.members.join(" "))).collect() }
    /// Narrow the Archives or Bundles list to the typed text and keep the selection on a shown row.
    fn apply_search(&mut self, mode: InputMode, query: &str) {
        match mode {
            InputMode::Ba2Search => {
                self.ba2_filter.set(query, &self.ba2_entries);
                self.ba2_selected = self.ba2_filter.step(self.ba2_selected, self.ba2_entries.len(), 0);
            }
            InputMode::BundleSearch => {
                let rows = self.bundle_search_rows();
                self.bundle_filter.set(query, &rows);
                self.selected = self.bundle_filter.step(self.selected, rows.len(), 0);
            }
            _ => {}
        }
    }
    /// Move the Mods selection to the first mod named like `query`, from where the search started; back there when nothing matches.
    fn find_mod(&mut self, query: &str) {
        let names: Vec<&str> = self.state.mods.iter().map(|entry| entry.name.as_str()).collect();
        let found = search::find(query, &names, self.mod_search_origin, true);
        self.selected = found.unwrap_or(self.mod_search_origin);
        self.notice = if found.is_none() && !query.trim().is_empty() { tr!("No mod is named like that").into() } else { tr!("Type part of a mod's name; Up/Down go to the previous or next match, Enter stays there, Esc goes back").into() };
    }
    /// Move the Mods selection to the next (or previous) mod named like the typed text.
    fn find_next_mod(&mut self, query: &str, forward: bool) {
        let names: Vec<&str> = self.state.mods.iter().map(|entry| entry.name.as_str()).collect();
        if let Some(found) = search::find_next(query, &names, self.selected, forward) { self.selected = found; }
    }
    /// Jump the Mods selection to the next (or previous) mod matching the search Enter kept, wrapping round, so the matches can be
    /// walked after the search box has closed.
    fn repeat_mod_search(&mut self, forward: bool) {
        if self.mod_search_query.trim().is_empty() { self.notice = tr!("Press / to find a mod first").into(); return; }
        let names: Vec<&str> = self.state.mods.iter().map(|entry| entry.name.as_str()).collect();
        if let Some(found) = search::find_next(&self.mod_search_query, &names, self.selected, forward) { self.selected = found; }
        self.notice = self.found_mod_notice();
    }
    /// The notice naming the selected mod and its place among the mods matching the kept search, or saying that none matches.
    fn found_mod_notice(&self) -> String {
        let names: Vec<&str> = self.state.mods.iter().map(|entry| entry.name.as_str()).collect();
        match (self.state.mods.get(self.selected), search::match_rank(&self.mod_search_query, &names, self.selected)) {
            (Some(entry), Some((at, count))) => tr!("Found {name}, match {at} of {count} (F3 next, Shift+F3 previous)", name = entry.name, at, count),
            _ => tr!("No mod is named like that").into(),
        }
    }
    /// The selected bundle, when the search shows it.
    fn selected_bundle(&self) -> Option<&bundles::Bundle> { let len = self.state.bundles.len(); self.bundle_filter.nearest_row(self.selected.min(len.saturating_sub(1)), len).and_then(|row| self.bundle_filter.position(row, len)).map(|at| &self.state.bundles[at]) }
    /// The selected entry of the open archive, when the search shows it.
    fn selected_ba2_entry(&self) -> Result<String> {
        let len = self.ba2_entries.len();
        let row = self.ba2_filter.nearest_row(self.ba2_selected, len).context(if len == 0 { tr!("the archive has no entries") } else { tr!("no entry matches the search") })?;
        Ok(self.ba2_entries[self.ba2_filter.position(row, len).unwrap_or(row)].clone())
    }
    /// `w` on Mods: allow or forbid the selected mod to replace files the game shipped (after a backup).
    fn toggle_replace_game_files(&mut self) -> Result<()> {
        let index = self.selected.min(self.state.mods.len().saturating_sub(1));
        let allow = !self.state.may_replace_game_files(&self.state.mods.get(index).context(tr!("no mod is selected"))?.name);
        self.notice = library::set_replace_game_files(&mut self.state, &self.state_file, index, allow)?;
        Ok(())
    }
    /// `n` on Mods: put the selected mod in the typed bundle, or take it out of its bundle when the name is cleared.
    fn bundle_assign(&mut self, name: &str) -> Result<()> {
        let index = self.selected.min(self.state.mods.len().saturating_sub(1));
        let mod_name = self.state.mods.get(index).context(tr!("no mod is selected"))?.name.clone();
        let result = if name.trim().is_empty() { bundles::remove_member(&mut self.state, &self.state_file, &mod_name) } else { bundles::add_member(&mut self.state, &self.state_file, name, index) };
        self.notice = result?;
        self.refresh_health_quietly();
        Ok(())
    }
    fn bundle_build(&mut self) -> Result<()> {
        let name = self.selected_bundle().context(tr!("there are no bundles yet; press n on the Mods page to put a mod in one"))?.name.clone();
        self.notice = bundles::build(&mut self.state, &self.state_file, &name)?;
        self.mod_sizes.borrow_mut().clear();
        self.refresh_health_quietly();
        Ok(())
    }
    fn bundle_add_files(&mut self, input: &str) -> Result<()> {
        let name = self.selected_bundle().context(tr!("no bundle is selected"))?.name.clone();
        let (path, into) = input.split_once('|').unwrap_or((input, ""));
        anyhow::ensure!(!path.trim().is_empty(), "{}", tr!("type the path of a file or folder to add"));
        self.notice = bundles::add_files(&mut self.state, &self.state_file, &name, &[typed_path(path)], Path::new(into.trim().trim_matches('/')))?;
        self.refresh_health_quietly();
        Ok(())
    }
    fn bundle_dissolve(&mut self, name: &str) -> Result<()> {
        let result = bundles::dissolve(&mut self.state, &self.state_file, name);
        self.selected = self.selected.min(self.state.bundles.len().saturating_sub(1));
        self.refresh_health_quietly();
        self.notice = result?;
        Ok(())
    }
    fn selected_setting(&self) -> Setting { Setting::ALL[self.selected.min(Setting::ALL.len() - 1)] }
    /// Enter on Settings: type a path, ask before a destructive action, or run the action.
    fn setting_choose(&mut self) {
        let setting = self.selected_setting();
        if setting.takes_path() {
            self.editing_setting = Some(setting);
            self.input_mode = InputMode::SettingPath;
            let current = match setting {
                Setting::GameDir | Setting::Prefix | Setting::PtsGameDir | Setting::PtsPrefix => { let (game, prefix) = branches::paths(&self.state, setting.branch().unwrap_or(launch::Branch::Live)); if matches!(setting, Setting::GameDir | Setting::PtsGameDir) { game } else { prefix } }
                Setting::Downloads => self.state.downloads_dir.clone(), Setting::ModConfigs => self.state.mod_configs_dir.clone(), Setting::Library => Some(library::mods_dir(&self.state, &self.state_file)), _ => self.state.seven_zip.clone(),
            };
            self.input = Some(current.map(|path| path.display().to_string()).unwrap_or_default());
            self.notice = tr!("{setting}: {hint}. Enter saves, Esc cancels", setting = setting.label(), hint = setting.hint());
        } else if setting.needs_confirmation() {
            self.pending_setting = Some(setting);
            self.notice = tr!("{setting}? {hint}. Press y to confirm or n to cancel", setting = setting.label(), hint = setting.hint());
        } else { let result = self.setting_run(setting); report(self, setting.label(), result); }
    }
    fn setting_path(&mut self, value: &str) -> Result<()> {
        let setting = self.editing_setting.take().context(tr!("no setting is being edited"))?;
        let path = (!value.trim().is_empty()).then(|| typed_path(value));
        let result = settings::set_path(&mut self.state, &self.state_file, setting, path);
        self.after_setting(result)
    }
    fn setting_run(&mut self, setting: Setting) -> Result<()> {
        let result = settings::run(&mut self.state, &self.state_file, setting);
        // another install has another prefix: the open INI editors are stale
        if setting == Setting::Branch && result.is_ok() { self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None; self.ini_file = None; self.ini_content.clear(); }
        self.after_setting(result)
    }
    fn after_setting(&mut self, result: Result<String>) -> Result<()> {
        self.settings = settings::values(&self.state, &self.state_file);
        self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None;
        self.refresh_health_quietly();
        self.notice = result?;
        Ok(())
    }
    fn load_activity(&mut self) {
        self.activity = activity::recent(&self.state_file, 500);
        self.selected = 0;
        self.notice = tr!("{count} entries in the activity log", count = self.activity.len());
    }
    fn export_list(&mut self, path: &Path) -> Result<()> { self.notice = modlist::export_to(&self.state, path)?; Ok(()) }
    fn toggle_pack_nsfw(&mut self) -> anyhow::Result<()> {
        let name = self.state.mods.get(self.selected).context("Select a mod first.")?.name.clone();
        let mut flags = self.state.nsfw_mods.clone();
        let enabled = if flags.remove(&name) { false } else { flags.insert(name.clone()); true };
        let previous = std::mem::replace(&mut self.state.nsfw_mods, flags);
        if let Err(error) = self.save() {
            self.state.nsfw_mods = previous;
            return Err(error);
        }
        self.notice = format!("{name}: NSFW {}", if enabled { "on" } else { "off" });
        Ok(())
    }

    fn edit_pack_dependency(&mut self, value: &str) -> anyhow::Result<()> {
        use b_for_brahmin_tui::pack_dependencies::{self, Bundle, BundleFile};
        let selected_mod = || self.state.mods.get(self.selected).map(|entry| entry.name.clone()).context("Select a mod first.");
        let fields: Vec<_> = value.split('|').map(str::trim).collect();
        let mut dependencies = self.state.pack_dependencies.clone();
        let message = match fields.as_slice() {
            [name, "all"] => {
                let bundle = dependencies.iter_mut().find(|bundle| bundle.name.eq_ignore_ascii_case(name))
                    .context("No pack dependency has that name.")?;
                bundle.always_include = !bundle.always_include;
                format!("Always include {}: {}.", bundle.name, if bundle.always_include { "on" } else { "off" })
            }
            [name] => {
                let consumer = selected_mod()?;
                let bundle = dependencies.iter_mut().find(|bundle| bundle.name.eq_ignore_ascii_case(name))
                    .context("No pack dependency has that name.")?;
                if bundle.consumers.remove(&consumer) {
                    format!("Unlinked {} from {consumer}.", bundle.name)
                } else {
                    bundle.consumers.insert(consumer.clone());
                    format!("Linked {} to {consumer}.", bundle.name)
                }
            }
            [name, source, destination] | [name, source, destination, "all"] => {
                let consumer = if fields.len() == 3 { Some(selected_mod()?) } else { None };
                let source = typed_path(source).canonicalize()?;
                let index = dependencies.iter().position(|bundle| bundle.name.eq_ignore_ascii_case(name))
                    .unwrap_or_else(|| {
                        dependencies.push(Bundle { name: (*name).into(), ..Default::default() });
                        dependencies.len() - 1
                    });
                let bundle = &mut dependencies[index];
                let file = BundleFile { source, destination: (*destination).into() };
                if let Some(existing) = bundle.files.iter_mut().find(|file| file.destination.eq_ignore_ascii_case(destination)) {
                    anyhow::ensure!(existing.source == file.source, "That destination is already assigned. Edit it in Pack Files.");
                } else {
                    bundle.files.push(file);
                }
                if let Some(consumer) = consumer {
                    bundle.consumers.insert(consumer.clone());
                    format!("Saved {} and linked it to {consumer}.", bundle.name)
                } else {
                    bundle.always_include = true;
                    format!("Saved {} for every pack.", bundle.name)
                }
            }
            _ => anyhow::bail!("Use name to link, name|all to toggle pack-wide inclusion, or name|source|destination[|all] to add a file."),
        };
        pack_dependencies::validate(&dependencies)?;
        let previous = std::mem::replace(&mut self.state.pack_dependencies, dependencies);
        if let Err(error) = self.save() {
            self.state.pack_dependencies = previous;
            return Err(error);
        }
        self.notice = message;
        Ok(())
    }

    fn export_for_sharing(&mut self, folder: &Path) -> Result<()> { self.notice = share::export(&self.state, &self.state_file, folder)?.message; Ok(()) }
    fn import_list(&mut self, path: &Path) -> Result<()> {
        let applied = modlist::import_from(&mut self.state, &self.state_file, path)?;
        self.notice = applied.summary();
        self.refresh_health_quietly();
        Ok(())
    }
    /// `path` or `path|folder inside the mod`: add a file or a folder's files to the selected mod.
    fn add_files_from_input(&mut self, input: &str) -> Result<()> {
        let (path, into) = input.split_once('|').unwrap_or((input, ""));
        anyhow::ensure!(!path.trim().is_empty(), "{}", tr!("type the path of a file or folder to add"));
        let index = self.selected.min(self.state.mods.len().saturating_sub(1));
        let result = library::add_files(&mut self.state, &self.state_file, index, &[typed_path(path)], Path::new(into.trim().trim_matches('/')))?;
        self.mod_sizes.borrow_mut().clear();
        self.notice = result.message;
        self.refresh_health_quietly();
        Ok(())
    }
    fn import_ba2(&mut self, path: &Path) -> Result<()> { let added = library::import_ba2(&mut self.state, &self.state_file, path)?; self.after_add(added); Ok(()) }
    /// After the library added mods: select the first new one and say what happened.
    fn after_add(&mut self, added: library::Added) {
        if let Some(first) = added.names.first() { if let Some(index) = self.state.mods.iter().position(|entry| &entry.name == first) { self.selected = index; } }
        self.notice = added.message;
        self.refresh_health_quietly();
    }
    fn refresh_conflicts(&mut self) -> Result<()> {
        self.conflicts.load(deploy::analyze_conflicts(&self.state.mods)?);
        self.page = Feature::Conflicts;
        self.notice = self.conflicts.summary();
        Ok(())
    }
    /// Make the chosen mod win the selected overlap: move it below the others, save, and scan again.
    fn conflict_make_winner(&mut self) -> Result<()> {
        let outcome = self.conflicts.make_winner(&mut self.state, &self.state_file, None)?;
        self.notice = if outcome.changed { tr!("{message}. Press d on the Mods page to deploy.", message = outcome.message) } else { outcome.message };
        Ok(())
    }
    /// Enter on a health finding: go to the page where it is fixed, or show its detail when there is no such page.
    fn open_selected_finding(&mut self) {
        let Some(finding) = self.health.get(self.health_selected.min(self.health.len().saturating_sub(1))).cloned() else { return };
        match finding.goto { Some(feature) => self.open_feature(feature), None => self.notice = finding.detail }
    }
    fn refresh_health(&mut self) {
        self.run_health(health::Scan::Full);
        self.notice = tr!("Health refreshed: {health}", health = health::summary(&self.health));
    }
    /// After an action, bring the findings up to date without re-reading every archive.
    fn refresh_health_quietly(&mut self) { self.run_health(health::Scan::Cheap); }
    fn run_health(&mut self, scan: health::Scan) {
        self.health = health::check(&self.state, &self.state_file, scan);
        self.downloads = downloads::pending(&self.state).len();
        self.health_selected = self.health_selected.min(self.health.len().saturating_sub(1));
    }
    fn open_selected_ba2(&mut self) -> Result<()> {
        let entry = self.state.mods.get(self.selected).context(tr!("no mod is selected"))?;
        anyhow::ensure!(is_ba2_file(&entry.source), "{}", tr!("select an imported BA2 file first"));
        let path = entry.source.clone();
        let (kind, entries) = ba2::list(&path)?;
        self.ba2_path = Some(path.clone());
        self.ba2_type = kind;
        self.ba2_entries = entries;
        self.ba2_selected = 0;
        self.ba2_filter = search::Filter::default();
        self.ba2_preview = None; self.ba2_mesh = None; self.ba2_anim = None;
        self.page = Feature::Archives;
        self.notice = tr!("{ba2_entries} entries in {path}", ba2_entries = self.ba2_entries.len(), path = path.display());
        Ok(())
    }
    fn extract_open_ba2(&mut self) -> Result<()> {
        let archive = self.ba2_path.clone().context(tr!("open a BA2 archive first"))?;
        let added = library::extract_ba2(&mut self.state, &self.state_file, &archive)?;
        self.after_add(added);
        self.page = Feature::Mods;
        Ok(())
    }
    /// `p` on the BA2 page: show the selected texture beside the list, or play the selected sound.
    fn preview_selected_ba2_entry(&mut self) -> Result<()> {
        let archive = self.ba2_path.clone().context(tr!("open a BA2 archive first"))?;
        let name = self.selected_ba2_entry()?;
        match preview::kind_of(&name) {
            preview::Kind::Texture => {
                let image = preview::texture(&archive, &name)?;
                self.notice = format!("{name}: {}{}", image.description, if self.truecolor { "" } else { tr!(" (no 24-bit color in this terminal, so colors are approximate)") });
                self.ba2_preview = Some(image); self.ba2_mesh = None; self.ba2_anim = None;
            }
            preview::Kind::Audio => {
                let temp = self.state_file.parent().context(tr!("state directory missing"))?.to_path_buf();
                self.notice = tr!("{message}; s stops it", message = self.audio.play(&archive, &name, &temp)?);
                self.playing = Some(name);
            }
            preview::Kind::Mesh => {
                let data = self.state.game_dir.as_ref().map(|game| game.join("Data"));
                let mesh = mesh::from_archive(&archive, &name, data.as_deref())?;
                self.notice = tr!("{name}: {description}. H/L turn, J/K tilt, +/- zoom, z resets the view", name, description = mesh.description);
                self.ba2_mesh = Some((mesh, mesh::Camera::default())); self.ba2_preview = None; self.ba2_anim = None;
            }
            preview::Kind::Animation => {
                let data = self.state.game_dir.as_ref().map(|game| game.join("Data"));
                let animation = anim::from_archive(&archive, &name, data.as_deref())?;
                self.notice = tr!("{name}: {description}. Space pauses; H/L turn, J/K tilt, +/- zoom, z resets the view", name, description = animation.description);
                self.ba2_anim = Some((animation, mesh::Camera::default(), std::time::Instant::now(), None)); self.ba2_preview = None; self.ba2_mesh = None;
            }
            preview::Kind::None => anyhow::bail!("{name} has no preview; p shows .dds textures and .nif meshes, and plays .hkx animations and .wav, .xwm and .fuz sounds"),
        }
        Ok(())
    }
    /// The camera of the previewed mesh or animation.
    fn preview_camera(&mut self) -> Option<&mut mesh::Camera> {
        if let Some((_, camera)) = &mut self.ba2_mesh { return Some(camera); }
        self.ba2_anim.as_mut().map(|(_, camera, _, _)| camera)
    }
    /// Space on the BA2 page: pause the animation where it is, or play on from there.
    fn toggle_animation_pause(&mut self) {
        let Some((_, _, started, paused)) = &mut self.ba2_anim else { return };
        match paused.take() { Some(at) => *started = std::time::Instant::now() - Duration::from_secs_f32(at), None => *paused = Some(started.elapsed().as_secs_f32()) }
    }
    fn stop_audio(&mut self) { self.audio.stop(); self.notice = match self.playing.take() { Some(name) => tr!("Stopped {name}", name), None => tr!("Nothing is playing").into() }; }
    /// The library mod of the open archive and the selected entry, when that entry is a text file the editor opens.
    fn selected_ba2_text_entry(&self) -> Result<(usize, String)> {
        let archive = self.ba2_path.as_ref().context(tr!("open a BA2 archive first"))?;
        let index = self.state.mods.iter().position(|entry| &entry.source == archive).context(tr!("the open archive is no longer in the library"))?;
        let name = self.selected_ba2_entry()?;
        anyhow::ensure!(ba2edit::is_text_entry(&name), "{name} is not a text file; e edits .ini, .json, .xml, .txt and similar entries");
        Ok((index, name))
    }
    /// Save an edited entry (see [`ba2edit::save_text`]), list the repacked archive again and keep the same entry selected.
    fn save_ba2_text(&mut self, index: usize, name: &str, text: &str) -> Result<()> {
        let message = ba2edit::save_text(&mut self.state, &self.state_file, index, name, text)?;
        let (kind, entries) = ba2::list(&self.state.mods[index].source)?;
        let wanted = name.replace('\\', "/").to_lowercase();
        self.ba2_selected = entries.iter().position(|entry| entry.replace('\\', "/").to_lowercase() == wanted).unwrap_or(0);
        self.ba2_type = kind; self.ba2_entries = entries;
        self.ba2_filter.refresh(&self.ba2_entries);
        self.notice = message;
        self.refresh_health_quietly();
        Ok(())
    }
    fn pack_selected_mod(&mut self) -> Result<()> { let added = library::pack_mod(&mut self.state, &self.state_file, self.selected)?; self.after_add(added); Ok(()) }
    fn open_ini(&mut self, filename: &str) -> Result<()> {
        // the folder the library uses for the archive lists and tweaks, so this edits the same files
        let dir = self.state.prefix.as_deref().map(custom_ini_path).and_then(|path| path.parent().map(Path::to_path_buf)).context(tr!("Proton Documents folder was not found; configure --prefix"))?;
        let path = dir.join(filename);
        let (file, text) = ini_docs::OpenedIni::open(&path)?;
        (self.ini_file, self.ini_content) = (Some(file), text);
        self.backup_selected = 0;
        self.notice = if self.ini_content.is_empty() && !path.exists() { tr!("{path} does not exist yet; editing will create it", path = path.display()) } else { tr!("Opened {path}", path = path.display()) };
        Ok(())
    }



    /// Read the open INI file again when something else changed it, so an edit starts from what is on disk. (The TUI keeps no
    /// unsaved INI text, so nothing typed is lost.)
    fn reload_ini_if_changed(&mut self) -> Result<()> {
        let Some(path) = self.ini_file.as_ref().filter(|file| file.changed_on_disk()).map(|file| file.path.clone()) else { return Ok(()) };
        let (file, text) = ini_docs::OpenedIni::open(&path)?;
        (self.ini_file, self.ini_content) = (Some(file), text);
        Ok(())
    }
    fn edit_ini(&mut self, input: &str) -> Result<()> {
        self.reload_ini_if_changed()?;
        let path = self.ini_file.as_ref().map(|file| file.path.clone()).context(tr!("open Fallout76Custom.ini or Fallout76Prefs.ini first"))?;
        let mut fields = input.splitn(3, '|');
        let section = fields.next().unwrap_or_default().trim();
        let key = fields.next().unwrap_or_default().trim();
        let value = fields.next().context(tr!("enter Section|Key|Value"))?;
        anyhow::ensure!(!section.is_empty() && !key.is_empty(), "{}", tr!("section and key cannot be empty"));
        anyhow::ensure!(!section.chars().any(|c| "[]\r\n".contains(c)) && !key.chars().any(|c| "=\r\n".contains(c)) && !value.chars().any(|c| "\r\n".contains(c)), "{}", tr!("section, key, and value must each be on one line"));
        let original = ini_docs::read_text(&path)?;
        let updated = set_ini_value(&original, section, key, value);
        self.save_ini_contents(&updated, &tr!("Updated [{section}] {key}", section, key))
    }

    fn save_ini_contents(&mut self, contents: &str, description: &str) -> Result<()> {
        let result = self.save_ini_contents_unlogged(contents, description);
        activity::logged(&self.state_file, "Edit INI", result.map(|()| self.notice.clone()), |notice| notice.clone()).map(|_| ())
    }
    fn save_ini_contents_unlogged(&mut self, contents: &str, description: &str) -> Result<()> {
        let backup_dir = self.state_file.parent().context(tr!("state directory missing"))?.join("Backups");
        let backup = self.ini_file.as_mut().context(tr!("open Fallout76Custom.ini or Fallout76Prefs.ini first"))?.save(contents, &backup_dir)?;
        self.ini_content = contents.to_string();
        self.notice = match &backup { Some(backup) => tr!("{description}; backup: {backup}", description, backup = backup.display()), None => description.to_string() };
        Ok(())
    }

    // ---- shared navigation

    fn open_feature(&mut self, feature: Feature) {
        self.page = feature;
        match feature {
            Feature::Conflicts => { if let Err(e) = self.refresh_conflicts() { self.notice = tr!("Conflict analysis failed: {e}", e = format!("{e:#}")); } }
            Feature::Backups => { if let Err(e) = self.load_backups() { self.notice = tr!("Could not list backups: {e}", e = format!("{e:#}")); } }
            Feature::Activity => self.load_activity(),
            Feature::Bundles => { let rows = self.bundle_search_rows(); self.bundle_filter.refresh(&rows); self.selected = self.bundle_filter.step(self.selected, rows.len(), 0); }
            Feature::Settings => { self.settings = settings::values(&self.state, &self.state_file); self.selected = self.selected.min(Setting::ALL.len() - 1); }
            Feature::Groups => self.selected = self.selected.min(self.state.groups.len().saturating_sub(1)),
            Feature::Tweaks => { self.ensure_tweaks(); self.selected = self.selected.min(self.tweak_items().len().saturating_sub(1)); }
            Feature::Pipboy => self.ensure_pipboy(),
            Feature::Themes => { self.reload_themes(); self.selected = self.themes.iter().position(|each| each.id == self.state.active_theme_id()).unwrap_or(0); }
            Feature::About => { self.activity = activity::recent(&self.state_file, 500); self.selected = 0; }
            Feature::InGame => {
                self.selected = 0;
                if let Err(error) = in_game::prepare_library(&self.state, &self.state_file) { self.notice = format!("{error:#}"); }
            }
            Feature::IniEditor => { if let Err(error) = self.reload_ini_if_changed() { self.notice = format!("{error:#}"); } }
            Feature::Dashboard | Feature::Mods | Feature::Profiles | Feature::Archives => {}
        }
    }
    fn cycle_feature(&mut self, direction: isize) {
        let all = Feature::for_frontend(Frontend::Tui);
        let position = all.iter().position(|each| *each == self.page).unwrap_or(0) as isize;
        self.open_feature(all[(position + direction).rem_euclid(all.len() as isize) as usize]);
    }
    fn data_dir(&self) -> Result<PathBuf> { self.state.data_dir() }
    fn deploy(&mut self) -> Result<()> { let report = deploy::deploy(&mut self.state, &self.state_file)?; self.notice = report.summary(); self.refresh_health_quietly(); Ok(()) }
    /// Deploy what is queued, then start the game through Steam. `run` starts the program; the key binding passes [`launch::spawn_detached`].
    fn launch_game(&mut self, run: impl FnOnce(&Path, &[String]) -> Result<()>) {
        let result = launch::launch(&mut self.state, &self.state_file, run);
        self.refresh_health_quietly();
        self.notice = match result { Ok(report) => report.summary(), Err(error) => tr!("Launch failed: {error}", error = format!("{error:#}")) };
    }
    /// The launch setups `G` offers: the current setup, then each profile.
    fn launch_choices(&self) -> Vec<Option<String>> { std::iter::once(None).chain(self.state.profiles.iter().map(|profile| Some(profile.name.clone()))).collect() }
    fn launch_chosen(&mut self, setup: Option<String>, run: impl FnOnce(&Path, &[String]) -> Result<()>) {
        let result = launch::launch_setup(&mut self.state, &self.state_file, setup.as_deref(), run);
        self.refresh_health_quietly();
        self.notice = match result { Ok(report) => report.summary(), Err(error) => tr!("Launch failed: {error}", error = format!("{error:#}")) };
    }
    fn undeploy(&mut self) -> Result<()> { let report = deploy::undeploy(&mut self.state, &self.state_file)?; self.notice = report.summary(); self.refresh_health_quietly(); Ok(()) }
    fn open_picker(&mut self) -> Result<()> {
        anyhow::ensure!(!self.state.mods.is_empty(), "{}", tr!("no mod is selected"));
        let index = self.selected.min(self.state.mods.len() - 1);
        let choices = attached::choices(&self.state, &self.state_file, index)?;
        self.notice = if choices.is_empty() { tr!("Put config files in {path} (laid out like the game's Data folder), then press c again", path = library::attached_root(&self.state, &self.state_file).display()) } else { tr!("Space ticks a file, e edits it, Enter saves, Esc cancels").into() };
        if !choices.is_empty() { self.picker = Some(Picker { index, choices, selected: 0 }); }
        Ok(())
    }
    fn save_picker(&mut self) -> Result<()> {
        let picker = self.picker.take().context(tr!("no files are being picked"))?;
        let chosen: Vec<PathBuf> = attached::selected_files(&picker.choices);
        self.notice = attached::set(&mut self.state, &self.state_file, picker.index, &chosen)?;
        self.refresh_health_quietly();
        Ok(())
    }
    fn delete_marked_backups(&mut self) -> Result<()> {
        let paths: Vec<PathBuf> = self.backup_marked.iter().filter_map(|index| self.backups.get(*index)).map(|backup| backup.path.clone()).collect();
        let message = deploy::delete_backups(&self.state_file, &paths)?;
        self.load_backups()?;
        // the health check reports how much space backups take
        self.refresh_health_quietly();
        self.notice = message;
        Ok(())
    }
    fn load_backups(&mut self) -> Result<()> {
        self.backups = deploy::list_backups(&self.state_file, self.state.prefix.as_deref())?;
        self.backup_selected = 0;
        self.backup_marked.clear();
        self.backup_total = deploy::backup_usage(&self.state_file).total;
        self.page = Feature::Backups;
        self.notice = tr!("Found {backups} INI and deployment backup(s)", backups = self.backups.len());
        Ok(())
    }
    fn restore_backup(&mut self, selected: &BackupEntry) -> Result<()> {
        let restored = deploy::restore_backup(&mut self.state, &self.state_file, selected)?;
        if let Some(target) = &restored.ini_target { if self.ini_file.as_ref().is_some_and(|file| &file.path == target) { let (file, text) = ini_docs::OpenedIni::open(target)?; (self.ini_file, self.ini_content) = (Some(file), text); } }
        self.notice = restored.message;
        self.refresh_health_quietly();
        Ok(())
    }
    fn backups_dir(&self) -> PathBuf { self.state_file.parent().unwrap_or(Path::new(".")).join("Backups") }

    // ---- tweaks

    fn ensure_tweaks(&mut self) {
        let prefix = self.state.prefix.clone();
        if self.tweak_prefix != prefix || self.tweaks.as_ref().is_none_or(|session| !session.is_dirty()) {
            self.tweaks = prefix.as_deref().map(TweakSession::load);
            self.tweak_prefix = prefix;
        }
    }
    fn tweak_items(&self) -> Vec<&'static tweaks::Tweak> { tweaks::in_category(self.tweak_category).collect() }
    fn selected_tweak(&self) -> Option<&'static tweaks::Tweak> { self.tweak_items().get(self.selected).copied() }
    fn tweak_session(&mut self) -> Result<&mut TweakSession> { self.tweaks.as_mut().context(tr!("set the Proton/Wine prefix first (--prefix, or choose one on the Dashboard)")) }
    fn tweak_adjust(&mut self, direction: i32, big: bool) -> Result<()> {
        let tweak = self.selected_tweak().context(tr!("nothing selected"))?;
        let session = self.tweak_session()?;
        let next = tweak.step_value(&session.value(tweak.id), direction, big);
        session.set(tweak.id, next)
    }
    fn tweak_next_category(&mut self) {
        let position = Category::ALL.iter().position(|each| *each == self.tweak_category).unwrap_or(0);
        self.tweak_category = Category::ALL[(position + 1) % Category::ALL.len()];
        self.selected = 0;
    }
    fn tweak_apply_preset(&mut self, id: &str) -> Result<()> {
        let count = self.tweak_session()?.apply_preset(id)?;
        self.notice = tr!("Staged {count} change(s) from the preset. Press s to save them.", count);
        Ok(())
    }
    fn tweak_next_preset(&mut self) -> Result<()> {
        let active = self.tweak_session()?.active_preset();
        let position = tweaks::PRESETS.iter().position(|preset| Some(preset.id) == active).map_or(0, |index| index + 1) % tweaks::PRESETS.len();
        self.tweak_apply_preset(tweaks::PRESETS[position].id)
    }
    fn tweak_save(&mut self) -> Result<()> {
        let backups = self.backups_dir();
        let result = self.tweak_session()?.save(&backups);
        self.notice = activity::logged(&self.state_file, "Save tweaks", result, |summary| summary.message("option(s)"))?.message("option(s)");
        Ok(())
    }
    /// While the Tweaks or Pip-Boy page is open, re-read the INI files when they were edited outside the manager (at most once per
    /// [`WATCH_INTERVAL`](b_for_brahmin_tui::ini_docs::WATCH_INTERVAL)).
    fn watch_ini(&mut self) {
        if self.ini_checked.elapsed() < b_for_brahmin_tui::ini_docs::WATCH_INTERVAL { return; }
        self.ini_checked = std::time::Instant::now();
        let notice = match self.page {
            Feature::Tweaks => self.tweaks.as_mut().and_then(|session| session.sync_with_disk().notice("tweaks", tr!("press d"))),
            Feature::Pipboy => self.pipboy.as_mut().and_then(|session| session.sync_with_disk().notice(tr!("Pip-Boy colors"), "press d")),
            _ => None,
        };
        if let Some(notice) = notice { self.notice = notice; }
    }
    fn tweak_reload(&mut self) -> Result<()> {
        let prefix = self.state.prefix.clone().context(tr!("set the Proton/Wine prefix first"))?;
        self.tweak_session()?.reload(&prefix);
        self.notice = tr!("Reloaded the INI files").into();
        Ok(())
    }
    fn tweak_register(&mut self, list: ArchiveList) -> Result<()> {
        let mods = self.state.mods.clone();
        let added = tweaks::register_ba2_aliases(self.tweak_session()?.docs_mut(), &mods, list)?;
        self.notice = tr!("Registered {added} new alias(es) in {list}. Press s to save.", added, list = archive_list_key(list));
        Ok(())
    }

    // ---- Pip-Boy colors

    fn ensure_pipboy(&mut self) {
        let prefix = self.state.prefix.clone();
        if self.pipboy_prefix != prefix || self.pipboy.as_ref().is_none_or(|session| session.pending_count() == 0) {
            let sync_all = self.pipboy.as_ref().is_some_and(|session| session.sync_all);
            self.pipboy = prefix.as_deref().map(PipboySession::load);
            if let Some(session) = self.pipboy.as_mut() { session.sync_all = sync_all; }
            self.pipboy_prefix = prefix;
        }
    }
    fn pipboy_session(&mut self) -> Result<&mut PipboySession> { self.pipboy.as_mut().context(tr!("set the Proton/Wine prefix first (--prefix, or choose one on the Dashboard)")) }
    fn pipboy_adjust(&mut self, delta: i16) -> Result<()> {
        let (target, channel) = (self.pipboy_target, self.pipboy_channel);
        let session = self.pipboy_session()?;
        let color = session.color(target).nudge(channel, delta);
        session.set_color(target, color);
        Ok(())
    }
    fn pipboy_cycle_target(&mut self, direction: isize) {
        let position = Target::ALL.iter().position(|each| *each == self.pipboy_target).unwrap_or(0) as isize;
        self.pipboy_target = Target::ALL[(position + direction).rem_euclid(Target::ALL.len() as isize) as usize];
    }
    fn pipboy_set_hex(&mut self, text: &str) -> Result<()> {
        let color = Rgb::parse_hex(text)?;
        let target = self.pipboy_target;
        self.pipboy_session()?.set_color(target, color);
        self.notice = tr!("{name} set to {color}. Press s to save.", name = target.name(), color = color.to_hex());
        Ok(())
    }
    fn pipboy_next_preset(&mut self) -> Result<()> {
        let target = self.pipboy_target;
        let session = self.pipboy_session()?;
        let current = session.color(target);
        let position = pipboy::PRESETS.iter().position(|(_, color)| *color == current).map_or(0, |index| index + 1) % pipboy::PRESETS.len();
        let (name, color) = pipboy::PRESETS[position];
        session.set_color(target, color);
        self.notice = tr!("{name} preset: {name2}", name = target.name(), name2 = pipboy::preset_name(name));
        Ok(())
    }
    fn pipboy_save(&mut self) -> Result<()> {
        let backups = self.backups_dir();
        let result = self.pipboy_session()?.save(&backups);
        self.notice = activity::logged(&self.state_file, "Save Pip-Boy colors", result, |summary| summary.message("color(s)"))?.message("color(s)");
        Ok(())
    }

    // ---- profiles

    fn selected_profile_name(&self) -> Option<String> { self.state.profiles.get(self.selected.min(self.state.profiles.len().saturating_sub(1))).map(|profile| profile.name.clone()) }
    /// What pressing a profile key does. No wildcard arm: a new [`ActionKind`] must be given behavior here.
    fn profile_key(&mut self, kind: ActionKind) {
        if kind.needs_existing_profile() && self.state.profiles.is_empty() { self.notice = tr!("There are no profiles yet. Press s to save the current setup as one").into(); return; }
        let result = match kind {
            ActionKind::SaveNew => { self.input_mode = InputMode::SaveProfile; self.input = Some(String::new()); self.notice = tr!("Name for the new profile (blank for the next free number), then Enter (Esc cancels)").into(); Ok(()) }
            ActionKind::Update => self.profile_update(),
            ActionKind::Rename => { self.input_mode = InputMode::RenameProfile; self.input = self.selected_profile_name(); self.notice = tr!("New name for the selected profile, then Enter").into(); Ok(()) }
            ActionKind::Delete => { if let Some(name) = self.selected_profile_name() { self.notice = tr!("Delete profile '{name}'? Press y to confirm or n to cancel", name); self.pending_delete_profile = Some(name); } Ok(()) }
            ActionKind::Load => self.profile_load(false),
            ActionKind::LoadModsOnly => self.profile_load(true),
            ActionKind::SetBranch => match self.state.profiles.get(self.selected.min(self.state.profiles.len().saturating_sub(1))).map(|profile| (profile.name.clone(), profiles::next_branch(profile.branch))) {
                Some((name, next)) => self.profile_do(Action::SetBranch(&name, next)),
                None => Ok(()),
            },
        };
        report(self, "Profile", result);
    }
    fn profile_do(&mut self, action: Action) -> Result<()> {
        let done = profiles::perform_here(&mut self.state, &self.state_file, action)?;
        self.save()?;
        if done.ini_changed { self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None; } // the INI changed under any open editor
        self.notice = done.message;
        if done.redeploy { if let Err(error) = self.deploy() { self.notice = tr!("{notice}. Deployment update failed: {error}", error = format!("{error:#}"), notice = self.notice); } }
        self.refresh_health_quietly();
        Ok(())
    }
    fn profile_save_new(&mut self, name: &str) -> Result<()> {
        self.profile_do(Action::SaveNew(name))?;
        if let Some(index) = self.state.profiles.iter().position(|profile| profile.name.eq_ignore_ascii_case(name.trim())).or(self.state.profiles.len().checked_sub(1)) { self.selected = index; }
        Ok(())
    }
    fn profile_update(&mut self) -> Result<()> { let name = self.selected_profile_name().context(tr!("no profile selected"))?; self.profile_do(Action::Update(&name)) }
    fn profile_rename(&mut self, new_name: &str) -> Result<()> { let name = self.selected_profile_name().context(tr!("no profile selected"))?; self.profile_do(Action::Rename(&name, new_name)) }
    fn profile_delete(&mut self, name: &str) -> Result<()> { self.profile_do(Action::Delete(name))?; self.selected = self.selected.min(self.state.profiles.len().saturating_sub(1)); Ok(()) }
    fn profile_load(&mut self, mods_only: bool) -> Result<()> { let name = self.selected_profile_name().context(tr!("no profile selected"))?; self.profile_do(Action::Load { name: &name, mods_only }) }

    // ---- themes

    fn reload_themes(&mut self) {
        let (themes, warnings) = theme::load_all(&theme::themes_dir(&self.state_file));
        self.themes = themes; self.theme_warnings = warnings;
    }
    fn selected_theme(&self) -> Option<&Theme> { self.themes.get(self.selected) }
    fn theme_apply_selected(&mut self) -> Result<()> {
        let chosen = self.selected_theme().context(tr!("no theme selected"))?.clone();
        self.state.theme_id = chosen.id.clone();
        self.save()?;
        self.notice = tr!("Theme: {name}", name = chosen.name);
        Ok(())
    }
    fn theme_import(&mut self, path: &Path) -> Result<()> {
        let dir = theme::themes_dir(&self.state_file);
        let imported = theme::import_into(&dir, path)?;
        self.reload_themes();
        self.selected = self.themes.iter().position(|each| each.id == imported.id).unwrap_or(0);
        self.notice = tr!("Imported theme {name}. Press Enter to use it.", name = imported.name);
        Ok(())
    }
    fn theme_copy(&mut self, name: &str) -> Result<()> {
        let dir = theme::themes_dir(&self.state_file);
        let source = self.selected_theme().context(tr!("no theme selected"))?.clone();
        let copy = theme::copy_as(&dir, &source, name)?;
        self.reload_themes();
        self.selected = self.themes.iter().position(|each| each.id == copy.id).unwrap_or(0);
        self.notice = tr!("Created {name}. Press e to change its colors, Enter to use it.", name = copy.name);
        Ok(())
    }
    /// `role=#hex`, for example `primary=#ff8800`. Only your own themes can be edited; built-in ones are copied first.
    fn theme_edit(&mut self, spec: &str) -> Result<()> {
        let mut chosen = self.selected_theme().context(tr!("no theme selected"))?.clone();
        anyhow::ensure!(!theme::is_builtin(&chosen.id), "{}", tr!("built-in themes cannot be changed. Press c to make a copy first"));
        let (key, value) = spec.split_once('=').context(tr!("use role=#hex, for example primary=#ff8800"))?;
        let role = Role::from_key(key).with_context(|| tr!("unknown color '{key}'. Roles: {roles}", key = key.trim(), roles = Role::ALL.map(|role| role.key()).join(", ")))?;
        chosen.set_color(role, theme::Color::parse(value)?);
        theme::save_user_theme(&theme::themes_dir(&self.state_file), &chosen)?;
        let id = chosen.id.clone();
        self.reload_themes();
        self.selected = self.themes.iter().position(|each| each.id == id).unwrap_or(0);
        self.notice = format!("{} = {}", role.label(), chosen.color(role).to_hex());
        Ok(())
    }
    fn theme_delete(&mut self, id: &str) -> Result<()> {
        theme::delete_user_theme(&theme::themes_dir(&self.state_file), id)?;
        if self.state.theme_id == id { self.state.theme_id = theme::DEFAULT_THEME_ID.into(); self.save()?; }
        self.reload_themes();
        self.selected = self.selected.min(self.themes.len().saturating_sub(1));
        self.notice = tr!("Deleted theme").into();
        Ok(())
    }
    fn toggle_selected_archive_list(&mut self) -> Result<()> {
        let index = self.selected.min(self.state.mods.len().saturating_sub(1));
        anyhow::ensure!(self.state.mods.get(index).is_some_and(|entry| is_ba2_file(&entry.source)), tr!("select a BA2 mod first"));
        let entry = &mut self.state.mods[index];
        entry.archive_list = match entry.archive_list { ArchiveList::Index => ArchiveList::Archive2, ArchiveList::Archive2 => ArchiveList::Index };
        self.state.deployment_pending = true;
        self.save()?;
        self.notice = tr!("{name} now uses {archive_list}; press d to apply", name = self.state.mods[index].name, archive_list = archive_list_key(self.state.mods[index].archive_list));
        Ok(())
    }

    fn set_selected_mod_group(&mut self, value: &str) -> Result<()> {
        let index = self.selected.min(self.state.mods.len().saturating_sub(1));
        self.notice = groups::assign(&mut self.state, &self.state_file, index, value)?;
        Ok(())
    }
    fn selected_group(&self) -> Option<String> { self.state.groups.get(self.selected.min(self.state.groups.len().saturating_sub(1))).cloned() }
    fn create_group(&mut self, value: &str) -> Result<()> {
        self.notice = groups::create(&mut self.state, &self.state_file, value)?;
        self.selected = self.state.groups.iter().position(|group| group.eq_ignore_ascii_case(value.trim())).unwrap_or(0);
        Ok(())
    }
    fn rename_selected_group(&mut self, value: &str) -> Result<()> {
        let old = self.selected_group().context(tr!("that group no longer exists"))?;
        self.notice = groups::rename(&mut self.state, &self.state_file, &old, value)?;
        self.selected = self.state.groups.iter().position(|group| group.eq_ignore_ascii_case(value.trim())).unwrap_or(0);
        Ok(())
    }
    fn edit_group_members(&mut self) {
        let Some(group) = self.selected_group() else { return; };
        let checked = groups::members(&self.state, &group);
        let rows = self.state.mods.iter().map(|entry| {
            let label = entry.group.as_deref().filter(|name| !name.eq_ignore_ascii_case(&group))
                .map_or_else(|| entry.name.clone(), |name| format!("{}  ({name})", entry.name));
            (entry.name.clone(), label)
        }).collect();
        self.membership = Some(MembershipPicker { target: MembershipTarget::Group(group), rows, checked, selected: 0 });
    }

    fn edit_profile_groups(&mut self) {
        let Some(profile) = self.state.profiles.get(self.selected.min(self.state.profiles.len().saturating_sub(1))) else { return; };
        let rows = self.state.groups.iter().map(|group| (group.clone(), group.clone())).collect();
        self.membership = Some(MembershipPicker { target: MembershipTarget::Profile(profile.name.clone()), rows,
            checked: profile.groups.iter().cloned().collect(), selected: 0 });
    }

    fn create_profile_group(&mut self, name: &str) {
        self.notice = groups::create_from_profile(&mut self.state, &self.state_file, name).unwrap_or_else(|error| format!("{error:#}"));
    }

    fn membership_key(&mut self, key: KeyCode) {
        let Some(mut picker) = self.membership.take() else { return; };
        match key {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                let result = match &picker.target {
                    MembershipTarget::Group(name) => groups::edit_members(&mut self.state, &self.state_file, name, &picker.checked),
                    MembershipTarget::Profile(name) => profiles::set_groups(&mut self.state, &self.state_file, name, &picker.checked),
                };
                match result {
                    Ok(message) => { self.notice = message; return; }
                    Err(error) => self.notice = format!("{error:#}"),
                }
            }
            KeyCode::Down | KeyCode::Char('j') => picker.selected = (picker.selected + 1).min(picker.rows.len().saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Char(' ') => if let Some((key, _)) = picker.rows.get(picker.selected) {
                if !picker.checked.remove(key) { picker.checked.insert(key.clone()); }
            },
            _ => {}
        }
        self.membership = Some(picker);
    }

    fn toggle_selected_group(&mut self) -> Result<()> {
        let Some(group) = self.selected_group() else { return Ok(()) };
        self.notice = groups::toggle(&mut self.state, &self.state_file, &group)?;
        Ok(())
    }
    fn delete_selected_group(&mut self) -> Result<()> {
        let Some(group) = self.selected_group() else { return Ok(()) };
        self.notice = groups::delete(&mut self.state, &self.state_file, &group)?;
        self.selected = self.selected.min(self.state.groups.len().saturating_sub(1));
        Ok(())
    }

    /// Reorder the mod list (one step, to the top or bottom, or all enabled mods to the top). The selection follows the mod.
    fn order_mod(&mut self, action: OrderAction) -> Result<()> {
        if self.state.mods.is_empty() { self.notice = tr!("There are no mods to move").into(); return Ok(()); }
        let outcome = modorder::apply_to_state(&mut self.state, action, self.selected)?;
        self.selected = outcome.index;
        if outcome.changed { self.save()?; self.notice = tr!("{message}; press d once to apply", message = outcome.message); } else { self.notice = outcome.message; }
        Ok(())
    }
    fn remove_mod(&mut self, index: usize) -> Result<()> {
        let result = library::remove_mod(&mut self.state, &self.state_file, index);
        self.selected = self.selected.min(self.state.mods.len().saturating_sub(1));
        self.refresh_health_quietly();
        self.notice = result?;
        Ok(())
    }
}
fn cached_mod_size(app: &App, entry: &b_for_brahmin_tui::ModEntry) -> Option<u64> { app.mod_sizes.borrow_mut().mod_size(&app.state, entry) }
/// Hand `text` to `$VISUAL`/`$EDITOR` (vi when neither is set) in a temporary file named with `extension`, and return what the editor
/// saved. The terminal leaves the alternate screen while the editor runs.
fn edit_externally<B: ratatui::backend::Backend<Error: Send + Sync + 'static> + io::Write>(app: &App, terminal: &mut Terminal<B>, text: &str, extension: &str) -> Result<String> {
    let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| "vi".into());
    let mut parts = editor.split_whitespace();
    let executable = parts.next().context(tr!("VISUAL/EDITOR is empty"))?;
    let args = parts.collect::<Vec<_>>();
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let temp = app.state_file.parent().context(tr!("state directory missing"))?.join(format!(".b-for-brahmin-edit-{nonce}.{extension}"));
    fs::create_dir_all(temp.parent().context(tr!("state directory missing"))?)?;
    {
        use std::io::Write;
        let mut buffer = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        buffer.write_all(text.as_bytes())?;
    }
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    let editor_result = Command::new(executable).args(args).arg(&temp).status().context(tr!("launching configured editor"));
    let restore_result = (|| -> Result<()> {
        enable_raw_mode()?;
        execute!(terminal.backend_mut(), EnterAlternateScreen)?;
        terminal.hide_cursor()?;
        terminal.clear()?;
        Ok(())
    })();
    restore_result?;
    let status = match editor_result { Ok(status) => status, Err(error) => { let _ = fs::remove_file(&temp); return Err(error); } };
    if !status.success() { let _ = fs::remove_file(&temp); anyhow::bail!("editor exited with status {status}"); }
    let edited = (|| -> io::Result<String> {
        use std::{io::Read, os::unix::fs::OpenOptionsExt};
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        let mut file = fs::OpenOptions::new().read(true).custom_flags(flags.bits() as i32).open(&temp)?;
        if !file.metadata()?.is_file() { return Err(io::Error::other("The editing buffer is no longer a regular file")); }
        let mut contents = String::new();
        file.read_to_string(&mut contents)?;
        Ok(contents)
    })();
    let _ = fs::remove_file(&temp);
    edited.context(tr!("editor removed its temporary file"))
}
fn edit_ini_external<B: ratatui::backend::Backend<Error: Send + Sync + 'static> + io::Write>(app: &mut App, terminal: &mut Terminal<B>) -> Result<()> {
    let _ = app.ini_file.as_ref().context(tr!("open Fallout76Custom.ini or Fallout76Prefs.ini first"))?;
    app.reload_ini_if_changed()?;
    let contents = edit_externally(app, terminal, &app.ini_content.clone(), "ini")?;
    if contents != app.ini_content { app.save_ini_contents(&contents, tr!("Saved full-file INI edit")) }
    else { app.notice = tr!("INI file unchanged").into(); Ok(()) }
}
/// `e` in the attach picker: edit the highlighted INI, JSON or XML file in the external editor. It is saved (after a backup) only when it is
/// well formed; otherwise the edit is kept and the next `e` starts from it, so nothing typed is lost.
fn edit_in_game<B: ratatui::backend::Backend<Error: Send + Sync + 'static> + io::Write>(app: &mut App, terminal: &mut Terminal<B>, restore: bool) -> Result<()> {
    let (entries, _) = in_game::catalog(&app.state, &app.state_file);
    let entry = &entries[app.selected.min(entries.len() - 1)];
    let mut editor = if app.in_game_draft.as_ref().is_some_and(|draft| draft.selection() == entry.selection && !restore) {
        app.in_game_draft.take().unwrap()
    } else {
        in_game::Editor::open_selection(&app.state, &app.state_file, &entry.selection)?
    };
    let text = if restore {
        let backups = editor.backups(&app.state_file)?;
        let latest = backups.first().context(tr!("No backups yet"))?;
        editor.backup_text(&app.state_file, latest)?
    } else {
        editor.text.clone()
    };
    let extension = editor.path().extension().and_then(|ext| ext.to_str()).unwrap_or("json").to_ascii_lowercase();
    match edit_externally(app, terminal, &text, &extension) {
        Ok(edited) => editor.text = edited,
        Err(error) => { if editor.dirty() { app.in_game_draft = Some(editor); } return Err(error); }
    }
    if restore && editor.dirty() {
        app.pending_config_restore = Some(editor);
        app.notice = tr!("Restore the latest config backup? Press y to confirm or Esc to cancel.").into();
    } else {
        save_in_game(app, editor);
    }
    Ok(())
}

fn save_in_game(app: &mut App, mut editor: in_game::Editor) {
    let warnings = editor.validate();
    match editor.save(&mut app.state, &app.state_file) {
        Ok(message) => {
            app.notice = message;
            if let Some(warning) = warnings.iter().find(|issue| !issue.error) {
                app.notice.push_str(&format!(" • {}", warning.message));
            }
        }
        Err(error) => {
            app.notice = tr!("Not saved, {problem}. Press e to fix it; your edit is kept", problem = format!("{error:#}"));
            app.in_game_draft = Some(editor);
        }
    }
}

fn edit_attached_external<B: ratatui::backend::Backend<Error: Send + Sync + 'static> + io::Write>(app: &mut App, terminal: &mut Terminal<B>) -> Result<()> {
    let picker = app.picker.as_ref().context(tr!("no files are being picked"))?;
    let relative = picker.choices.get(picker.selected).filter(|choice| !choice.directory).context(tr!("no file is selected"))?.path.clone();
    let path = library::attached_root(&app.state, &app.state_file).join(&relative);
    let kind = configs::kind_of(&path).with_context(|| tr!("{path} is not an INI, JSON or XML file", path = relative.display()))?;
    let text = match app.unsaved_edit.take() { Some((pending, text)) if pending == path => text, _ => configs::open(&path)? };
    let extension = path.extension().map(|ext| ext.to_string_lossy().into_owned()).unwrap_or_default();
    let edited = edit_externally(app, terminal, &text, &extension)?;
    if edited == configs::open(&path)? { app.notice = tr!("{name} unchanged", name = relative.display()); return Ok(()); }
    let problems = configs::check(kind, &edited);
    if let Some(error) = problems.iter().find(|problem| problem.error) {
        app.notice = tr!("Not saved, {problem}. Press e to fix it; your edit is kept", problem = error.text());
        app.unsaved_edit = Some((path, edited));
        return Ok(());
    }
    app.notice = configs::save(&app.state_file, &path, &edited)?;
    Ok(())
}
/// `e` on the BA2 page: open the selected text entry in the external editor and repack the archive with the result.
fn edit_ba2_entry_external<B: ratatui::backend::Backend<Error: Send + Sync + 'static> + io::Write>(app: &mut App, terminal: &mut Terminal<B>) -> Result<()> {
    let (index, name) = app.selected_ba2_text_entry()?;
    let text = ba2edit::read_text(&app.state.mods[index].source, &name)?;
    let extension = Path::new(&name.replace('\\', "/")).extension().map(|ext| ext.to_string_lossy().to_lowercase()).unwrap_or_else(|| "txt".into());
    let edited = edit_externally(app, terminal, &text, &extension)?;
    if edited == text { app.notice = tr!("{name} unchanged", name); return Ok(()); }
    app.save_ba2_text(index, &name, &edited)
}
fn run(app: &mut App) -> Result<()> {
    // a panic must not leave the terminal in raw mode on the alternate screen: put it back, then report the panic as usual
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| { let _ = disable_raw_mode(); let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show); default_hook(info); }));
    enable_raw_mode()?;
    let mut stdout = io::stdout(); execute!(stdout, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    let result = loop {
        app.watch_ini();
        app.playing = app.audio.now_playing().map(str::to_string);
        // bundle actions (build, dissolve, n on Mods) change the list the Bundles search was worked out from
        if app.page == Feature::Bundles && app.bundle_filter.is_active() { let rows = app.bundle_search_rows(); app.bundle_filter.refresh(&rows); }
        terminal.draw(|f| draw(f, app))?;
        // an animation playing needs frequent redraws; otherwise wake up a few times a second
        let playing = app.page == Feature::Archives && app.ba2_anim.as_ref().is_some_and(|(_, _, _, paused)| paused.is_none());
        if event::poll(Duration::from_millis(if playing { 40 } else { 100 }))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press { continue; }
                if app.membership.is_some() { app.membership_key(key.code); continue; }
                if let Some(name) = app.pending_profile_group.take() {
                    if key.code == KeyCode::Char('y') { app.create_profile_group(&name); }
                    else { app.notice = tr!("Cancelled").into(); }
                    continue;
                }
                if let Some(mut picker) = app.picker.take() {
                    let count = picker.choices.len();
                    match key.code {
                        KeyCode::Down | KeyCode::Char('j') => picker.selected = (picker.selected + 1).min(count.saturating_sub(1)),
                        KeyCode::Up | KeyCode::Char('k') => picker.selected = picker.selected.saturating_sub(1),
                        KeyCode::Char(' ') => attached::toggle(&mut picker.choices, picker.selected),
                        KeyCode::Esc => { app.notice = tr!("Attached files unchanged").into(); app.unsaved_edit = None; continue; }
                        KeyCode::Enter => { app.picker = Some(picker); let result = app.save_picker(); report(app, tr!("Could not attach the files"), result); continue; }
                        KeyCode::Char('e') => { app.picker = Some(picker); if let Err(error) = edit_attached_external(app, &mut terminal) { app.notice = format!("{error:#}"); } continue; }
                        _ => {}
                    }
                    app.picker = Some(picker);
                    continue;
                }
                if let Some(scroll) = app.help_scroll {
                    app.help_scroll = match key.code {
                        KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Enter => None,
                        KeyCode::Down | KeyCode::Char('j') => Some(scroll.saturating_add(1)),
                        KeyCode::Up | KeyCode::Char('k') => Some(scroll.saturating_sub(1)),
                        KeyCode::PageDown | KeyCode::Char(' ') => Some(scroll.saturating_add(10)),
                        KeyCode::PageUp => Some(scroll.saturating_sub(10)),
                        KeyCode::Home => Some(0),
                        _ => Some(scroll),
                    };
                    continue;
                }
                if let Some(at) = app.launch_pick.take() {
                    let choices = app.launch_choices();
                    match key.code {
                        KeyCode::Down | KeyCode::Char('j') => app.launch_pick = Some((at + 1).min(choices.len() - 1)),
                        KeyCode::Up | KeyCode::Char('k') => app.launch_pick = Some(at.saturating_sub(1)),
                        KeyCode::Enter | KeyCode::Char('G') => { let setup = choices.get(at).cloned().flatten(); app.launch_chosen(setup, launch::spawn_detached); }
                        KeyCode::Esc | KeyCode::Char('n') => app.notice = tr!("Launch cancelled").into(),
                        _ => app.launch_pick = Some(at),
                    }
                    continue;
                }
                if app.pending_delete_backups {
                    app.pending_delete_backups = false;
                    match key.code {
                        KeyCode::Char('y') => { let result = app.delete_marked_backups(); report(app, tr!("Could not delete the backups"), result); }
                        _ => app.notice = tr!("Delete cancelled").into(),
                    }
                    continue;
                }
                if let Some(index) = app.pending_remove.take() {
                    match key.code {
                        KeyCode::Char('y') => if let Err(e) = app.remove_mod(index) { app.notice = tr!("Remove failed: {e}", e = format!("{e:#}")); },
                        KeyCode::Char('n') | KeyCode::Esc => app.notice = tr!("Remove cancelled").into(),
                        _ => app.pending_remove = Some(index),
                    }
                    continue;
                }
                if let Some(name) = app.pending_delete_profile.take() {
                    match key.code {
                        KeyCode::Char('y') => { let result = app.profile_delete(&name); report(app, tr!("Could not delete profile"), result); }
                        KeyCode::Char('n') | KeyCode::Esc => app.notice = tr!("Delete cancelled").into(),
                        _ => app.pending_delete_profile = Some(name),
                    }
                    continue;
                }
                if let Some(name) = app.pending_dissolve.take() {
                    match key.code {
                        KeyCode::Char('y') => { let result = app.bundle_dissolve(&name); report(app, tr!("Could not dissolve the bundle"), result); }
                        KeyCode::Char('n') | KeyCode::Esc => app.notice = tr!("Cancelled").into(),
                        _ => app.pending_dissolve = Some(name),
                    }
                    continue;
                }
                if let Some(setting) = app.pending_setting.take() {
                    match key.code {
                        KeyCode::Char('y') => { let result = app.setting_run(setting); report(app, setting.label(), result); }
                        KeyCode::Char('n') | KeyCode::Esc => app.notice = tr!("Cancelled").into(),
                        _ => app.pending_setting = Some(setting),
                    }
                    continue;
                }
                if let Some(id) = app.pending_delete_theme.take() {
                    match key.code {
                        KeyCode::Char('y') => { let result = app.theme_delete(&id); report(app, tr!("Could not delete theme"), result); }
                        KeyCode::Char('n') | KeyCode::Esc => app.notice = tr!("Delete cancelled").into(),
                        _ => app.pending_delete_theme = Some(id),
                    }
                    continue;
                }
                if let Some(backup) = app.pending_restore.take() {
                    match key.code {
                        KeyCode::Char('y') => if let Err(e) = app.restore_backup(&backup) { app.notice = tr!("Restore failed: {e}", e = format!("{e:#}")); },
                        KeyCode::Char('n') | KeyCode::Esc => app.notice = tr!("Restore cancelled").into(),
                        _ => app.pending_restore = Some(backup),
                    }
                    continue;
                }
                if app.input.is_some() {
                    let searching = matches!(app.input_mode, InputMode::Ba2Search | InputMode::BundleSearch);
                    match key.code {
                        KeyCode::Esc if matches!(app.input_mode, InputMode::ModSearch) => { app.input = None; app.selected = app.mod_search_origin; app.notice = tr!("Search cancelled").into(); }
                        KeyCode::Down | KeyCode::Up if matches!(app.input_mode, InputMode::ModSearch) => { let query = app.input.clone().unwrap_or_default(); app.find_next_mod(&query, key.code == KeyCode::Down); }
                        KeyCode::Esc if searching => { app.input = None; app.apply_search(app.input_mode, ""); app.notice = tr!("Search cleared").into(); }
                        KeyCode::Esc => app.input = None,
                        KeyCode::Enter => {
                            let value = app.input.take().unwrap();
                            let result = match app.input_mode {
                                InputMode::Ba2Search | InputMode::BundleSearch => Ok(()),
                                InputMode::ModSearch => { app.mod_search_query = value.trim().to_string(); if !app.mod_search_query.is_empty() { app.notice = app.found_mod_notice(); } Ok(()) }
                                InputMode::SettingPath => app.setting_path(&value),
                                InputMode::BundleName => app.bundle_assign(&value),
                                InputMode::BundleFiles => app.bundle_add_files(&value),
                                InputMode::ImportStandalone => library::import_standalone(&mut app.state, &app.state_file, &typed_path(&value)).map(|added| app.after_add(added)),
                                InputMode::ImportFolder => app.import_folder(&typed_path(&value)),
                                InputMode::ImportArchive => app.import_archive(&typed_path(&value)),
                                InputMode::ImportBa2 => app.import_ba2(&typed_path(&value)),
                                InputMode::AddFiles => app.add_files_from_input(&value),
                                InputMode::PublisherProfile => {
                                    let name = app.selected_profile_name().context(tr!("no profile selected"));
                                    name.and_then(|name| b_for_brahmin_tui::publisher_export::export_to(&app.state, &app.state_file, &name, &typed_path(&value)))
                                        .map(|notice| { app.notice = notice; })
                                }
                                InputMode::PackDraft => {
                                    let path = typed_path(&value);
                                    use b_for_brahmin_tui::publisher_export::{export_pack_draft, export_profile_pack_draft};
                                    let exported = if app.page == Feature::Profiles {
                                        app.selected_profile_name().context(tr!("no profile selected"))
                                            .and_then(|name| export_profile_pack_draft(&app.state, &name, &path))
                                    } else {
                                        export_pack_draft(&app.state, &path)
                                    };
                                    exported.map(|()| app.notice = format!("Pack draft saved to {}.", path.display()))
                                }
                                InputMode::PackDependency => app.edit_pack_dependency(&value),
                                InputMode::ExportList => app.export_list(&typed_path(&value)),
                                InputMode::ShareExport => app.export_for_sharing(&typed_path(&value)),
                                InputMode::ImportList => app.import_list(&typed_path(&value)),
                                InputMode::EditIni => app.edit_ini(&value),
                                InputMode::SetModGroup => app.set_selected_mod_group(&value),
                                InputMode::CreateGroup => app.create_group(&value),
                                InputMode::RenameGroup => app.rename_selected_group(&value),
                                InputMode::PipboyHex => app.pipboy_set_hex(&value),
                                InputMode::ImportTheme => app.theme_import(&typed_path(&value)),
                                InputMode::CopyTheme => app.theme_copy(&value),
                                InputMode::EditTheme => app.theme_edit(&value),
                                InputMode::SaveProfile => app.profile_save_new(&value),
                                InputMode::RenameProfile => app.profile_rename(&value),
                            };
                            if let Err(e) = result { app.notice = tr!("Action failed: {e}", e = format!("{e:#}")); }
                        }
                        KeyCode::Backspace => { app.input.as_mut().unwrap().pop(); }
                        KeyCode::Char(c) => app.input.as_mut().unwrap().push(c),
                        _ => {}
                    }
                    if searching && matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace) { if let Some(query) = app.input.clone() { app.apply_search(app.input_mode, &query); } }
                    if matches!(app.input_mode, InputMode::ModSearch) && matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace) { if let Some(query) = app.input.clone() { app.find_mod(&query); } }
                    continue;
                }
                if let Some(editor) = app.pending_config_restore.take() {
                    if key.code == KeyCode::Char('y') {
                        save_in_game(app, editor);
                    } else {
                        app.notice = tr!("Cancelled").into();
                    }
                    continue;
                }
                if let KeyCode::Char(c) = key.code { if let Some(feature) = feature_for_key(c) { app.open_feature(feature); continue; } }
                match key.code {
                    KeyCode::Char('q') => break Ok(()),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::InGame => {
                        app.selected = (app.selected + 1).min(in_game::catalog(&app.state, &app.state_file).0.len() - 1);
                    }
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::InGame => {
                        app.selected = app.selected.saturating_sub(1);
                    }
                    KeyCode::Enter | KeyCode::Char('e' | 'r') if app.page == Feature::InGame => {
                        let result = edit_in_game(app, &mut terminal, key.code == KeyCode::Char('r'));
                        report(app, tr!("In-game config"), result);
                    }
                    KeyCode::Tab => app.cycle_feature(1),
                    KeyCode::BackTab => app.cycle_feature(-1),
                    KeyCode::Char('G') if app.state.profiles.is_empty() => app.launch_game(launch::spawn_detached),
                    KeyCode::Char('G') => { let choices = app.launch_choices(); app.launch_pick = Some(choices.iter().position(|choice| *choice == app.state.launch_setup).unwrap_or(0)); app.notice = tr!("Choose a launch setup: j/k, Enter or G starts the game, Esc cancels").into(); },
                    KeyCode::Char('r') if app.page == Feature::Dashboard => app.refresh_health(),
                    KeyCode::Char('r') if app.page == Feature::Activity => app.load_activity(),
                    KeyCode::Enter if app.page == Feature::Settings => app.setting_choose(),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Bundles => app.selected = app.bundle_filter.step(app.selected, app.state.bundles.len(), 1),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Bundles => app.selected = app.bundle_filter.step(app.selected, app.state.bundles.len(), -1),
                    KeyCode::Char('p') | KeyCode::Enter if app.page == Feature::Bundles => { let result = app.bundle_build(); report(app, tr!("Could not build the bundle"), result); },
                    KeyCode::Char('f') if app.page == Feature::Bundles && app.selected_bundle().is_some() => { app.input_mode = InputMode::BundleFiles; app.input = Some(String::new()); app.notice = tr!("File or folder to add to the bundle, optionally |folder inside it (e.g. ~/rock.nif|Meshes/Rocks). Enter adds, Esc cancels").into(); },
                    KeyCode::Char('D') if app.page == Feature::Bundles && app.selected_bundle().is_some() => { let name = app.selected_bundle().map(|bundle| bundle.name.clone()).unwrap_or_default(); app.notice = tr!("Dissolve {name}? Its archives go to the Trash and its members are enabled again. Press y to confirm or n to cancel", name); app.pending_dissolve = Some(name); },
                    KeyCode::Char('b') if app.page == Feature::Dashboard => { let result = app.switch_branch(); report(app, tr!("Could not switch branch"), result); },
                    KeyCode::Char('R') if app.page == Feature::Mods => { let result = startup::rescan(&mut app.state, &app.state_file); match result { Ok(message) => { app.notice = message; app.refresh_health_quietly(); } Err(error) => app.notice = format!("{error:#}") } },
                    KeyCode::Char('c') if app.page == Feature::Mods => { let result = app.open_picker(); report(app, tr!("Could not list the files"), result); },
                    KeyCode::Char(' ') if app.page == Feature::Backups && !app.backups.is_empty() => { let at = app.backup_selected.min(app.backups.len() - 1); if !app.backup_marked.remove(&at) { app.backup_marked.insert(at); } app.backup_selected = (at + 1).min(app.backups.len() - 1); },
                    KeyCode::Char('M') if app.page == Feature::Backups => { if app.backup_marked.len() == app.backups.len() { app.backup_marked.clear(); } else { app.backup_marked = (0..app.backups.len()).collect(); } },
                    KeyCode::Char('D') if app.page == Feature::Backups => { if app.backup_marked.is_empty() && !app.backups.is_empty() { app.backup_marked.insert(app.backup_selected.min(app.backups.len() - 1)); }
                        if !app.backup_marked.is_empty() { app.pending_delete_backups = true; app.notice = tr!("Delete {count} backup(s) for good? Press y to confirm, any other key cancels", count = app.backup_marked.len()); } },
                    KeyCode::Enter if app.page == Feature::Mods && !app.state.mods.is_empty() => { let index = app.selected.min(app.state.mods.len() - 1); match details::of(&app.state, index) { Ok(found) => app.mod_details = Some(found), Err(error) => app.notice = format!("{error:#}") } },
                    KeyCode::Char('I') if app.page == Feature::Mods => { match downloads::import_all(&mut app.state, &app.state_file) { Ok(imports) => app.notice = imports.summary(), Err(error) => app.notice = format!("{error:#}") } app.refresh_health_quietly(); },
                    KeyCode::Char('K') if app.page == Feature::Mods => { match downloads::skip_all(&mut app.state, &app.state_file) { Ok(message) => app.notice = message, Err(error) => app.notice = format!("{error:#}") } app.refresh_health_quietly(); },
                    KeyCode::Char('S') if app.page == Feature::Mods => { app.mod_sizes.borrow_mut().clear(); app.notice = tr!("Mod sizes refreshed").into(); },
                    KeyCode::Enter if app.page == Feature::Dashboard && !app.health.is_empty() => app.open_selected_finding(),
                    KeyCode::Char('?') => app.help_scroll = Some(0),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Archives => app.ba2_selected = app.ba2_filter.step(app.ba2_selected, app.ba2_entries.len(), 1),
                    KeyCode::PageDown if app.page == Feature::Archives => app.ba2_selected = app.ba2_filter.step(app.ba2_selected, app.ba2_entries.len(), PAGE_STEP),
                    KeyCode::PageUp if app.page == Feature::Archives => app.ba2_selected = app.ba2_filter.step(app.ba2_selected, app.ba2_entries.len(), -PAGE_STEP),
                    KeyCode::Home if app.page == Feature::Archives => app.ba2_selected = app.ba2_filter.step(0, app.ba2_entries.len(), 0),
                    KeyCode::End if app.page == Feature::Archives => app.ba2_selected = app.ba2_filter.step(app.ba2_entries.len(), app.ba2_entries.len(), 0),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Archives => app.ba2_selected = app.ba2_filter.step(app.ba2_selected, app.ba2_entries.len(), -1),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::About => { let lines: usize = about::sections(&app.state, &app.state_file, Vec::new()).iter().map(|section| section.rows.len() + 2).sum(); app.selected = (app.selected + 1).min(lines + 12); }
                    // Terminals send Shift+F3 either as F3 with Shift or, in rxvt and the Linux console, as F15.
                    KeyCode::F(3) if app.page == Feature::Mods => app.repeat_mod_search(!key.modifiers.contains(KeyModifiers::SHIFT)),
                    KeyCode::F(15) if app.page == Feature::Mods => app.repeat_mod_search(false),
                    KeyCode::Char('/') if app.page == Feature::Mods && !app.state.mods.is_empty() => { app.mod_search_origin = app.selected.min(app.state.mods.len() - 1); app.input_mode = InputMode::ModSearch; app.input = Some(String::new()); app.find_mod(""); },
                    KeyCode::Char('/') if matches!(app.page, Feature::Archives | Feature::Bundles) => {
                        let (mode, query) = if app.page == Feature::Archives { (InputMode::Ba2Search, app.ba2_filter.query().to_string()) } else { (InputMode::BundleSearch, app.bundle_filter.query().to_string()) };
                        app.input_mode = mode; app.input = Some(query);
                        app.notice = tr!("Type to narrow the list; Enter keeps the search, Esc clears it").into();
                    }
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Conflicts => app.conflicts.move_selection(1),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Conflicts => app.conflicts.move_selection(-1),
                    KeyCode::Left | KeyCode::Char('h') if app.page == Feature::Conflicts => app.conflicts.move_candidate(-1),
                    KeyCode::Right | KeyCode::Char('l') if app.page == Feature::Conflicts => app.conflicts.move_candidate(1),
                    KeyCode::Char('v') if app.page == Feature::Conflicts => { let other = app.conflicts.tab.other(); app.conflicts.set_tab(other); },
                    KeyCode::Char('w') | KeyCode::Enter if app.page == Feature::Conflicts => { let result = app.conflict_make_winner(); report(app, tr!("Make winner"), result); },
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Dashboard && !app.health.is_empty() => app.health_selected = (app.health_selected + 1).min(app.health.len()-1),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Dashboard => app.health_selected = app.health_selected.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Backups && !app.backups.is_empty() => app.backup_selected = (app.backup_selected + 1).min(app.backups.len()-1),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Backups => app.backup_selected = app.backup_selected.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Tweaks => app.selected = (app.selected + 1).min(app.tweak_items().len().saturating_sub(1)),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Tweaks => app.selected = app.selected.saturating_sub(1),
                    KeyCode::Left | KeyCode::Char('h') if app.page == Feature::Tweaks => { let result = app.tweak_adjust(-1, false); report(app, "Tweak", result); },
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') if app.page == Feature::Tweaks => { let result = app.tweak_adjust(1, false); report(app, "Tweak", result); },
                    KeyCode::Char('H') if app.page == Feature::Tweaks => { let result = app.tweak_adjust(-1, true); report(app, "Tweak", result); },
                    KeyCode::Char('L') if app.page == Feature::Tweaks => { let result = app.tweak_adjust(1, true); report(app, "Tweak", result); },
                    KeyCode::Char('c') if app.page == Feature::Tweaks => app.tweak_next_category(),
                    KeyCode::Char('p') if app.page == Feature::Tweaks => { let result = app.tweak_next_preset(); report(app, "Preset", result); },
                    KeyCode::F(number @ 1..=4) if app.page == Feature::Tweaks => { let result = app.tweak_apply_preset(tweaks::PRESETS[usize::from(number) - 1].id); report(app, "Preset", result); },
                    KeyCode::Char('s') if app.page == Feature::Tweaks => { let result = app.tweak_save(); report(app, tr!("Could not save tweaks"), result); },
                    KeyCode::Char('d') if app.page == Feature::Tweaks => { let result = app.tweak_reload(); report(app, "Reload", result); },
                    KeyCode::Char('i') if app.page == Feature::Tweaks && app.tweak_category == Category::Mods => { let result = app.tweak_register(ArchiveList::Index); report(app, "Register", result); },
                    KeyCode::Char('a') if app.page == Feature::Tweaks && app.tweak_category == Category::Mods => { let result = app.tweak_register(ArchiveList::Archive2); report(app, "Register", result); },
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Pipboy => app.pipboy_channel = Channel::ALL[(Channel::ALL.iter().position(|c| *c == app.pipboy_channel).unwrap_or(0) + 1).min(2)],
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Pipboy => app.pipboy_channel = Channel::ALL[Channel::ALL.iter().position(|c| *c == app.pipboy_channel).unwrap_or(0).saturating_sub(1)],
                    KeyCode::Left | KeyCode::Char('h') if app.page == Feature::Pipboy => { let result = app.pipboy_adjust(-1); report(app, "Pip-Boy", result); },
                    KeyCode::Right | KeyCode::Char('l') if app.page == Feature::Pipboy => { let result = app.pipboy_adjust(1); report(app, "Pip-Boy", result); },
                    KeyCode::Char('H') if app.page == Feature::Pipboy => { let result = app.pipboy_adjust(-10); report(app, "Pip-Boy", result); },
                    KeyCode::Char('L') if app.page == Feature::Pipboy => { let result = app.pipboy_adjust(10); report(app, "Pip-Boy", result); },
                    KeyCode::Char('[') if app.page == Feature::Pipboy => app.pipboy_cycle_target(-1),
                    KeyCode::Char(']') if app.page == Feature::Pipboy => app.pipboy_cycle_target(1),
                    KeyCode::Char('p') if app.page == Feature::Pipboy => { let result = app.pipboy_next_preset(); report(app, "Pip-Boy", result); },
                    KeyCode::Char('x') if app.page == Feature::Pipboy => { app.input_mode = InputMode::PipboyHex; app.input = Some(app.pipboy.as_ref().map(|s| s.color(app.pipboy_target).to_hex()).unwrap_or_default()); app.notice = tr!("Type a hex color like #1EFF00, then Enter (Esc cancels)").into(); },
                    KeyCode::Char('y') if app.page == Feature::Pipboy => { if let Some(session) = app.pipboy.as_mut() { session.sync_all = !session.sync_all; app.notice = if session.sync_all { tr!("Sync all colors: on") } else { tr!("Sync all colors: off") }.to_string(); } },
                    KeyCode::Char('s') if app.page == Feature::Pipboy => { let result = app.pipboy_save(); report(app, tr!("Could not save colors"), result); },
                    KeyCode::Char('d') if app.page == Feature::Pipboy => { if let Some(session) = app.pipboy.as_mut() { session.discard(); app.notice = tr!("Discarded unsaved colors").into(); } },
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Themes => app.selected = (app.selected + 1).min(app.themes.len().saturating_sub(1)),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Themes => app.selected = app.selected.saturating_sub(1),
                    KeyCode::Enter if app.page == Feature::Themes => { let result = app.theme_apply_selected(); report(app, tr!("Could not set theme"), result); },
                    KeyCode::Char('i') if app.page == Feature::Themes => { app.input_mode = InputMode::ImportTheme; app.input = Some(String::new()); app.notice = tr!("Path to a .f76theme or .json theme file, then Enter (Esc cancels)").into(); },
                    KeyCode::Char('c') if app.page == Feature::Themes => { app.input_mode = InputMode::CopyTheme; app.input = Some(String::new()); app.notice = tr!("Name for the copy (blank adds ' copy'), then Enter").into(); },
                    KeyCode::Char('e') if app.page == Feature::Themes => { app.input_mode = InputMode::EditTheme; app.input = Some(String::new()); app.notice = tr!("Type role=#hex. Roles: {key}", key = Role::ALL.map(|role| role.key()).join(", ")); },
                    KeyCode::Char('D') if app.page == Feature::Themes => { if let Some(chosen) = app.selected_theme().map(|t| t.id.clone()) { if theme::is_builtin(&chosen) { app.notice = tr!("Built-in themes cannot be deleted").into(); } else { app.pending_delete_theme = Some(chosen); app.notice = tr!("Delete this theme? Press y to confirm or n to cancel").into(); } } },
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Groups && !app.state.groups.is_empty() => app.selected = (app.selected + 1).min(app.state.groups.len()-1),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Groups => app.selected = app.selected.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') if app.page == Feature::Mods => app.selected = step_within(app.selected, app.state.mods.len(), 1),
                    KeyCode::Up | KeyCode::Char('k') if app.page == Feature::Mods => app.selected = step_within(app.selected, app.state.mods.len(), -1),
                    KeyCode::PageDown if app.page == Feature::Mods => app.selected = step_within(app.selected, app.state.mods.len(), PAGE_STEP),
                    KeyCode::PageUp if app.page == Feature::Mods => app.selected = step_within(app.selected, app.state.mods.len(), -PAGE_STEP),
                    KeyCode::Home if app.page == Feature::Mods => app.selected = 0,
                    KeyCode::End if app.page == Feature::Mods => app.selected = app.state.mods.len().saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => app.selected = app.selected.saturating_add(1),
                    KeyCode::Up | KeyCode::Char('k') => app.selected = app.selected.saturating_sub(1),
                    KeyCode::Char('l') if app.page == Feature::Mods => { app.input_mode = InputMode::ImportStandalone; app.input = Some(String::new()); },
                    KeyCode::Char('i') if app.page == Feature::Mods => { app.input_mode = InputMode::ImportFolder; app.input = Some(String::new()); app.notice = tr!("Enter path to a mod folder, then Enter (Esc cancels)").into(); },
                    KeyCode::Char('a') if app.page == Feature::Mods => { app.input_mode = InputMode::ImportArchive; app.input = Some(String::new()); app.notice = tr!("Enter path to a .zip, .7z, or .rar mod archive, then Enter (Esc cancels)").into(); },
                    KeyCode::Char('b') if app.page == Feature::Mods => { app.input_mode = InputMode::ImportBa2; app.input = Some(String::new()); app.notice = tr!("Enter path to a .ba2 archive, then Enter (Esc cancels)").into(); },
                    KeyCode::Char('v') if app.page == Feature::Mods => { if let Err(e) = app.open_selected_ba2() { app.notice = tr!("Could not open BA2: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('p') if app.page == Feature::Mods => { if let Err(e) = app.pack_selected_mod() { app.notice = tr!("BA2 build failed: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('L') if app.page == Feature::Mods && !app.state.mods.is_empty() => { if let Err(e) = app.toggle_selected_archive_list() { app.notice = tr!("Could not switch archive list: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('n') if app.page == Feature::Mods && !app.state.mods.is_empty() => {
                        let entry = &app.state.mods[app.selected.min(app.state.mods.len() - 1)];
                        let current = bundles::bundle_of(&app.state, &entry.name).map(|bundle| bundle.name.clone());
                        app.notice = match &current { Some(bundle) => tr!("{name} is in the bundle {bundle}. Clear the name and press Enter to take it out, Esc cancels", bundle, name = entry.name), None => tr!("Bundle to put {name} in (a new name creates it), then Enter. Esc cancels", name = entry.name) };
                        app.input_mode = InputMode::BundleName; app.input = Some(current.unwrap_or_default());
                    },
                    KeyCode::Char('w') if app.page == Feature::Mods && !app.state.mods.is_empty() => { let result = app.toggle_replace_game_files(); report(app, tr!("Could not change it"), result); },
                    KeyCode::Char('P') if app.page == Feature::Mods || app.page == Feature::Profiles => {
                        app.input_mode = InputMode::PackDraft;
                        let folder = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
                        app.input = Some(folder.join(b_for_brahmin_tui::publisher_export::PACK_DRAFT_FILENAME).display().to_string());
                        app.notice = "Choose a path for the pack draft used by Publisher pack review.".into();
                    },
                    KeyCode::Char('N') if app.page == Feature::Mods => {
                        let result = app.toggle_pack_nsfw();
                        report(app, "Could not change the pack NSFW flag", result);
                    },
                    KeyCode::Char('D') if app.page == Feature::Mods => {
                        app.input_mode = InputMode::PackDependency;
                        app.input = Some(String::new());
                        app.notice = "Use name to link, name|all to toggle pack-wide inclusion, or name|source|destination[|all] to add a file.".into();
                    },
                    KeyCode::Char('E') if app.page == Feature::Mods => { app.input_mode = InputMode::ShareExport; app.input = Some(default_share_folder().display().to_string()); app.notice = tr!("Folder for the sharing export (Fallout76Custom.ini with the real archive names, and an install guide), then Enter (Esc cancels)").into(); },
                    KeyCode::Char('X') if app.page == Feature::Mods => { app.input_mode = InputMode::ExportList; app.input = Some(default_list_path().display().to_string()); app.notice = tr!("Where to save the mod list (JSON), then Enter (Esc cancels)").into(); },
                    KeyCode::Char('O') if app.page == Feature::Mods => { app.input_mode = InputMode::ImportList; app.input = Some(default_list_path().display().to_string()); app.notice = tr!("Mod list to apply: sets enabled mods, load order and groups, and disables mods it does not list. Enter applies, Esc cancels").into(); },
                    KeyCode::Char('f') if app.page == Feature::Mods && !app.state.mods.is_empty() => { app.input_mode = InputMode::AddFiles; app.input = Some(String::new()); app.notice = tr!("Path to a file or folder to add to the selected mod; add |Meshes/Rocks to put it in a folder inside the mod. Enter adds, Esc cancels").into(); },
                    KeyCode::Char('g') if app.page == Feature::Mods && !app.state.mods.is_empty() => { app.input_mode = InputMode::SetModGroup; app.input = Some(String::new()); app.notice = tr!("Enter group name (blank removes group), then Enter").into(); },
                    KeyCode::Char('m') if app.page == Feature::Mods => { let result = settings::run(&mut app.state, &app.state_file, Setting::DeployMode); match result { Ok(message) => app.notice = message, Err(error) => app.notice = format!("{error:#}") } },
                    KeyCode::Char('p') if app.page == Feature::Archives => { let result = app.preview_selected_ba2_entry(); report(app, tr!("Preview failed"), result); },
                    KeyCode::Char('s') if app.page == Feature::Archives => app.stop_audio(),
                    KeyCode::Char(' ') if app.page == Feature::Archives && app.ba2_anim.is_some() => app.toggle_animation_pause(),
                    KeyCode::Char(c @ ('H' | 'L' | 'J' | 'K' | '+' | '=' | '-' | 'z')) if app.page == Feature::Archives && app.preview_camera().is_some() => { if let Some(camera) = app.preview_camera() { *camera = match c { 'H' => camera.turned(-15.0, 0.0), 'L' => camera.turned(15.0, 0.0), 'J' => camera.turned(0.0, -10.0), 'K' => camera.turned(0.0, 10.0), '+' | '=' => camera.zoomed(1.25), '-' => camera.zoomed(0.8), _ => mesh::Camera::default() }; } },
                    KeyCode::Char('a') if app.page == Feature::Archives && app.ba2_preview.is_some() => { app.preview_view = app.preview_view.toggled(); app.notice = if app.preview_view == preview::View::Alpha { tr!("Showing the texture's alpha channel") } else { tr!("Showing the texture's colors") }.to_string(); },
                    KeyCode::Char('e') if app.page == Feature::Archives => { if let Err(e) = edit_ba2_entry_external(app, &mut terminal) { app.notice = tr!("BA2 edit failed: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('x') if app.page == Feature::Archives => { if let Err(e) = app.extract_open_ba2() { app.notice = tr!("BA2 extraction failed: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('r') if app.page == Feature::Mods && !app.state.mods.is_empty() => { let index = app.selected.min(app.state.mods.len()-1); app.pending_remove = Some(index); let name = &app.state.mods[index].name; app.notice = match attached::of(&app.state, name).len() { 0 => tr!("Delete {name}? It is disabled, taken out of the game and moved into the Trash. y confirms, n cancels", name), count => tr!("Delete {name} and its {count} attached file(s)? They are disabled, taken out of the game and moved into the Trash. y confirms, n cancels", name, count) }; },
                    KeyCode::Char(' ') if app.page == Feature::Mods && !app.state.mods.is_empty() => { let i = app.selected.min(app.state.mods.len()-1); app.state.mods[i].enabled = !app.state.mods[i].enabled; app.state.deployment_pending = true; app.save()?; app.notice = tr!("Mod selection saved; press d once to apply deployment changes").into(); },
                    KeyCode::Char(c) if app.page == Feature::Mods && order_action_for_key(c).is_some() => { if let Some(action) = order_action_for_key(c) { let result = app.order_mod(action); report(app, "Reorder", result); } },
                    KeyCode::Char('d') if app.page == Feature::Mods => { if let Err(e) = app.deploy() { app.notice = tr!("Deploy failed: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('u') if app.page == Feature::Mods => { if let Err(e) = app.undeploy() { app.notice = tr!("Undeploy failed: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('c') if app.page == Feature::IniEditor => { if let Err(e) = app.open_ini("Fallout76Custom.ini") { app.notice = tr!("Could not open Custom.ini: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('p') if app.page == Feature::IniEditor => { if let Err(e) = app.open_ini("Fallout76Prefs.ini") { app.notice = tr!("Could not open Prefs.ini: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('e') if app.page == Feature::IniEditor => { app.input_mode = InputMode::EditIni; app.input = Some(String::new()); app.notice = tr!("Enter Section|Key|Value, then Enter (Esc cancels)").into(); },
                    KeyCode::Char('f') if app.page == Feature::IniEditor => { if let Err(e) = edit_ini_external(app, &mut terminal) { app.notice = tr!("Full-file edit failed: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('b') if app.page == Feature::IniEditor => { if let Err(e) = app.load_backups() { app.notice = tr!("Could not list backups: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('r') if app.page == Feature::Backups && !app.backups.is_empty() => { let backup = app.backups[app.backup_selected.min(app.backups.len()-1)].clone(); app.pending_restore = Some(backup.clone()); app.notice = tr!("Restore {backup}? Current contents will be backed up. Press y to confirm or n to cancel", backup = backup.label); },
                    KeyCode::Char('c') if app.page == Feature::Groups => { app.input_mode = InputMode::CreateGroup; app.input = Some(String::new()); app.notice = tr!("Enter a new mod group name, then Enter").into(); },
                    KeyCode::Char('e') | KeyCode::Enter if app.page == Feature::Groups => app.edit_group_members(),
                    KeyCode::Char('R') if app.page == Feature::Groups && !app.state.groups.is_empty() => { app.input_mode = InputMode::RenameGroup; app.input = Some(app.state.groups[app.selected.min(app.state.groups.len()-1)].clone()); app.notice = tr!("Edit group name, then Enter").into(); },
                    KeyCode::Char('r') if app.page == Feature::Groups && !app.state.groups.is_empty() => { if let Err(e) = app.delete_selected_group() { app.notice = tr!("Could not delete group: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char(' ') if app.page == Feature::Groups => { if let Err(e) = app.toggle_selected_group() { app.notice = tr!("Could not toggle group: {e}", e = format!("{e:#}")); } },
                    KeyCode::Char('c') if app.page == Feature::Profiles => {
                        if let Some(name) = app.selected_profile_name() {
                            if groups::profile_members_already_grouped(&app.state, &name) {
                                app.pending_profile_group = Some(name);
                                app.notice = format!("{}  y / Esc", tr!("Some mods already belong to a group. Move them to the new group?"));
                            } else { app.create_profile_group(&name); }
                        }
                    }
                    KeyCode::Char('X') if app.page == Feature::Profiles && app.selected_profile_name().is_some() => {
                        app.input_mode = InputMode::PublisherProfile;
                        let output = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(b_for_brahmin_tui::publisher_export::FILENAME);
                        app.input = Some(output.display().to_string());
                        app.notice = tr!("Export profile for publisher…").into();
                    },
                    KeyCode::Char('g') if app.page == Feature::Profiles => app.edit_profile_groups(),
                    KeyCode::Char(c) if app.page == Feature::Profiles && profile_kind_for_key(c).is_some() => { if let Some(kind) = profile_kind_for_key(c) { app.profile_key(kind); } },
                    _ => {}
                }
            }
        }
    };
    disable_raw_mode()?; execute!(terminal.backend_mut(), LeaveAlternateScreen)?; terminal.show_cursor()?;
    result
}
fn draw(f: &mut Frame, app: &App) {
    // the status line grows (up to four lines) with a long notice, so the end of a message is never cut off; word wrapping
    // leaves lines a little short, hence the slack
    let width = usize::from(f.area().width.saturating_sub(2)).max(1);
    let mascot_width = if f.area().width >= 100 && f.area().height >= 18 { 24 } else { 0 };
    let status_width = width.saturating_sub(usize::from(mascot_width)).max(1);
    let footer_lines = if app.input.is_some() { 1 } else { ((app.notice.chars().count() + 1) * 11 / 10).div_ceil(status_width).clamp(1, 4) as u16 };
    let footer_height = (footer_lines + 2).max(if mascot_width > 0 { 5 } else { 0 });
    let theme = ui_theme(theme::find_or_default(&app.themes, app.state.active_theme_id()), app.truecolor);
    let section = app.page.section();
    let mut nav_lines = navigation_rows(Section::ALL.into_iter().map(|each| {
        let key = key_for_feature(each.pages()[0]);
        (format!("[{key}] {}", each.name()), each == section)
    }), width, theme);
    if section.pages().len() > 1 {
        nav_lines.extend(navigation_rows(section.pages().iter().map(|&each| {
            (format!("[{}] {}", key_for_feature(each), each.name()), each == app.page)
        }), width, theme));
    }
    let nav_height = (nav_lines.len() as u16 + 2).min(f.area().height.saturating_sub(8));
    let chunks = Layout::vertical([Constraint::Length(nav_height), Constraint::Min(5), Constraint::Length(footer_height)]).split(f.area());
    f.render_widget(Block::default().style(Style::default().bg(theme.background)), f.area());
    let nav = Paragraph::new(nav_lines).style(Style::default().fg(theme.accent).bg(theme.panel))
        .block(themed_block(theme).title(tr!("B for Brahmin • Linux")));
    f.render_widget(nav, chunks[0]);
    match app.page {
        Feature::Dashboard => {
            let quick = stats::quick_stats(&app.state, &app.health);
            let sections = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(quick.len() as u16 + 2), Constraint::Min(3)].as_ref()).split(chunks[1]);
            let cards = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Ratio(1, 3), Constraint::Ratio(2, 3)].as_ref()).split(sections[0]);
            let game = app.state.game_dir.as_ref().map_or_else(|| tr!("Not discovered").to_string(), |path| path.display().to_string());
            let data = app.data_dir().ok();
            let game_state = if data.as_ref().is_some_and(|path| path.is_dir()) { tr!("Ready") } else { tr!("Needs attention") };
            let branch = branches::active(&app.state).map(|branch| tr!("{name} • b switches to {name2}", name = branch.name(), name2 = branches::other(branch).name())).unwrap_or_else(|_| tr!("not a Steam install").into());
            f.render_widget(Paragraph::new(tr!("{game_state} • {branch}\n{game}\nG deploys and launches", game_state, branch, game)).style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("GAME INSTALL"))).wrap(Wrap { trim: true }), cards[0]);
            let lines: Vec<Line> = quick.iter().map(|stat| {
                let key = stat.goto.map(|feature| format!("[{}] ", key_for_feature(feature))).unwrap_or_else(|| "    ".into());
                let value = Span::styled(stat.value.clone(), Style::default().fg(if stat.attention { theme.warn } else { theme.text }).add_modifier(Modifier::BOLD));
                let detail = stat.detail.as_ref().map(|detail| Span::styled(format!("  {detail}"), Style::default().fg(theme.muted))).unwrap_or_default();
                Line::from(vec![Span::styled(format!("{key}{:<11}", stat.label), Style::default().fg(theme.accent)), value, detail])
            }).collect();
            f.render_widget(Paragraph::new(lines).style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("QUICK STATS - press the key in brackets to open the page"))), cards[1]);
            let (errors, warnings) = health::counts(&app.health);
            let items = if app.health.is_empty() { vec![ListItem::new(tr!("Health check has not run."))] }
                else { app.health.iter().map(|item| ListItem::new(format!("[{}] {} - {}", item.level.label(), item.title, item.detail)).style(Style::default().fg(health_color(theme, item.level)))).collect::<Vec<_>>() };
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("HEALTH CHECK - {errors} error(s) - {warnings} warning(s) - r refresh - Enter opens the page - j/k browse", errors, warnings))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD)).highlight_symbol("▶ ");
            let offset = draw_list(f, list, items, sections[1], (!app.health.is_empty()).then(|| app.health_selected.min(app.health.len()-1)));
            let shown: Vec<usize> = if app.health.is_empty() { vec![tr!("Health check has not run.").chars().count()] } else { app.health.iter().map(|item| format!("▶ [{}] {} - {}", item.level.label(), item.title, item.detail).chars().count()).collect() };
            paint_logo(f, app, theme, sections[1].inner(ratatui::layout::Margin { horizontal: 1, vertical: 1 }), offset, &shown);
        }
        Feature::Mods => draw_mods(f, app, theme, chunks[1]),
        Feature::Profiles => {
            let items = app.state.profiles.iter().map(|p| {
                let description = profiles::describe(p);
                ListItem::new(if p.groups.is_empty() { description } else { format!("{description}  +  {}", p.groups.join(", ")) })
            }).collect::<Vec<_>>();
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD)).highlight_symbol("▶ ");
            let list = list.block(themed_block(theme).title(tr!("Profiles - {actions}", actions = ActionKind::ALL.iter().map(|kind| format!("{} {}", profile_key_for(*kind), kind.label().to_lowercase())).collect::<Vec<_>>().join(" - "))).title_bottom(format!("{} • P Make mod pack • X {}", tr!("c create group • g profile groups • ? help"), tr!("Export profile for publisher…"))));
            draw_list(f, list, items, chunks[1], (!app.state.profiles.is_empty()).then(|| app.selected.min(app.state.profiles.len()-1)));
        }
        Feature::IniEditor => {
            let title = app.ini_file.as_ref().map(|file| &file.path).map(|p| p.file_name().unwrap_or_default().to_string_lossy().to_string()).unwrap_or_else(|| tr!("Choose an INI file").into());
            let text = if app.ini_file.is_some() { app.ini_content.clone() } else { tr!("Press c to open Fallout76Custom.ini or p to open Fallout76Prefs.ini. Use e for a key edit, f for a full-file editor, b for backup management, or 8 for tweak presets.").into() };
            f.render_widget(Paragraph::new(text).style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Configuration • {title} • c Custom • p Prefs • e key • f full file • b backups • 8 tweaks", title))).wrap(Wrap { trim: false }), chunks[1]);
        }
        Feature::Archives => {
            let title = app.ba2_path.as_ref().map(|p| format!("{} • {}", p.display(), app.ba2_type)).unwrap_or_else(|| tr!("No archive open").into());
            let playing = app.playing.as_ref().map(|name| tr!(" • ♪ {name} (s stops)", name)).unwrap_or_default();
            // only the rows that fit are built, around the selection, so huge archives stay quick to draw
            let rows = usize::from(chunks[1].height.saturating_sub(2)).max(1);
            let (total, filter) = (app.ba2_entries.len(), &app.ba2_filter);
            let shown = filter.count(total);
            let selected = filter.nearest_row(app.ba2_selected, total).unwrap_or(0);
            let first = selected.saturating_sub(rows / 2).min(shown.saturating_sub(rows));
            let items = (first..(first + rows).min(shown)).filter_map(|row| filter.position(row, total)).map(|at| ListItem::new(app.ba2_entries[at].clone())).collect::<Vec<_>>();
            let search = if filter.is_active() { tr!(" • /{query}: {shown} of {total}", query = filter.query(), shown, total) } else { tr!(" • / search").to_string() };
            let list = List::new(items).style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("BA2 contents • {title}{search} • p preview/play • e edit text • x extract as loose mod{playing}", title, search, playing))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD)).highlight_symbol("▶ ");
            let halves = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(45), Constraint::Percentage(55)]).split(chunks[1]);
            let area = if let Some(image) = &app.ba2_preview {
                let block = themed_block(theme).title(format!("{} • {} • a {}", image.description, app.preview_view.label(), app.preview_view.toggled().label()));
                paint_image(f, app, theme, image, app.preview_view, block.inner(halves[1])); f.render_widget(block, halves[1]);
                halves[0]
            } else if let Some((mesh, camera)) = &app.ba2_mesh {
                let block = themed_block(theme).title(tr!("{description} • H/L turn • J/K tilt • +/- zoom • z reset", description = mesh.description));
                let inner = block.inner(halves[1]);
                paint_image(f, app, theme, &mesh.render(*camera, u32::from(inner.width), u32::from(inner.height) * 2), preview::View::Color, inner); f.render_widget(block, halves[1]);
                halves[0]
            } else if let Some((animation, camera, started, paused)) = &app.ba2_anim {
                let seconds = paused.unwrap_or_else(|| started.elapsed().as_secs_f32());
                let frame = animation.frame_at(seconds);
                let block = themed_block(theme).title(if paused.is_some() { tr!("{description} • frame {frame}/{frame_count} • Space plays • H/L J/K +/- z view", description = animation.description, frame = frame + 1, frame_count = animation.frame_count()) } else { tr!("{description} • frame {frame}/{frame_count} • Space pauses • H/L J/K +/- z view", description = animation.description, frame = frame + 1, frame_count = animation.frame_count()) });
                let inner = block.inner(halves[1]);
                paint_image(f, app, theme, &animation.render(frame, *camera, u32::from(inner.width), u32::from(inner.height) * 2), preview::View::Color, inner); f.render_widget(block, halves[1]);
                halves[0]
            } else { chunks[1] };
            let mut list_state = ListState::default(); if shown > 0 { list_state.select(Some(selected - first)); } f.render_stateful_widget(list, area, &mut list_state);
        }
        Feature::Conflicts => {
            let visible = app.conflicts.visible();
            let items = if visible.is_empty() {
                vec![ListItem::new(if app.conflicts.all.is_empty() { tr!("No overlapping paths found among enabled mods.") } else { tr!("Nothing in this view. Press v to switch.") })]
            } else {
                visible.iter().enumerate().map(|(row, conflict)| {
                    let mut text = tr!("[{status}] {path}\nMods: {mods}\n{resolution}", status = conflict.status.label(), path = conflict.path, mods = conflict.mods.join(" → "), resolution = conflict.resolution);
                    if row == app.conflicts.selected {
                        let candidates = app.conflicts.candidates();
                        if candidates.is_empty() { text.push_str(tr!("\nNothing to resolve here")); }
                        else { text.push_str(&tr!("\nMake winner: {choices}   (h/l choose, w apply)", choices = candidates.iter().enumerate().map(|(i, name)| if i == app.conflicts.candidate { format!("[{name}]") } else { name.clone() }).collect::<Vec<_>>().join(" ")) ); }
                    }
                    ListItem::new(text)
                }).collect::<Vec<_>>()
            };
            let (real, harmless) = app.conflicts.counts();
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Conflicts • {tab} • {real} differ, {harmless} identical", real, harmless, tab = app.conflicts.tab.label())).title_bottom(tr!("j/k select • h/l pick a mod • w make it the winner • v switch view • 6 rescan"))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD)).highlight_symbol("▶ ");
            draw_list(f, list, items, chunks[1], (!visible.is_empty()).then(|| app.conflicts.selected.min(visible.len()-1)));
        }
        Feature::Backups => {
            let items = if app.backups.is_empty() { vec![ListItem::new(tr!("No backups found."))] }
                else { app.backups.iter().enumerate().map(|(at, backup)| ListItem::new(format!("{} {}  {}", if app.backup_marked.contains(&at) { "[*]" } else { "[ ]" }, match backup.kind { BackupKind::Ini => "INI", BackupKind::Deployment => "DEPLOY" }, backup.label))).collect::<Vec<_>>() };
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Backups • {size} in all • {marked} marked • j/k select • r restore • Space mark • M mark all • D delete marked (y confirm) • 7 refresh", size = library::format_size(app.backup_total), marked = app.backup_marked.len()))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD)).highlight_symbol("▶ ");
            draw_list(f, list, items, chunks[1], (!app.backups.is_empty()).then(|| app.backup_selected.min(app.backups.len()-1)));
        }
        Feature::Tweaks => draw_tweaks(f, app, theme, chunks[1]),
        Feature::Groups => {
            let items = if app.state.groups.is_empty() { vec![ListItem::new(tr!("No groups yet. Press c to create one."))] }
                else { app.state.groups.iter().map(|group| {
                    let members = app.state.mods.iter().filter(|entry| entry.group.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(group))).collect::<Vec<_>>();
                    let enabled = members.iter().filter(|entry| entry.enabled).count();
                    ListItem::new(tr!("{group}  •  {enabled}/{members} enabled", group, enabled, members = members.len()))
                }).collect::<Vec<_>>() };
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Mod Groups • c create • e edit members • R rename • Space toggle • r delete"))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD)).highlight_symbol("▶ ");
            draw_list(f, list, items, chunks[1], (!app.state.groups.is_empty()).then(|| app.selected.min(app.state.groups.len()-1)));
        }
        Feature::Pipboy => draw_pipboy(f, app, theme, chunks[1]),
        Feature::Themes => draw_themes(f, app, theme, chunks[1]),
        Feature::Bundles => {
            let parts = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(45), Constraint::Percentage(55)].as_ref()).split(chunks[1]);
            let items = if app.state.bundles.is_empty() { vec![ListItem::new(tr!("No bundles yet. On the Mods page, select a loose-file mod and press n to put it in a new bundle."))] }
                else { (0..app.bundle_filter.count(app.state.bundles.len())).filter_map(|row| app.bundle_filter.position(row, app.state.bundles.len())).map(|at| &app.state.bundles[at]).map(|bundle| ListItem::new(bundle.describe()).style(Style::default().fg(if bundle.is_built() && !bundle.stale { theme.text } else { theme.warn }))).collect() };
            let search = if app.bundle_filter.is_active() { tr!(" • /{query}", query = app.bundle_filter.query()) } else { tr!(" • / search").to_string() };
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Bundles{search} • j/k select • p build • f add files • D dissolve • n on Mods adds a mod", search))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD));
            draw_list(f, list, items, parts[0], app.bundle_filter.row_of(app.selected, app.state.bundles.len()).or_else(|| app.bundle_filter.nearest_row(app.selected, app.state.bundles.len())));
            let mut lines: Vec<Line> = Vec::new();
            if let Some(bundle) = app.selected_bundle() {
                lines.push(Line::styled(tr!("Members (packed in load order; a later one wins a shared file):"), Style::default().fg(theme.accent)));
                for member in &bundle.members {
                    let status = app.state.mods.iter().find(|entry| entry.name.eq_ignore_ascii_case(member)).map_or(tr!("missing from the library"), |entry| if entry.enabled { "enabled" } else { "disabled" });
                    lines.push(Line::raw(format!("  {member}  ({status})")));
                }
                lines.push(Line::styled(tr!("Archives:"), Style::default().fg(theme.accent)));
                if bundle.archives.is_empty() { lines.push(Line::raw(tr!("  not built yet; press p"))); }
                for archive in &bundle.archives { lines.push(Line::raw(format!("  {archive}"))); }
                for problem in bundles::problems(&app.state).into_iter().filter(|problem| problem.contains(&bundle.name)) { lines.push(Line::styled(problem, Style::default().fg(theme.warn))); }
            }
            f.render_widget(Paragraph::new(lines).style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("SELECTED BUNDLE"))).wrap(Wrap { trim: false }), parts[1]);
        }
        Feature::Settings => {
            // a heading line before each group; the selection skips them
            let (mut items, mut shown_at, mut group) = (Vec::new(), 0, None);
            for (at, (setting, value)) in app.settings.iter().enumerate() {
                if group != Some(setting.group()) { group = Some(setting.group()); items.push(ListItem::new(Line::from(Span::styled(format!("── {} ──", setting.group().label()), Style::default().fg(theme.muted).add_modifier(Modifier::BOLD))))); }
                if at == app.selected.min(Setting::ALL.len() - 1) { shown_at = items.len(); }
                let action = if setting.takes_path() { tr!("Enter to change") } else if setting.needs_confirmation() { tr!("Enter, then y") } else { "Enter" };
                items.push(ListItem::new(Line::from(vec![Span::styled(format!("  {:<29}", setting.label()), Style::default().fg(theme.accent)), Span::styled(value.clone(), Style::default().fg(theme.text).add_modifier(Modifier::BOLD)), Span::styled(format!("   {action}"), Style::default().fg(theme.muted))])));
            }
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Settings • j/k select • Enter change • {hint}", hint = Setting::ALL[app.selected.min(Setting::ALL.len() - 1)].hint()))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD));
            draw_list(f, list, items, chunks[1], Some(shown_at));
        }
        Feature::About => draw_about(f, app, theme, chunks[1]),
        Feature::InGame => draw_in_game(f, app, theme, chunks[1]),
        Feature::Activity => {
            let items = if app.activity.is_empty() { vec![ListItem::new(tr!("Nothing logged yet. Deploys, imports, saves, profile loads and launches show up here."))] }
                else { app.activity.iter().map(|entry| {
                    // the entry, then its first few specifics indented under it
                    let mut lines = vec![Line::from(Span::styled(entry.line(), Style::default().fg(if entry.ok { theme.text } else { theme.error })))];
                    lines.extend(entry.item_lines(3).into_iter().map(|item| Line::from(Span::styled(format!("      • {item}"), Style::default().fg(theme.muted)))));
                    ListItem::new(lines)
                }).collect() };
            let list = List::default().style(Style::default().fg(theme.text).bg(theme.panel)).block(themed_block(theme).title(tr!("Activity • newest first • j/k move • r refresh"))).highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD));
            draw_list(f, list, items, chunks[1], (!app.activity.is_empty()).then(|| app.selected.min(app.activity.len() - 1)));
        }
    }
    let footer = app.input.as_ref().map(|s| match app.input_mode { InputMode::Ba2Search | InputMode::BundleSearch => tr!(" Search: {s}_   (Enter keeps it, Esc clears) ", s), InputMode::ModSearch => tr!(" Find mod: {s}_   (Up/Down next match, Enter stays, Esc goes back) ", s), InputMode::BundleName => tr!(" Bundle name (blank: take it out): {s}_ ", s), InputMode::BundleFiles => tr!(" File or folder[|folder inside the bundle]: {s}_ ", s), InputMode::SettingPath => if app.editing_setting == Some(Setting::SevenZip) { tr!(" {setting} (blank: find on PATH): {s}_ ", s, setting = app.editing_setting.map_or(tr!("Path"), |setting| setting.label())) } else if app.editing_setting == Some(Setting::ModConfigs) { tr!(" {setting} (blank: use default): {s}_ ", s, setting = Setting::ModConfigs.label()) } else { tr!(" {setting} (blank: keep): {s}_ ", s, setting = app.editing_setting.map_or(tr!("Path"), |setting| setting.label())) }, InputMode::ImportStandalone => tr!("Standalone file or folder path: {s}_", s), InputMode::ImportFolder => tr!(" Folder path: {s}_ ", s), InputMode::ImportArchive => tr!(" Archive path: {s}_ ", s), InputMode::ImportBa2 => tr!(" BA2 path: {s}_ ", s), InputMode::AddFiles => tr!(" File or folder[|folder inside the mod]: {s}_ ", s), InputMode::PublisherProfile | InputMode::ExportList => tr!(" Export mod list to: {s}_ ", s), InputMode::PackDraft => format!(" Pack draft path: {s}_ "), InputMode::PackDependency => format!(" Pack files (name[|all] or name|source|destination[|all]): {s}_ "), InputMode::ShareExport => tr!(" Sharing export folder: {s}_ ", s), InputMode::ImportList => tr!(" Import mod list from: {s}_ ", s), InputMode::EditIni => tr!(" Section|Key|Value: {s}_ ", s), InputMode::SetModGroup => tr!(" Mod group (blank clears): {s}_ ", s), InputMode::CreateGroup => tr!(" New group name: {s}_ ", s), InputMode::RenameGroup => tr!(" Rename group: {s}_ ", s), InputMode::PipboyHex => tr!(" Hex color: {s}_ ", s), InputMode::ImportTheme => tr!(" Theme file: {s}_ ", s), InputMode::CopyTheme => tr!(" Copy name: {s}_ ", s), InputMode::EditTheme => tr!(" role=#hex: {s}_ ", s), InputMode::SaveProfile => tr!(" Profile name: {s}_ ", s), InputMode::RenameProfile => tr!(" New profile name: {s}_ ", s) }).unwrap_or_else(|| format!(" {}", app.notice));
    let keys = Line::from(tr!(" Tab / Shift-Tab switch pages • ? help • q quit ")).right_aligned();
    let status = Layout::horizontal([Constraint::Min(0), Constraint::Length(mascot_width)]).split(chunks[2]);
    f.render_widget(Paragraph::new(footer).wrap(Wrap { trim: false }).style(Style::default().fg(theme.accent).bg(theme.panel)).block(themed_block(theme).title_bottom(keys)), status[0]);
    if mascot_width > 0 { draw_walking_brahmin(f, app, theme, status[1], 12, 0.30); }
    if let Some(picker) = &app.membership {
        let area = f.area();
        let width = area.width.saturating_sub(4).min(90);
        let height = area.height.saturating_sub(4);
        let popup = Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height };
        let name = match &picker.target { MembershipTarget::Group(name) | MembershipTarget::Profile(name) => name };
        let items = picker.rows.iter().map(|(key, label)| ListItem::new(format!("{} {label}", if picker.checked.contains(key) { "[x]" } else { "[ ]" }))).collect::<Vec<_>>();
        f.render_widget(Clear, popup);
        let list = List::default().block(themed_block(theme).title(name.as_str()).title_bottom(tr!("Space toggle • Enter save • Esc cancel")))
            .highlight_style(selected_style(theme)).highlight_symbol("▶ ");
        draw_list(f, list, items, popup, Some(picker.selected));
    }
    if let Some(scroll) = app.help_scroll { draw_help(f, theme, app.page, scroll); }
    // G with saved profiles: the launch setups, over the page
    if let Some(at) = app.launch_pick {
        let choices = app.launch_choices();
        let lines: Vec<ListItem> = choices.iter().map(|choice| ListItem::new(match choice {
            None => tr!("Current setup (as it is now)").to_string(),
            Some(name) => app.state.profiles.iter().find(|profile| &profile.name == name).map(profiles::describe).unwrap_or_else(|| name.clone()),
        })).collect();
        let area = f.area();
        let (width, height) = (area.width.min(70), (choices.len() as u16 + 2).min(area.height.saturating_sub(4)));
        let popup = Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height };
        f.render_widget(Clear, popup);
        let list = List::default().style(plain(theme)).block(themed_block(theme).title(tr!("LAUNCH WITH • Enter start • Esc cancel"))).highlight_style(selected_style(theme)).highlight_symbol("▶ ");
        draw_list(f, list, lines, popup, Some(at));
    }
}
/// The ? box over the page: the keys of the open page, then the keys that work everywhere.
fn draw_help(f: &mut Frame, theme: UiTheme, page: Feature, scroll: u16) {
    let area = f.area();
    let (width, height) = (area.width.saturating_sub(8).min(110), area.height.saturating_sub(4));
    let popup = Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height };
    let heading = |text: String| Line::from(Span::styled(text, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)));
    let mut lines = vec![heading(page.name().to_uppercase())];
    lines.extend(page_help(page).lines().map(|line| Line::raw(line.to_string())));
    lines.push(Line::raw(""));
    lines.push(heading(tr!("EVERY PAGE").into()));
    lines.extend(global_help().lines().map(|line| Line::raw(line.to_string())));
    let scroll = scroll.min((lines.len() as u16).saturating_sub(height.saturating_sub(2)));
    f.render_widget(Clear, popup);
    f.render_widget(Paragraph::new(lines).style(plain(theme)).wrap(Wrap { trim: false }).scroll((scroll, 0)).block(themed_block(theme).title(tr!("KEYS • j/k scroll • Esc or ? closes"))), popup);
}
/// The keys that work on every page, for the ? box.
fn global_help() -> String {
    let pages = Feature::for_frontend(Frontend::Tui).into_iter().map(|feature| format!("{} {}", key_for_feature(feature), feature.name())).collect::<Vec<_>>().join(" • ");
    tr!("Tab / Shift-Tab   next / previous page\n{pages}\nG                 deploy and launch the game (with profiles: choose the setup first)\nq                 quit\n?                 this help", pages)
}
/// The keys of one page, for the ? box. No wildcard arm: a new page cannot go without help.
fn page_help(feature: Feature) -> String {
    match feature {
        Feature::Dashboard => tr!("j/k               browse the health check\nEnter             open the page a finding is about\nr                 run the health check again\nb                 switch between Live and PTS\nkeys in [ ]       open the page of a quick stat").into(),
        Feature::Mods => format!("{}\n{}\n{}\n{}\nP                 make a mod pack draft\nN                 toggle NSFW for the selected mod\nD                 link, unlink, or add a pack dependency", tr!("j/k               select a mod\n/                 find a mod by name and jump to it\nSpace             enable or disable it\nEnter             what it contains and which mods it overrides\ni / a / b         import a folder / ZIP, 7z or RAR / BA2\nI / K             import / skip the new archives in the downloads folder\nf                 add files to the selected loose mod (path|folder inside)\nc                 attach config files (e edits one)\nn                 put the loose mod in a bundle\nw                 allow it to replace game files\ng                 set its group\nv                 inspect the BA2 on the BA2 page\np                 build BA2s from the loose mod\nL                 switch the BA2's INI list\nr then y          delete: disable, take out of the game, move with its attached files to the Trash\nm                 copy or symlink deployment\nd / u             deploy / undeploy\nX / O             export / import the mod list\nE                 sharing export: Fallout76Custom.ini with the real archive names, and an install guide\nR                 rescan the INI archive lists\nS                 measure sizes again"), tr!("F3 / Shift+F3     next / previous match of the last search"), tr!("PgUp / PgDn       move twenty mods up or down\nHome / End        jump to the first or last mod"), tr!("Load order: {keys}", keys = order_help())),
        Feature::Groups => tr!("j/k               select a group\nc                 create a group\ne                 edit members\nR                 rename the group\nSpace             enable all its mods, or disable them all\nr                 remove the group (its mods stay)\ng on Mods         put a mod in a group").into(),
        Feature::Profiles => {
            let mut actions = ActionKind::ALL.iter().map(|kind| format!("{:<18}{}", profile_key_for(*kind), kind.label())).collect::<Vec<_>>();
            actions.push(format!("{:<18}{}", 'c', tr!("Create group from profile")));
            actions.push(format!("{:<18}{}", 'g', tr!("Profile groups")));
            actions.push(format!("{:<18}{}", 'P', tr!("Make mod pack")));
            actions.push(format!("{:<18}{}", 'X', "Export for Publisher profile import"));
            actions.push(tr!("Mods can belong to one group. Adding a mod here moves it from its previous group.").into());
            actions.join("\n")
        }
        Feature::Tweaks => tr!("j/k               select a tweak\nh/l or Space      change it (H/L big steps)\nc                 next category\nF1-F4 or p        stage a preset\ni / a             put the enabled BA2 aliases in either archive list\ns                 save, with a backup\nd                 discard the changes").into(),
        Feature::Pipboy => tr!("j/k               pick red, green or blue\nh/l               change it by 1 (H/L by 10)\n[ ]               previous / next screen\np                 next preset\nx                 type a hex color\ny                 use these colors on all three screens\ns                 save, with a backup\nd                 discard the changes").into(),
        Feature::Themes => tr!("j/k               select a theme\nEnter             use it\ni                 import a .f76theme or .json file\nc                 copy it\ne                 change a color of your own theme (role=#hex)\nD then y          delete your own theme").into(),
        Feature::IniEditor => tr!("c / p             open Fallout76Custom.ini / Fallout76Prefs.ini\ne                 set one key (Section|Key|Value)\nf                 edit the whole file in $VISUAL/$EDITOR\nb                 INI backups\n8                 tweak presets").into(),
        Feature::Archives => tr!("v on Mods         open a BA2 here\nj/k, PgUp/PgDn    move; Home/End first/last\n/                 search the entries (Enter keeps, Esc clears)\np                 preview a texture or mesh, play an animation or sound\na                 texture colors / alpha\nH/L J/K + - z     turn, tilt, zoom and reset a mesh or animation\nSpace             pause the animation\ns                 stop the sound\ne                 edit a text entry in $VISUAL/$EDITOR\nx                 extract the archive as a loose mod").into(),
        Feature::Conflicts => tr!("j/k               select an overlap\nh/l               pick a mod\nw or Enter        make it the winner\nv                 switch between differing and identical files\n6                 scan again").into(),
        Feature::Backups => tr!("j/k               select a backup\nr then y          restore it\nSpace             mark it\nM                 mark all\nD then y          delete the marked backups\n7                 list them again").into(),
        Feature::Activity => tr!("j/k               move\nr                 read the log again").into(),
        Feature::Settings => tr!("j/k               select a setting\nEnter             change it (paths are typed; upkeep asks for y first)").into(),
        Feature::Bundles => tr!("j/k               select a bundle\n/                 search by bundle or member name\np or Enter        build it\nf                 add files to it\nD then y          dissolve it\nn on Mods         put a mod in a bundle").into(),
        Feature::About => tr!("j/k               scroll").into(),
        Feature::InGame => tr!("j/k               select a mod\nEnter/e           open the full config in your editor to view, change or add entries\nr                 open the latest backup in the editor").into(),
    }
}
/// Color for a health finding. No wildcard arm: a new [`health::Level`] must be given a color here.
fn health_color(theme: UiTheme, level: health::Level) -> Color {
    match level { health::Level::Ok => theme.ok, health::Level::Info => theme.accent, health::Level::Warn => theme.warn, health::Level::Error => theme.error }
}
fn draw_in_game(f: &mut Frame, app: &App, theme: UiTheme, area: Rect) {
    let (entries, errors) = in_game::catalog(&app.state, &app.state_file);
    let index = app.selected.min(entries.len() - 1);
    let entry = &entries[index];
    let config = entry.selection.config;
    let panels = Layout::vertical([Constraint::Length(10), Constraint::Min(2)]).split(area);
    let rows = entries.iter().map(|entry| {
        if entry.availability.path().is_none() {
            ListItem::new(format!("{}  ·  {}", entry.label, entry.availability.label())).style(Style::default().fg(theme.muted))
        } else { ListItem::new(entry.label.clone()) }
    }).collect::<Vec<_>>();
    let position = tr!("{index}/{total} • ↑/↓ or j/k browse configs", index = index + 1, total = entries.len());
    let list = List::default().block(themed_block(theme).title(Feature::InGame.name()).title_bottom(position))
        .highlight_style(Style::default().fg(theme.select_fg).bg(theme.select_bg));
    draw_list(f, list, rows, panels[0], Some(index));
    let mut info = vec![
        Line::styled(entry.label.clone(), Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
        Line::from(entry.availability.path().map_or_else(|| format!("Data/{}", config.file), |path| path.display().to_string())),
        Line::from(format!("{}  {}", Setting::ModConfigs.label(), library::mod_configs_dir(&app.state, &app.state_file).display())),
    ];
    info.insert(1, Line::from(tr!("Enter opens the full config in your editor to view or add entries.")));
    if !config.source.is_empty() { info.push(Line::from(format!("{}  {}", tr!("Source"), config.source))); }
    if config.is_vats() { info.push(Line::from(format!("{}  {}", tr!("Body part reference"), in_game::LIMB_REFERENCE))); }
    for error in errors { info.push(Line::styled(error, Style::default().fg(theme.warn))); }
    f.render_widget(Paragraph::new(info).wrap(Wrap { trim: true }).block(themed_block(theme)
        .title_bottom(tr!("Enter open full config • r open latest backup"))), panels[1]);
}

fn navigation_rows(items: impl IntoIterator<Item = (String, bool)>, width: usize, theme: UiTheme) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut row = Line::default();
    for (label, active) in items {
        let style = if active { Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD) }
            else { Style::default().fg(theme.accent).bg(theme.panel) };
        let item = Span::styled(label, style);
        if !row.spans.is_empty() && row.width() + item.width() + 2 > width {
            rows.push(std::mem::take(&mut row));
        }
        if !row.spans.is_empty() { row.spans.push(Span::raw("  ")); }
        row.spans.push(item);
    }
    if !row.spans.is_empty() { rows.push(row); }
    rows
}
/// Where the export and import prompts start: `f76-modlist.json` in the home folder.
/// Where the sharing export prompt starts: `f76-share` in the home folder.
fn default_share_folder() -> PathBuf { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("f76-share") }
fn default_list_path() -> PathBuf { std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("f76-modlist.json") }
/// The key that opens each page. Digits keep their old meaning; `t` is Themes, `A` Activity, `o` Settings (options) and `B` Bundles. No wildcard arm, so a new feature
/// cannot be forgotten.
fn key_for_feature(feature: Feature) -> char {
    match feature {
        Feature::Dashboard => '1', Feature::Mods => '2', Feature::Profiles => '3', Feature::IniEditor => '4', Feature::Archives => '5', Feature::Conflicts => '6', Feature::Backups => '7',
        Feature::Tweaks => '8', Feature::Groups => '9', Feature::Pipboy => '0', Feature::Themes => 't', Feature::Activity => 'A', Feature::Settings => 'o', Feature::Bundles => 'B', Feature::About => 'V', Feature::InGame => 'C',
    }
}
/// The key for each reordering action on the Mods page. No wildcard arm: a new [`OrderAction`] must be given a key here.
fn order_key_for(action: OrderAction) -> char {
    match action { OrderAction::Up => '[', OrderAction::Down => ']', OrderAction::ToTop => '{', OrderAction::ToBottom => '}', OrderAction::EnabledToTop => 'e' }
}
fn order_action_for_key(key: char) -> Option<OrderAction> { OrderAction::ALL.into_iter().find(|action| order_key_for(*action) == key) }
fn order_short_label(action: OrderAction) -> &'static str {
    match action { OrderAction::Up => "up", OrderAction::Down => "down", OrderAction::ToTop => tr!("top"), OrderAction::ToBottom => tr!("bottom"), OrderAction::EnabledToTop => tr!("enabled first") }
}
fn order_help() -> String { OrderAction::ALL.iter().map(|action| format!("{} {}", order_key_for(*action), order_short_label(*action))).collect::<Vec<_>>().join(" • ") }

/// The key for each profile action on the Profiles page.
fn profile_key_for(kind: ActionKind) -> char {
    match kind { ActionKind::SaveNew => 's', ActionKind::Update => 'u', ActionKind::Rename => 'r', ActionKind::Delete => 'D', ActionKind::Load => 'l', ActionKind::LoadModsOnly => 'm', ActionKind::SetBranch => 'b' }
}
fn profile_kind_for_key(key: char) -> Option<ActionKind> { ActionKind::ALL.into_iter().find(|kind| profile_key_for(*kind) == key) }
fn feature_for_key(key: char) -> Option<Feature> { Feature::for_frontend(Frontend::Tui).into_iter().find(|feature| key_for_feature(*feature) == key) }
/// Rows that PgUp and PgDn move a list selection by.
const PAGE_STEP: isize = 20;
/// Move a selection in a list of `len` rows by `delta`, stopping at either end. A selection already past the end counts as the last row.
fn step_within(position: usize, len: usize, delta: isize) -> usize { let last = len.saturating_sub(1); position.min(last).saturating_add_signed(delta).min(last) }
fn report(app: &mut App, what: &str, result: Result<()>) { if let Err(error) = result { app.notice = format!("{what}: {error:#}"); } }

fn plain(theme: UiTheme) -> Style { Style::default().fg(theme.text).bg(theme.panel) }
fn selected_style(theme: UiTheme) -> Style { Style::default().fg(theme.select_fg).bg(theme.select_bg).add_modifier(Modifier::BOLD) }
fn needs_prefix(f: &mut Frame, theme: UiTheme, area: Rect, title: &str, what: &str) {
    f.render_widget(Paragraph::new(tr!("Set the Proton/Wine prefix first: start with --prefix PATH, or let the Dashboard find one. {what}", what)).style(plain(theme)).block(themed_block(theme).title(title.to_string())).wrap(Wrap { trim: true }), area);
}

/// The Mods page: a table of the mods with the same columns as the GUI, the selected mod's details under it (with its contents and
/// conflicts after Enter), or the attach-files picker in place of the table.
fn draw_mods(f: &mut Frame, app: &App, theme: UiTheme, area: Rect) {
    let mode = if app.state.virtual_mode { "symlink" } else { "copy" };
    let index_chars = index_file_list_line_chars_for_prefix(app.state.prefix.as_deref());
    let pending = if app.state.deployment_pending { tr!(" • APPLY PENDING (d)") } else { "" };
    let pending = if app.downloads > 0 { format!("{pending}{}", tr!(" • {count} NEW DOWNLOAD(S) (I import, K skip)", count = app.downloads)) } else { pending.to_string() };
    let order = order_help();
    let block = themed_block(theme).title(tr!("Mods{pending} • {mode} deploy • sResourceIndexFileList {index_chars} chars", pending, mode, index_chars))
        .title_bottom(format!("l {} • {}", tr!("Import standalone…"), tr!("/ find • Space toggle • Enter details • c attach files • {order} • d deploy • G launch • u undeploy • f add files • n bundle • w may replace game files • X/O export/import list • g group • L BA2 list • S sizes • R rescan", order)));
    if app.state.mods.is_empty() {
        f.render_widget(Paragraph::new(tr!("No mods found. Put BA2 files in {new} and press r to rescan.", new = library::mods_dir(&app.state, &app.state_file).display())).style(plain(theme)).block(block).wrap(Wrap { trim: true }), area);
        return;
    }
    let selected = app.selected.min(app.state.mods.len() - 1);
    let entry = &app.state.mods[selected];
    // the selected mod at a glance, plus its contents and conflicts once Enter was pressed for it
    let mut lines: Vec<String> = Vec::new();
    let kind = if is_ba2_file(&entry.source) { tr!("BA2 archive") } else { tr!("Loose files") };
    let size = cached_mod_size(app, entry).map(|bytes| format!("{bytes} B")).unwrap_or_else(|| "?".into());
    lines.push(tr!("{name} • {kind} • {size} • {state} • load order {order}", name = entry.name, kind, size, state = if entry.enabled { tr!("enabled") } else { tr!("disabled") }, order = entry.load_order));
    lines.push(tr!("Source: {path}", path = entry.source.display()));
    if is_ba2_file(&entry.source) {
        lines.push(tr!("INI list: {list} • Data alias: {alias}", list = archive_list_key(entry.archive_list), alias = ba2_alias_for(&app.state.mods, selected).unwrap_or_else(|| tr!("none while disabled").into())));
    }
    let mut notes = vec![tr!("Group: {group}", group = entry.group.as_deref().unwrap_or(tr!("none"))).to_string()];
    if app.state.nsfw_mods.contains(&entry.name) {
        notes.push("NSFW (N)".into());
    }
    let dependencies: Vec<_> = app.state.pack_dependencies.iter()
        .filter(|bundle| bundle.consumers.contains(&entry.name))
        .map(|bundle| bundle.name.as_str()).collect();
    if !dependencies.is_empty() {
        notes.push(format!("Pack dependencies (D): {}", dependencies.join(", ")));
    }
    if let Some(bundle) = bundles::bundle_of(&app.state, &entry.name) { notes.push(tr!("in the bundle {name}", name = bundle.name)); }
    notes.push(if app.state.may_replace_game_files(&entry.name) { tr!("may replace game files (w)").into() } else { tr!("does not replace game files (w allows it)").into() });
    lines.push(notes.join(" • "));
    let attached = attached::of(&app.state, &entry.name);
    lines.push(if attached.is_empty() { tr!("No attached files (c attaches config files)").into() } else { tr!("Attached files: {files}", files = attached.iter().map(|file| file.path.display().to_string()).collect::<Vec<_>>().join(", ")) });
    match app.mod_details.as_ref().filter(|found| found.name == entry.name) {
        Some(found) => lines.extend(found.lines().into_iter().skip(1)),
        None => lines.push(tr!("Enter shows its folders and which mods it overrides").into()),
    }
    let details_height = (lines.len() as u16 + 2).min(area.height.saturating_sub(7).max(3));
    let parts = Layout::default().direction(Direction::Vertical).constraints([Constraint::Min(5), Constraint::Length(details_height)].as_ref()).split(area);
    if let Some(picker) = &app.picker {
        // the files offered to the mod, in place of the table while picking
        let name = app.state.mods.get(picker.index).map(|entry| entry.name.as_str()).unwrap_or_default();
        let items: Vec<ListItem> = picker.choices.iter().map(|choice| ListItem::new(format!("{} {}{}", if choice.attached { "[x]" } else { "[ ]" }, choice.label(), if !choice.directory && configs::kind_of(&choice.path).is_some() { "  (e edit)" } else { "" }))).collect();
        let list = List::default().style(plain(theme)).block(themed_block(theme).title(tr!("FILES FOR {name} • from {folder} • Space tick • e edit • Enter save • Esc cancel", name, folder = library::attached_root(&app.state, &app.state_file).display()))).highlight_style(selected_style(theme)).highlight_symbol("▶ ");
        draw_list(f, list, items, parts[0], Some(picker.selected));
    } else {
        let header = Row::new([tr!("#"), tr!("On"), tr!("Mod"), tr!("Size"), tr!("Group"), tr!("INI list"), tr!("Data alias"), tr!("Files"), tr!("Notes")]).style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));
        let rows: Vec<Row> = app.state.mods.iter().enumerate().map(|(index, m)| {
            let ba2 = is_ba2_file(&m.source);
            let list = if ba2 { if m.archive_list == ArchiveList::Index { "Index" } else { "Archive2" } } else { "—" };
            let alias = if ba2 { ba2_alias_for(&app.state.mods, index).unwrap_or_else(|| "—".into()) } else { tr!("loose").into() };
            let files = attached::of(&app.state, &m.name).len();
            let mut notes = Vec::new();
            if let Some(bundle) = bundles::bundle_of(&app.state, &m.name) { notes.push(format!("{{{}}}", bundle.name)); }
            if app.state.may_replace_game_files(&m.name) { notes.push(tr!("replaces game files").into()); }
            let style = if m.enabled { Style::default().fg(theme.text) } else { Style::default().fg(theme.muted) };
            Row::new([m.load_order.to_string(), (if m.enabled { "[x]" } else { "[ ]" }).into(), m.name.clone(), cached_mod_size(app, m).map(library::format_size).unwrap_or_else(|| "?".into()),
                m.group.clone().unwrap_or_default(), list.into(), alias, if files == 0 { String::new() } else { files.to_string() }, notes.join(" ")]).style(style)
        }).collect();
        let widths = [Constraint::Length(4), Constraint::Length(3), Constraint::Min(24), Constraint::Length(10), Constraint::Length(12), Constraint::Length(8), Constraint::Length(10), Constraint::Length(5), Constraint::Min(10)];
        let table = Table::new(rows, widths).header(header).block(block).style(plain(theme)).row_highlight_style(selected_style(theme)).highlight_symbol("▶ ");
        // the borders and the header row take three lines
        let offset = centered_offset(&vec![1; app.state.mods.len()], selected, usize::from(parts[0].height.saturating_sub(3)));
        let mut state = TableState::default().with_offset(offset).with_selected(Some(selected));
        f.render_stateful_widget(table, parts[0], &mut state);
    }
    f.render_widget(Paragraph::new(lines.join("\n")).style(plain(theme)).block(themed_block(theme).title(tr!("SELECTED MOD"))).wrap(Wrap { trim: true }), parts[1]);
}
/// An image drawn with half blocks into `inner`: each cell shows two pixels, the upper one as `▀` and the lower one as its background.
fn paint_image(f: &mut Frame, app: &App, theme: UiTheme, image: &preview::Image, view: preview::View, inner: Rect) {
    let (columns, rows, cells) = image.grid(u32::from(inner.width), u32::from(inner.height) * 2, 1.0, view);
    let color = |cell: [u8; 3]| rgb_color(Rgb { r: cell[0], g: cell[1], b: cell[2] }, app.truecolor);
    let lines = (0..rows.div_ceil(2)).map(|row| Line::from((0..columns).map(|column| {
        let top = cells[(row * 2 * columns + column) as usize];
        let bottom = cells.get(((row * 2 + 1) * columns + column) as usize).filter(|_| row * 2 + 1 < rows).copied();
        Span::styled("▀", Style::default().fg(color(top)).bg(bottom.map_or(theme.panel, color)))
    }).collect::<Vec<_>>())).collect::<Vec<_>>();
    f.render_widget(Paragraph::new(lines).style(Style::default().bg(theme.panel)), inner);
}
/// The app icon (the GUI's), 64×64 RGBA.
const LOGO: &[u8] = include_bytes!("../share/icons/brahmin-terminal-badge-64.rgba");
/// The app logo in half blocks in the bottom-right corner of `inner`, at the largest size whose rows stay clear of the list text
/// (`shown`: the width of each list row from `offset`); left out when none fits.
fn paint_logo(f: &mut Frame, app: &App, theme: UiTheme, inner: Rect, offset: usize, shown: &[usize]) {
    let Some(size) = [32u16, 24, 16].into_iter().find(|size| {
        let (columns, rows) = (*size, size / 2);
        if inner.width < columns + 20 || inner.height < rows + 1 { return false; }
        let left = usize::from(inner.width - columns - 1);
        (inner.height - rows..inner.height).all(|row| shown.get(offset + usize::from(row)).is_none_or(|width| *width < left))
    }) else { return };
    let area = Rect { x: inner.x + inner.width - size - 1, y: inner.y + inner.height - size / 2, width: size, height: size / 2 };
    f.render_widget(Paragraph::new(logo_lines(app, theme, size)), area);
}
/// The app logo `size` cells wide (64, 32, 24 or 16) and half as tall, in half blocks over the panel color.
fn logo_lines(app: &App, theme: UiTheme, size: u16) -> Vec<Line<'static>> {
    let panel = match theme.panel { Color::Rgb(r, g, b) => Some([r, g, b]), _ => None };
    // a pixel of the logo scaled to `size`: the box average of the source, blended over the panel (or, off true color, shown when mostly opaque)
    let pixel = |x: u16, y: u16| -> Option<Color> {
        let scaled = |value: u16| usize::from(value) * 64 / usize::from(size);
        let (left, right) = (scaled(x), scaled(x + 1));
        let (top, bottom) = (scaled(y), scaled(y + 1));
        let (mut sum, mut alpha) = ([0u32; 3], 0u32);
        for sy in top..bottom { for sx in left..right {
            let at = (sy * 64 + sx) * 4; let a = u32::from(LOGO[at + 3]);
            for channel in 0..3 { sum[channel] += u32::from(LOGO[at + channel]) * a; } alpha += a;
        } }
        let count = ((right - left) * (bottom - top)) as u32;
        if alpha < 128 * count / 2 { return None; }
        let color = sum.map(|total| (total / alpha.max(1)) as u8);
        let coverage = (alpha / count) as f32 / 255.0;
        let mixed = match panel { Some(back) if coverage < 0.98 => [0, 1, 2].map(|c| (f32::from(color[c]) * coverage + f32::from(back[c]) * (1.0 - coverage)).round() as u8), _ => color };
        Some(rgb_color(Rgb { r: mixed[0], g: mixed[1], b: mixed[2] }, app.truecolor))
    };
    (0..size / 2).map(|row| Line::from((0..size).map(|column| match (pixel(column, row * 2), pixel(column, row * 2 + 1)) {
        (Some(top), bottom) => Span::styled("▀", Style::default().fg(top).bg(bottom.unwrap_or(theme.panel))),
        (None, Some(bottom)) => Span::styled("▄", Style::default().fg(bottom).bg(theme.panel)),
        (None, None) => Span::styled(" ", Style::default().bg(theme.panel)),
    }).collect::<Vec<_>>())).collect()
}
fn draw_walking_brahmin(f: &mut Frame, app: &App, theme: UiTheme, area: Rect, width: u16, pace: f64) {
    let height = width / 4;
    if area.width < width || area.height < height || height == 0 { return; }
    let (frame, position, left) = about::brahmin_step(app.mascot_started.elapsed().as_secs_f64(), pace, 0.1);
    let rgba = about::brahmin_frame(frame);
    let pixel = |x: u16, y: u16| {
        let x = if left { width - x - 1 } else { x };
        let sx = (usize::from(x) * about::BRAHMIN_WIDTH + about::BRAHMIN_WIDTH / 2) / usize::from(width);
        let sy = (usize::from(y) * about::BRAHMIN_HEIGHT + about::BRAHMIN_HEIGHT / 2) / usize::from(height * 2);
        let pixel = (sy * about::BRAHMIN_WIDTH + sx) * 4;
        (rgba[pixel + 3] > 110).then(|| rgb_color(Rgb { r: rgba[pixel], g: rgba[pixel + 1], b: rgba[pixel + 2] }, app.truecolor))
    };
    let lines: Vec<_> = (0..height).map(|row| Line::from((0..width).map(|column| {
        match (pixel(column, row * 2), pixel(column, row * 2 + 1)) {
            (Some(top), bottom) => Span::styled("▀", Style::default().fg(top).bg(bottom.unwrap_or(theme.panel))),
            (None, Some(bottom)) => Span::styled("▄", Style::default().fg(bottom).bg(theme.panel)),
            (None, None) => Span::styled(" ", Style::default().bg(theme.panel)),
        }
    }).collect::<Vec<_>>())).collect();
    f.render_widget(Paragraph::new("").style(plain(theme)), area);
    let x = area.x + (f32::from(area.width - width) * position).round() as u16;
    let y = area.y + (area.height - height) / 2;
    f.render_widget(Paragraph::new(lines), Rect::new(x, y, width, height));
}

/// The About page: the logo, as large as fits, beside the shared sections (see [`about::sections`]), which scroll with j/k.
fn draw_about(f: &mut Frame, app: &App, theme: UiTheme, area: Rect) {
    let block = themed_block(theme).title(tr!("About • j/k scroll"));
    let inner = block.inner(area);
    f.render_widget(block.style(plain(theme)), area);
    let size = [64u16, 32, 16].into_iter().find(|size| inner.width >= size + 40 && inner.height >= size / 2 + 2).unwrap_or(0);
    let mut lines = vec![Line::from(Span::styled(tr!("B for Brahmin {version} for Linux", version = about::VERSION), Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)))];
    lines.push(Line::styled(format!("[A] {}", tr!("Activity")), Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)));
    if app.activity.is_empty() {
        lines.push(Line::from(tr!("Nothing logged yet. Deploys, imports, saves, profile loads and launches show up here.")));
    } else {
        lines.extend(app.activity.iter().take(5).map(|entry| Line::styled(entry.line(), Style::default().fg(if entry.ok { theme.text } else { theme.warn }))));
    }
    let colors = if app.truecolor { tr!("24-bit color") } else { tr!("256 colors; set COLORTERM=truecolor for exact colors") };
    for section in about::sections(&app.state, &app.state_file, vec![(tr!("Interface"), tr!("Terminal (TUI)").into()), (tr!("Terminal colors"), colors.into())]) {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(section.title, Style::default().fg(theme.muted).add_modifier(Modifier::BOLD))));
        lines.extend(section.rows.into_iter().map(|(label, value)| Line::from(vec![Span::styled(format!("  {label:<22}"), Style::default().fg(theme.accent)), Span::styled(value, Style::default().fg(theme.text))])));
    }
    let text_area = Rect { x: inner.x + if size > 0 { size + 2 } else { 0 }, width: inner.width.saturating_sub(if size > 0 { size + 2 } else { 0 }), ..inner };
    let scroll = (app.selected as u16).min((lines.len() as u16).saturating_sub(text_area.height));
    f.render_widget(Paragraph::new(lines).style(plain(theme)).wrap(Wrap { trim: false }).scroll((scroll, 0)), text_area);
    if size > 0 {
        f.render_widget(Paragraph::new(logo_lines(app, theme, size)), Rect { x: inner.x + 1, y: inner.y + 1, width: size, height: size / 2 });
        let used = size / 2 + 2;
        let track = Rect::new(inner.x + 1, inner.y + used, size, inner.height.saturating_sub(used).min(7));
        draw_walking_brahmin(f, app, theme, track, size.min(26), 0.16);
    }
}
fn draw_tweaks(f: &mut Frame, app: &App, theme: UiTheme, area: Rect) {
    let Some(session) = app.tweaks.as_ref() else { needs_prefix(f, theme, area, "Tweaks", tr!("Tweaks edit its Fallout76Custom.ini and Fallout76Prefs.ini.")); return; };
    let parts = Layout::default().direction(Direction::Vertical).constraints([Constraint::Length(5), Constraint::Min(5)].as_ref()).split(area);
    let mut categories = vec![Span::styled(tr!(" Category: "), Style::default().fg(theme.muted).bg(theme.panel))];
    for each in Category::ALL { categories.push(Span::styled(format!(" {} ", each.name()), if each == app.tweak_category { selected_style(theme) } else { plain(theme) })); }
    let presets = tweaks::PRESETS.iter().enumerate().map(|(index, preset)| format!("F{} {}{}", index + 1, preset.display_name(), if session.active_preset() == Some(preset.id) { tr!(" (staged)") } else { "" })).collect::<Vec<_>>().join("   ");
    let unsaved = if session.is_dirty() { tr!("{pending_count} unsaved change(s)", pending_count = session.pending_count()) } else { tr!("no unsaved changes").to_string() };
    let header = Paragraph::new(vec![Line::from(categories), Line::from(Span::styled(tr!(" Presets: {presets}   p next", presets), plain(theme))), Line::from(Span::styled(tr!(" {unsaved}   s save with backup   d discard/reload   c next category", unsaved), Style::default().fg(if session.is_dirty() { theme.warn } else { theme.muted }).bg(theme.panel)))])
        .style(plain(theme)).block(themed_block(theme).title(tr!("Tweaks - performance, graphics and network options")));
    f.render_widget(header, parts[0]);
    let columns = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(58), Constraint::Percentage(42)].as_ref()).split(parts[1]);
    let tweaks_here = app.tweak_items();
    let items = tweaks_here.iter().map(|tweak| {
        let value = session.value(tweak.id);
        ListItem::new(format!("{} {:<30} {}", if session.is_pending(tweak.id) { "*" } else { " " }, tweak.name(), tweak.display(&value)))
    }).collect::<Vec<_>>();
    let list = List::default().style(plain(theme)).block(themed_block(theme).title(tr!("j/k select - h/l or Space change - H/L big step"))).highlight_style(selected_style(theme)).highlight_symbol("▶ ");
    draw_list(f, list, items, columns[0], (!tweaks_here.is_empty()).then(|| app.selected.min(tweaks_here.len() - 1)));
    let mut lines = Vec::new();
    if let Some(tweak) = tweaks_here.get(app.selected.min(tweaks_here.len().saturating_sub(1))) {
        lines.push(Line::from(Span::styled(tweak.name(), Style::default().fg(theme.accent).bg(theme.panel).add_modifier(Modifier::BOLD))));
        lines.push(Line::from(tweak.about()));
        if let Some(warning) = tweak.caution() { lines.push(Line::from(Span::styled(tr!("Warning: {warning}", warning), Style::default().fg(theme.warn).bg(theme.panel)))); }
        lines.push(Line::from(""));
        lines.push(Line::from(match session.current(tweak.id) { Some(value) => tr!("In the INI now: {value}", value = tweak.display(value)), None => tr!("Not set in the INI, so the game default applies").to_string() }));
        if session.is_pending(tweak.id) { lines.push(Line::from(Span::styled(tr!("Staged: {id}", id = tweak.display(&session.value(tweak.id))), Style::default().fg(theme.warn).bg(theme.panel)))); }
        if tweak.category == Category::Mods { lines.push(Line::from("")); lines.push(Line::from(tr!("i registers enabled Index BA2 aliases, a registers Archive2 aliases (keeps what is already listed)."))); }
    }
    f.render_widget(Paragraph::new(lines).style(plain(theme)).block(themed_block(theme).title(tr!("Details"))).wrap(Wrap { trim: true }), columns[1]);
}

fn draw_pipboy(f: &mut Frame, app: &App, theme: UiTheme, area: Rect) {
    let Some(session) = app.pipboy.as_ref() else { needs_prefix(f, theme, area, tr!("Pip-Boy colors"), tr!("Colors are saved in its Fallout76Custom.ini and Fallout76Prefs.ini.")); return; };
    let columns = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(55), Constraint::Percentage(45)].as_ref()).split(area);
    let target = app.pipboy_target;
    let color = session.color(target);
    let mut tabs = vec![Span::styled(tr!(" Screen: "), Style::default().fg(theme.muted).bg(theme.panel))];
    for each in Target::ALL { tabs.push(Span::styled(format!(" {}{} ", each.name(), if session.is_pending(each) { " *" } else { "" }), if each == target { selected_style(theme) } else { plain(theme) })); }
    let mut lines = vec![Line::from(tabs), Line::from("")];
    for channel in Channel::ALL {
        let value = color.channel(channel);
        let hue = match channel { Channel::Red => Rgb::new(255, 70, 70), Channel::Green => Rgb::new(70, 255, 70), Channel::Blue => Rgb::new(90, 140, 255) };
        let filled = usize::from(value) * 32 / 255;
        let marker = if channel == app.pipboy_channel { "▶ " } else { "  " };
        lines.push(Line::from(vec![
            Span::styled(format!("{marker}{:<6}", channel.label()), if channel == app.pipboy_channel { selected_style(theme) } else { plain(theme) }),
            Span::styled(format!(" {}", "█".repeat(filled)), Style::default().fg(rgb_color(hue, app.truecolor)).bg(theme.panel)),
            Span::styled("░".repeat(32 - filled), Style::default().fg(theme.muted).bg(theme.panel)),
            Span::styled(format!(" {value:>3}"), plain(theme)),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(tr!("  Hex {color}   RGB({r}, {g}, {b})", color = color.to_hex(), r = color.r, g = color.g, b = color.b)));
    lines.push(Line::from(if session.sync_all { tr!("  Sync all screens: on   (y)") } else { tr!("  Sync all screens: off   (y)") }));
    lines.push(Line::from(tr!("  Presets (p): {presets}", presets = pipboy::PRESETS.iter().map(|(name, _)| pipboy::preset_name(name)).collect::<Vec<_>>().join(", "))));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(if session.pending_count() > 0 { tr!("  {pending_count} unsaved color(s): s saves with backup, d discards", pending_count = session.pending_count()) } else { tr!("  No unsaved changes").to_string() }, Style::default().fg(if session.pending_count() > 0 { theme.warn } else { theme.muted }).bg(theme.panel))));
    lines.push(Line::from(Span::styled(tr!("  Saved to both INI files, because Custom.ini overrides Prefs.ini. Restart the game to see it."), Style::default().fg(theme.muted).bg(theme.panel))));
    f.render_widget(Paragraph::new(lines).style(plain(theme)).block(themed_block(theme).title(tr!("Pip-Boy colors - j/k channel - h/l +-1 - H/L +-10 - [ ] screen - x hex"))).wrap(Wrap { trim: false }), columns[0]);
    let screen = Style::default().fg(rgb_color(color, app.truecolor)).bg(Color::Black);
    let mut preview = vec![
        Line::from(Span::styled(format!("  {}  *  76  *  2102  ", target.name().to_uppercase()), screen.add_modifier(Modifier::BOLD))),
        Line::from(Span::styled("  STATUS  SPECIAL  PERKS  INV  DATA  MAP  ", screen)),
        Line::from(Span::styled("  HP  ████████░░   AP  ██████░░░░  ", screen)),
        Line::from(Span::styled(format!("  {}  ", color.to_hex()), screen)),
    ];
    if !app.truecolor { preview.push(Line::from(Span::styled(tr!("  This terminal does not advertise 24-bit color (COLORTERM), so the preview is the closest of 256 colors. The saved color is still exact."), Style::default().fg(theme.warn).bg(Color::Black)))); }
    f.render_widget(Paragraph::new(preview).style(Style::default().bg(Color::Black)).block(themed_block(theme).title(tr!("Preview"))).wrap(Wrap { trim: true }), columns[1]);
}

fn draw_themes(f: &mut Frame, app: &App, theme: UiTheme, area: Rect) {
    let columns = Layout::default().direction(Direction::Horizontal).constraints([Constraint::Percentage(45), Constraint::Percentage(55)].as_ref()).split(area);
    let active = app.state.active_theme_id();
    let items = app.themes.iter().map(|each| {
        let mut spans = Vec::new();
        for role in [Role::BackgroundDark, Role::Surface, Role::Primary, Role::Accent, Role::Text] { spans.push(Span::styled("██", Style::default().fg(tui_color(each.color(role), each.background, app.truecolor)).bg(theme.panel))); }
        spans.push(Span::styled(format!(" {}{}{}", each.name, if theme::is_builtin(&each.id) { "" } else { tr!(" (custom)") }, if each.id == active { tr!("  <- in use") } else { "" }), plain(theme)));
        ListItem::new(Line::from(spans))
    }).collect::<Vec<_>>();
    let list = List::default().style(plain(theme)).block(themed_block(theme).title(tr!("Themes - j/k select - Enter use - i import - c copy - e edit - D delete"))).highlight_style(selected_style(theme)).highlight_symbol("▶ ");
    draw_list(f, list, items, columns[0], (!app.themes.is_empty()).then(|| app.selected.min(app.themes.len() - 1)));
    let mut lines = Vec::new();
    if let Some(shown) = app.selected_theme() {
        lines.push(Line::from(Span::styled(format!("{}  ({})", shown.name, if theme::is_builtin(&shown.id) { tr!("built-in, press c to copy it and edit the copy") } else { tr!("yours, press e to edit") }), Style::default().fg(theme.accent).bg(theme.panel).add_modifier(Modifier::BOLD))));
        for role in Role::ALL {
            let color = shown.color(role);
            lines.push(Line::from(vec![Span::styled(format!("{:<16}{:<10} ", role.label(), color.to_hex()), plain(theme)), Span::styled("████", Style::default().fg(tui_color(color, shown.surface, app.truecolor)).bg(theme.panel))]));
        }
        lines.push(Line::from(tr!("Edit a color with e, typing role=#hex, for example primary=#ff8800. Roles: {key}", key = Role::ALL.map(|role| role.key()).join(", "))));
        for problem in shown.problems() { lines.push(Line::from(Span::styled(tr!("Warning: {problem}", problem), Style::default().fg(theme.warn).bg(theme.panel)))); }
    }
    for warning in &app.theme_warnings { lines.push(Line::from(Span::styled(warning.clone(), Style::default().fg(theme.warn).bg(theme.panel)))); }
    if !app.truecolor { lines.push(Line::from(Span::styled(tr!("This terminal does not advertise 24-bit color (COLORTERM); colors are shown as the closest of 256."), Style::default().fg(theme.muted).bg(theme.panel)))); }
    f.render_widget(Paragraph::new(lines).style(plain(theme)).block(themed_block(theme).title(tr!("Colors"))).wrap(Wrap { trim: true }), columns[1]);
}
/// The first row to show so that `selected` sits in the middle of `view` lines, for rows of the given `heights` in lines.
///
/// Near the top the list starts at its first row, and near the end it stops with the last row at the bottom, so no space is left blank.
fn centered_offset(heights: &[usize], selected: usize, view: usize) -> usize {
    // the earliest row from which everything up to `end` fits in `room` lines
    let start_of = |end: usize, mut room: usize| {
        let mut first = end;
        while first > 0 && heights[first - 1] <= room { first -= 1; room -= heights[first]; }
        first
    };
    let Some(height) = heights.get(selected) else { return 0 };
    start_of(selected, view.saturating_sub(*height) / 2).min(start_of(heights.len(), view))
}
/// Draws `items` in `list`, which must have a border on all sides, with the selected one kept in the middle (see [`centered_offset`]).
/// Returns the index of the first item shown.
fn draw_list(f: &mut Frame, list: List, items: Vec<ListItem>, area: Rect, selected: Option<usize>) -> usize {
    let heights: Vec<usize> = items.iter().map(ListItem::height).collect();
    let offset = selected.map_or(0, |at| centered_offset(&heights, at, usize::from(area.height.saturating_sub(2))));
    let mut state = ListState::default().with_offset(offset).with_selected(selected);
    f.render_stateful_widget(list.items(items), area, &mut state);
    state.offset()
}
fn themed_block(theme: UiTheme) -> Block<'static> {
    Block::default().borders(Borders::ALL).border_style(Style::default().fg(theme.border)).title_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD))
}

#[cfg(test)]
mod virtual_deployment_tests {
    use super::*;
    use b_for_brahmin_tui::validate_relative;

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("b-for-brahmin-{label}-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn deployment_paths_reject_traversal_and_absolute_names() {
        assert!(validate_relative(Path::new("Meshes/armor.nif")).is_ok());
        assert!(validate_relative(Path::new("../outside.ba2")).is_err());
        assert!(validate_relative(Path::new("/absolute.ba2")).is_err());
    }

    #[test]
    fn shared_state_lock_excludes_a_second_manager() {
        let root = temp_root("lock"); let path = root.join("manager.lock");
        let first = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path).unwrap();
        let second = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path).unwrap();
        FileExt::try_lock_exclusive(&first).unwrap();
        assert!(FileExt::try_lock_exclusive(&second).is_err());
        drop(first);
        FileExt::try_lock_exclusive(&second).unwrap();
        drop(second); fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod tui_feature_tests {
    use super::*;
    use b_for_brahmin_tui::ModEntry;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn list_steps_stop_at_both_ends_so_the_way_back_is_immediate() {
        assert_eq!(step_within(4, 5, 1), 4);
        assert_eq!(step_within(4, 5, -1), 3);
        assert_eq!(step_within(0, 5, -1), 0);
        assert_eq!(step_within(3, 50, PAGE_STEP), 23);
        assert_eq!(step_within(40, 50, PAGE_STEP), 49);
        assert_eq!(step_within(10, 50, -PAGE_STEP), 0);
        assert_eq!(step_within(99, 5, -1), 3, "a selection left past the end by another page counts as the last row");
        assert_eq!(step_within(0, 0, 1), 0);
    }
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!("b-for-brahmin-tui-{label}-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path { &self.0 }
        fn write(&self, relative: &str, contents: &str) -> PathBuf { let path = self.0.join(relative); fs::create_dir_all(path.parent().unwrap()).unwrap(); fs::write(&path, contents).unwrap(); path }
    }
    impl Drop for Scratch { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }

    const INI_DIR: &str = "prefix/Documents/My Games/Fallout 76";
    fn app_in(dir: &Scratch, with_prefix: bool) -> App {
        fs::create_dir_all(dir.path().join("prefix/drive_c")).unwrap();
        let state = State { prefix: with_prefix.then(|| dir.path().join("prefix")), ..State::default() };
        App::new(state, dir.path().join("state/state.json"))
    }
    fn ini(dir: &Scratch, name: &str) -> String { fs::read_to_string(dir.path().join(INI_DIR).join(name)).unwrap_or_default() }
    fn select_tweak(app: &mut App, id: &str) { app.selected = app.tweak_items().iter().position(|tweak| tweak.id == id).unwrap_or_else(|| panic!("{id} is not in {:?}", app.tweak_category)); }

    // ---- parity with the shared feature list

    #[test]
    fn every_feature_has_its_own_key_and_a_nav_label() {
        let mut keys = std::collections::HashSet::new();
        for feature in Feature::for_frontend(Frontend::Tui) {
            let key = key_for_feature(feature);
            assert!(keys.insert(key), "{feature:?} shares the key {key}");
            assert_eq!(feature_for_key(key), Some(feature));
            assert!(feature.section().pages().contains(&feature));
        }
        assert_eq!(keys.len(), Feature::ALL.len() - b_for_brahmin_tui::features::EXCEPTIONS.iter().filter(|(_, frontend, _)| *frontend == Frontend::Tui).count());
        assert_eq!(feature_for_key('q'), None, "q still quits");
        for old in ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0'] { assert!(feature_for_key(old).is_some(), "digit {old} still opens a page"); }
        assert_eq!(feature_for_key('8'), Some(Feature::Tweaks));
        assert_eq!(feature_for_key('0'), Some(Feature::Pipboy));
    }

    #[test]
    fn tab_cycles_through_every_page_and_wraps() {
        let dir = Scratch::new("tab");
        let mut app = app_in(&dir, false);
        let mut visited = vec![app.page];
        for _ in 0..Feature::ALL.len() - 1 { app.cycle_feature(1); visited.push(app.page); }
        assert_eq!(visited, Feature::for_frontend(Frontend::Tui));
        app.cycle_feature(1);
        assert_eq!(app.page, Feature::Dashboard);
        app.cycle_feature(-1);
        assert_eq!(app.page, *Feature::ALL.last().unwrap());
    }

    #[test]
    fn every_page_renders_at_normal_and_tiny_sizes_with_and_without_a_prefix() {
        for (with_prefix, width, height) in [(true, 140, 40), (false, 140, 40), (true, 40, 12), (false, 20, 6)] {
            let dir = Scratch::new("render");
            let mut app = app_in(&dir, with_prefix);
            for feature in Feature::ALL {
                app.open_feature(feature);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| draw(f, &app)).unwrap_or_else(|e| panic!("{feature:?} at {width}x{height}: {e}"));
            }
        }
    }

    fn rendered(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(150, 40)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn question_mark_opens_the_keys_of_the_page_and_the_status_line_keeps_its_hint() {
        for feature in Feature::ALL { assert!(page_help(feature).lines().count() >= 1, "{feature:?} has no help"); }
        assert!(global_help().contains("B Bundles") && global_help().contains("V About"), "every page key is listed: {}", global_help());
        let dir = Scratch::new("tui-help");
        let mut app = app_in(&dir, false);
        app.page = Feature::Archives;
        app.help_scroll = Some(0);
        let screen = rendered(&app);
        assert!(screen.contains("search the entries") && screen.contains("KEYS"), "{screen}");
        app.help_scroll = Some(500);
        assert!(rendered(&app).contains("this help"), "scrolling stops at the end, which stays visible");
        app.help_scroll = None;
        app.notice = "word ".repeat(60);
        let screen = rendered(&app);
        assert!(screen.contains("Tab / Shift-Tab switch pages") && screen.contains("? help") && screen.matches("word").count() == 60, "a long notice wraps instead of hiding the hint: {screen}");
    }

    #[test]
    fn in_game_shows_how_to_browse_configs_and_edit_entries() {
        let dir = Scratch::new("tui-config-hints");
        let mut app = app_in(&dir, false);
        app.open_feature(Feature::InGame);
        let screen = rendered(&app);
        for hint in ["browse configs", "Enter open full config", "view or add entries"] {
            assert!(screen.contains(hint), "{hint} missing");
        }
    }

    #[test]
    fn the_about_page_shows_the_logo_and_the_shared_sections_and_scrolls() {
        let dir = Scratch::new("tui-about");
        let mut app = app_in(&dir, false);
        activity::record(&app.state_file, "Edit config", true, "Saved example config");
        app.open_feature(feature_for_key('V').unwrap());
        assert_eq!(app.page, Feature::About);
        let mut terminal = Terminal::new(TestBackend::new(160, 50)).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let screen: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
        for expected in ["This build", "Version", "Built", "UTC", "Terminal (TUI)", "Helper programs", "Saved example config"] { assert!(screen.contains(expected), "{expected} missing"); }
        let halves = terminal.backend().buffer().content().iter().filter(|cell| cell.symbol() == "▀" || cell.symbol() == "▄").count();
        assert!(halves > 400, "the logo is drawn large ({halves} half blocks)");
        app.selected = 1000;
        assert!(rendered(&app).contains("Credits"), "scrolling stops at the end, which stays visible");
    }

    #[test]
    fn the_dashboard_health_box_shows_the_logo_in_its_corner_without_covering_text() {
        let dir = Scratch::new("tui-logo");
        let mut app = app_in(&dir, false);
        app.page = Feature::Dashboard;
        let mut terminal = Terminal::new(TestBackend::new(150, 40)).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        // The bottom five rows have their own animated brahmin. Count only the page above them.
        let halves = |terminal: &Terminal<TestBackend>| terminal.backend().buffer().content()[..150 * 35].iter()
            .filter(|cell| cell.symbol() == "▀" || cell.symbol() == "▄").count();
        assert!(halves(&terminal) > 100, "the logo is drawn");
        assert!(terminal.backend().buffer().content()[150 * 35..].iter().any(|cell| matches!(cell.symbol(), "▀" | "▄")));
        app.health = (0..40).map(|n| health::Finding { level: health::Level::Warn, title: format!("item {n}"), detail: "x".repeat(140), goto: None }).collect();
        terminal.draw(|f| draw(f, &app)).unwrap();
        assert_eq!(halves(&terminal), 0, "a full list keeps its text and leaves the logo out");
    }

    #[test]
    fn the_dashboard_shows_the_shared_quick_stats_with_the_keys_that_open_their_pages() {
        let dir = Scratch::new("tui-stats");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("Meshes/rock.nif", "mesh")]);
        app.state.deployment_pending = true;
        app.open_feature(Feature::Dashboard);
        let screen = rendered(&app);
        assert!(screen.contains("QUICK STATS"), "{screen}");
        assert!(screen.contains("[2] Mods") && screen.contains("1 of 1 enabled"), "{screen}");
        assert!(screen.contains("[9] Groups") && screen.contains("changes queued; deploy to apply"), "{screen}");
    }

    #[test]
    fn the_new_pages_show_their_controls_and_the_navigation_lists_every_page() {
        let dir = Scratch::new("pages");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        let screen = rendered(&app);
        for expected in ["Tweaks - performance", "Godrays", "Presets", "F2 Performance", "Category"] { assert!(screen.contains(expected), "Tweaks page is missing {expected:?}"); }
        for label in ["Dashboard", "Mods", "Game config (system)", "In-game config", "About", "Tweaks", "Pip-Boy", "INI editor"] { assert!(screen.contains(label), "navigation is missing {label}"); }
        app.open_feature(Feature::Pipboy);
        let screen = rendered(&app);
        for expected in ["Pip-Boy colors", "Red", "Green", "Blue", "Hex #1AFF80", "Quick-Boy", "Power Armor", "Preview"] { assert!(screen.contains(expected), "Pip-Boy page is missing {expected:?}"); }
        app.open_feature(Feature::Themes);
        let screen = rendered(&app);
        for expected in ["Classic", "Fallout", "Vault-Tec Blue", "Enclave", "Background", "in use"] { assert!(screen.contains(expected), "Themes page is missing {expected:?}"); }
    }

    #[test]
    fn without_a_prefix_the_prefix_pages_say_what_to_do_and_actions_fail_clearly() {
        let dir = Scratch::new("noprefix");
        let mut app = app_in(&dir, false);
        app.open_feature(Feature::Tweaks);
        assert!(rendered(&app).contains("Set the Proton/Wine prefix first"));
        assert!(app.tweak_adjust(1, false).unwrap_err().to_string().contains("prefix"));
        assert!(app.tweak_save().is_err());
        app.open_feature(Feature::Pipboy);
        assert!(rendered(&app).contains("Set the Proton/Wine prefix first"));
        assert!(app.pipboy_adjust(1).unwrap_err().to_string().contains("prefix"));
    }

    // ---- the original TUI look is preserved

    #[test]
    fn the_tui_keeps_its_original_colors_for_the_built_in_themes() {
        let classic = ui_theme(theme::find_or_default(&theme::builtin_themes(), "classic"), true);
        assert_eq!((classic.background, classic.panel, classic.accent, classic.border), (Color::Rgb(12, 18, 24), Color::Rgb(20, 31, 38), Color::Rgb(63, 220, 176), Color::Rgb(90, 123, 132)));
        assert_eq!((classic.select_fg, classic.select_bg), (Color::Rgb(0, 0, 0), Color::Rgb(63, 220, 176)));
        let amber = ui_theme(theme::find_or_default(&theme::builtin_themes(), "amber"), true);
        assert_eq!((amber.background, amber.accent), (Color::Rgb(25, 17, 8), Color::Rgb(255, 184, 77)));
        let mono = ui_theme(theme::find_or_default(&theme::builtin_themes(), "mono"), true);
        assert_eq!((mono.background, mono.accent, mono.select_fg), (Color::Rgb(0, 0, 0), Color::Rgb(255, 255, 255), Color::Rgb(0, 0, 0)));
    }

    #[test]
    fn terminals_without_truecolor_get_the_closest_256_colors_instead() {
        let themes = theme::builtin_themes();
        let fallback = ui_theme(theme::find_or_default(&themes, "classic"), false);
        assert!(matches!(fallback.accent, Color::Indexed(_)) && matches!(fallback.background, Color::Indexed(_)));
        assert_eq!(rgb_color(Rgb::new(255, 0, 0), true), Color::Rgb(255, 0, 0));
        assert_eq!(rgb_color(Rgb::new(255, 0, 0), false), Color::Indexed(196));
    }

    // ---- tweaks

    #[test]
    fn changing_and_saving_a_tweak_writes_the_ini_and_makes_a_backup() {
        let dir = Scratch::new("tweak-save");
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nbVolumetricLightingEnable=1\r\nkeep=me\r\n");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        select_tweak(&mut app, "godrays");
        app.tweak_adjust(1, false).unwrap();
        assert_eq!(app.tweaks.as_ref().unwrap().pending_count(), 1);
        assert!(rendered(&app).contains("1 unsaved change(s)"));
        assert!(ini(&dir, "Fallout76Prefs.ini").contains("bVolumetricLightingEnable=1"), "nothing is written before saving");
        app.tweak_save().unwrap();
        let prefs = ini(&dir, "Fallout76Prefs.ini");
        assert!(prefs.contains("bVolumetricLightingEnable=0\r\n") && prefs.contains("keep=me"), "{prefs}");
        assert!(app.notice.contains("Saved 1 option(s); 1 backup(s) made"), "{}", app.notice);
        assert!(app.backups_dir().read_dir().unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("ini-")));
        assert_eq!(app.tweaks.as_ref().unwrap().pending_count(), 0);
        assert!(rendered(&app).contains("no unsaved changes"));
    }

    #[test]
    fn choices_cycle_and_ranges_step_the_same_way_as_the_shared_logic() {
        let dir = Scratch::new("tweak-step");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        select_tweak(&mut app, "shadows");
        app.tweak_adjust(1, false).unwrap();
        assert_eq!(app.tweaks.as_ref().unwrap().value("shadows"), tweaks::Value::choice("Ultra"), "High moves to Ultra");
        select_tweak(&mut app, "treedist");
        app.tweak_adjust(1, true).unwrap();
        assert_eq!(app.tweaks.as_ref().unwrap().value("treedist"), tweaks::Value::Number(35000));
        select_tweak(&mut app, "treedist");
        app.tweak_adjust(-1, false).unwrap();
        assert_eq!(app.tweaks.as_ref().unwrap().value("treedist"), tweaks::Value::Number(34000));
    }

    #[test]
    fn presets_stage_everything_and_p_walks_through_all_four_then_wraps() {
        let dir = Scratch::new("tweak-presets");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        app.tweak_apply_preset("potato").unwrap();
        assert!(app.tweaks.as_ref().unwrap().pending_count() > 20 && app.notice.contains("Staged"));
        let mut seen = Vec::new();
        for _ in 0..5 { app.tweak_next_preset().unwrap(); seen.push(app.tweaks.as_ref().unwrap().active_preset().unwrap()); }
        assert_eq!(seen, vec!["vanilla", "performance", "ultra", "potato", "vanilla"]);
        app.tweak_save().unwrap();
        assert!(ini(&dir, "Fallout76Prefs.ini").contains("fTreeLoadDistance=25000.0000"), "the last staged preset (Vanilla+) was written");
    }

    #[test]
    fn categories_cycle_and_reset_the_selection() {
        let dir = Scratch::new("tweak-categories");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        app.selected = 5;
        let mut seen = vec![app.tweak_category];
        for _ in 0..Category::ALL.len() { app.tweak_next_category(); seen.push(app.tweak_category); assert_eq!(app.selected, 0); }
        assert_eq!(seen[..4], Category::ALL);
        assert_eq!(seen[4], Category::Performance, "wraps around");
    }

    #[test]
    fn registering_aliases_from_the_mods_category_writes_them_on_save() {
        let dir = Scratch::new("tweak-register");
        let source = dir.write("lib/a.ba2", "x");
        let mut app = app_in(&dir, true);
        app.state.mods.push(ModEntry { name: "a.ba2".into(), source, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.open_feature(Feature::Tweaks);
        app.tweak_category = Category::Mods;
        app.tweak_register(ArchiveList::Index).unwrap();
        assert!(app.tweaks.as_ref().unwrap().is_dirty());
        app.tweak_save().unwrap();
        assert!(ini(&dir, "Fallout76Custom.ini").contains("sResourceIndexFileList=f76i1.ba2"));
        assert!(app.tweak_register(ArchiveList::Archive2).is_err(), "nothing enabled for the Archive2 list");
    }

    #[test]
    fn discarding_reloads_the_ini_and_drops_staged_changes() {
        let dir = Scratch::new("tweak-discard");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        select_tweak(&mut app, "godrays");
        app.tweak_adjust(1, false).unwrap();
        assert!(app.tweaks.as_ref().unwrap().is_dirty());
        app.tweak_reload().unwrap();
        assert!(!app.tweaks.as_ref().unwrap().is_dirty());
        app.tweak_adjust(1, false).unwrap();
        app.open_feature(Feature::Mods);
        app.open_feature(Feature::Tweaks);
        assert!(app.tweaks.as_ref().unwrap().is_dirty(), "leaving and returning keeps unsaved changes");
    }

    // ---- Pip-Boy

    #[test]
    fn pipboy_channels_adjust_with_small_and_big_steps_and_stay_in_range() {
        let dir = Scratch::new("pipboy-adjust");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Pipboy);
        let start = app.pipboy.as_ref().unwrap().color(Target::Pipboy);
        assert_eq!(start, Rgb::GAME_DEFAULT);
        app.pipboy_channel = Channel::Green;
        app.pipboy_adjust(-100).unwrap();
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::Pipboy), Rgb::new(26, 155, 128));
        app.pipboy_adjust(-1000).unwrap();
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::Pipboy).g, 0, "stops at 0");
        app.pipboy_channel = Channel::Red;
        app.pipboy_adjust(10).unwrap();
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::Pipboy).r, 36);
    }

    #[test]
    fn pipboy_hex_presets_screens_and_sync_work_and_save_to_both_ini_files() {
        let dir = Scratch::new("pipboy-save");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Pipboy);
        app.pipboy_set_hex("#FFB642").unwrap();
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::Pipboy), Rgb::new(255, 182, 66));
        assert!(app.pipboy_set_hex("not a color").is_err());
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::Pipboy), Rgb::new(255, 182, 66), "a bad code changes nothing");
        app.pipboy_cycle_target(1);
        assert_eq!(app.pipboy_target, Target::QuickBoy);
        app.pipboy_next_preset().unwrap();
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::QuickBoy), pipboy::PRESETS[0].1, "first preset from a non-preset color");
        app.pipboy_cycle_target(-1); app.pipboy_cycle_target(-1);
        assert_eq!(app.pipboy_target, Target::PowerArmor, "wraps backward");
        app.pipboy.as_mut().unwrap().sync_all = true;
        app.pipboy_set_hex("#46C7FF").unwrap();
        app.pipboy_save().unwrap();
        assert!(app.notice.contains("Saved 3 color(s)"), "{}", app.notice);
        for file in ["Fallout76Custom.ini", "Fallout76Prefs.ini"] {
            let text = ini(&dir, file);
            for key in ["fPipboyEffectColorR=0.275", "fQuickBoyEffectColorG=0.780", "fPAEffectColorB=1.000"] { assert!(text.contains(key), "{file} is missing {key}:\n{text}"); }
        }
    }

    // ---- themes

    #[test]
    fn choosing_a_theme_is_saved_and_survives_a_restart() {
        let dir = Scratch::new("theme-choose");
        let mut app = app_in(&dir, false);
        app.open_feature(Feature::Themes);
        assert_eq!(app.themes[app.selected].id, "brahmin", "the theme in use starts selected");
        app.selected = app.themes.iter().position(|t| t.id == "vault-tec").unwrap();
        app.theme_apply_selected().unwrap();
        let saved: State = serde_json::from_slice(&fs::read(dir.path().join("state/state.json")).unwrap()).unwrap();
        assert_eq!(saved.active_theme_id(), "vault-tec");
        let restarted = App::new(saved, dir.path().join("state/state.json"));
        assert_eq!(restarted.state.active_theme_id(), "vault-tec");
    }

    #[test]
    fn copying_editing_and_deleting_a_user_theme() {
        let dir = Scratch::new("theme-edit");
        let mut app = app_in(&dir, false);
        app.open_feature(Feature::Themes);
        app.selected = app.themes.iter().position(|t| t.id == "ocean").unwrap();
        assert!(app.theme_edit("primary=#ff0000").unwrap_err().to_string().contains("copy"), "built-in themes are copied, not edited");
        app.theme_copy("My Ocean").unwrap();
        assert_eq!(app.themes[app.selected].id, "my-ocean");
        app.theme_edit("primary=#FF8800").unwrap();
        assert_eq!(app.themes[app.selected].primary, theme::Color::rgb(255, 136, 0));
        app.theme_edit(" muted = rgba(255,255,255,0.5) ").unwrap();
        assert_eq!(app.themes[app.selected].text_muted.a, 128);
        for bad in ["primary", "nonsense=#fff", "primary=red"] { assert!(app.theme_edit(bad).is_err(), "{bad}"); }
        assert!(app.theme_edit("nonsense=#fff").unwrap_err().to_string().contains("Roles:"), "the error lists the valid roles");
        app.theme_apply_selected().unwrap();
        assert!(rendered(&app).contains("My Ocean"));
        app.theme_copy("").unwrap();
        assert_eq!(app.themes[app.selected].name, "My Ocean copy");
        let copy_id = app.themes[app.selected].id.clone();
        app.theme_delete("my-ocean").unwrap();
        assert_eq!(app.state.active_theme_id(), theme::DEFAULT_THEME_ID, "deleting the theme in use falls back to the default");
        assert!(app.themes.iter().all(|t| t.id != "my-ocean") && app.themes.iter().any(|t| t.id == copy_id));
        assert!(app.theme_delete("classic").is_err());
    }

    #[test]
    fn importing_theme_files_into_the_tui() {
        let dir = Scratch::new("theme-import");
        let mut shared = theme::builtin_themes().remove(1);
        shared.name = "Friend's Amber".into();
        let file = dir.write("friend.json", &serde_json::to_string_pretty(&shared).unwrap());
        let mut app = app_in(&dir, false);
        app.open_feature(Feature::Themes);
        app.theme_import(&file).unwrap();
        assert_eq!(app.themes[app.selected].name, "Friend's Amber");
        assert!(app.theme_import(&dir.path().join("missing.json")).is_err());
        assert!(app.theme_import(&dir.write("notes.txt", "x")).is_err());
        assert!(!theme::is_builtin(&app.themes[app.selected].id));
    }

    // ---- profiles

    fn add_mods(app: &mut App, dir: &Scratch, names: &[(&str, bool)]) {
        for (index, (name, enabled)) in names.iter().enumerate() {
            app.state.mods.push(ModEntry { name: (*name).into(), source: dir.write(&format!("lib/{name}"), "x"), enabled: *enabled, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
    }
    fn mod_names(app: &App) -> Vec<String> { app.state.mods.iter().map(|m| m.name.clone()).collect() }

    #[test]
    fn config_files_are_attached_through_the_picker_and_g_offers_the_launch_setups() {
        let dir = Scratch::new("tui-attach");
        let mut app = app_in(&dir, false);
        app.state.library_dir = Some(dir.path().join("fo76mods"));
        app.page = Feature::Mods;
        add_mods(&mut app, &dir, &[("Rocks.ba2", true)]);
        app.open_picker().unwrap();
        assert!(app.picker.is_none() && app.notice.contains("fo76mods/MOD_CONFIGS"), "with no files it says where to put them: {}", app.notice);
        fs::create_dir_all(dir.path().join("fo76mods/MOD_CONFIGS/MCM/Config")).unwrap();
        fs::write(dir.path().join("fo76mods/MOD_CONFIGS/MCM/Config/rocks.ini"), "[A]\n").unwrap();
        app.open_picker().unwrap();
        let screen = rendered(&app);
        assert!(screen.contains("FILES FOR Rocks.ba2") && screen.contains("[ ] MCM/") && screen.contains("[ ] MCM/Config/rocks.ini  (e edit)"), "the picker replaces the list");
        attached::toggle(&mut app.picker.as_mut().unwrap().choices, 0);
        app.save_picker().unwrap();
        assert_eq!(attached::of(&app.state, "Rocks.ba2")[0].path, PathBuf::from("MCM/Config/rocks.ini"));
        assert!(app.state.deployment_pending);
        profiles::save_profile(&mut app.state, "No mods", false).unwrap();
        app.launch_pick = Some(1);
        let screen = rendered(&app);
        assert!(screen.contains("LAUNCH WITH") && screen.contains("Current setup") && screen.contains("No mods"), "the launch setups pop up");
        assert_eq!(app.launch_choices(), [None, Some("No mods".to_string())]);
    }

    #[test]
    fn mod_details_show_below_the_list_while_their_mod_is_selected() {
        let dir = Scratch::new("tui-details");
        let mut app = app_in(&dir, false);
        app.page = Feature::Mods;
        fs::create_dir_all(dir.path().join("lib/Rocks/Meshes")).unwrap();
        fs::write(dir.path().join("lib/Rocks/Meshes/rock.nif"), "mesh").unwrap();
        app.state.mods.push(ModEntry { name: "Rocks".into(), source: dir.path().join("lib/Rocks"), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        add_mods(&mut app, &dir, &[("Other", false)]);
        app.mod_details = Some(details::of(&app.state, 0).unwrap());
        let screen = rendered(&app);
        assert!(screen.contains("SELECTED MOD") && screen.contains("Folders: Meshes (1)") && screen.contains("Loose files"), "the details join the selected mod's panel");
        assert!(screen.contains("Size") && screen.contains("INI list") && screen.contains("Notes"), "the table has the GUI's columns");
        app.selected = 1;
        let screen = rendered(&app);
        assert!(screen.contains("SELECTED MOD") && !screen.contains("Folders: Meshes (1)") && screen.contains("Enter shows its folders"), "another mod shows its own panel");
    }

    #[test]
    fn every_profile_action_has_its_own_key_and_the_old_keys_still_work() {
        let mut keys = std::collections::HashSet::new();
        for kind in ActionKind::ALL {
            let key = profile_key_for(kind);
            assert!(keys.insert(key), "{kind:?} shares the key {key}");
            assert_eq!(profile_kind_for_key(key), Some(kind));
        }
        assert_eq!((profile_key_for(ActionKind::SaveNew), profile_key_for(ActionKind::Load)), ('s', 'l'), "the original keys are unchanged");
        assert_eq!(profile_kind_for_key('q'), None);
    }

    #[test]
    fn profiles_save_load_and_restore_the_mod_order_the_tui_used_to_lose() {
        let dir = Scratch::new("profile-order");
        let mut app = app_in(&dir, false);
        add_mods(&mut app, &dir, &[("a", true), ("b", false), ("c", true)]);
        app.open_feature(Feature::Profiles);
        app.profile_save_new("Base").unwrap();
        assert_eq!(app.state.profiles[0].name, "Base");
        assert!(app.notice.contains("Saved profile 'Base'") && app.notice.contains("2 enabled"), "{}", app.notice);
        app.state.mods.reverse();
        for (index, entry) in app.state.mods.iter_mut().enumerate() { entry.load_order = index + 1; entry.enabled = !entry.enabled; }
        app.selected = 0;
        app.profile_load(false).unwrap();
        assert_eq!(mod_names(&app), vec!["a", "b", "c"], "the saved order is restored even though the load_order numbers said otherwise");
        assert_eq!(app.state.mods.iter().filter(|m| m.enabled).map(|m| m.name.as_str()).collect::<Vec<_>>(), vec!["a", "c"]);
        let saved: State = serde_json::from_slice(&fs::read(dir.path().join("state/state.json")).unwrap()).unwrap();
        assert_eq!(saved.profiles.len(), 1, "the change is written to the state file");
    }

    #[test]
    fn a_profile_carries_tweak_and_pipboy_settings_and_loading_it_writes_them_back() {
        let dir = Scratch::new("profile-settings");
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nbVolumetricLightingEnable=0\r\nkeep=me\r\n");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Pipboy);
        app.pipboy_set_hex("#FFB642").unwrap();
        app.pipboy_save().unwrap();
        app.profile_save_new("Amber look").unwrap();
        assert!(app.notice.contains("1 tweak(s), 1 Pip-Boy color(s)") || app.notice.contains("tweak(s)"), "{}", app.notice);
        let settings = app.state.profiles[0].settings.clone().unwrap();
        assert_eq!(settings.tweaks.get("godrays"), Some(&tweaks::Value::Bool(false)));
        assert_eq!(settings.pipboy.get("pipboy").map(String::as_str), Some("#FFB642"));

        // change the game settings behind the profile's back, with the editors open
        app.open_feature(Feature::Tweaks);
        select_tweak(&mut app, "godrays");
        app.tweak_adjust(1, false).unwrap();
        app.tweak_save().unwrap();
        app.open_feature(Feature::Pipboy);
        app.pipboy_set_hex("#46C7FF").unwrap();
        app.pipboy_save().unwrap();
        assert!(ini(&dir, "Fallout76Prefs.ini").contains("bVolumetricLightingEnable=1"));

        app.selected = 0;
        app.profile_load(false).unwrap();
        let prefs = ini(&dir, "Fallout76Prefs.ini");
        assert!(prefs.contains("bVolumetricLightingEnable=0") && prefs.contains("keep=me"), "{prefs}");
        assert!(prefs.contains("fPipboyEffectColorR=1.000") && ini(&dir, "Fallout76Custom.ini").contains("fPipboyEffectColorR=1.000"), "the Pip-Boy color is back in both files");
        assert!(app.tweaks.is_none() && app.pipboy.is_none(), "editors that held the old values are dropped");
        app.open_feature(Feature::Tweaks);
        assert_eq!(app.tweaks.as_ref().unwrap().value("godrays"), tweaks::Value::Bool(false));
        app.open_feature(Feature::Pipboy);
        assert_eq!(app.pipboy.as_ref().unwrap().color(Target::Pipboy), Rgb::new(255, 182, 66));
    }

    #[test]
    fn loading_mods_only_leaves_the_game_settings_alone() {
        let dir = Scratch::new("profile-mods-only");
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nbVolumetricLightingEnable=0\r\n");
        let mut app = app_in(&dir, true);
        add_mods(&mut app, &dir, &[("a", true)]);
        app.profile_save_new("P").unwrap();
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nbVolumetricLightingEnable=1\r\n");
        app.selected = 0;
        app.profile_load(true).unwrap();
        assert!(ini(&dir, "Fallout76Prefs.ini").contains("bVolumetricLightingEnable=1"));
        assert!(!app.notice.contains("tweak(s)"), "{}", app.notice);
    }

    #[test]
    fn update_rename_and_delete_with_confirmation() {
        let dir = Scratch::new("profile-manage");
        let mut app = app_in(&dir, false);
        add_mods(&mut app, &dir, &[("a", true), ("b", true)]);
        app.profile_key(ActionKind::Update);
        assert!(app.notice.contains("no profiles yet") && app.state.profiles.is_empty(), "{}", app.notice);
        app.profile_save_new("").unwrap();
        app.profile_save_new("Second").unwrap();
        assert_eq!((app.state.profiles[0].name.as_str(), app.selected), ("Profile 1", 1), "the new profile is selected");
        app.state.mods[1].enabled = false;
        app.profile_update().unwrap();
        assert_eq!(app.state.profiles[1].enabled, vec!["a"]);
        assert!(app.notice.starts_with("Updated profile 'Second'"));
        app.profile_rename("Renamed").unwrap();
        assert_eq!(app.state.profiles[1].name, "Renamed");
        assert!(app.profile_rename("profile 1").is_err(), "names must stay unique");
        app.profile_key(ActionKind::Delete);
        assert_eq!(app.pending_delete_profile.as_deref(), Some("Renamed"));
        assert_eq!(app.state.profiles.len(), 2, "nothing is deleted until confirmed");
        app.profile_delete("Renamed").unwrap();
        assert_eq!(app.state.profiles.len(), 1);
        assert_eq!(app.selected, 0);
        assert!(app.profile_delete("Renamed").is_err());
        app.profile_key(ActionKind::SaveNew);
        assert!(app.input.is_some() && matches!(app.input_mode, InputMode::SaveProfile));
    }

    #[test]
    fn the_profiles_page_lists_what_each_profile_holds_and_the_keys() {
        let dir = Scratch::new("profile-render");
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nbVolumetricLightingEnable=0\r\n");
        let mut app = app_in(&dir, true);
        add_mods(&mut app, &dir, &[("a", true), ("b", true)]);
        app.profile_save_new("Daily").unwrap();
        app.open_feature(Feature::Profiles);
        let screen = rendered(&app);
        for expected in ["Daily (2 enabled", "tweak(s)", "s save as new profile", "u update from current", "r rename", "D delete", "l load", "m load mods only"] { assert!(screen.contains(expected), "Profiles page is missing {expected:?}"); }
    }

    // ---- deploying through the shared module

    /// A mod that is a folder of loose files (add_mods makes single-file mods).
    fn add_folder_mod(app: &mut App, dir: &Scratch, name: &str, files: &[(&str, &str)]) {
        for (relative, contents) in files { dir.write(&format!("lib/{name}/{relative}"), contents); }
        let order = app.state.mods.len() + 1;
        app.state.mods.push(ModEntry { name: name.into(), source: dir.path().join("lib").join(name), enabled: true, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
    }

    #[test]
    fn the_ba2_page_edits_only_text_entries_and_keeps_the_edited_entry_selected() {
        let dir = Scratch::new("tui-ba2edit");
        let mut app = app_in(&dir, false);
        dir.write("src/Interface/Settings.ini", "[A]\nx=1\n");
        dir.write("src/Scripts/a.pex", "script");
        let archive = library::legacy_mods_dir(&app.state_file).join("Pack.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&dir.path().join("src"), Some(&archive), None).unwrap();
        app.state.mods.push(ModEntry { name: "Pack.ba2".into(), source: archive.clone(), enabled: false, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.open_selected_ba2().unwrap();
        let ini = app.ba2_entries.iter().position(|entry| entry.ends_with("settings.ini")).unwrap();
        app.ba2_selected = 1 - ini;
        assert!(app.selected_ba2_text_entry().unwrap_err().to_string().contains("not a text file"));
        app.ba2_selected = ini;
        let (index, name) = app.selected_ba2_text_entry().unwrap();
        app.save_ba2_text(index, &name, "[A]\nx=2\n").unwrap();
        assert!(app.notice.starts_with("Saved"), "{}", app.notice);
        assert!(app.ba2_entries[app.ba2_selected].ends_with("settings.ini"));
        assert_eq!(ba2edit::read_text(&archive, &name).unwrap(), "[A]\nx=2\n");
        assert!(!app.state.deployment_pending, "a disabled mod needs no deploy");
    }

    #[test]
    fn the_ba2_page_previews_a_texture_beside_the_list_and_refuses_scripts() {
        let dir = Scratch::new("tui-preview");
        let mut app = app_in(&dir, false);
        // an 8x4 BC1 texture whose blocks are pure red
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (at, value) in [(4, 124u32), (12, 4), (16, 8), (28, 1), (76, 32), (80, 4)] { dds[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        dds[84..88].copy_from_slice(b"DXT1");
        dds.extend_from_slice(&[0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0].repeat(2));
        let source = dir.path().join("src/Textures/red_d.dds");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, dds).unwrap();
        dir.write("src/Scripts/a.pex", "script");
        let general = dir.path().join("lib/Pack - Main.ba2");
        let textures = dir.path().join("lib/Pack - Textures.ba2");
        fs::create_dir_all(general.parent().unwrap()).unwrap();
        ba2::pack(&dir.path().join("src"), Some(&general), Some(&textures)).unwrap();
        for (order, source) in [general, textures].into_iter().enumerate() { app.state.mods.push(ModEntry { name: source.file_name().unwrap().to_string_lossy().into(), source, enabled: true, load_order: order + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }); }
        app.selected = 0;
        app.open_selected_ba2().unwrap();
        assert!(app.preview_selected_ba2_entry().unwrap_err().to_string().contains("has no preview"));
        app.selected = 1;
        app.open_selected_ba2().unwrap();
        app.preview_selected_ba2_entry().unwrap();
        assert!(app.notice.contains("BC1 8x4"), "{}", app.notice);
        app.truecolor = true;
        let mut terminal = Terminal::new(TestBackend::new(150, 40)).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        let red = terminal.backend().buffer().content().iter().filter(|cell| cell.symbol() == "▀" && cell.fg == Color::Rgb(255, 0, 0)).count();
        assert!(red > 100, "the texture is drawn in red half blocks ({red} cells)");
        app.open_selected_ba2().unwrap();
        assert!(app.ba2_preview.is_none(), "opening an archive again clears the old preview");
    }

    #[test]
    fn a_chosen_language_translates_page_names_and_tweaks_and_leaves_the_rest_in_english() {
        let dir = Scratch::new("tui-language");
        let mut app = app_in(&dir, true);
        i18n::set(i18n::Language::German);
        app.open_feature(Feature::Tweaks);
        let screen = rendered(&app);
        assert!(screen.contains("Lichtstrahlen"), "the Godrays tweak in German");
        assert!(screen.contains("Übersicht"), "the Dashboard tab is translated");
        assert!(screen.contains("Spielkonfiguration (System)"), "the new section is translated");
        assert!(!screen.contains("Groups"), "mod pages are hidden outside the Mods section");
        app.open_feature(Feature::Mods);
        assert!(rendered(&app).contains("Groups"), "pages the original has no word for stay English");
        i18n::set(i18n::Language::English);
    }

    #[test]
    fn the_ba2_page_draws_a_mesh_and_turns_it() {
        let dir = Scratch::new("tui-mesh");
        let mut app = app_in(&dir, false);
        let square = mesh::sample_nif(&[[-10.0, 0.0, -10.0], [10.0, 0.0, -10.0], [-10.0, 0.0, 10.0], [10.0, 0.0, 10.0]], &[[0, 1, 2], [1, 3, 2]], 0.0);
        let source = dir.path().join("src/Meshes/square.nif");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, square).unwrap();
        let archive = dir.path().join("lib/Pack - Main.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&dir.path().join("src"), Some(&archive), None).unwrap();
        app.state.mods.push(ModEntry { name: "Pack - Main.ba2".into(), source: archive, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.open_selected_ba2().unwrap();
        app.preview_selected_ba2_entry().unwrap();
        assert!(app.notice.contains("1 shape(s), 4 vertices, 2 triangles"), "{}", app.notice);
        app.truecolor = true;
        let lit = |app: &App| { let mut terminal = Terminal::new(TestBackend::new(150, 40)).unwrap(); terminal.draw(|f| draw(f, app)).unwrap(); terminal.backend().buffer().content().iter().filter(|cell| cell.symbol() == "▀" && matches!(cell.fg, Color::Rgb(r, _, _) if r > 60)).count() };
        app.ba2_mesh.as_mut().unwrap().1 = mesh::Camera { yaw: 0.0, pitch: 0.0, zoom: 1.0 };
        let facing = lit(&app);
        assert!(facing > 200, "the square faces the viewer ({facing} lit cells)");
        app.ba2_mesh.as_mut().unwrap().1 = mesh::Camera { yaw: 90.0, pitch: 0.0, zoom: 1.0 };
        assert!(lit(&app) < facing / 4, "turned edge-on it nearly disappears");
    }

    #[test]
    fn the_ba2_page_plays_an_hkx_and_space_pauses_it() {
        let dir = Scratch::new("tui-anim");
        let mut app = app_in(&dir, false);
        let source = dir.path().join("src/Meshes/Actors/Thing/CharacterAssets/skeleton.hkx");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, anim::sample_skeleton_tagfile()).unwrap();
        let archive = dir.path().join("lib/Pack - Main.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&dir.path().join("src"), Some(&archive), None).unwrap();
        app.state.mods.push(ModEntry { name: "Pack - Main.ba2".into(), source: archive, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.open_selected_ba2().unwrap();
        app.preview_selected_ba2_entry().unwrap();
        assert!(app.notice.contains("skeleton, 2 bones, rest pose"), "{}", app.notice);
        app.truecolor = true;
        let screen = rendered(&app);
        assert!(screen.contains("frame 1/1"), "the caption shows the frame");
        let mut terminal = Terminal::new(TestBackend::new(150, 40)).unwrap();
        terminal.draw(|f| draw(f, &app)).unwrap();
        assert!(terminal.backend().buffer().content().iter().any(|cell| cell.symbol() == "▀" && (cell.fg == Color::Rgb(120, 200, 255) || cell.bg == Color::Rgb(120, 200, 255))), "a bone is drawn");
        app.toggle_animation_pause();
        assert!(app.ba2_anim.as_ref().unwrap().3.is_some(), "Space pauses");
        app.toggle_animation_pause();
        assert!(app.ba2_anim.as_ref().unwrap().3.is_none(), "and plays on");
        app.open_selected_ba2().unwrap();
        assert!(app.ba2_anim.is_none());
    }

    #[test]
    fn finding_a_mod_jumps_the_selection_to_it_and_keeps_the_whole_list() {
        let dir = Scratch::new("tui-find-mod");
        let mut app = app_in(&dir, false);
        app.page = Feature::Mods;
        for (index, name) in ["Better Inventory", "Perk Loadout", "Better Map", "Clean HUD"].iter().enumerate() { app.state.mods.push(ModEntry { name: (*name).into(), source: dir.path().join("lib").join(name), enabled: true, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }); }
        app.selected = 1;
        app.mod_search_origin = 1;
        app.find_mod("better");
        assert_eq!(app.selected, 2, "the first match from where the search started");
        app.find_mod("better inv");
        assert_eq!(app.selected, 0, "wraps round to the top");
        app.find_next_mod("better", true);
        assert_eq!(app.selected, 2);
        app.find_next_mod("better", false);
        assert_eq!(app.selected, 0);
        let screen = rendered(&app);
        assert!(screen.contains("Clean HUD") && screen.contains("Perk Loadout"), "nothing is hidden: {screen}");
        app.find_mod("zzz");
        assert_eq!(app.selected, 1, "no match goes back to the start");
        assert!(app.notice.contains("No mod"));
    }

    /// F3 and Shift+F3 walk the matches of the search Enter kept, after the search box has closed.
    #[test]
    fn f3_repeats_the_kept_mod_search_after_enter() {
        let dir = Scratch::new("tui-find-mod-again");
        let mut app = app_in(&dir, false);
        app.page = Feature::Mods;
        for (index, name) in ["Better Inventory", "Perk Loadout", "Better Map", "Clean HUD"].iter().enumerate() { app.state.mods.push(ModEntry { name: (*name).into(), source: dir.path().join("lib").join(name), enabled: true, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }); }
        app.repeat_mod_search(true);
        assert!(app.notice.contains("Press /"), "nothing to repeat before a search: {}", app.notice);
        app.mod_search_query = "better".into();
        app.selected = 0;
        app.repeat_mod_search(true);
        assert_eq!(app.selected, 2);
        assert!(app.notice.contains("Better Map") && app.notice.contains("2 of 2"), "{}", app.notice);
        app.repeat_mod_search(true);
        assert_eq!(app.selected, 0, "wraps round to the top");
        app.repeat_mod_search(false);
        assert_eq!(app.selected, 2, "Shift+F3 goes back, wrapping to the bottom");
        app.mod_search_query = "zzz".into();
        app.repeat_mod_search(true);
        assert_eq!(app.selected, 2, "no match keeps the selection");
        assert!(app.notice.contains("No mod"));
    }

    #[test]
    fn searching_narrows_the_archive_and_bundle_lists_and_actions_use_the_shown_rows() {
        let dir = Scratch::new("tui-search");
        let mut app = app_in(&dir, false);
        app.page = Feature::Archives;
        app.ba2_entries = vec!["meshes/rock.nif".into(), "textures/rock.dds".into(), "meshes/tree.nif".into(), "sound/wind.fuz".into()];
        app.apply_search(InputMode::Ba2Search, "MESHES");
        assert_eq!(app.selected_ba2_entry().unwrap(), "meshes/rock.nif");
        app.ba2_selected = app.ba2_filter.step(app.ba2_selected, 4, 1);
        assert_eq!(app.selected_ba2_entry().unwrap(), "meshes/tree.nif", "j skips the hidden texture");
        let screen = rendered(&app);
        assert!(screen.contains("tree.nif") && !screen.contains("rock.dds") && screen.contains("/MESHES: 2 of 4"), "{screen}");
        app.apply_search(InputMode::Ba2Search, "nothing");
        assert!(app.selected_ba2_entry().unwrap_err().to_string().contains("no entry matches"));
        app.apply_search(InputMode::Ba2Search, "");
        assert!(rendered(&app).contains("rock.dds"), "Esc shows everything again");

        app.page = Feature::Bundles;
        for (name, member) in [("Rocks", "Big Rocks"), ("Trees", "Pine")] { app.state.bundles.push(bundles::Bundle { name: name.into(), members: vec![member.into()], archives: Vec::new(), stale: true }); }
        app.apply_search(InputMode::BundleSearch, "pine");
        assert_eq!(app.selected_bundle().unwrap().name, "Trees", "a bundle is found by a member's name");
        assert!(!rendered(&app).contains("Rocks"));
        app.apply_search(InputMode::BundleSearch, "zzz");
        assert!(app.selected_bundle().is_none(), "nothing hidden can be built or dissolved");
    }

    #[test]
    fn a_huge_archive_listing_draws_only_the_rows_around_the_selection() {
        let dir = Scratch::new("tui-huge-list");
        let mut app = app_in(&dir, false);
        app.page = Feature::Archives;
        app.ba2_entries = (0..300_000).map(|n| format!("sound/voice/line{n:06}.fuz")).collect();
        app.ba2_selected = 250_000;
        let started = std::time::Instant::now();
        let screen = rendered(&app);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "drawing took {:?}", started.elapsed());
        assert!(screen.contains("line250000.fuz") && !screen.contains("line000000.fuz"), "the selection's neighbourhood is shown");
        app.ba2_selected = 299_999;
        assert!(rendered(&app).contains("line299999.fuz"), "the last entry can be reached");
    }

    fn app_with_game(dir: &Scratch) -> App {
        fs::create_dir_all(dir.path().join("game/Data")).unwrap();
        let mut app = app_in(dir, true);
        app.state.game_dir = Some(dir.path().join("game"));
        app
    }

    #[test]
    fn the_sharing_export_writes_the_real_archive_names_into_the_chosen_folder() {
        let dir = Scratch::new("tui-share");
        let mut app = app_with_game(&dir);
        let source = dir.write("lib/Better Inventory.ba2", "x");
        app.state.mods.push(ModEntry { name: "Better Inventory.ba2".into(), source, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.export_for_sharing(&dir.path().join("out")).unwrap();
        assert!(app.notice.starts_with("Wrote Fallout76Custom.ini"), "{}", app.notice);
        assert!(fs::read_to_string(dir.path().join("out/Fallout76Custom.ini")).unwrap().contains("sResourceIndexFileList=Better Inventory.ba2"));
        assert!(fs::read_to_string(dir.path().join("out/How to install.txt")).unwrap().contains("Better Inventory.ba2 -> Data/Better Inventory.ba2"));
    }

    #[test]
    fn deploy_and_undeploy_report_through_the_notice_and_the_state_file() {
        let dir = Scratch::new("tui-deploy");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("Meshes/rock.nif", "mesh")]);
        app.deploy().unwrap();
        assert!(app.notice.starts_with("Deployed 1 files into "), "{}", app.notice);
        assert!(dir.path().join("game/Data/Meshes/rock.nif").exists());
        let saved: State = serde_json::from_slice(&fs::read(dir.path().join("state/state.json")).unwrap()).unwrap();
        assert_eq!(saved.deployed_files.len(), 1);
        app.undeploy().unwrap();
        assert!(app.notice.starts_with("Undeployed manager-owned files"), "{}", app.notice);
        assert!(!dir.path().join("game/Data/Meshes/rock.nif").exists());
    }

    #[test]
    fn f_adds_a_file_into_a_folder_of_the_selected_mod() {
        let dir = Scratch::new("tui-add-files");
        let mut app = app_with_game(&dir);
        dir.write("in/Rocks/a.txt", "a");
        app.import_folder(&dir.path().join("in/Rocks")).unwrap();
        dir.write("loose/pebble.nif", "p");
        app.add_files_from_input(&format!("{}|Meshes/Small/", dir.path().join("loose/pebble.nif").display())).unwrap();
        assert!(app.notice.starts_with("Added 1 and replaced 0 file(s) in Rocks"), "{}", app.notice);
        assert!(dir.path().join("state/f76manager-mods/Rocks/Meshes/Small/pebble.nif").is_file());
        assert!(app.add_files_from_input("  ").is_err());
    }

    #[test]
    fn the_tweaks_page_notices_an_ini_edited_outside_the_manager() {
        let dir = Scratch::new("tui-ini-watch");
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nkeep=me\r\n");
        let mut app = app_in(&dir, true);
        app.open_feature(Feature::Tweaks);
        app.ini_checked -= b_for_brahmin_tui::ini_docs::WATCH_INTERVAL;
        app.watch_ini();
        assert!(!app.notice.contains("outside"), "nothing changed yet: {}", app.notice);
        dir.write(&format!("{INI_DIR}/Fallout76Prefs.ini"), "[Display]\r\nkeep=me\r\nbGodRays=0\r\n");
        app.watch_ini();
        assert!(!app.notice.contains("outside"), "checked at most once per interval");
        app.ini_checked -= b_for_brahmin_tui::ini_docs::WATCH_INTERVAL;
        app.watch_ini();
        assert!(app.notice.starts_with("The INI files changed outside the manager; tweaks were read again"), "{}", app.notice);
    }

    #[test]
    fn the_mod_list_exports_and_imports_through_the_notice() {
        let dir = Scratch::new("tui-modlist");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("a.txt", "a")]);
        add_folder_mod(&mut app, &dir, "Trees", &[("b.txt", "b")]);
        let path = dir.path().join("list.json");
        app.export_list(&path).unwrap();
        assert!(app.notice.starts_with("Exported 2 mod(s)"), "{}", app.notice);
        app.state.mods.reverse();
        app.state.mods[0].enabled = false;
        app.import_list(&path).unwrap();
        assert_eq!(app.state.mods.iter().map(|entry| (entry.name.as_str(), entry.enabled)).collect::<Vec<_>>(), [("Rocks", true), ("Trees", true)]);
        assert!(app.notice.starts_with("Applied the mod list to 2 mod(s)"), "{}", app.notice);
    }

    #[test]
    fn switching_branches_needs_a_steam_install_and_says_why() {
        let dir = Scratch::new("tui-branch");
        let mut app = app_with_game(&dir);
        app.open_feature(Feature::Dashboard);
        assert!(app.switch_branch().unwrap_err().to_string().contains("needs a Steam install"));
        assert!(rendered(&app).contains("not a Steam install"));
    }

    #[test]
    fn the_activity_page_lists_what_was_done_newest_first_including_failures() {
        let dir = Scratch::new("tui-activity");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("Meshes/rock.nif", "mesh")]);
        app.deploy().unwrap();
        app.launch_game(|_, _| Ok(()));
        app.open_feature(Feature::Activity);
        assert_eq!(app.activity.iter().map(|entry| (entry.action.as_str(), entry.ok)).collect::<Vec<_>>(), [("Launch", false), ("Deploy", true)]);
        let screen = rendered(&app);
        assert!(screen.contains("Launch FAILED") && screen.contains("Deploy  Deployed 1 files"), "{screen}");
        assert_eq!(feature_for_key('A'), Some(Feature::Activity));
    }

    #[test]
    fn the_settings_page_changes_paths_and_asks_before_upkeep() {
        let dir = Scratch::new("tui-settings");
        let mut app = app_with_game(&dir);
        app.open_feature(Feature::Settings);
        assert!(rendered(&app).contains(Setting::GameDir.label()));
        app.selected = Setting::ALL.iter().position(|setting| *setting == Setting::GameDir).unwrap();
        app.setting_choose();
        assert!(matches!(app.input_mode, InputMode::SettingPath) && app.input.as_deref() == Some(dir.path().join("game").display().to_string().as_str()));
        fs::create_dir_all(dir.path().join("other/Data")).unwrap();
        app.input = None;
        app.setting_path(&dir.path().join("other").display().to_string()).unwrap();
        assert_eq!(app.state.game_dir, Some(dir.path().join("other")));
        dir.write("state/f76-manager-trash/Old-1/a.txt", "x");
        app.selected = Setting::ALL.iter().position(|setting| *setting == Setting::EmptyTrash).unwrap();
        app.setting_choose();
        assert_eq!(app.pending_setting, Some(Setting::EmptyTrash));
        assert!(dir.path().join("state/f76-manager-trash/Old-1").exists(), "nothing is deleted before y");
        app.setting_run(Setting::EmptyTrash).unwrap();
        assert!(!dir.path().join("state/f76-manager-trash/Old-1").exists());
        assert_eq!(feature_for_key('o'), Some(Feature::Settings));
    }

    #[test]
    fn mods_go_into_a_bundle_with_n_and_the_bundles_page_builds_it() {
        let dir = Scratch::new("tui-bundles");
        let mut app = app_with_game(&dir);
        dir.write("in/Rocks/Meshes/rock.nif", "mesh");
        app.import_folder(&dir.path().join("in/Rocks")).unwrap();
        app.selected = 0;
        app.bundle_assign("Scenery").unwrap();
        assert!(app.notice.starts_with("Created the bundle Scenery and added Rocks"), "{}", app.notice);
        app.open_feature(Feature::Bundles);
        assert!(rendered(&app).contains("Scenery • 1 member(s) • not built yet"));
        app.bundle_build().unwrap();
        assert!(app.notice.starts_with("Built the bundle Scenery"), "{}", app.notice);
        assert!(app.state.mods.iter().any(|entry| entry.name == "Scenery - Bundle.ba2" && entry.enabled));
        app.selected = 0;
        app.bundle_dissolve("Scenery").unwrap();
        assert!(app.state.bundles.is_empty() && app.state.mods[0].enabled);
        assert_eq!(feature_for_key('B'), Some(Feature::Bundles));
    }

    #[test]
    fn w_allows_a_mod_to_replace_game_files_and_the_list_says_so() {
        let dir = Scratch::new("tui-vanilla");
        let mut app = app_with_game(&dir);
        dir.write("game/Data/Meshes/vanilla.nif", "vanilla");
        add_folder_mod(&mut app, &dir, "Better", &[("Meshes/vanilla.nif", "better")]);
        assert!(app.deploy().is_err());
        app.selected = 0;
        app.toggle_replace_game_files().unwrap();
        assert!(app.notice.starts_with("Better may now replace game files"), "{}", app.notice);
        app.open_feature(Feature::Mods);
        assert!(rendered(&app).contains("may replace game files (w)"));
        app.deploy().unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("game/Data/Meshes/vanilla.nif")).unwrap(), "better");
        app.toggle_replace_game_files().unwrap();
        assert!(!app.state.may_replace_game_files("Better"));
    }

    #[test]
    fn launching_a_game_outside_steam_explains_why_and_starts_nothing() {
        let dir = Scratch::new("tui-launch");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("Meshes/rock.nif", "mesh")]);
        let mut started = false;
        app.launch_game(|_, _| { started = true; Ok(()) });
        assert!(!started);
        assert!(app.notice.starts_with("Launch failed:") && app.notice.contains("not inside a Steam library"), "{}", app.notice);
    }

    #[test]
    fn deploying_without_a_game_folder_says_what_is_missing() {
        let dir = Scratch::new("tui-deploy-nogame");
        let mut app = app_in(&dir, true);
        assert!(app.deploy().unwrap_err().to_string().contains("game directory is not set"));
        assert!(app.data_dir().is_err());
    }

    #[test]
    fn an_open_ini_is_read_again_before_an_edit_so_a_deploy_in_between_is_not_undone() {
        let dir = Scratch::new("tui-ini-stale");
        dir.write(&format!("{INI_DIR}/Fallout76Custom.ini"), "[Archive]\r\nsResourceIndexFileList=f76i1.ba2\r\n");
        let mut app = app_with_game(&dir);
        app.open_ini("Fallout76Custom.ini").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        dir.write(&format!("{INI_DIR}/Fallout76Custom.ini"), "[Archive]\r\nsResourceIndexFileList=f76i1.ba2,f76i2.ba2\r\n");
        app.edit_ini("Display|fGamma|1.2").unwrap();
        let text = ini(&dir, "Fallout76Custom.ini");
        assert!(text.contains("f76i2.ba2") && text.contains("fGamma=1.2"), "{text}");
        assert!(app.ini_content.contains("f76i2.ba2"), "the editor shows the file as it is now");
    }

    #[test]
    fn the_backups_page_lists_deploy_and_ini_backups_and_restoring_refreshes_an_open_ini_editor() {
        let dir = Scratch::new("tui-backups");
        dir.write(&format!("{INI_DIR}/Fallout76Custom.ini"), "[Archive]\r\nk=original\r\n");
        let mut app = app_with_game(&dir);
        app.open_ini("Fallout76Custom.ini").unwrap();
        app.save_ini_contents("[Archive]\nk=edited\n", "edit").unwrap();
        assert!(app.ini_content.contains("edited"));
        app.open_feature(Feature::Backups);
        assert_eq!(app.page, Feature::Backups);
        let entry = app.backups.iter().find(|b| matches!(b.kind, BackupKind::Ini)).cloned().expect("the edit made an INI backup");
        assert!(entry.target.is_some(), "a prefix is set, so the INI backup knows where it restores to");
        app.restore_backup(&entry).unwrap();
        assert!(app.ini_content.contains("original"), "the open editor shows the restored text: {}", app.ini_content);
        assert!(app.notice.contains("Previous contents saved as"), "{}", app.notice);
    }

    #[test]
    fn the_conflicts_page_uses_the_shared_analysis() {
        let dir = Scratch::new("tui-conflicts");
        let mut app = app_in(&dir, false);
        add_folder_mod(&mut app, &dir, "First", &[("Meshes/Rock.nif", "a")]);
        add_folder_mod(&mut app, &dir, "Second", &[("meshes/rock.nif", "b")]);
        app.refresh_conflicts().unwrap();
        assert!(app.conflicts.all.iter().any(|c| c.mods == vec!["First".to_string(), "Second".to_string()] && c.resolution.contains("Winner: Second")), "{:?}", app.conflicts);
    }

    #[test]
    fn the_conflicts_page_splits_identical_copies_and_makes_a_winner() {
        let dir = Scratch::new("tui-make-winner");
        let mut app = app_in(&dir, false);
        add_folder_mod(&mut app, &dir, "First", &[("Meshes/rock.nif", "aaaa"), ("same.txt", "same")]);
        add_folder_mod(&mut app, &dir, "Second", &[("meshes/rock.nif", "bbbb"), ("SAME.txt", "same")]);
        add_folder_mod(&mut app, &dir, "Third", &[("MESHES/ROCK.NIF", "cccc")]);
        app.refresh_conflicts().unwrap();
        assert!(app.notice.contains("2 conflict(s) with different contents; 2 identical"), "{}", app.notice);
        let screen = rendered(&app);
        assert!(screen.contains("Conflicts") && screen.contains("[Differs]") && screen.contains("First → Second → Third"), "{screen}");
        assert!(screen.contains("Make winner: [First] Second"), "the selected row offers the mods that are not winning: {screen}");
        assert!(!screen.contains("same.txt"), "identical copies are on the other view");

        app.conflicts.move_candidate(1);
        assert_eq!(app.conflicts.candidate_name().as_deref(), Some("Second"));
        app.conflict_make_winner().unwrap();
        let names = app.state.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>();
        assert_eq!(names, ["First", "Third", "Second"], "Second moved below Third and nothing else moved");
        assert!(app.state.deployment_pending && app.notice.contains("Press d on the Mods page"), "{}", app.notice);
        let saved: State = serde_json::from_slice(&fs::read(&app.state_file).unwrap()).unwrap();
        assert_eq!(saved.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), names);
        assert_eq!(app.conflicts.current().unwrap().winner.as_deref(), Some("Second"));

        let other = app.conflicts.tab.other();
        app.conflicts.set_tab(other);
        let screen = rendered(&app);
        assert!(screen.contains("[Identical]") && screen.contains("same.txt") && screen.contains("Nothing to resolve here"), "{screen}");
        assert!(app.conflict_make_winner().is_err(), "an identical overlap has no winner to pick");
    }

    // ---- health check

    fn finding_index(app: &App, title: &str) -> usize { app.health.iter().position(|item| item.title == title).unwrap_or_else(|| panic!("no '{title}' finding in {:?}", app.health)) }

    #[test]
    fn the_dashboard_shows_the_shared_findings_with_their_counts() {
        let dir = Scratch::new("tui-health");
        let mut app = app_with_game(&dir);
        app.refresh_health();
        assert!(app.notice.starts_with("Health refreshed: "), "{}", app.notice);
        assert_eq!(app.page, Feature::Dashboard);
        let screen = rendered(&app);
        assert!(screen.contains("HEALTH CHECK"), "{screen}");
        assert!(screen.contains("[OK] Game Data") || screen.contains("Game Data"), "the shared findings are listed");
        let (errors, warnings) = health::counts(&app.health);
        assert!(screen.contains(&format!("{errors} error(s)")) && screen.contains(&format!("{warnings} warning(s)")));
    }

    #[test]
    fn enter_on_a_finding_opens_the_page_that_fixes_it_and_findings_without_a_page_show_their_detail() {
        let dir = Scratch::new("tui-health-open");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("Meshes/rock.nif", "m")]);
        app.refresh_health();
        app.health_selected = finding_index(&app, "Deployment sync");
        app.open_selected_finding();
        assert_eq!(app.page, Feature::Mods, "an out-of-sync deployment is fixed from the Mods page");
        app.open_feature(Feature::Dashboard);
        app.health_selected = finding_index(&app, "Backups");
        app.open_selected_finding();
        assert_eq!(app.page, Feature::Backups);
        app.open_feature(Feature::Dashboard);
        app.health_selected = finding_index(&app, "Game Data");
        app.open_selected_finding();
        assert_eq!(app.page, Feature::Dashboard, "no page to go to, so it stays put");
        assert!(app.notice.contains("Data"), "and shows the detail instead: {}", app.notice);
        app.health.clear();
        app.open_selected_finding();
    }

    #[test]
    fn deploying_brings_the_sync_finding_up_to_date_without_a_manual_refresh() {
        let dir = Scratch::new("tui-health-deploy");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("Meshes/rock.nif", "m")]);
        app.refresh_health();
        let before = &app.health[finding_index(&app, "Deployment sync")];
        assert!(before.level == health::Level::Warn && before.detail.contains("1 to add"), "{before:?}");
        app.deploy().unwrap();
        let after = &app.health[finding_index(&app, "Deployment sync")];
        assert_eq!(after.level, health::Level::Ok, "{after:?}");
        assert!(app.notice.starts_with("Deployed 1 files"), "the quiet refresh must not replace the deploy message: {}", app.notice);
        app.undeploy().unwrap();
        assert!(app.health.iter().all(|item| item.title != "Deployment sync" || item.level == health::Level::Warn), "after undeploying, enabled mods are out of sync again");
    }

    #[test]
    fn loading_a_profile_refreshes_the_findings_too() {
        let dir = Scratch::new("tui-health-profile");
        let mut app = app_with_game(&dir);
        add_folder_mod(&mut app, &dir, "Rocks", &[("a.txt", "a")]);
        app.profile_save_new("On").unwrap();
        app.state.mods[0].enabled = false;
        app.refresh_health();
        app.selected = 0;
        app.profile_load(true).unwrap();
        assert!(app.health.iter().any(|item| item.title == "Deployment sync" && item.level == health::Level::Warn), "{:?}", app.health);
    }

    #[test]
    fn every_health_level_has_its_own_theme_color() {
        let themes = theme::builtin_themes();
        let ui = ui_theme(theme::find_or_default(&themes, "classic"), true);
        let colors = health::Level::ALL.map(|level| health_color(ui, level));
        for (index, color) in colors.iter().enumerate() { assert!(!colors[..index].contains(color), "{:?} shares a color", health::Level::ALL[index]); }
        assert_eq!(colors[0], Color::Rgb(0x4C, 0xAF, 0x50), "OK uses the theme's success color, not a fixed green");
    }

    // ---- reordering the mod list

    fn mod_order(app: &App) -> String { app.state.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(" ") }
    fn mods_from(app: &mut App, dir: &Scratch, spec: &str) {
        for token in spec.split_whitespace() {
            let (name, enabled) = (&token[..token.len() - 1], token.ends_with('+'));
            let order = app.state.mods.len() + 1;
            app.state.mods.push(ModEntry { name: name.into(), source: dir.write(&format!("lib/{name}"), "x"), enabled, load_order: order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
    }

    #[test]
    fn every_ordering_action_has_its_own_key_and_the_old_move_keys_still_work() {
        let mut keys = std::collections::HashSet::new();
        for action in OrderAction::ALL {
            let key = order_key_for(action);
            assert!(keys.insert(key), "{action:?} shares the key {key}");
            assert_eq!(order_action_for_key(key), Some(action));
            assert!(!order_short_label(action).is_empty());
        }
        assert_eq!((order_key_for(OrderAction::Up), order_key_for(OrderAction::Down)), ('[', ']'), "the original keys are unchanged");
        assert_eq!(order_action_for_key('q'), None);
        let help = order_help();
        for action in OrderAction::ALL { assert!(help.contains(&format!("{} {}", order_key_for(action), order_short_label(action))), "{help}"); }
    }

    #[test]
    fn the_mods_page_title_lists_the_ordering_keys() {
        let dir = Scratch::new("order-title");
        let mut app = app_in(&dir, false);
        mods_from(&mut app, &dir, "a+ b+");
        app.open_feature(Feature::Mods);
        let screen = rendered(&app);
        assert!(screen.contains("{ top") && screen.contains("} bottom") && screen.contains("e enabled first"), "{screen}");
    }

    /// The selection stays in the middle, except at the ends of the list, which leave no blank space.
    #[test]
    fn a_long_list_keeps_the_selection_in_the_middle() {
        let rows = [1; 20];
        let first = |selected| centered_offset(&rows, selected, 9);
        assert_eq!([first(0), first(4), first(5), first(10)], [0, 0, 1, 6]);
        assert_eq!([first(15), first(16), first(19)], [11, 11, 11], "the last row stays at the bottom");
        assert_eq!(centered_offset(&rows[..5], 4, 9), 0, "a list that fits does not scroll");
        assert_eq!(centered_offset(&[], 0, 9), 0);
        assert_eq!(centered_offset(&rows, 10, 0), 10, "no room at all");
    }

    /// Rows of several lines (Conflicts, Activity) are centered by their lines, not their count.
    #[test]
    fn centering_counts_the_lines_of_tall_rows() {
        assert_eq!(centered_offset(&[3; 10], 5, 9), 4);
        assert_eq!(centered_offset(&[3, 3, 3, 3, 4, 3, 3], 4, 10), 3);
        assert_eq!(centered_offset(&[3; 10], 9, 10), 7);
    }

    /// The Mods table and the lists of the other pages show the rows after the selected one.
    #[test]
    fn the_rows_after_the_selection_are_on_screen() {
        let dir = Scratch::new("centered");
        let mut app = app_in(&dir, false);
        let spec = (0..120).map(|at| format!("item{at:03}+")).collect::<Vec<_>>().join(" ");
        mods_from(&mut app, &dir, &spec);
        app.state.groups = (0..120).map(|at| format!("item{at:03}")).collect();
        for page in [Feature::Mods, Feature::Groups] {
            app.open_feature(page);
            app.selected = 60;
            let screen = rendered(&app);
            for name in ["item057", "item060", "item063"] { assert!(screen.contains(name), "{page:?} {name}: {screen}"); }
            app.selected = 119;
            assert!(rendered(&app).contains("item119"), "{page:?}");
        }
    }

    #[test]
    fn moving_a_mod_to_the_top_or_bottom_follows_the_selection_queues_a_deploy_and_saves() {
        let dir = Scratch::new("order-jump");
        let mut app = app_in(&dir, false);
        mods_from(&mut app, &dir, "a+ b+ c+ d+ e+");
        app.open_feature(Feature::Mods);
        app.selected = 3;
        app.order_mod(OrderAction::ToTop).unwrap();
        assert_eq!((mod_order(&app).as_str(), app.selected), ("d a b c e", 0));
        assert!(app.state.deployment_pending && app.notice.contains("loads first") && app.notice.contains("press d once to apply"), "{}", app.notice);
        app.order_mod(OrderAction::ToBottom).unwrap();
        assert_eq!((mod_order(&app).as_str(), app.selected), ("a b c e d", 4));
        assert!(app.notice.contains("wins conflicts"));
        let saved: State = serde_json::from_slice(&fs::read(dir.path().join("state/state.json")).unwrap()).unwrap();
        assert_eq!(saved.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "e", "d"], "the new order is on disk");
        assert_eq!(saved.mods.iter().map(|m| m.load_order).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn single_step_moves_still_work_and_report_when_they_cannot() {
        let dir = Scratch::new("order-step");
        let mut app = app_in(&dir, false);
        mods_from(&mut app, &dir, "a+ b+ c+");
        app.selected = 1;
        app.order_mod(OrderAction::Up).unwrap();
        assert_eq!((mod_order(&app).as_str(), app.selected), ("b a c", 0));
        app.state.deployment_pending = false;
        app.order_mod(OrderAction::Up).unwrap();
        assert!(app.notice == "b is already first" && !app.state.deployment_pending, "{}", app.notice);
        app.selected = 2;
        app.order_mod(OrderAction::Down).unwrap();
        assert_eq!(app.notice, "c is already last");
    }

    #[test]
    fn enabled_mods_to_top_closes_the_gaps_after_unchecking_one() {
        let dir = Scratch::new("order-enabled");
        let mut app = app_in(&dir, false);
        mods_from(&mut app, &dir, "a+ b+ c+ d+");
        app.state.mods[1].enabled = false; // uncheck b
        app.selected = 2;
        app.order_mod(OrderAction::EnabledToTop).unwrap();
        assert_eq!(mod_order(&app), "a c d b");
        assert_eq!(app.selected, 1, "the selection stays on c");
        assert!(app.state.deployment_pending && app.notice.contains("2 enabled") || app.notice.contains("3 enabled"), "{}", app.notice);
        assert_eq!(app.state.mods.iter().map(|m| m.load_order).collect::<Vec<_>>(), [1, 2, 3, 4], "a continuous list again");
        app.state.deployment_pending = false;
        app.order_mod(OrderAction::EnabledToTop).unwrap();
        assert!(!app.state.deployment_pending && app.notice.contains("already together at the top"), "pressing it again changes nothing: {}", app.notice);
    }

    #[test]
    fn reordering_an_empty_list_is_not_an_error() {
        let dir = Scratch::new("order-empty");
        let mut app = app_in(&dir, false);
        app.order_mod(OrderAction::ToTop).unwrap();
        assert_eq!(app.notice, "There are no mods to move");
    }
}
