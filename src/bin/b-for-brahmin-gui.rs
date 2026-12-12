//! Desktop frontend for the shared mod manager.
//! Owns egui state and interaction and delegates filesystem operations to the library.

use egui::{Color32, RichText};
use anyhow::Context;
use fs2::FileExt;
use b_for_brahmin_tui::{atomic_write, ba2_alias_for, bootstrap_ini_mods, custom_ini_path, index_file_list_line_chars_for_prefix, is_ba2_file, archive_list_key, ArchiveList, State};
use std::{fs, path::{Path, PathBuf}, sync::Arc};
use b_for_brahmin_tui::publisher_export::{self, PackDraft};
use b_for_brahmin_tui::tr;
use b_for_brahmin_tui::{activity, anim, ba2, startup, updates, downloads, details, attached, configs, in_game, ba2edit, i18n, mesh, preview, deploy::{self, BackupEntry, BackupKind}, branches, bundles, groups, health, launch, library, modlist, search, settings::{self, Setting}, share, stats, about};
use b_for_brahmin_tui::{conflicts::{ConflictBrowser, Tab as ConflictTab}, features::{Feature, Section}, pipboy::{self, Channel, PipboySession, Rgb, Target}, modorder::{self, OrderAction}, profiles::{self, Action, ActionKind}, theme::{self, Role, Theme}, tweaks::{self, Category, Kind, TweakSession, Value}};

#[path = "gui/config_page.rs"]
mod config_page;
use config_page::ConfigTabs;

struct GuiApp {
    state: State, state_file: PathBuf, _state_lock: fs::File, page: Feature, notice: String,
    group_name: String, profile_name: String, confirm_delete_profile: Option<String>, /// The profile being renamed on its row, and the name typed.
    renaming_profile: Option<(String, String)>, health: Vec<health::Finding>, drag_mod: Option<usize>, row_handles: Vec<egui::Pos2>, ini_text: String,
    group_member_filter: String,
    group_members: Option<(String, std::collections::BTreeSet<String>)>,
    confirm_profile_group: Option<String>,
    profile_groups: Option<(String, std::collections::BTreeSet<String>)>,
    rename_text: String, editing_group: Option<String>, ini_is_custom: bool, /// The INI file the text box holds, once it was read.
    ini_loaded: Option<b_for_brahmin_tui::ini_docs::OpenedIni>,
    tweaks: Option<TweakSession>, tweak_prefix: Option<PathBuf>, tweak_category: Category,
    /// When the INI files were last checked for outside edits.
    ini_checked: std::time::Instant,
    pipboy: Option<PipboySession>, pipboy_prefix: Option<PathBuf>, pipboy_target: Target, pipboy_hex: String,
    themes: Vec<Theme>, theme_warnings: Vec<String>, edit_theme: Option<Theme>, theme_name: String, applied_theme: Option<Theme>,
    ba2_mod: Option<String>, ba2_entries: Vec<String>, pack_mod_index: usize,
    /// The search over the listed archive's entries, the text of the open search picker, and the search over bundles.
    ba2_filter: search::Filter, pick_query: String, bundle_query: String,
    /// The text typed into the Mods page's find box, the mod it found (by name, so reordering keeps it), and whether the list still
    /// has to scroll to that mod.
    mod_find: String, mod_found: Option<String>, scroll_to_found: bool,
    /// The mod whose entries `ba2_entries` lists, and the text entry open in the editor (its name and the text being edited).
    ba2_listed: Option<String>, ba2_edit: Option<(String, String)>,
    /// The previewed texture, its uploaded copy for the current view, how it is shown, and the sound player.
    ba2_preview: Option<(String, preview::Image)>,
    /// The previewed mesh with its camera, and its drawing for the camera it was drawn with.
    ba2_mesh: Option<(String, mesh::Mesh, mesh::Camera)>, mesh_texture: Option<(mesh::Camera, egui::TextureHandle)>,
    /// The previewed animation: its camera, when playback started, where it was paused, and the frame drawn for which camera.
    ba2_anim: Option<(String, anim::Animation, mesh::Camera, std::time::Instant, Option<f32>)>, anim_texture: Option<((mesh::Camera, usize), egui::TextureHandle)>,
    preview_texture: Option<(preview::View, egui::TextureHandle)>, preview_view: preview::View, audio: preview::AudioPlayer,
    conflicts: ConflictBrowser, backup_entries: Vec<BackupEntry>, backup_index: usize,
    pending_restore: Option<usize>,
    mod_sizes: library::SizeCache,
    /// The language whose fonts are installed in egui, so a CJK font is loaded once when such a language is chosen.
    fonts_for: Option<i18n::Language>,
    /// New archives waiting in the downloads folder, read with each health check.
    downloads: Vec<downloads::Download>,
    /// What a mod contains and overrides, after its name is clicked on the Mods page.
    mod_details: Option<details::Details>,
    /// The app icon as a texture, for the Settings page.
    pack_preview: Option<PackPreview>,
    pack_review: Option<PackReview>,
    pack_publish_result: Option<String>,
    pack_profile: Option<String>,
    pack_preparing: Option<std::sync::mpsc::Receiver<anyhow::Result<PackReview>>>,
    pack_dependencies: Option<Vec<b_for_brahmin_tui::pack_dependencies::Bundle>>,
    pack_publish: Option<std::sync::mpsc::Receiver<anyhow::Result<String>>>,
    logo: Option<egui::TextureHandle>,
    /// The attach-files window: the mod and the files offered to it, with ticks.
    attach: Option<(usize, Vec<attached::Choice>)>,
    /// The config editor window: the file, its kind and the text being edited.
    config_edit: Option<(PathBuf, configs::Kind, String)>,
    brahmin_walk: Vec<egui::TextureHandle>,
    config_tabs: ConfigTabs,
    /// Backups ticked for deletion, and whether the delete is waiting for a confirmation.
    backup_marked: std::collections::BTreeSet<usize>, confirm_delete_backups: bool, /// The Backups folder's size, read with the list.
    backup_total: u64,
    /// Folder inside a mod that Add files puts files into; empty means the mod's top level.
    add_into: String,
    activity: Vec<activity::Entry>,
    settings: Vec<(Setting, String)>,
    /// A setting that deletes or undoes something, waiting for Confirm.
    pending_setting: Option<Setting>,
    /// Typed name for a new bundle, the loose mod chosen to add, and a bundle waiting for Confirm dissolve.
    bundle_name: String, bundle_pick: Option<usize>, pending_dissolve: Option<String>,
    /// The mod waiting for a second click before it goes to the Trash, by name so a reorder cannot change which one.
    pending_remove: Option<String>,
}

impl GuiApp {
    /// Start on the state loaded by `main` (`existed` is false on a first run).
    fn new(state_lock: fs::File, data: &directories::ProjectDirs, mut state: State, existed: bool) -> Self {
        let state_file = data.data_dir().join("state.json");
        let started = startup::prepare(&mut state, &state_file, existed, None, None);
        let mut app = Self::with_state(state, state_file, state_lock);
        if let Some(notice) = started.notice { app.notice = notice; }
        app.health = health::check(&app.state, &app.state_file, health::Scan::Full);
        app
    }
    /// Build the app around a given state and state file, without reading or migrating the user's data folder. `new` uses this after
    /// loading the real state; tests use it with a temporary one.
    fn with_state(state: State, state_file: PathBuf, state_lock: fs::File) -> Self {
        let (themes, theme_warnings) = theme::load_all(&theme::themes_dir(&state_file));
        Self { state, state_file, _state_lock: state_lock, page: Feature::Dashboard, notice: tr!("Ready — shared state loaded").into(), group_name: String::new(), profile_name: String::new(), confirm_delete_profile: None, renaming_profile: None, health: Vec::new(), drag_mod: None, row_handles: Vec::new(), ini_text: String::new(), rename_text: String::new(), group_member_filter: String::new(), group_members: None, confirm_profile_group: None, profile_groups: None, editing_group: None, ini_is_custom: true, ini_loaded: None,
            tweaks: None, tweak_prefix: None, tweak_category: Category::Performance, ini_checked: std::time::Instant::now(),
            pipboy: None, pipboy_prefix: None, pipboy_target: Target::Pipboy, pipboy_hex: String::new(),
            themes, theme_warnings, edit_theme: None, theme_name: String::new(), applied_theme: None, ba2_mod: None, ba2_entries: Vec::new(), ba2_filter: search::Filter::default(), pick_query: String::new(), bundle_query: String::new(), mod_find: String::new(), mod_found: None, scroll_to_found: false, pack_mod_index: 0, ba2_listed: None, ba2_edit: None, ba2_preview: None, ba2_mesh: None, mesh_texture: None, ba2_anim: None, anim_texture: None, preview_texture: None, preview_view: preview::View::Color, audio: preview::AudioPlayer::default(), conflicts: ConflictBrowser::default(), backup_entries: Vec::new(), backup_index: 0, pending_restore: None, add_into: String::new(), activity: Vec::new(), settings: Vec::new(), pending_setting: None, bundle_name: String::new(), bundle_pick: None, pending_dissolve: None, pending_remove: None, mod_sizes: library::SizeCache::default(), fonts_for: None, downloads: Vec::new(), mod_details: None, logo: None, pack_preview: None, pack_review: None, pack_publish_result: None, pack_profile: None, pack_preparing: None, pack_publish: None, pack_dependencies: None, attach: None, config_edit: None, config_tabs: ConfigTabs::default(), brahmin_walk: Vec::new(), backup_marked: Default::default(), confirm_delete_backups: false, backup_total: 0 }
    }
    fn bootstrap_ini_mods(&mut self) {
        let Some(data_dir) = self.state_file.parent() else { return; };
        match bootstrap_ini_mods(&mut self.state, data_dir) {
            Ok(result) => { if let Some(notice) = startup::bootstrap_notice(&result, &self.state, &self.state_file) { self.notice = notice; } self.save(); }
            Err(error) => self.notice = tr!("Could not read initial BA2 configuration: {error}", error = format!("{error:#}")),
        }
    }
    fn scan_mod_library(&mut self) {
        self.notice = startup::rescan(&mut self.state, &self.state_file).unwrap_or_else(|error| format!("{error:#}"));
        self.refresh_health(health::Scan::Cheap);
    }
    fn mods_dir(&self) -> PathBuf { library::mods_dir(&self.state, &self.state_file) }
    fn save(&mut self) -> bool {
        let result = serde_json::to_vec_pretty(&self.state).map_err(anyhow::Error::from).and_then(|bytes| atomic_write(&self.state_file, &bytes));
        match result { Ok(()) => true, Err(error) => { self.notice = tr!("Could not save state: {error}", error = format!("{error:#}")); false } }
    }
    fn import_folder(&mut self, source: &Path) -> anyhow::Result<()> { let added = library::import_folder(&mut self.state, &self.state_file, source)?; self.after_add(added); Ok(()) }
    fn import_archive(&mut self, path: &Path) -> anyhow::Result<()> { let added = library::import_archive(&mut self.state, &self.state_file, path)?; self.after_add(added); self.page = Feature::Mods; Ok(()) }
    /// Switch between the Live and PTS installs (see [`branches`]). Open INI pages re-read the other prefix's files.
    fn switch_branch(&mut self, to: launch::Branch) {
        match branches::switch_here(&mut self.state, &self.state_file, to) {
            Ok(message) => { self.notice = message; self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None; self.ini_text.clear(); self.refresh_health(health::Scan::Cheap); }
            Err(error) => self.notice = tr!("Could not switch branch: {error}", error = format!("{error:#}")),
        }
    }
    fn export_for_sharing(&mut self, folder: &Path) { self.notice = share::export(&self.state, &self.state_file, folder).map(|exported| exported.message).unwrap_or_else(|error| tr!("Sharing export failed: {error}", error = format!("{error:#}"))); }
    fn export_list(&mut self, path: &Path) { self.notice = modlist::export_to(&self.state, path).unwrap_or_else(|error| tr!("Export failed: {error}", error = format!("{error:#}"))); }
    fn import_list(&mut self, path: &Path) {
        match modlist::import_from(&mut self.state, &self.state_file, path) {
            Ok(applied) => { self.notice = applied.summary(); self.refresh_health(health::Scan::Cheap); }
            Err(error) => self.notice = tr!("Import failed: {error}", error = format!("{error:#}")),
        }
    }
    /// Import what was dropped onto the window (folders, BA2s, ZIP/7z/RAR), and show a hint while files are dragged over it.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (hovering, dropped): (usize, Vec<PathBuf>) = ctx.input(|input| (input.raw.hovered_files.len(), input.raw.dropped_files.iter().map(|file| file.path().to_path_buf()).collect()));
        if hovering > 0 {
            let screen = ctx.viewport_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-hint")));
            painter.rect_filled(screen, 0.0, Color32::from_black_alpha(170));
            painter.text(screen.center(), egui::Align2::CENTER_CENTER, if hovering == 1 { tr!("Drop to import it into the mod library\n(folders, .ba2, .zip, .7z, .rar)").to_string() } else { tr!("Drop to import these {hovering} into the mod library\n(folders, .ba2, .zip, .7z, .rar)", hovering) }, egui::FontId::proportional(22.0), Color32::WHITE);
        }
        if dropped.is_empty() { return; }
        let result = library::import_paths(&mut self.state, &self.state_file, &dropped);
        self.notice = result.summary();
        if !result.imported.is_empty() { self.page = Feature::Mods; self.refresh_health(health::Scan::Cheap); }
    }
    /// While the Tweaks or Pip-Boy page is open, re-read the INI files when they were edited outside the manager (at most once per
    /// [`WATCH_INTERVAL`](b_for_brahmin_tui::ini_docs::WATCH_INTERVAL)).
    fn watch_ini(&mut self) {
        if self.ini_checked.elapsed() < b_for_brahmin_tui::ini_docs::WATCH_INTERVAL { return; }
        self.ini_checked = std::time::Instant::now();
        let notice = match self.page {
            Feature::Tweaks => self.tweaks.as_mut().and_then(|session| session.sync_with_disk().notice("tweaks", tr!("use Reload from INI"))),
            Feature::Pipboy => self.pipboy.as_mut().and_then(|session| session.sync_with_disk().notice(tr!("Pip-Boy colors"), "use Reload from INI")),
            _ => None,
        };
        if let Some(notice) = notice { self.notice = notice; }
    }
    /// Add files or a folder's files to the mod at `index`, into the folder typed in the Mods toolbar.
    fn add_files(&mut self, index: usize, sources: Vec<PathBuf>) {
        let into = PathBuf::from(self.add_into.trim().trim_matches('/'));
        match library::add_files(&mut self.state, &self.state_file, index, &sources, &into) {
            Ok(result) => { self.mod_sizes.clear(); self.notice = result.message; self.refresh_health(health::Scan::Cheap); }
            Err(error) => self.notice = tr!("Could not add files: {error}", error = format!("{error:#}")),
        }
    }
    fn import_ba2(&mut self, path: &Path) -> anyhow::Result<()> { let added = library::import_ba2(&mut self.state, &self.state_file, path)?; self.after_add(added); Ok(()) }
    /// After the library added mods: say what happened and bring the health check up to date.
    fn after_add(&mut self, added: library::Added) { self.notice = added.message; self.refresh_health(health::Scan::Cheap); }
    fn inspect_ba2(&mut self, mod_index: usize) -> anyhow::Result<()> {
        let entry = self.state.mods.get(mod_index).context(tr!("select a mod first"))?;
        anyhow::ensure!(is_ba2_file(&entry.source), "{}", tr!("selected mod is not a BA2"));
        let (kind, entries) = ba2::list(&entry.source)?;
        if self.ba2_listed.as_ref() != Some(&entry.name) { self.ba2_filter = search::Filter::default(); }
        self.ba2_filter.refresh(&entries);
        self.ba2_mod = Some(entry.name.clone()); self.ba2_listed = Some(entry.name.clone()); self.ba2_entries = entries; self.ba2_edit = None; self.ba2_preview = None; self.preview_texture = None; self.ba2_mesh = None; self.mesh_texture = None; self.ba2_anim = None; self.anim_texture = None;
        self.notice = tr!("Opened {kind} BA2 with {ba2_entries} entries", kind, ba2_entries = self.ba2_entries.len());
        Ok(())
    }
    fn listed_ba2_index(&self) -> anyhow::Result<usize> {
        let name = self.ba2_listed.as_ref().context(tr!("inspect a BA2 first"))?;
        self.state.mods.iter().position(|entry| &entry.name == name).context(tr!("the BA2 mod was removed"))
    }
    /// Show a texture of the listed archive above the entries, or play a sound.
    fn preview_ba2_entry(&mut self, name: &str) -> anyhow::Result<()> {
        let archive = self.state.mods[self.listed_ba2_index()?].source.clone();
        match preview::kind_of(name) {
            preview::Kind::Texture => { let image = preview::texture(&archive, name)?; self.notice = format!("{name}: {}", image.description); self.ba2_preview = Some((name.to_string(), image)); self.preview_texture = None; self.ba2_mesh = None; self.ba2_anim = None; }
            preview::Kind::Mesh => { let data = self.state.game_dir.as_ref().map(|game| game.join("Data")); let mesh = mesh::from_archive(&archive, name, data.as_deref())?; self.notice = tr!("{name}: {description}. Drag to turn it, scroll to zoom", name, description = mesh.description); self.ba2_mesh = Some((name.to_string(), mesh, mesh::Camera::default())); self.mesh_texture = None; self.ba2_preview = None; self.ba2_anim = None; }
            preview::Kind::Animation => {
                let data = self.state.game_dir.as_ref().map(|game| game.join("Data"));
                let animation = anim::from_archive(&archive, name, data.as_deref())?;
                self.notice = tr!("{name}: {description}. Drag to turn it, scroll to zoom", name, description = animation.description);
                self.ba2_anim = Some((name.to_string(), animation, mesh::Camera::default(), std::time::Instant::now(), None)); self.anim_texture = None; self.ba2_preview = None; self.ba2_mesh = None;
            }
            preview::Kind::Audio => { let temp = self.state_file.parent().context(tr!("state directory missing"))?.to_path_buf(); self.notice = self.audio.play(&archive, name, &temp)?; }
            preview::Kind::None => anyhow::bail!(tr!("{name} has no preview")),
        }
        Ok(())
    }
    /// Open a text entry of the listed archive in the editor box.
    fn open_ba2_text(&mut self, name: &str) -> anyhow::Result<()> {
        let index = self.listed_ba2_index()?;
        let text = ba2edit::read_text(&self.state.mods[index].source, name)?;
        self.ba2_edit = Some((name.to_string(), text));
        self.notice = tr!("Editing {name}; Save repacks the archive", name);
        Ok(())
    }
    /// Save the editor box into the archive (see [`ba2edit::save_text`]) and list the repacked archive again.
    fn save_ba2_text(&mut self) -> anyhow::Result<()> {
        let index = self.listed_ba2_index()?;
        let (name, text) = self.ba2_edit.clone().context(tr!("no text file is open"))?;
        let message = ba2edit::save_text(&mut self.state, &self.state_file, index, &name, &text)?;
        self.inspect_ba2(index)?;
        self.notice = message;
        self.refresh_health(health::Scan::Cheap);
        Ok(())
    }
    fn extract_selected_ba2(&mut self) -> anyhow::Result<()> {
        let name = self.ba2_mod.clone().context(tr!("inspect a BA2 first"))?;
        let source = self.state.mods.iter().find(|entry| entry.name == name).context(tr!("the BA2 mod was removed"))?.source.clone();
        let added = library::extract_ba2(&mut self.state, &self.state_file, &source)?;
        self.after_add(added);
        Ok(())
    }
    fn pack_selected_mod(&mut self, index: usize) -> anyhow::Result<()> { let added = library::pack_mod(&mut self.state, &self.state_file, index)?; self.after_add(added); Ok(()) }
    fn refresh_conflicts(&mut self) -> anyhow::Result<()> {
        self.conflicts.load(deploy::analyze_conflicts(&self.state.mods)?);
        self.notice = self.conflicts.summary();
        Ok(())
    }
    fn deploy(&mut self) -> anyhow::Result<()> { let report = deploy::deploy(&mut self.state, &self.state_file)?; self.notice = report.summary(); self.refresh_health(health::Scan::Cheap); Ok(()) }
    /// Deploy what is queued, then start the game through Steam. `run` starts the program; the button passes [`launch::spawn_detached`].
    fn launch_game(&mut self, run: impl FnOnce(&std::path::Path, &[String]) -> anyhow::Result<()>) {
        let setup = self.state.launch_setup.clone().filter(|name| self.state.profiles.iter().any(|profile| &profile.name == name));
        let result = launch::launch_setup(&mut self.state, &self.state_file, setup.as_deref(), run);
        self.refresh_health(health::Scan::Cheap);
        self.notice = match result { Ok(report) => report.summary(), Err(error) => tr!("Launch failed: {error}", error = format!("{error:#}")) };
    }
    fn undeploy(&mut self) -> anyhow::Result<()> { let report = deploy::undeploy(&mut self.state, &self.state_file)?; self.notice = report.summary(); self.refresh_health(health::Scan::Cheap); Ok(()) }
    fn load_backups(&mut self) -> anyhow::Result<()> {
        self.backup_entries = deploy::list_backups(&self.state_file, self.state.prefix.as_deref())?;
        self.backup_index = 0;
        self.backup_marked.clear(); self.confirm_delete_backups = false;
        self.backup_total = deploy::backup_usage(&self.state_file).total;
        self.notice = tr!("Loaded {backup_entries} backup file(s)", backup_entries = self.backup_entries.len());
        Ok(())
    }
    fn restore_backup(&mut self, selected: &BackupEntry) -> anyhow::Result<()> {
        let restored = deploy::restore_backup(&mut self.state, &self.state_file, selected)?;
        if restored.ini_target.is_some() && self.ini_path() == restored.ini_target { self.load_ini(); }
        self.notice = restored.message;
        self.refresh_health(health::Scan::Cheap);
        Ok(())
    }
    fn ini_path(&self) -> Option<PathBuf> {
        let custom = custom_ini_path(self.state.prefix.as_ref()?);
        Some(if self.ini_is_custom { custom } else { custom.with_file_name("Fallout76Prefs.ini") })
    }
    fn load_ini(&mut self) {
        let Some(path) = self.ini_path() else { self.notice = tr!("Set the Proton/Wine prefix first").into(); return; };
        match b_for_brahmin_tui::ini_docs::OpenedIni::open(&path) {
            Ok((opened, text)) => { self.ini_text = text; self.ini_loaded = Some(opened); self.notice = tr!("Editing {path}", path = path.display()); }
            // an unreadable file is not shown as empty, and cannot be saved over
            Err(error) => { self.ini_text.clear(); self.ini_loaded = None; self.notice = format!("{error:#}"); }
        }
    }
    fn save_ini(&mut self) {
        let Some(path) = self.ini_path() else { self.notice = tr!("Set the Proton/Wine prefix first").into(); return; };
        let result = (|| -> anyhow::Result<()> {
            let opened = self.ini_loaded.as_mut().filter(|opened| opened.path == path).with_context(|| tr!("{path} was not opened successfully, so it is not saved", path = path.display()))?;
            opened.save(&self.ini_text, &self.state_file.parent().unwrap_or(Path::new(".")).join("Backups")).map(|_| ())
        })();
        let result = activity::logged(&self.state_file, "Edit INI", result.map(|()| tr!("Saved {path} (backup created when replacing an existing file)", path = path.display())), |message| message.clone());
        self.notice = match result { Ok(message) => message, Err(error) => tr!("Could not save INI: {error}", error = format!("{error:#}")) };
    }
    fn remove_mod(&mut self, index: usize) -> anyhow::Result<()> {
        let result = library::remove_mod(&mut self.state, &self.state_file, index);
        self.refresh_health(health::Scan::Cheap);
        self.notice = result?;
        Ok(())
    }
}

impl eframe::App for GuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.fonts_for != Some(i18n::current()) { install_fonts(&ctx, i18n::current()); ctx.global_style_mut(text_sizes); self.fonts_for = Some(i18n::current()); }
        self.handle_dropped_files(&ctx);
        if matches!(self.page, Feature::Tweaks | Feature::Pipboy) { self.watch_ini(); ctx.request_repaint_after(b_for_brahmin_tui::ini_docs::WATCH_INTERVAL); }
        let active = self.active_theme();
        if self.applied_theme.as_ref() != Some(&active) { ctx.set_visuals(theme_visuals(&active)); self.applied_theme = Some(active); }
        ui.set_style(ctx.global_style());
        egui::Panel::top("nav").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.heading(RichText::new(tr!("B for Brahmin").to_uppercase()).strong());
                ui.separator();
                if !self.state.profiles.is_empty() {
                    let current = self.state.launch_setup.clone();
                    let mut chosen = current.clone();
                    egui::ComboBox::from_id_salt("launch-setup").selected_text(chosen.clone().unwrap_or_else(|| tr!("Current setup").into())).show_ui(ui, |ui| {
                        ui.selectable_value(&mut chosen, None, tr!("Current setup")).on_hover_text(tr!("Launch with the mods as they are now"));
                        for profile in &self.state.profiles { ui.selectable_value(&mut chosen, Some(profile.name.clone()), &profile.name).on_hover_text(profiles::describe(profile)); }
                    }).response.on_hover_text(tr!("The launch setup: a profile's mods, load order and settings are loaded and deployed before the game starts"));
                    if chosen != current { self.state.launch_setup = chosen; self.save(); }
                }
                if ui.add(primary_button(ui, tr!("Launch game"))).on_hover_text(tr!("Deploy any queued changes, then start Fallout 76 (Live or PTS, whichever the game folder is) through Steam")).clicked() { self.launch_game(launch::spawn_detached); }
            });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                for section in Section::ALL {
                    // strong text keeps the normal text color, which can't be read on the selection fill, so the open section's name takes the selection text color
                    let open = self.page.section() == section;
                    let name = RichText::new(section.name()).strong();
                    let name = if open { name.color(ui.visuals().selection.stroke.color) } else { name };
                    if ui.add(navigation_tab(open, name)).clicked() && !open {
                        self.open(section.pages()[0]);
                    }
                }
            });
            let pages = self.page.section().pages();
            if pages.len() > 1 {
                control_group(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for &feature in pages {
                            if ui.add(navigation_tab(self.page == feature, feature.name())).on_hover_text(feature.summary()).clicked() { self.open(feature); }
                        }
                    });
                });
            }
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            let width = ui.available_width();
            if self.page == Feature::About || width < 280.0 {
                ui.label(&self.notice);
            } else {
                ui.horizontal_centered(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(width - 124.0, 24.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.label(&self.notice);
                    });
                    self.walking_brahmins(ui, 112.0, 24.0, false);
                });
            }
        });
        let shown_notice = self.notice.clone();
        egui::CentralPanel::default().show(ui, |ui| self.show(ui, self.page));
        self.attach_window(&ctx);
        self.config_editor(&ctx);
        self.pack_review_window(&ctx);
        // the status line is laid out before the page, so a notice the page set this frame needs one more frame to appear
        if self.notice != shown_notice { ctx.request_repaint(); }
    }
}

/// The color of each kind of piece in the config editor, from the theme (kept readable on its surface).
fn token_color(theme: &Theme, token: configs::Token) -> Color32 {
    let pick = match token {
        configs::Token::Section | configs::Token::Literal => theme.primary, configs::Token::Key => theme.accent, configs::Token::Text => theme.success,
        configs::Token::Number => theme.warning, configs::Token::Comment | configs::Token::Punctuation => theme.text_muted, configs::Token::Value | configs::Token::Plain => theme.text,
    };
    readable(solid(pick, theme.surface), solid(theme.surface, theme.background), 3.0)
}

/// Where an ordering action is offered: next to the deploy buttons, or on every row.
enum Placement { Toolbar, Row }
/// No wildcard arm: a new [`OrderAction`] must be given a place here.
fn order_placement(action: OrderAction) -> Placement {
    match action { OrderAction::Up | OrderAction::Down | OrderAction::ToTop | OrderAction::ToBottom => Placement::Row, OrderAction::EnabledToTop => Placement::Toolbar }
}
fn row_button_text(action: OrderAction) -> &'static str {
    match action { OrderAction::Up => "⏶", OrderAction::Down => "⏷", OrderAction::ToTop => tr!("Top"), OrderAction::ToBottom => tr!("End"), OrderAction::EnabledToTop => tr!("Enabled first") }
}

/// The pages shown in the navigation bar, from the list both frontends share.
/// A button that opens a list with a search field on top, for choosing from a long list; returns the key of the row clicked.
fn search_picker<K: Clone>(ui: &mut egui::Ui, id: impl egui::AsIdSalt, shown: &str, query: &mut String, rows: &[(K, String)]) -> Option<K> {
    let popup = ui.make_persistent_id(id);
    let button = ui.button(format!("{shown}  ⏷"));
    if button.clicked() { query.clear(); egui::Popup::toggle_id(ui.ctx(), popup); }
    let mut picked = None;
    egui::Popup::from_response(&button)
        .id(popup)
        .open_memory(None)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(button.rect.width().max(320.0));
            let field = ui.add(egui::TextEdit::singleline(query).hint_text(tr!("Type to search")).desired_width(f32::INFINITY));
            if button.clicked() { field.request_focus(); }
            let matching: Vec<&(K, String)> = rows.iter().filter(|(_, name)| search::matches(query, name)).collect();
            ui.label(RichText::new(tr!("{shown} of {total}", shown = matching.len(), total = rows.len())).weak());
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (key, name) in matching {
                    if ui.selectable_label(false, name).clicked() {
                        picked = Some(key.clone());
                    }
                }
            });
        });
    if picked.is_some() { egui::Popup::close_id(ui.ctx(), popup); }
    picked
}
#[cfg(test)]
fn nav_features() -> Vec<Feature> { Section::ALL.into_iter().flat_map(Section::pages).copied().collect() }

impl GuiApp {
    /// The files of the library's attachment folder offered to a mod: tick the ones it needs, edit INI, JSON and XML files, save.
    fn attach_window(&mut self, ctx: &egui::Context) {
        let Some((index, mut choices)) = self.attach.take() else { return };
        let name = self.state.mods.get(index).map(|entry| entry.name.clone()).unwrap_or_default();
        let (mut keep, mut save, mut edit) = (true, false, None);
        egui::Window::new(tr!("Attachments for {name}", name)).collapsible(false).default_width((ctx.content_rect().width() * 0.72).min(1000.0)).show(ctx, |ui| {
            ui.label(tr!("Select files or folders from {folder}. Selecting a folder ticks all its listed files. Deploy keeps their paths under the game's Data folder.", folder = library::attached_root(&self.state, &self.state_file).display()));
            ui.separator();
            if choices.is_empty() { ui.label(tr!("No files are available to attach. Copy the mod's files or folders into the library's attachment folder, then reopen this picker.")); }
            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                for row in 0..choices.len() {
                    let choice = &choices[row];
                    let mut checked = choice.attached;
                    let changed = ui.horizontal(|ui| {
                        let changed = ui.checkbox(&mut checked, choice.label()).changed();
                        if !choice.directory && configs::kind_of(&choice.path).is_some() && ui.small_button(tr!("Edit")).clicked() { edit = Some(choice.path.clone()); }
                        changed
                    }).inner;
                    if changed { attached::toggle(&mut choices, row); }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr!("Save")).clicked() { save = true; }
                if ui.button(tr!("Cancel")).clicked() { keep = false; }
            });
        });
        if let Some(relative) = edit {
            let path = library::attached_root(&self.state, &self.state_file).join(&relative);
            match (configs::kind_of(&path), configs::open(&path)) { (Some(kind), Ok(text)) => self.config_edit = Some((path, kind, text)), (_, Err(error)) => self.notice = format!("{error:#}"), _ => {} }
        }
        if save {
            let chosen: Vec<PathBuf> = attached::selected_files(&choices);
            match attached::set(&mut self.state, &self.state_file, index, &chosen) { Ok(message) => { self.notice = message; self.refresh_health(health::Scan::Cheap); } Err(error) => { self.notice = format!("{error:#}"); self.attach = Some((index, choices)); } }
        } else if keep { self.attach = Some((index, choices)); }
    }
    /// An INI, JSON or XML file open for editing, colored, with its problems listed under it. It cannot be saved while it has errors.
    fn config_editor(&mut self, ctx: &egui::Context) {
        let Some((path, kind, mut text)) = self.config_edit.take() else { return };
        let theme = self.active_theme();
        let problems = configs::check(kind, &text);
        let blocked = problems.iter().any(|problem| problem.error);
        let (mut keep, mut save) = (true, false);
        let title = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        egui::Window::new(tr!("Edit {name}", name = title)).id(egui::Id::unique("config-editor")).default_size([(ctx.content_rect().width() * 0.84).min(1200.0), 520.0]).show(ctx, |ui| {
            ui.small(path.display().to_string());
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                let text = text.as_str();
                let mut job = egui::text::LayoutJob::default();
                let font = egui::FontId::monospace(15.0);
                for (range, token) in configs::highlight_document(kind, text) {
                    job.append(&text[range], 0.0, egui::TextFormat { font_id: font.clone(), color: token_color(&theme, token), ..Default::default() });
                }
                job.wrap.max_width = wrap;
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY).desired_rows(20).layouter(&mut layouter));
            });
            if problems.is_empty() { ui.label(RichText::new(tr!("No problems found")).color(token_color(&theme, configs::Token::Text))); }
            for problem in &problems { ui.label(RichText::new(problem.text()).color(if problem.error { color32(theme.danger) } else { self.warn_color() })); }
            ui.horizontal(|ui| {
                if ui.add_enabled(!blocked, egui::Button::new(tr!("Save"))).on_disabled_hover_text(tr!("Fix the errors first")).clicked() { save = true; }
                if ui.button(tr!("Close")).clicked() { keep = false; }
            });
        });
        if save { match configs::save(&self.state_file, &path, &text) { Ok(message) => { self.notice = message; keep = false; } Err(error) => self.notice = format!("{error:#}") } }
        if keep { self.config_edit = Some((path, kind, text)); }
    }
    fn open(&mut self, feature: Feature) {
        self.page = feature;
        match feature {
            Feature::IniEditor => self.load_ini(),
            Feature::Backups => { if let Err(error) = self.load_backups() { self.notice = tr!("Could not list backups: {error}", error = format!("{error:#}")); } }
            Feature::Conflicts => { if let Err(error) = self.refresh_conflicts() { self.notice = tr!("Conflict analysis failed: {error}", error = format!("{error:#}")); } }
            Feature::Tweaks => self.ensure_tweaks(),
            Feature::Pipboy => self.ensure_pipboy(),
            Feature::Themes => self.reload_themes(),
            Feature::Activity => self.activity = activity::recent(&self.state_file, 500),
            Feature::Settings => { self.settings = settings::values(&self.state, &self.state_file); self.pending_setting = None; }
            Feature::Bundles => self.pending_dissolve = None,
            Feature::Mods => self.pending_remove = None,
            Feature::About => self.activity = activity::recent(&self.state_file, 500),
            Feature::InGame => {
                if let Err(error) = in_game::prepare_library(&self.state, &self.state_file) { self.notice = format!("{error:#}"); }
            }
            Feature::Dashboard | Feature::Groups | Feature::Profiles | Feature::Archives => {}
        }
    }
    /// No wildcard arm: a feature added to the shared list does not compile until this frontend draws it.
    fn show(&mut self, ui: &mut egui::Ui, feature: Feature) {
        match feature {
            Feature::Dashboard => scroll_page(ui, feature, |ui| self.dashboard(ui)),
            Feature::Mods => self.mods(ui),
            Feature::Groups => scroll_page(ui, feature, |ui| self.groups(ui)),
            Feature::Profiles => scroll_page(ui, feature, |ui| self.profiles(ui)),
            Feature::Tweaks => self.tweaks(ui),
            Feature::Pipboy => scroll_page(ui, feature, |ui| self.pipboy(ui)),
            Feature::Themes => scroll_page(ui, feature, |ui| self.themes_page(ui)),
            Feature::IniEditor => self.ini(ui),
            Feature::Archives => self.archives(ui),
            Feature::Conflicts => self.conflicts(ui),
            Feature::Backups => self.backups(ui),
            Feature::Activity => self.activity_page(ui),
            Feature::Settings => self.settings_page(ui),
            Feature::Bundles => self.bundles_page(ui),
            Feature::About => self.about_page(ui),
            Feature::InGame => self.in_game_page(ui),
        }
    }
    fn in_game_page(&mut self, ui: &mut egui::Ui) {
        let theme = self.active_theme();
        self.config_tabs.show(ui, &mut self.state, &self.state_file, &mut self.notice, &theme);
    }

    fn refresh_health(&mut self, scan: health::Scan) { self.health = health::check(&self.state, &self.state_file, scan); self.downloads = downloads::pending(&self.state); }
    fn backups_dir(&self) -> PathBuf { self.state_file.parent().unwrap_or(Path::new(".")).join("Backups") }
    fn active_theme(&self) -> Theme { self.edit_theme.clone().unwrap_or_else(|| theme::find_or_default(&self.themes, self.state.active_theme_id()).clone()) }
    fn warn_color(&self) -> Color32 { let theme = self.active_theme(); readable(solid(theme.warning, theme.background), color32(theme.background), 3.0) }
    fn reload_themes(&mut self) {
        let (themes, warnings) = theme::load_all(&theme::themes_dir(&self.state_file));
        self.themes = themes; self.theme_warnings = warnings;
    }
    fn ensure_tweaks(&mut self) {
        let prefix = self.state.prefix.clone();
        if self.tweak_prefix != prefix || self.tweaks.as_ref().is_none_or(|session| !session.is_dirty()) {
            self.tweaks = prefix.as_deref().map(TweakSession::load);
            self.tweak_prefix = prefix;
        }
    }
    fn ensure_pipboy(&mut self) {
        let prefix = self.state.prefix.clone();
        if self.pipboy_prefix != prefix || self.pipboy.as_ref().is_none_or(|session| session.pending_count() == 0) {
            let sync_all = self.pipboy.as_ref().is_some_and(|session| session.sync_all);
            self.pipboy = prefix.as_deref().map(PipboySession::load);
            if let Some(session) = self.pipboy.as_mut() { session.sync_all = sync_all; }
            self.pipboy_prefix = prefix;
        }
    }
}

/// Color for a health finding. No wildcard arm: a new [`health::Level`] must be given a color here.
fn health_color(theme: &Theme, level: health::Level) -> Color32 {
    let color = match level { health::Level::Ok => theme.success, health::Level::Info => theme.accent, health::Level::Warn => theme.warning, health::Level::Error => theme.danger };
    readable(solid(color, theme.background), color32(theme.background), 3.0)
}
fn color32(color: theme::Color) -> Color32 { Color32::from_rgba_unmultiplied(color.r, color.g, color.b, color.a) }
fn solid(color: theme::Color, behind: theme::Color) -> Color32 { let flat = color.over(behind); Color32::from_rgb(flat.r, flat.g, flat.b) }
fn mix(from: Color32, toward: Color32, percent: u16) -> Color32 {
    let blend = |a: u8, b: u8| ((u16::from(a) * (100 - percent) + u16::from(b) * percent) / 100) as u8;
    Color32::from_rgb(blend(from.r(), toward.r()), blend(from.g(), toward.g()), blend(from.b(), toward.b()))
}
/// Black or white, whichever is easier to read on `background`.
fn readable_on(background: Color32) -> Color32 {
    let theme_color = theme::Color::rgb(background.r(), background.g(), background.b());
    if theme_color.contrast(theme::Color::rgb(0, 0, 0)) >= theme_color.contrast(theme::Color::rgb(255, 255, 255)) { Color32::BLACK } else { Color32::WHITE }
}

fn contrast(a: Color32, b: Color32) -> f64 { theme::Color::rgb(a.r(), a.g(), a.b()).contrast(theme::Color::rgb(b.r(), b.g(), b.b())) }
/// `front` when it reads on `back` with at least `minimum` contrast, otherwise black or white, so no theme (built in or the
/// user's own) can put text in a color that disappears into what is behind it.
fn readable(front: Color32, back: Color32, minimum: f64) -> Color32 { if contrast(front, back) >= minimum { front } else { readable_on(back) } }
/// `base` mixed toward `toward` as far as `text` stays readable on it (at most `percent`).
fn tint_keeping_text(base: Color32, toward: Color32, percent: u16, text: Color32) -> Color32 {
    (0..=percent).rev().step_by(2).map(|step| mix(base, toward, step)).find(|fill| contrast(text, *fill) >= 4.5).unwrap_or(base)
}

/// egui visuals for a shared theme.
fn theme_visuals(theme: &Theme) -> egui::Visuals {
    let mut visuals = if theme.is_dark() { egui::Visuals::dark() } else { egui::Visuals::light() };
    let (panel, raised) = (color32(theme.background), color32(theme.surface_light));
    let lowest = [panel, color32(theme.surface), raised].into_iter().min_by(|a, b| contrast(solid(theme.text, theme.surface), *a).total_cmp(&contrast(solid(theme.text, theme.surface), *b))).unwrap_or(panel);
    let (text, border) = (readable(solid(theme.text, theme.surface), lowest, 4.5), solid(theme.border, theme.surface));
    let primary = color32(theme.primary);
    let on_primary = readable(solid(theme.on_primary, theme.primary), primary, 4.5);
    let stroke = |color: Color32| egui::Stroke::new(1.0_f32, color);
    visuals.panel_fill = color32(theme.background);
    visuals.weak_text_color = Some(readable(solid(theme.text_muted, theme.surface), lowest, 3.0));
    visuals.window_fill = color32(theme.surface);
    visuals.extreme_bg_color = raised;
    visuals.faint_bg_color = color32(theme.surface);
    visuals.code_bg_color = raised;
    visuals.window_stroke = stroke(border);
    visuals.hyperlink_color = readable(primary, panel, 3.0);
    visuals.warn_fg_color = readable(solid(theme.warning, theme.background), panel, 3.0);
    visuals.error_fg_color = readable(solid(theme.danger, theme.background), panel, 3.0);
    visuals.selection.bg_fill = primary;
    visuals.selection.stroke = stroke(on_primary);
    let widgets = &mut visuals.widgets;
    for (state, fill, outline, foreground) in [
        (&mut widgets.noninteractive, color32(theme.surface), border, text),
        (&mut widgets.inactive, raised, border, text),
        (&mut widgets.hovered, tint_keeping_text(raised, primary, 22, text), primary, text),
        // egui draws strong text (headings, values) in the pressed-button color, so a pressed button keeps the normal text color
        // on a primary tint it can be read on; with on_primary here, strong text came out black on dark themes
        (&mut widgets.active, tint_keeping_text(raised, primary, 45, text), primary, text),
        (&mut widgets.open, tint_keeping_text(raised, primary, 12, text), border, text),
    ] {
        state.bg_fill = fill; state.weak_bg_fill = fill; state.bg_stroke = stroke(outline); state.fg_stroke = stroke(foreground);
    }
    visuals
}

/// A box title in the family look shared by every B for Brahmin app: a strip in the raised panel color with a primary
/// edge and the title in capitals. `extra` adds controls to the strip's row.
fn section_heading<R>(ui: &mut egui::Ui, title: impl AsRef<str>, extra: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let (fill, edge, text) = (ui.visuals().extreme_bg_color, ui.visuals().selection.bg_fill, ui.visuals().strong_text_color());
    let shown = egui::Frame::NONE.fill(fill).inner_margin(egui::Margin { left: 11, right: 8, top: 4, bottom: 4 }).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal_wrapped(|ui| { ui.label(RichText::new(title.as_ref().to_uppercase()).heading().strong().color(text)); extra(ui) }).inner
    });
    let rect = shown.response.rect;
    ui.painter().rect_filled(egui::Rect::from_min_max(rect.min, egui::pos2(rect.min.x + 3.0, rect.max.y)), 0.0, edge);
    shown.inner
}

fn control_group<R>(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::group(ui.style())
        .fill(ui.visuals().faint_bg_color)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            draw(ui)
        })
        .inner
}

fn navigation_tab(selected: bool, label: impl Into<egui::WidgetText>) -> egui::Button<'static> {
    egui::Button::selectable(selected, label).min_size(egui::vec2(0.0, 24.0))
}

fn primary_button(ui: &egui::Ui, label: impl Into<String>) -> egui::Button<'static> {
    let selection = ui.visuals().selection;
    egui::Button::new(RichText::new(label.into()).strong().color(selection.stroke.color))
        .fill(selection.bg_fill)
}

fn scroll_page(ui: &mut egui::Ui, feature: Feature, draw: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical().id_salt(feature).auto_shrink([false, true]).show(ui, draw);
}

fn split_row(
    ui: &mut egui::Ui,
    fraction: f32,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) {
    let width = ui.available_width();
    if width < 560.0 {
        ui.vertical(left);
        ui.vertical(right);
        return;
    }
    let height = ui.available_height();
    ui.horizontal_top(|ui| {
        let left_width = (width - ui.spacing().item_spacing.x) * fraction;
        ui.allocate_ui_with_layout(
            egui::vec2(left_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(left_width);
                ui.set_max_height(height);
                left(ui);
            },
        );
        ui.vertical(right);
    });
}

fn responsive_columns(
    ui: &mut egui::Ui,
    items: usize,
    max_columns: usize,
    min_width: f32,
    mut draw: impl FnMut(&mut egui::Ui, usize),
) {
    let columns = ((ui.available_width() / min_width) as usize).clamp(1, max_columns);
    for start in (0..items).step_by(columns) {
        if columns == 1 {
            draw(ui, start);
        } else {
            ui.columns(columns, |uis| {
                for (offset, column) in uis.iter_mut().take(items - start).enumerate() {
                    draw(column, start + offset);
                }
            });
        }
    }
}

fn preview_extent(ui: &egui::Ui) -> f32 {
    let height = ui.ctx().content_rect().height();
    ui.available_width().min((height * 0.55).max(160.0))
}

fn toolbar_field_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() * 0.55).min(720.0)
}

/// A horizontal gradient bar, used to show what a slider's range looks like.
fn gradient_bar(ui: &mut egui::Ui, left: Color32, right: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), left); mesh.colored_vertex(rect.right_top(), right);
    mesh.colored_vertex(rect.right_bottom(), right); mesh.colored_vertex(rect.left_bottom(), left);
    mesh.add_triangle(0, 1, 2); mesh.add_triangle(0, 2, 3);
    ui.painter().add(mesh);
}

impl GuiApp {
    fn dashboard(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, tr!("B for Brahmin"), |_| ());
        ui.label(tr!("Desktop interface - shares state with b-for-brahmin-tui."));
        if let Some(update) = updates::pending(&self.state) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(update.message()).strong().color(self.warn_color()));
                if ui.button(tr!("Deploy now")).clicked() { if let Err(error) = self.deploy() { self.notice = tr!("Deploy failed: {e}", e = format!("{error:#}")); } }
            });
        }
        ui.separator();
        let mut virtual_mode = self.state.virtual_mode;
        if ui.checkbox(&mut virtual_mode, tr!("Virtual deployment (symlink mod files into Data instead of copying)")).changed() {
            let result = settings::run(&mut self.state, &self.state_file, Setting::DeployMode);
            self.apply_setting(result);
        }
        responsive_columns(ui, 3, 3, 235.0, |ui, index| {
            ui.group(|ui| {
                ui.set_min_width(ui.available_width());
                match index {
                0 => {
                    ui.label(RichText::new(tr!("Game install")).strong());
                    ui.label(self.state.game_dir.as_deref().map_or(tr!("Not configured").into(), |path| path.display().to_string()));
                    if ui.button(tr!("Choose install folder…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_folder() { let result = settings::set_path(&mut self.state, &self.state_file, Setting::GameDir, Some(path)); self.apply_setting(result); } }
                }
                1 => {
                    ui.label(RichText::new(tr!("Proton / Wine prefix")).strong());
                    ui.label(self.state.prefix.as_deref().map_or(tr!("Not configured").into(), |path| path.display().to_string()));
                    if ui.button(tr!("Choose prefix…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_folder() { let result = settings::set_path(&mut self.state, &self.state_file, Setting::Prefix, Some(path)); let ok = result.is_ok(); self.apply_setting(result); if ok { self.bootstrap_ini_mods(); } } }
                }
                _ => {
                    ui.label(RichText::new(tr!("Branch")).strong());
                    match branches::active(&self.state) {
                        Ok(branch) => {
                            ui.label(branch.name());
                            let other = branches::other(branch);
                            if ui.button(tr!("Switch to {name}", name = other.name())).on_hover_text(tr!("Each branch keeps its own install, prefix and deployed files; mods, load order and profiles are shared")).clicked() { self.switch_branch(other); }
                        }
                        Err(_) => { ui.label(RichText::new(tr!("Not a Steam install")).weak()); }
                    }
                }
                }
            });
        });
        ui.add_space(16.0);
        let mut open_stat = None;
        let warn = self.warn_color();
        let stats = stats::quick_stats(&self.state, &self.health);
        responsive_columns(ui, stats.len(), 5, 155.0, |ui, index| {
            let stat = &stats[index];
            ui.group(|ui| {
                ui.set_min_width(ui.available_width());
                ui.label(RichText::new(stat.label).small().weak());
                let value = RichText::new(&stat.value).strong();
                ui.label(if stat.attention { value.color(warn) } else { value });
                if let Some(detail) = &stat.detail { ui.label(RichText::new(detail).small().weak()); }
                if let Some(feature) = stat.goto { if ui.small_button(tr!("Open {name}", name = feature.name())).clicked() { open_stat = Some(feature); } }
            });
        });
        if let Some(feature) = open_stat { self.open(feature); }
        ui.separator();
        let theme = self.active_theme();
        let (mut refresh, mut open) = (false, None);
        section_heading(ui, tr!("Health check"), |ui| {
            ui.label(RichText::new(health::summary(&self.health)).weak());
            if ui.button(tr!("Refresh")).on_hover_text(tr!("Run every check, including reading each BA2 and comparing archive contents")).clicked() { refresh = true; }
        });
        if self.health.is_empty() { ui.label(tr!("The health check has not run yet.")); }
        egui::ScrollArea::vertical().id_salt("health-list").max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
            for finding in &self.health {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(health_color(&theme, finding.level), RichText::new(format!("[{}]", finding.level.label())).monospace().strong());
                    ui.label(RichText::new(&finding.title).strong());
                    ui.label(&finding.detail);
                    if let Some(feature) = finding.goto { if ui.small_button(tr!("Open {name}", name = feature.name())).clicked() { open = Some(feature); } }
                });
            }
        });
        if refresh { self.refresh_health(health::Scan::Full); self.notice = tr!("Health refreshed: {health}", health = health::summary(&self.health)); }
        if let Some(feature) = open { self.open(feature); }
    }
    fn dependency_bundles(&mut self, ui: &mut egui::Ui) {
        use b_for_brahmin_tui::pack_dependencies::{self, Bundle, BundleFile};
        if ui.button("Pack files and dependencies…").clicked() {
            self.pack_dependencies = Some(self.state.pack_dependencies.clone());
        }
        let Some(draft) = &mut self.pack_dependencies else { return };
        let mut save = false;
        let mut open = true;
        egui::Window::new("Mod pack dependency bundles").open(&mut open).default_width(580.0).show(ui.ctx(), |ui| {
            ui.label("Include files in every export or link them to the mods that need them.");
            let show_bundle = if ui.button("New dependency bundle").clicked() {
                let index = draft.len();
                draft.push(Bundle::default());
                Some(index)
            } else {
                None
            };
            egui::ScrollArea::vertical().max_height(460.0).show(ui, |ui| {
                let mut remove_bundle = None;
                for (index, bundle) in draft.iter_mut().enumerate() {
                    let name = if bundle.name.trim().is_empty() { "Untitled bundle" } else { bundle.name.trim() };
                    let reveal = show_bundle == Some(index);
                    let response = egui::CollapsingHeader::new(format!("{name} ({} files)", bundle.files.len()))
                        .id_salt(("pack-bundle", index))
                        .open(reveal.then_some(true))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Bundle name");
                                ui.text_edit_singleline(&mut bundle.name);
                                if ui.button("Remove bundle").clicked() { remove_bundle = Some(index); }
                            });
                            ui.checkbox(&mut bundle.always_include, "Always include in pack");
                            let mut remove_file = None;
                            for (file_index, file) in bundle.files.iter_mut().enumerate() {
                                ui.push_id(file_index, |ui| {
                                    ui.label(file.source.display().to_string());
                                    ui.horizontal(|ui| {
                                        ui.label("Install as");
                                        ui.text_edit_singleline(&mut file.destination);
                                        if ui.small_button("Remove file").clicked() { remove_file = Some(file_index); }
                                    });
                                });
                            }
                            if let Some(index) = remove_file { bundle.files.remove(index); }
                            let (pick_files, pick_folder) = ui.horizontal_wrapped(|ui| {
                                (
                                    ui.button("Add files…").clicked(),
                                    ui.button("Add all files from folder…")
                                        .on_hover_text("Adds files directly in the chosen folder")
                                        .clicked(),
                                )
                            }).inner;
                            let mut paths = Vec::new();
                            if pick_files || pick_folder {
                                let mut dialog = rfd::FileDialog::new();
                                if let Some(root) = &self.state.game_dir {
                                    dialog = dialog.set_directory(root);
                                }
                                if pick_files {
                                    paths = dialog.pick_files().unwrap_or_default();
                                } else if let Some(folder) = dialog.pick_folder() {
                                    let files = (|| -> std::io::Result<Vec<PathBuf>> {
                                        let mut files = Vec::new();
                                        for entry in std::fs::read_dir(&folder)? {
                                            let entry = entry?;
                                            if entry.file_type()?.is_file() {
                                                files.push(entry.path());
                                            }
                                        }
                                        files.sort();
                                        Ok(files)
                                    })();
                                    match files {
                                        Ok(files) if files.is_empty() => {
                                            self.notice = format!("No files found in {}.", folder.display());
                                        }
                                        Ok(files) => paths = files,
                                        Err(error) => {
                                            self.notice = format!("Could not read {}: {error}", folder.display());
                                        }
                                    }
                                }
                            }
                            for source in paths {
                                if bundle.files.iter().any(|file| file.source == source) {
                                    continue;
                                }
                                let default = self.state.game_dir.as_deref()
                                    .and_then(|root| source.strip_prefix(root).ok())
                                    .map(|path| path.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| {
                                        let name = source.file_name().unwrap_or_default().to_string_lossy();
                                        if name.eq_ignore_ascii_case("dxgi.dll") || name.eq_ignore_ascii_case("xscal.ini") {
                                            name.into_owned()
                                        } else {
                                            format!("Data/{name}")
                                        }
                                    });
                                bundle.files.push(BundleFile { source, destination: default });
                            }
                            ui.collapsing(format!("Required by {} mod(s)", bundle.consumers.len()), |ui| {
                                for entry in &self.state.mods {
                                    let mut linked = bundle.consumers.contains(&entry.name);
                                    if ui.checkbox(&mut linked, &entry.name).changed() {
                                        if linked { bundle.consumers.insert(entry.name.clone()); }
                                        else { bundle.consumers.remove(&entry.name); }
                                    }
                                }
                            });
                        });
                    if reveal {
                        response.header_response.scroll_to_me(None);
                    }
                }
                if let Some(index) = remove_bundle { draft.remove(index); }
            });
            save = ui.button("Save dependency bundles").clicked();
        });
        if save {
            match pack_dependencies::validate(draft) {
                Err(error) => self.notice = format!("{error:#}"),
                Ok(()) => {
                    let previous = std::mem::replace(&mut self.state.pack_dependencies, draft.clone());
                    if self.save() {
                        self.pack_dependencies = None;
                        self.notice = "Dependency bundles saved.".into();
                    } else {
                        self.state.pack_dependencies = previous;
                    }
                }
            }
        } else if !open {
            self.pack_dependencies = None;
        }
    }

    fn can_make_pack(&self) -> bool {
        self.pack_preview.is_none() && self.pack_publish_result.is_none() && self.pack_dependencies.is_none()
            && self.pack_preparing.is_none() && self.pack_publish.is_none()
    }

    fn mod_pack(&mut self, ui: &mut egui::Ui) {
        if self.pack_profile.as_deref().is_some_and(|name| !self.state.profiles.iter().any(|profile| profile.name.eq_ignore_ascii_case(name))) {
            self.pack_profile = None;
        }
        if !self.state.profiles.is_empty() {
            egui::ComboBox::from_id_salt("pack-profile")
                .selected_text(self.pack_profile.as_ref().map_or_else(|| "Currently enabled mods".into(), |name| format!("Profile: {name}")))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.pack_profile, None, "Currently enabled mods");
                    for profile in &self.state.profiles {
                        ui.selectable_value(&mut self.pack_profile, Some(profile.name.clone()), &profile.name);
                    }
                }).response.on_hover_text("Choose which mods and load order to include in the pack");
        }
        if ui.add_enabled(self.can_make_pack(), egui::Button::new("Publish Mod Pack…")).clicked() {
            self.open_pack_review(ui.ctx(), self.pack_profile.clone());
        }
    }

    fn open_pack_review(&mut self, ctx: &egui::Context, profile: Option<String>) {
        match publisher_export::prepare_pack_draft(&self.state, profile.as_deref()) {
            Ok(draft) => {
                let source = profile.map_or_else(|| "Currently enabled mods".into(), |name| format!("Profile: {name}"));
                self.pack_preview = Some(PackPreview { source, draft, message: None });
                self.prepare_pack_review(ctx);
            }
            Err(error) => self.notice = format!("Could not make mod pack: {error:#}"),
        }
    }

    fn pack_review_window(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;

        if let Some(task) = &self.pack_preparing {
            match task.try_recv() {
                Ok(result) => {
                    self.pack_preparing = None;
                    if let Some(preview) = &mut self.pack_preview {
                        match result {
                            Ok(review) => self.pack_review = Some(review),
                            Err(error) => preview.message = Some(format!("Publisher review failed: {error:#}")),
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.pack_preparing = None;
                    if let Some(preview) = &mut self.pack_preview { preview.message = Some("The pack review stopped.".into()); }
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            }
        }
        if let Some(task) = &self.pack_publish {
            match task.try_recv() {
                Ok(Ok(message)) => {
                    self.pack_publish_result = Some(message);
                    self.pack_publish = None;
                    self.pack_review = None;
                    self.pack_preview = None;
                }
                Ok(Err(error)) => {
                    self.pack_publish = None;
                    if let Some(preview) = &mut self.pack_preview { preview.message = Some(format!("{error:#}")); }
                }
                Err(TryRecvError::Disconnected) => {
                    self.pack_publish = None;
                    if let Some(preview) = &mut self.pack_preview { preview.message = Some("The pack publisher stopped.".into()); }
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(150)),
            }
        }
        if let Some(report) = &self.pack_publish_result {
            let mut close = false;
            egui::Window::new("Pack publish result").collapsible(false).default_width(620.0).show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    ui.add(egui::Label::new(report).selectable(true));
                });
                ui.horizontal(|ui| {
                    if ui.button("Copy Result").clicked() {
                        ctx.copy_text(report.clone());
                    }
                    close = ui.button("Done").clicked();
                });
            });
            if close {
                self.pack_publish_result = None;
            }
            return;
        }
        let Some(preview) = &mut self.pack_preview else { return };
        let checking = self.pack_preparing.is_some();
        let publishing = self.pack_publish.is_some();
        let mut publish = false;
        let mut close = false;
        let mut refresh = false;
        let mut save = false;
        egui::Window::new("Review mod pack").collapsible(false).default_width(650.0).show(ctx, |ui| {
            ui.strong(&preview.source);
            if checking { ui.label("Checking local files and the current Proton release…"); }
            if publishing { ui.label("Publishing your pack. The first publish also builds the Linux and Windows installers."); }
            if let Some(message) = &preview.message { ui.label(message); }
            if let Some(review) = &self.pack_review {
                if review.no_changes {
                    ui.strong("No changes to publish.");
                } else if review.metadata_only {
                    ui.strong("Release metadata changed.");
                }
                ui.label(format!(
                    "{} payloads to upload ({}) · {} reused · {} install paths removed",
                    review.uploads, library::format_size(review.upload_bytes), review.reused, review.removed.len()
                ));
                if review.staging_bytes != 0 {
                    ui.label(format!("Local staging: {}", library::format_size(review.staging_bytes)));
                }
            }
            ui.horizontal_wrapped(|ui| {
                if let Some(review) = &self.pack_review {
                    if !review.no_changes {
                        publish = ui.add_enabled(
                            !checking && !publishing && review.files.iter().all(|(_, approval)| approval.unwrap_or(true)),
                            egui::Button::new("Publish Pack"),
                        ).clicked();
                    }
                }
                if self.pack_review.is_none() && preview.message.is_some() {
                    refresh = ui.add_enabled(!checking && !publishing, egui::Button::new("Retry Review")).clicked();
                }
                close = ui.add_enabled(!publishing, egui::Button::new("Close")).clicked();
            });
            ui.collapsing("Advanced", |ui| {
                save = ui.add_enabled(!publishing, egui::Button::new("Save draft…")).clicked();
                if ui.add_enabled(!checking && !publishing, egui::Button::new("Refresh Review")).clicked() {
                    refresh = true;
                }
            });
            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                if !preview.draft.mods().is_empty() {
                    egui::CollapsingHeader::new(format!("Mods in load order ({})", preview.draft.mods().len())).default_open(true).show(ui, |ui| {
                        for (name, _) in preview.draft.mods() {
                            if preview.draft.is_optional(name) {
                                ui.label(format!("{name} · Optional NSFW"));
                            } else {
                                ui.label(name);
                            }
                        }
                    });
                }
                if !preview.draft.bundles.is_empty() {
                    egui::CollapsingHeader::new("Pack dependencies").default_open(true).show(ui, |ui| {
                        for (index, (name, paths)) in preview.draft.bundles.iter().enumerate() {
                            ui.push_id(index, |ui| {
                                egui::CollapsingHeader::new(format!("{name} ({} files)", paths.len())).default_open(true).show(ui, |ui| {
                                    for path in paths { ui.label(path); }
                                });
                            });
                        }
                    });
                }
                if let Some(review) = &mut self.pack_review {
                    for path in &review.removed {
                        ui.label(format!("Remove on update · {path}"));
                    }
                    let needs_approval = review.files.iter().any(|(_, approval)| *approval == Some(false));
                    egui::CollapsingHeader::new("Install files and executable approvals").default_open(needs_approval).show(ui, |ui| {
                        if needs_approval && ui.add_enabled(!publishing, egui::Button::new("Approve Listed Executables")).clicked() {
                            for (_, approval) in &mut review.files {
                                if let Some(approved) = approval {
                                    *approved = true;
                                }
                            }
                        }
                        for (label, approval) in &mut review.files {
                            if let Some(approved) = approval {
                                ui.add_enabled(!publishing, egui::Checkbox::new(approved, label.as_str()));
                            } else {
                                ui.label(label.as_str());
                            }
                        }
                    });
                } else {
                    ui.collapsing(format!("Install files ({})", preview.draft.files.len()), |ui| {
                        for file in &preview.draft.files {
                            ui.label(format!("{} → {}/{}", file.source.display(), file.root, file.destination));
                        }
                    });
                }
            });

        });
        if save {
            if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Mod pack draft"), &["json"])
                .set_file_name(publisher_export::PACK_DRAFT_FILENAME).save_file()
            {
                preview.message = Some(match preview.draft.save(&path) {
                    Ok(()) => format!("Draft saved to {}.", path.display()),
                    Err(error) => format!("Could not save draft: {error:#}"),
                });
            }
        } else if publish {
            if let Some(review) = self.pack_review.clone() {
                preview.message = None;
                let (sender, receiver) = std::sync::mpsc::channel();
                self.pack_publish = Some(receiver);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = sender.send(review.publish());
                    ctx.request_repaint();
                });
            }
        } else if refresh {
            self.prepare_pack_review(ctx);
        } else if close {
            self.pack_preview = None;
            self.pack_review = None;
            self.pack_preparing = None;
        }
    }

    fn prepare_pack_review(&mut self, ctx: &egui::Context) {
        let Some(preview) = &mut self.pack_preview else { return };
        self.pack_review = None;
        preview.message = None;
        let (Some(seed), Some(root)) = (std::env::var_os("BRAHMIN_PACK_SIGNING_SEED"), std::env::var_os("BRAHMIN_PACK_DRIVE_ROOT")) else {
            preview.message = Some("Set BRAHMIN_PACK_SIGNING_SEED and BRAHMIN_PACK_DRIVE_ROOT to publish from Manager.".into());
            return;
        };
        let draft = match PublisherDraft::new(&preview.draft) {
            Ok(draft) => Arc::new(draft),
            Err(error) => {
                preview.message = Some(format!("Could not prepare draft for Publisher: {error:#}"));
                return;
            }
        };
        let (sender, receiver) = std::sync::mpsc::channel();
        self.pack_preparing = Some(receiver);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(PackReview::prepare(draft, seed.into(), root));
            ctx.request_repaint();
        });
    }

    /// The Mods page's find box: typing jumps to the first mod named like the text (keeping the found one while it still matches),
    /// Enter or the arrows go to the next or previous match. The list stays whole; the found mod is highlighted and scrolled to.
    fn mod_find_bar(&mut self, ui: &mut egui::Ui) {
        let names: Vec<&str> = self.state.mods.iter().map(|entry| entry.name.as_str()).collect();
        let current = self.mod_found.as_deref().and_then(|found| names.iter().position(|name| *name == found));
        let warn = self.warn_color();
        let mut target = None;
        ui.horizontal_wrapped(|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut self.mod_find).id(egui::Id::unique("mod-find")).hint_text(tr!("Find a mod by name")).desired_width(toolbar_field_width(ui)));
            if field.changed() { target = Some(search::find(&self.mod_find, &names, current.unwrap_or(0), true)); }
            let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if entered { field.request_focus(); }
            let searching = !self.mod_find.trim().is_empty();
            if ui.add_enabled(searching, egui::Button::new("▲")).on_hover_text(tr!("Previous match")).clicked() { target = Some(search::find_next(&self.mod_find, &names, current.unwrap_or(0), false)); }
            if ui.add_enabled(searching, egui::Button::new("▼")).on_hover_text(tr!("Next match (Enter)")).clicked() || (entered && searching) { target = Some(match current { Some(at) => search::find_next(&self.mod_find, &names, at, true), None => search::find(&self.mod_find, &names, 0, true) }); }
            if searching && current.is_none() && target.is_none() { ui.label(RichText::new(tr!("No mod is named like that")).color(warn)); }
        });
        if let Some(found) = target {
            self.mod_found = found.map(|at| names[at].to_string());
            self.scroll_to_found = found.is_some();
        }
    }
    fn mods(&mut self, ui: &mut egui::Ui) {
        enum Request { Action(OrderAction, usize), Drop { from: usize, to: usize } }
        section_heading(ui, tr!("Mods"), |_| ());
        ui.ctx().request_repaint_after(library::MOD_SIZE_REFRESH_INTERVAL);
        if !self.downloads.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(downloads::summary(&self.downloads)).strong());
                if ui.button(tr!("Import downloads")).clicked() { self.notice = match downloads::import_all(&mut self.state, &self.state_file) { Ok(imports) => imports.summary(), Err(error) => format!("{error:#}") }; self.refresh_health(health::Scan::Cheap); }
                if ui.button(tr!("Skip them")).clicked() { self.notice = match downloads::skip_all(&mut self.state, &self.state_file) { Ok(message) => message, Err(error) => format!("{error:#}") }; self.refresh_health(health::Scan::Cheap); }
            });
        }
        let mut close_details = false;
        if let Some(found) = &self.mod_details {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| { ui.strong(tr!("Mod details")); if ui.small_button(tr!("Close")).clicked() { close_details = true; } });
                for line in found.lines() { ui.label(line); }
            });
        }
        if close_details { self.mod_details = None; }
        let mut request: Option<Request> = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!("Rescan library")).clicked() { self.scan_mod_library(); }
            if ui.button(tr!("Refresh sizes")).clicked() { self.mod_sizes.clear(); }
            if ui.button(tr!("Import mod folder…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_folder() { if let Err(error) = self.import_folder(&path) { self.notice = tr!("Import failed: {error}", error = format!("{error:#}")); } } }
            ui.menu_button(tr!("Import standalone…"), |ui| {
                let mut path = None;
                if ui.button(tr!("File…")).clicked() { ui.close(); path = rfd::FileDialog::new().pick_file(); }
                if ui.button(tr!("Folder…")).clicked() { ui.close(); path = rfd::FileDialog::new().pick_folder(); }
                if let Some(path) = path {
                    match library::import_standalone(&mut self.state, &self.state_file, &path) {
                        Ok(added) => self.after_add(added),
                        Err(error) => self.notice = tr!("Import failed: {error}", error = format!("{error:#}")),
                    }
                }
            });
        });
        control_group(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.add(primary_button(ui, if self.state.deployment_pending { tr!("Apply queued changes / deploy") } else { tr!("Deploy enabled mods") })).clicked() { if let Err(error) = self.deploy() { self.notice = tr!("Deploy failed: {error}", error = format!("{error:#}")); } }
                if ui.button(tr!("Undeploy tracked files")).clicked() { if let Err(error) = self.undeploy() { self.notice = tr!("Undeploy failed: {error}", error = format!("{error:#}")); } }
                ui.label(if self.state.virtual_mode { tr!("Virtual mode: symlinks") } else { tr!("Mode: copy files") });
            });
        });
        self.dependency_bundles(ui);
        self.mod_pack(ui);
        ui.collapsing("Advanced import and export", |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Export INI and manual install guide…").on_hover_text(tr!("Write Fallout76Custom.ini with the real archive names instead of the short aliases, and an install guide, into a folder. Give both to another player with a zip of your mod library")).clicked() {
                    if let Some(folder) = rfd::FileDialog::new().set_title(tr!("Folder for the sharing export")).pick_folder() { self.export_for_sharing(&folder); }
                }
                if ui.button(tr!("Export mod list…")).on_hover_text(tr!("Save the names, order, enabled state and groups of your mods to a JSON file")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Mod list"), &["json"]).set_file_name("f76-modlist.json").save_file() { self.export_list(&path); }
                }
                if ui.button(tr!("Import mod list…")).on_hover_text(tr!("Apply a saved mod list: enabled mods, load order and groups. Mods it does not list are disabled")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Mod list"), &["json"]).pick_file() { self.import_list(&path); }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            for action in OrderAction::ALL {
                if let Placement::Toolbar = order_placement(action) { if ui.button(action.label()).on_hover_text(action.hint()).clicked() { request = Some(Request::Action(action, 0)); } }
            }
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("Add files into folder inside the mod:"));
            ui.add(egui::TextEdit::singleline(&mut self.add_into).hint_text(tr!("top level, or e.g. Meshes/Rocks")).desired_width(toolbar_field_width(ui)));
        });
        ui.small(tr!("Library: {mods_dir}", mods_dir = self.mods_dir().display()));
        ui.small(tr!("Drag the ☰ handle to reorder. The top loads first (lowest priority); the bottom loads last and wins conflicts."));
        ui.separator();
        let index_list_chars = index_file_list_line_chars_for_prefix(self.state.prefix.as_deref());
        ui.label(tr!("Fallout76Custom.ini • sResourceIndexFileList line: {index_list_chars} characters (including key)", index_list_chars));
        self.mod_find_bar(ui);
        let mut remove_index = None;
        let mut add_request: Option<(usize, Vec<PathBuf>)> = None;
        let mut replace_request: Option<(usize, bool)> = None;
        let mut details_request: Option<usize> = None;
        let mut attach_request: Option<usize> = None;
        let drag_color = color32(self.active_theme().primary);
        let source_width = (ui.available_width() * 0.2).clamp(180.0, 480.0);
        egui::ScrollArea::both().auto_shrink([false, true]).show(ui, |ui| {
            let mut changed = false;
            let mut deployment_changed = false;
            let mut handles: Vec<egui::Pos2> = Vec::new();
            let grid = egui::Grid::new("mods_grid").striped(true).show(ui, |ui| {
                ui.strong(""); ui.strong(tr!("On")); ui.strong("NSFW"); ui.strong(tr!("Load order")); ui.strong(tr!("Mod / original archive")); ui.strong(tr!("Size")); ui.strong(tr!("Group")); ui.strong(tr!("INI list")); ui.strong(tr!("Data alias")); ui.strong(tr!("Source")); ui.strong(tr!("Add files")); ui.strong(tr!("Game files")); ui.strong("Remove"); ui.end_row();
                for index in 0..self.state.mods.len() {
                    let handle = ui.add(egui::Label::new(RichText::new("☰").strong()).selectable(false).sense(egui::Sense::drag()))
                        .on_hover_cursor(egui::CursorIcon::Grab).on_hover_text(tr!("Drag to change the load order"));
                    handles.push(handle.rect.center());
                    if handle.drag_started() { self.drag_mod = Some(index); }
                    let mut enabled = self.state.mods[index].enabled;
                    if ui.checkbox(&mut enabled, "").changed() { self.state.mods[index].enabled = enabled; changed = true; deployment_changed = true; }
                    let name = self.state.mods[index].name.clone();
                    let mut nsfw = self.state.nsfw_mods.contains(&name);
                    if ui.checkbox(&mut nsfw, "").on_hover_text("Optional NSFW content in mod packs").changed() {
                        if nsfw { self.state.nsfw_mods.insert(name); }
                        else { self.state.nsfw_mods.remove(&name); }
                        changed = true;
                    }
                    ui.horizontal(|ui| {
                        ui.label(format!("{}", self.state.mods[index].load_order));
                        for action in OrderAction::ALL {
                            if let Placement::Row = order_placement(action) { if ui.small_button(row_button_text(action)).on_hover_text(action.hint()).clicked() { request = Some(Request::Action(action, index)); } }
                        }
                    });
                    let hover = match bundles::bundle_of(&self.state, &self.state.mods[index].name) { Some(bundle) => tr!("In the bundle {name}. Click for details", name = bundle.name).to_string(), None => tr!("Click for what this mod contains and overrides").to_string() };
                    let found = self.mod_found.as_deref() == Some(self.state.mods[index].name.as_str());
                    let name_text = if found { RichText::new(&self.state.mods[index].name).strong().background_color(ui.visuals().selection.bg_fill) } else { RichText::new(&self.state.mods[index].name) };
                    let link = ui.link(name_text).on_hover_text(hover);
                    if link.clicked() { details_request = Some(index); }
                    if found && self.scroll_to_found { link.scroll_to_me(Some(egui::Align::Center)); self.scroll_to_found = false; }
                    let source = self.state.mods[index].source.clone();
                    let size = self.mod_sizes.mod_size(&self.state, &self.state.mods[index]);
                    let label = ui.label(size.map(library::format_size).unwrap_or_else(|| "—".into()));
                    if let Some(bytes) = size { label.on_hover_text(format!("{bytes} B")); }
                    let mut group = self.state.mods[index].group.clone().unwrap_or_default();
                    egui::ComboBox::from_id_salt(("mod-group", index)).selected_text(if group.is_empty() { tr!("Ungrouped") } else { &group }).show_ui(ui, |ui| {
                        ui.selectable_value(&mut group, String::new(), tr!("Ungrouped"));
                        for known in &self.state.groups { ui.selectable_value(&mut group, known.clone(), known); }
                    });
                    let new_group = if group.is_empty() { None } else { Some(group.clone()) };
                    if new_group != self.state.mods[index].group { self.state.mods[index].group = new_group; changed = true; }
                    if is_ba2_file(&self.state.mods[index].source) {
                        let mut list = self.state.mods[index].archive_list;
                        egui::ComboBox::from_id_salt(("ba2-list", index)).selected_text(archive_list_key(list)).show_ui(ui, |ui| {
                            ui.selectable_value(&mut list, ArchiveList::Index, "sResourceIndexFileList");
                            ui.selectable_value(&mut list, ArchiveList::Archive2, "sResourceArchive2List");
                        });
                        if list != self.state.mods[index].archive_list { self.state.mods[index].archive_list = list; changed = true; deployment_changed = true; }
                    } else { ui.label("—"); }
                    ui.label(ba2_alias_for(&self.state.mods, index).unwrap_or_else(|| "—".into()));
                    let source_path = source.display().to_string();
                    ui.add_sized([source_width, 0.0], egui::Label::new(&source_path).truncate())
                        .on_hover_text(source_path);
                    if self.state.mods[index].source.is_dir() {
                        ui.horizontal(|ui| {
                            if ui.small_button(tr!("Files…")).on_hover_text(tr!("Copy files into this mod, into the folder typed above")).clicked() { if let Some(files) = rfd::FileDialog::new().pick_files() { add_request = Some((index, files)); } }
                            if ui.small_button(tr!("Folder…")).on_hover_text(tr!("Copy a folder's files into this mod, keeping its layout, into the folder typed above")).clicked() { if let Some(folder) = rfd::FileDialog::new().pick_folder() { add_request = Some((index, vec![folder])); } }
                        });
                    } else { ui.label("—"); }
                    let mut may_replace = self.state.may_replace_game_files(&self.state.mods[index].name);
                    let attached_count = attached::of(&self.state, &self.state.mods[index].name).len();
                    ui.horizontal(|ui| {
                        let label = if attached_count == 0 { tr!("Attach…").to_string() } else { tr!("Attached ({count})…", count = attached_count).to_string() };
                        if ui.small_button(label).on_hover_text(tr!("Choose files or folders from the library's attachment folder")).clicked() { attach_request = Some(index); }
                        if ui.checkbox(&mut may_replace, tr!("may replace")).on_hover_text(tr!("Let this mod replace files the game shipped. The game's file is backed up first (with the Steam build id) and put back when you undeploy or disable the mod")).changed() { replace_request = Some((index, may_replace)); }
                    });
                    ui.horizontal(|ui| {
                        if self.pending_remove.as_deref() == Some(self.state.mods[index].name.as_str()) {
                            if ui.small_button(RichText::new(tr!("Confirm delete")).color(self.warn_color())).clicked() { remove_index = Some(index); }
                            if ui.small_button(tr!("Cancel")).clicked() { self.pending_remove = None; }
                        } else if ui.small_button(tr!("Delete…")).on_hover_text(tr!("Disable the mod, take it out of the game and move it and its attached files into the Trash. Settings > Empty the Trash frees the space")).clicked() {
                            self.pending_remove = Some(self.state.mods[index].name.clone());
                        }
                    });
                    ui.end_row();
                }
            });
            let row_centers: Vec<f32> = handles.iter().map(|point| point.y).collect();
            self.row_handles = handles;
            if let Some(from) = self.drag_mod {
                let ctx = ui.ctx().clone();
                ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                ctx.request_repaint();
                let released = ctx.input(|input| input.pointer.any_released());
                let cancelled = ctx.input(|input| input.key_pressed(egui::Key::Escape));
                match ctx.pointer_interact_pos().filter(|_| !cancelled && !row_centers.is_empty()) {
                    Some(pointer) => {
                        let slot = modorder::drop_slot(&row_centers, pointer.y);
                        let target = modorder::drop_target(from, slot);
                        let half_row = if row_centers.len() > 1 { (row_centers[1] - row_centers[0]) / 2.0 } else { 12.0 };
                        let line_y = if slot == 0 { row_centers[0] - half_row } else { row_centers[slot - 1] + half_row };
                        ui.painter().hline(grid.response.rect.x_range(), line_y, egui::Stroke::new(2.0_f32, drag_color));
                        let name = self.state.mods.get(from).map(|entry| entry.name.clone()).unwrap_or_default();
                        egui::Area::new(egui::Id::unique("mod-drag-ghost")).order(egui::Order::Tooltip).fixed_pos(pointer + egui::vec2(16.0, 12.0)).interactable(false).show(&ctx, |ui| {
                            egui::Frame::popup(ui.style()).show(ui, |ui| { ui.label(tr!("{name}  ->  load order {target}", name, target = target + 1)); });
                        });
                        let visible = ui.clip_rect();
                        if pointer.y < visible.top() + 36.0 { ui.scroll_with_delta(egui::vec2(0.0, 14.0)); } else if pointer.y > visible.bottom() - 36.0 { ui.scroll_with_delta(egui::vec2(0.0, -14.0)); }
                        if released { request = Some(Request::Drop { from, to: target }); self.drag_mod = None; }
                    }
                    None => { if released || cancelled { self.drag_mod = None; } }
                }
            }
            if changed {
                if deployment_changed { self.state.deployment_pending = true; }
                self.save();
                if deployment_changed { self.notice = tr!("Mod changes saved; use Apply queued changes / deploy when ready").into(); }
            }
        });
        if let Some(request) = request {
            let result = match request { Request::Action(action, index) => modorder::apply_to_state(&mut self.state, action, index), Request::Drop { from, to } => modorder::move_to_in_state(&mut self.state, from, to) };
            match result {
                Ok(outcome) if outcome.changed => { self.save(); self.notice = tr!("{message}; use Apply queued changes / deploy when ready", message = outcome.message); }
                Ok(outcome) => self.notice = outcome.message,
                Err(error) => self.notice = format!("{error:#}"),
            }
        }
        if let Some((index, sources)) = add_request { self.add_files(index, sources); }
        if let Some(index) = attach_request { match attached::choices(&self.state, &self.state_file, index) { Ok(choices) => self.attach = Some((index, choices)), Err(error) => self.notice = format!("{error:#}") } }
        if let Some(index) = details_request { match details::of(&self.state, index) { Ok(found) => self.mod_details = Some(found), Err(error) => self.notice = format!("{error:#}") } }
        if let Some((index, allow)) = replace_request { self.notice = library::set_replace_game_files(&mut self.state, &self.state_file, index, allow).unwrap_or_else(|error| format!("{error:#}")); }
        if let Some(index) = remove_index { self.pending_remove = None; if let Err(error) = self.remove_mod(index) { self.notice = tr!("Could not move mod to trash: {error}", error = format!("{error:#}")); } }
        ui.label(tr!("BA2 source names stay intact in f76manager-mods. Choose the INI list per archive; enabled archives deploy as short ordered symlinks and retain their order within each list."));
        if self.state.deployment_pending { ui.colored_label(self.warn_color(), tr!("Deployment changes are queued. Reorder as many mods as needed, then apply once above.")); }
    }
    fn archives(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, tr!("Archive and BA2 tools"), |_| ());
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!("Import ZIP / 7z / RAR…")).clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("Mod archives"), &["zip","7z","rar"]).pick_file() {
                    if let Err(error) = self.import_archive(&path) { self.notice = tr!("Archive import failed: {error}", error = format!("{error:#}")); }
                }
            }
            if ui.button(tr!("Import BA2…")).clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter(tr!("BA2 archives"), &["ba2"]).pick_file() {
                    if let Err(error) = self.import_ba2(&path) { self.notice = tr!("BA2 import failed: {error}", error = format!("{error:#}")); }
                }
            }
        });
        ui.separator();
        let ba2_names = self.state.mods.iter().filter(|entry| is_ba2_file(&entry.source)).map(|entry| entry.name.clone()).collect::<Vec<_>>();
        control_group(ui, |ui| {
            ui.strong(tr!("BA2 in library"));
            ui.horizontal_wrapped(|ui| {
                let mut selected = self.ba2_mod.clone().filter(|name| ba2_names.contains(name)).unwrap_or_else(|| ba2_names.first().cloned().unwrap_or_default());
                let choices: Vec<(String, String)> = ba2_names.iter().map(|name| (name.clone(), name.clone())).collect();
                if let Some(name) = search_picker(ui, "ba2-pick", if selected.is_empty() { tr!("No BA2 archives") } else { &selected }, &mut self.pick_query, &choices) { selected = name; }
                if !selected.is_empty() { self.ba2_mod = Some(selected.clone()); }
                if ui.button(tr!("Inspect")).clicked() {
                    if let Some(index) = self.state.mods.iter().position(|entry| entry.name == selected) { if let Err(error) = self.inspect_ba2(index) { self.notice = tr!("BA2 inspect failed: {error}", error = format!("{error:#}")); } }
                }
                if ui.button(tr!("Extract as loose mod")).clicked() { if let Err(error) = self.extract_selected_ba2() { self.notice = tr!("BA2 extraction failed: {error}", error = format!("{error:#}")); } }
            });
        });
        control_group(ui, |ui| {
            ui.strong(tr!("Build BA2 from loose mod"));
            ui.horizontal_wrapped(|ui| {
                let loose = self.state.mods.iter().enumerate().filter(|(_,entry)| entry.source.is_dir()).map(|(index,entry)|(index,entry.name.clone())).collect::<Vec<_>>();
                if let Some(first) = loose.first() { if !loose.iter().any(|(index,_)| *index == self.pack_mod_index) { self.pack_mod_index = first.0; } }
                let label = loose.iter().find(|(index,_)| *index == self.pack_mod_index).map(|(_,name)| name.as_str()).unwrap_or(tr!("No loose mods"));
                if let Some(index) = search_picker(ui, "pack-pick", label, &mut self.pick_query, &loose) { self.pack_mod_index = index; }
                if ui.add(primary_button(ui, tr!("Build GNRL / DX10 BA2"))).clicked() { if let Err(error) = self.pack_selected_mod(self.pack_mod_index) { self.notice = tr!("BA2 build failed: {error}", error = format!("{error:#}")); } }
            });
        });
        ui.separator();
        if let Some((name, mut text)) = self.ba2_edit.take() {
            enum Act { None, Save, Cancel }
            let mut act = Act::None;
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr!("{name} in {ba2_listed}", name, ba2_listed = self.ba2_listed.as_deref().unwrap_or_default()));
                if ui.add(primary_button(ui, tr!("Save"))).clicked() { act = Act::Save; }
                if ui.button(tr!("Cancel")).clicked() { act = Act::Cancel; }
            });
            egui::ScrollArea::vertical().id_salt("ba2-edit").max_height(380.0).show(ui, |ui| { ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY).desired_rows(18)); });
            self.ba2_edit = Some((name, text));
            match act {
                Act::None => {}
                Act::Save => if let Err(error) = self.save_ba2_text() { self.notice = tr!("BA2 edit failed: {error}", error = format!("{error:#}")); },
                Act::Cancel => { self.ba2_edit = None; self.notice = tr!("Edit cancelled; the archive is unchanged").into(); }
            }
            ui.separator();
        }
        if let Some(playing) = self.audio.now_playing().map(str::to_string) {
            ui.horizontal_wrapped(|ui| { ui.label(tr!("Playing {playing}", playing)); if ui.button(tr!("Stop")).clicked() { self.audio.stop(); self.notice = tr!("Stopped {playing}", playing); } });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        if let Some((name, image)) = &self.ba2_preview {
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                ui.strong(name.as_str()); ui.label(&image.description);
                ui.selectable_value(&mut self.preview_view, preview::View::Color, tr!("Color")); ui.selectable_value(&mut self.preview_view, preview::View::Alpha, tr!("Alpha"));
                if ui.button(tr!("Close")).clicked() { close = true; }
            });
            if self.preview_texture.as_ref().is_none_or(|(view, _)| *view != self.preview_view) {
                let pixels = egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.view_rgba(self.preview_view));
                self.preview_texture = Some((self.preview_view, ui.ctx().load_texture("ba2-preview", pixels, egui::TextureOptions::LINEAR)));
            }
            if let Some((_, texture)) = &self.preview_texture {
                let scale = (preview_extent(ui) / image.width.max(image.height) as f32).min(4.0);
                ui.vertical_centered(|ui| {
                    ui.image((texture.id(), egui::vec2(image.width as f32 * scale, image.height as f32 * scale)));
                });
            }
            if close { self.ba2_preview = None; self.preview_texture = None; }
            ui.separator();
        }
        if let Some((name, mesh, camera)) = &mut self.ba2_mesh {
            let mut close = false;
            ui.horizontal_wrapped(|ui| {
                ui.strong(name.as_str()); ui.label(&mesh.description);
                if ui.button(tr!("Reset view")).clicked() { *camera = mesh::Camera::default(); }
                if ui.button(tr!("Close")).clicked() { close = true; }
            });
            if self.mesh_texture.as_ref().is_none_or(|(drawn, _)| drawn != camera) {
                let image = mesh.render(*camera, 480, 480);
                let pixels = egui::ColorImage::from_rgba_unmultiplied([480, 480], &image.rgba);
                self.mesh_texture = Some((*camera, ui.ctx().load_texture("ba2-mesh", pixels, egui::TextureOptions::LINEAR)));
            }
            if let Some((_, texture)) = &self.mesh_texture {
                let side = preview_extent(ui);
                let response = ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((texture.id(), egui::vec2(side, side))).sense(egui::Sense::drag()))
                }).inner.on_hover_text(tr!("Drag to turn, scroll to zoom"));
                let drag = response.drag_delta();
                if drag != egui::Vec2::ZERO { *camera = camera.turned(drag.x * 0.5, drag.y * 0.5); }
                if response.hovered() { let scroll = ui.input(|input| input.smooth_scroll_delta.y); if scroll != 0.0 { *camera = camera.zoomed((scroll / 200.0).exp()); } }
            }
            if close { self.ba2_mesh = None; self.mesh_texture = None; }
            ui.separator();
        }
        if let Some((name, animation, camera, started, paused)) = &mut self.ba2_anim {
            let mut close = false;
            let frame = animation.frame_at(paused.unwrap_or_else(|| started.elapsed().as_secs_f32()));
            ui.horizontal_wrapped(|ui| {
                ui.strong(name.as_str()); ui.label(&animation.description); ui.label(tr!("frame {frame}/{frame_count}", frame = frame + 1, frame_count = animation.frame_count()));
                if ui.button(if paused.is_some() { tr!("Play") } else { tr!("Pause") }).clicked() {
                    match paused.take() { Some(at) => *started = std::time::Instant::now() - std::time::Duration::from_secs_f32(at), None => *paused = Some(started.elapsed().as_secs_f32()) }
                }
                if ui.button(tr!("Reset view")).clicked() { *camera = mesh::Camera::default(); }
                if ui.button(tr!("Close")).clicked() { close = true; }
            });
            if self.anim_texture.as_ref().is_none_or(|(drawn, _)| *drawn != (*camera, frame)) {
                let image = animation.render(frame, *camera, 480, 480);
                let pixels = egui::ColorImage::from_rgba_unmultiplied([480, 480], &image.rgba);
                self.anim_texture = Some(((*camera, frame), ui.ctx().load_texture("ba2-anim", pixels, egui::TextureOptions::LINEAR)));
            }
            if let Some((_, texture)) = &self.anim_texture {
                let side = preview_extent(ui);
                let response = ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((texture.id(), egui::vec2(side, side))).sense(egui::Sense::drag()))
                }).inner.on_hover_text(tr!("Drag to turn, scroll to zoom"));
                let drag = response.drag_delta();
                if drag != egui::Vec2::ZERO { *camera = camera.turned(drag.x * 0.5, drag.y * 0.5); }
                if response.hovered() { let scroll = ui.input(|input| input.smooth_scroll_delta.y); if scroll != 0.0 { *camera = camera.zoomed((scroll / 200.0).exp()); } }
            }
            if paused.is_none() && animation.frame_count() > 1 { ui.ctx().request_repaint_after(std::time::Duration::from_millis(33)); }
            if close { self.ba2_anim = None; self.anim_texture = None; }
            ui.separator();
        }
        ui.label(match &self.ba2_listed { Some(name) => tr!("{count} BA2 entries in {name}; Edit opens a text file, Preview shows a texture or mesh, Play plays an animation or sound", count = self.ba2_entries.len(), name), None => tr!("{count} BA2 entries", count = self.ba2_entries.len()) });
        let mut open = None;
        let mut show = None;
        let total = self.ba2_entries.len();
        ui.horizontal_wrapped(|ui| {
            let mut query = self.ba2_filter.query().to_string();
            let field = ui.add(egui::TextEdit::singleline(&mut query).hint_text(tr!("Search the entries")).desired_width(toolbar_field_width(ui)));
            if field.changed() { self.ba2_filter.set(&query, &self.ba2_entries); }
            if self.ba2_filter.is_active() {
                ui.label(tr!("{shown} of {total}", shown = self.ba2_filter.count(total), total));
                if ui.small_button(tr!("Clear")).clicked() { self.ba2_filter.set("", &self.ba2_entries); }
            }
        });
        // only the visible rows are laid out, so archives with hundreds of thousands of entries stay smooth
        let row_height = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Monospace)) + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().id_salt("ba2-entries").max_height(430.0).auto_shrink([false, true]).show_rows(ui, row_height, self.ba2_filter.count(total), |ui, rows| {
            for name in rows.filter_map(|row| self.ba2_filter.position(row, total)).map(|at| &self.ba2_entries[at]) {
                ui.horizontal(|ui| {
                    if ba2edit::is_text_entry(name) && ui.small_button(tr!("Edit")).clicked() { open = Some(name.clone()); }
                    match preview::kind_of(name) {
                        preview::Kind::Texture | preview::Kind::Mesh => if ui.small_button(tr!("Preview")).clicked() { show = Some(name.clone()); },
                        preview::Kind::Animation => if ui.small_button(tr!("Play")).clicked() { show = Some(name.clone()); },
                        preview::Kind::Audio => if ui.small_button(tr!("Play")).clicked() { show = Some(name.clone()); },
                        preview::Kind::None => {}
                    }
                    ui.monospace(name);
                });
            }
        });
        if let Some(name) = show { if let Err(error) = self.preview_ba2_entry(&name) { self.notice = tr!("Could not preview {name}: {error}", name, error = format!("{error:#}")); } }
        if let Some(name) = open { if let Err(error) = self.open_ba2_text(&name) { self.notice = tr!("Could not open {name}: {error}", name, error = format!("{error:#}")); } }
    }
    /// Make `winner` load after the other mods of the overlap at `path`, save, and scan again.
    fn conflict_make_winner(&mut self, path: &str, winner: &str) {
        match self.conflicts.make_winner(&mut self.state, &self.state_file, Some((path, winner))) {
            Ok(outcome) => {
                self.notice = if outcome.changed { tr!("{message}. Deploy on the Mods page to apply it.", message = outcome.message) } else { outcome.message };
            }
            Err(error) => self.notice = tr!("Make winner: {error}", error = format!("{error:#}")),
        }
    }
    fn conflicts(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, tr!("Mod conflicts"), |_| ());
        let (real, harmless) = self.conflicts.counts();
        let mut promote: Option<(String, String)> = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!("Refresh analysis")).clicked() { if let Err(error) = self.refresh_conflicts() { self.notice = tr!("Conflict analysis failed: {error}", error = format!("{error:#}")); } }
        });
        ui.horizontal_wrapped(|ui| {
            for (tab, count) in [(ConflictTab::Differs, real), (ConflictTab::Identical, harmless)] {
                if ui.add(navigation_tab(self.conflicts.tab == tab, format!("{} ({count})", tab.label()))).clicked() { self.conflicts.set_tab(tab); }
            }
        });
        ui.small(tr!("The mod that loads last wins. Make winner moves that mod below the others, which affects every file they share. Identical copies never need it."));
        ui.separator();
        let rows = self.conflicts.visible().into_iter().cloned().collect::<Vec<_>>();
        if !rows.is_empty() && ui.available_width() >= 560.0 {
            split_row(ui, 0.42, |ui| {
                ui.horizontal_wrapped(|ui| { ui.strong(tr!("Status")); ui.strong(tr!("Path")); });
            }, |ui| {
                ui.strong(tr!("Mods, in load order"));
            });
        }
        egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
            for conflict in &rows {
                split_row(ui, 0.42, |ui| {
                    ui.strong(conflict.status.label());
                    ui.monospace(&conflict.path);
                }, |ui| {
                    ui.horizontal_wrapped(|ui| for name in &conflict.mods {
                        if conflict.winner.as_deref() == Some(name.as_str()) { ui.strong(tr!("{name} (wins)", name)); }
                        else {
                            ui.label(name);
                            if conflict.winner.is_some() && ui.small_button(tr!("Make winner")).on_hover_text(tr!("Load {name} after the other mods here", name)).clicked() { promote = Some((conflict.path.clone(), name.clone())); }
                        }
                    });
                    if !conflict.resolution.is_empty() {
                        ui.label(&conflict.resolution).on_hover_text(tr!("Resolution notes"));
                    }
                });
                ui.separator();
            }
        });
        if let Some((path, winner)) = promote { self.conflict_make_winner(&path, &winner); }
        if self.conflicts.all.is_empty() { ui.label(tr!("No path overlaps found. Press Refresh analysis after changing mod state.")); }
        else if rows.is_empty() { ui.label(tr!("Nothing in this view.")); }
    }
    fn bundle_result(&mut self, result: anyhow::Result<String>) {
        self.notice = match result { Ok(message) => message, Err(error) => format!("{error:#}") };
        self.mod_sizes.clear();
        self.refresh_health(health::Scan::Cheap);
    }
    fn bundles_page(&mut self, ui: &mut egui::Ui) {
        enum Do { Add(String, usize), TakeOut(String), Build(String), Files(String, Vec<PathBuf>), AskDissolve(String), Dissolve(String), Cancel }
        let mut todo = None;
        section_heading(ui, tr!("Bundles"), |_| ());
        ui.label(RichText::new(tr!("A bundle packs several loose-file mods into one shared BA2. Members are packed in load order, so a later one wins a file both have; building disables them so only the archive is deployed. Dissolving moves the archives to the Trash and turns the members back on.")).weak());
        let free: Vec<(usize, String)> = self.state.mods.iter().enumerate().filter(|(_, entry)| entry.source.is_dir() && bundles::bundle_of(&self.state, &entry.name).is_none()).map(|(index, entry)| (index, entry.name.clone())).collect();
        if self.bundle_pick.is_some_and(|pick| !free.iter().any(|(index, _)| *index == pick)) { self.bundle_pick = None; }
        let pick_text = |pick: Option<usize>| free.iter().find(|(index, _)| Some(*index) == pick).map_or(tr!("Choose a loose-file mod").to_string(), |(_, name)| name.clone());
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!("New bundle:"));
            ui.add(egui::TextEdit::singleline(&mut self.bundle_name).hint_text("name").desired_width(toolbar_field_width(ui)));
            if let Some(index) = search_picker(ui, "bundle-new-pick", &pick_text(self.bundle_pick), &mut self.pick_query, &free) { self.bundle_pick = Some(index); }
            if ui.add_enabled(self.bundle_pick.is_some() && !self.bundle_name.trim().is_empty(), egui::Button::new(tr!("Create with this mod"))).clicked() { if let Some(index) = self.bundle_pick { todo = Some(Do::Add(self.bundle_name.clone(), index)); } }
        });
        ui.separator();
        if self.state.bundles.is_empty() { ui.label(tr!("No bundles yet.")); }
        else { ui.horizontal_wrapped(|ui| { ui.add(egui::TextEdit::singleline(&mut self.bundle_query).hint_text(tr!("Search bundles and their members")).desired_width(toolbar_field_width(ui))); if !self.bundle_query.is_empty() && ui.small_button(tr!("Clear")).clicked() { self.bundle_query.clear(); } }); }
        let problems = bundles::problems(&self.state);
        let warn = self.warn_color();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for bundle in self.state.bundles.clone().into_iter().filter(|bundle| search::matches(&self.bundle_query, &format!("{} {}", bundle.name, bundle.members.join(" ")))) {
                egui::CollapsingHeader::new(RichText::new(bundle.describe()).strong()).id_salt(("bundle", bundle.name.clone())).show_background(true).default_open(true).show(ui, |ui| {
                    for member in &bundle.members {
                        let status = self.state.mods.iter().find(|entry| entry.name.eq_ignore_ascii_case(member)).map_or(tr!("missing from the library"), |entry| if entry.enabled { "enabled" } else { "disabled" });
                        split_row(ui, 0.64, |ui| {
                            ui.label(format!("{member} ({status})"));
                        }, |ui| {
                            if ui.small_button(tr!("Take out")).clicked() { todo = Some(Do::TakeOut(member.clone())); }
                        });
                    }
                    ui.horizontal(|ui| {
                        if let Some(index) = search_picker(ui, ("bundle-add", bundle.name.as_str()), tr!("Add a mod…"), &mut self.pick_query, &free) { todo = Some(Do::Add(bundle.name.clone(), index)); }
                        if ui.button(if bundle.is_built() { tr!("Rebuild") } else { tr!("Build") }).clicked() { todo = Some(Do::Build(bundle.name.clone())); }
                        if ui.button(tr!("Add files…")).on_hover_text(tr!("Copied into the bundle's own extra-files member")).clicked() { if let Some(files) = rfd::FileDialog::new().pick_files() { todo = Some(Do::Files(bundle.name.clone(), files)); } }
                        if ui.button(tr!("Add folder…")).clicked() { if let Some(folder) = rfd::FileDialog::new().pick_folder() { todo = Some(Do::Files(bundle.name.clone(), vec![folder])); } }
                        if self.pending_dissolve.as_deref() == Some(bundle.name.as_str()) {
                            if ui.button(RichText::new(tr!("Confirm dissolve")).color(warn)).clicked() { todo = Some(Do::Dissolve(bundle.name.clone())); }
                            if ui.button(tr!("Cancel")).clicked() { todo = Some(Do::Cancel); }
                        } else if ui.button(tr!("Dissolve…")).clicked() { todo = Some(Do::AskDissolve(bundle.name.clone())); }
                    });
                    if !bundle.archives.is_empty() { ui.label(RichText::new(tr!("Archives: {archives}", archives = bundle.archives.join(", "))).weak()); }
                    for problem in problems.iter().filter(|problem| problem.contains(&bundle.name)) { ui.colored_label(warn, problem); }
                });
            }
        });
        match todo {
            Some(Do::Add(name, index)) => { let result = bundles::add_member(&mut self.state, &self.state_file, &name, index); if result.is_ok() { self.bundle_pick = None; } self.bundle_result(result); }
            Some(Do::TakeOut(member)) => { let result = bundles::remove_member(&mut self.state, &self.state_file, &member); self.bundle_result(result); }
            Some(Do::Build(name)) => { let result = bundles::build(&mut self.state, &self.state_file, &name); self.bundle_result(result); }
            Some(Do::Files(name, sources)) => { let into = PathBuf::from(self.add_into.trim().trim_matches('/')); let result = bundles::add_files(&mut self.state, &self.state_file, &name, &sources, &into); self.bundle_result(result); }
            Some(Do::AskDissolve(name)) => { self.notice = tr!("Dissolve {name}? Its archives go to the Trash and its members are enabled again. Press Confirm dissolve to go ahead", name); self.pending_dissolve = Some(name); }
            Some(Do::Dissolve(name)) => { self.pending_dissolve = None; let result = bundles::dissolve(&mut self.state, &self.state_file, &name); self.bundle_result(result); }
            Some(Do::Cancel) => { self.pending_dissolve = None; self.notice = tr!("Cancelled").into(); }
            None => {}
        }
    }
    fn apply_setting(&mut self, result: anyhow::Result<String>) {
        self.notice = match result { Ok(message) => message, Err(error) => format!("{error:#}") };
        self.settings = settings::values(&self.state, &self.state_file);
        self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None;
        self.refresh_health(health::Scan::Cheap);
    }
    /// The About page: the logo beside the name and version, then the shared sections (see [`about::sections`]).
    fn walking_brahmins(&mut self, ui: &mut egui::Ui, width: f32, height: f32, about_page: bool) {
        let (_, rect) = ui.allocate_space(egui::vec2(width, height));
        if !ui.is_rect_visible(rect) { return; }
        if self.brahmin_walk.is_empty() {
            for frame in 0..about::BRAHMIN_FRAMES {
                let image = egui::ColorImage::from_rgba_unmultiplied([about::BRAHMIN_WIDTH, about::BRAHMIN_HEIGHT], about::brahmin_frame(frame));
                self.brahmin_walk.push(ui.ctx().load_texture(format!("brahmin-walk-{frame}"), image, egui::TextureOptions::LINEAR));
            }
        }
        let seconds = ui.input(|input| input.time);
        let painter = ui.painter_at(rect);
        let lanes: &[(f32, f32, f64, f64)] = if about_page {
            &[(74.0, 38.0, 0.08, 0.15), (60.0, 62.0, 0.07, 1.15)]
        } else {
            &[(44.0, 24.0, 0.25, 0.1)]
        };
        for &(size, bottom, pace, offset) in lanes {
            let (frame, position, left) = about::brahmin_step(seconds, pace, offset);
            let pos = egui::pos2(rect.left() + (width - size).max(0.0) * position, rect.top() + bottom - size / 2.0);
            let bounds = egui::Rect::from_min_size(pos, egui::vec2(size, size / 2.0));
            let uv = if left { egui::Rect { min: egui::pos2(1.0, 0.0), max: egui::pos2(0.0, 1.0) } } else {
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0))
            };
            painter.image(self.brahmin_walk[frame].id(), bounds, uv, Color32::WHITE);
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(70));
    }

    fn about_page(&mut self, ui: &mut egui::Ui) {
        let accent = color32(self.active_theme().primary);
        ui.horizontal(|ui| {
            let icon = self.logo.get_or_insert_with(|| { let data = window_icon(); ui.ctx().load_texture("app-logo", egui::ColorImage::from_rgba_unmultiplied([data.width as usize, data.height as usize], &data.rgba), egui::TextureOptions::LINEAR) });
            ui.add(egui::Image::new(&*icon).fit_to_exact_size(egui::vec2(128.0, 128.0)));
            ui.vertical(|ui| {
                ui.heading(RichText::new(about::NAME).size(28.0).color(accent));
                ui.label(tr!("B for Brahmin {version} for Linux", version = about::VERSION));
                ui.hyperlink_to(about::REPOSITORY, about::REPOSITORY);
            });
        });
        if ui.available_width() >= 115.0 { self.walking_brahmins(ui, ui.available_width(), 64.0, true); }
        ui.separator();
        section_heading(ui, tr!("Activity"), |ui| {
            if ui.button(tr!("Activity log")).clicked() { self.open(Feature::Activity); }
        });
        if self.activity.is_empty() {
            ui.label(tr!("Nothing logged yet. Deploys, imports, saves, profile loads and launches show up here."));
        } else {
            for entry in self.activity.iter().take(5) {
                let line = entry.line();
                ui.add(egui::Label::new(&line).truncate()).on_hover_text(line);
            }
        }
        ui.separator();
        let sections = about::sections(&self.state, &self.state_file, vec![(tr!("Interface"), tr!("Desktop (GUI)").into())]);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for section in sections {
                ui.label(RichText::new(section.title).heading().color(accent));
                for (label, value) in section.rows {
                    split_row(ui, 0.25, |ui| {
                        ui.label(RichText::new(label).strong());
                    }, |ui| {
                        if value.starts_with("https://") { ui.hyperlink(value); } else { ui.label(value); }
                    });
                }
                ui.add_space(8.0);
            }
        });
    }
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, tr!("Settings"), |_| ());
        if self.settings.is_empty() { self.settings = settings::values(&self.state, &self.state_file); }
        enum Do { Path(Setting, Option<PathBuf>), Run(Setting), Ask(Setting), Language(Option<i18n::Language>), Cancel }
        let mut todo = None;
        egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
            let mut group = None;
            for (setting, value) in &self.settings {
                if group != Some(setting.group()) {
                    group = Some(setting.group());
                    ui.add_space(8.0);
                    ui.label(RichText::new(setting.group().label()).heading().color(color32(self.active_theme().primary)));
                }
                split_row(ui, 0.44, |ui| {
                    ui.label(RichText::new(setting.label()).strong()).on_hover_text(setting.hint());
                    ui.label(value);
                }, |ui| {
                    ui.horizontal_wrapped(|ui| match setting {
                        Setting::GameDir | Setting::Prefix | Setting::PtsGameDir | Setting::PtsPrefix | Setting::Library => { if ui.button(tr!("Choose…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_folder() { todo = Some(Do::Path(*setting, Some(path))); } } }
                        Setting::Language => {
                            let chosen = self.state.language.as_deref().and_then(i18n::Language::from_code);
                            egui::ComboBox::from_id_salt("language").selected_text(chosen.map_or(tr!("Automatic"), |language| language.native_name())).show_ui(ui, |ui| {
                                if ui.selectable_label(chosen.is_none(), tr!("Automatic")).clicked() { todo = Some(Do::Language(None)); }
                                for language in i18n::Language::ALL { if ui.selectable_label(chosen == Some(language), language.native_name()).clicked() { todo = Some(Do::Language(Some(language))); } }
                            });
                        }
                        Setting::ModConfigs => {
                            if ui.button(tr!("Choose…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_folder() { todo = Some(Do::Path(*setting, Some(path))); } }
                            if self.state.mod_configs_dir.is_some() && ui.button(tr!("Use default")).clicked() { todo = Some(Do::Path(*setting, None)); }
                        }
                        Setting::Downloads => {
                            if ui.button(tr!("Choose…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_folder() { todo = Some(Do::Path(*setting, Some(path))); } }
                            if self.state.downloads_dir.is_some() && ui.button(tr!("Turn off")).clicked() { todo = Some(Do::Path(*setting, None)); }
                        }
                        Setting::SevenZip => {
                            if ui.button(tr!("Choose…")).clicked() { if let Some(path) = rfd::FileDialog::new().pick_file() { todo = Some(Do::Path(*setting, Some(path))); } }
                            if self.state.seven_zip.is_some() && ui.button(tr!("Find on PATH")).clicked() { todo = Some(Do::Path(*setting, None)); }
                        }
                        _ if setting.needs_confirmation() && self.pending_setting == Some(*setting) => {
                            if ui.button(RichText::new(tr!("Confirm")).color(self.warn_color())).clicked() { todo = Some(Do::Run(*setting)); }
                            if ui.button(tr!("Cancel")).clicked() { todo = Some(Do::Cancel); }
                        }
                        _ if setting.needs_confirmation() => { if ui.button(setting.label()).clicked() { todo = Some(Do::Ask(*setting)); } }
                        _ => { if ui.button(if matches!(setting, Setting::DeployMode | Setting::Branch) { tr!("Switch") } else { tr!("Run") }).clicked() { todo = Some(Do::Run(*setting)); } }
                    });
                    ui.label(RichText::new(setting.hint()).small().weak());
                });
                ui.separator();
            }
        });
        match todo {
            Some(Do::Path(setting, path)) => { let result = settings::set_path(&mut self.state, &self.state_file, setting, path); self.apply_setting(result); }
            Some(Do::Language(language)) => { let result = settings::set_language(&mut self.state, &self.state_file, language); self.apply_setting(result); }
            Some(Do::Run(setting)) => {
                self.pending_setting = None;
                let result = settings::run(&mut self.state, &self.state_file, setting);
                // another install has another prefix: the open INI editors are stale
                if setting == Setting::Branch && result.is_ok() { self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None; self.ini_text.clear(); }
                self.apply_setting(result);
            }
            Some(Do::Ask(setting)) => { self.pending_setting = Some(setting); self.notice = tr!("{setting}? {hint}. Press Confirm to go ahead", setting = setting.label(), hint = setting.hint()); }
            Some(Do::Cancel) => { self.pending_setting = None; self.notice = tr!("Cancelled").into(); }
            None => {}
        }
    }
    fn activity_page(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, tr!("Activity"), |_| ());
        ui.horizontal(|ui| {
            if ui.button(tr!("Refresh")).clicked() { self.activity = activity::recent(&self.state_file, 500); }
            ui.label(RichText::new(tr!("{activity} entries, newest first. Times are UTC.", activity = self.activity.len())).weak());
        });
        ui.separator();
        if self.activity.is_empty() { ui.label(tr!("Nothing logged yet. Deploys, imports, saves, profile loads and launches show up here.")); }
        let error = ui.visuals().error_fg_color;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (at, entry) in self.activity.iter().enumerate() {
                split_row(ui, 0.25, |ui| {
                    ui.label(RichText::new(activity::format_time(entry.at)).monospace().weak());
                    if entry.ok { ui.label(RichText::new(&entry.action).strong()); } else { ui.label(RichText::new(tr!("{action} FAILED", action = entry.action)).strong().color(error)); }
                }, |ui| {
                    ui.label(&entry.detail);
                    if !entry.items.is_empty() {
                        egui::CollapsingHeader::new(tr!("{count} detail(s)", count = entry.items.len())).id_salt(("activity-items", at)).show(ui, |ui| {
                            for line in entry.item_lines(activity::MAX_ITEMS) { ui.label(RichText::new(line).small()); }
                        });
                    }
                });
                ui.separator();
            }
        });
    }
    fn backups(&mut self, ui: &mut egui::Ui) {
        section_heading(ui, tr!("Backups"), |_| ());
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!("Refresh")).clicked() { if let Err(error) = self.load_backups() { self.notice = tr!("Could not list backups: {error}", error = format!("{error:#}")); } }
            if !self.backup_entries.is_empty() && self.pending_restore.is_none() && ui.button(tr!("Restore selected…")).clicked() { self.pending_restore = Some(self.backup_index.min(self.backup_entries.len()-1)); }
            if let Some(index) = self.pending_restore {
                if ui.button(tr!("Confirm restore")).clicked() {
                    let selected = self.backup_entries.get(index).cloned();
                    if let Some(selected) = selected { if let Err(error) = self.restore_backup(&selected) { self.notice = tr!("Restore failed: {error}", error = format!("{error:#}")); } else { self.load_backups().ok(); } }
                    self.pending_restore = None;
                }
                if ui.button(tr!("Cancel")).clicked() { self.pending_restore = None; }
            }
        });
        control_group(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let all = !self.backup_entries.is_empty() && self.backup_marked.len() == self.backup_entries.len();
                if ui.button(if all { tr!("Select none") } else { tr!("Select all") }).clicked() { self.backup_marked = if all { Default::default() } else { (0..self.backup_entries.len()).collect() }; self.confirm_delete_backups = false; }
                if self.confirm_delete_backups {
                    if ui.button(RichText::new(tr!("Delete {count} for good", count = self.backup_marked.len())).color(self.warn_color())).clicked() {
                        let paths: Vec<PathBuf> = self.backup_marked.iter().filter_map(|index| self.backup_entries.get(*index)).map(|entry| entry.path.clone()).collect();
                        match deploy::delete_backups(&self.state_file, &paths) { Ok(message) => { self.load_backups().ok(); self.notice = message; self.refresh_health(health::Scan::Cheap); } Err(error) => self.notice = format!("{error:#}") }
                        self.backup_marked.clear(); self.confirm_delete_backups = false;
                    }
                    if ui.button(tr!("Cancel")).clicked() { self.confirm_delete_backups = false; }
                } else if ui.add_enabled(!self.backup_marked.is_empty(), egui::Button::new(tr!("Delete selected ({count})", count = self.backup_marked.len()))).clicked() { self.confirm_delete_backups = true; }
                ui.label(tr!("All backups: {size}", size = library::format_size(self.backup_total)));
            });
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (index, entry) in self.backup_entries.iter().enumerate() {
                let kind = match entry.kind { BackupKind::Ini => "INI", BackupKind::Deployment => "DEPLOY" };
                ui.horizontal(|ui| {
                    let mut marked = self.backup_marked.contains(&index);
                    if ui.checkbox(&mut marked, "").changed() { if marked { self.backup_marked.insert(index); } else { self.backup_marked.remove(&index); } self.confirm_delete_backups = false; }
                    let label = egui::Button::selectable(self.backup_index == index, format!("{kind} • {}", entry.label)).wrap();
                    if ui.add_sized([ui.available_width(), ui.spacing().interact_size.y], label).clicked() { self.backup_index = index; }
                });
            }
        });
        if self.backup_entries.is_empty() { ui.label(tr!("No INI or deployment backups found.")); }
    }
    fn groups(&mut self, ui: &mut egui::Ui) {
        enum Do { Create(String), Toggle(String), Rename(String, String), Delete(String), Members(String, std::collections::BTreeSet<String>) }
        let mut todo = None;
        section_heading(ui, tr!("Mod groups"), |_| ());
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.group_name).desired_width(toolbar_field_width(ui)));
            if ui.button(tr!("Create")).clicked() { todo = Some(Do::Create(self.group_name.clone())); }
        });
        ui.separator();
        for name in self.state.groups.clone() {
            let members: Vec<_> = self.state.mods.iter().filter(|entry| entry.group.as_deref().is_some_and(|group| group.eq_ignore_ascii_case(&name))).collect();
            let enabled = members.iter().filter(|entry| entry.enabled).count();
            split_row(ui, 0.34, |ui| {
                ui.strong(&name);
                ui.label(tr!("{enabled}/{members} enabled", enabled, members = members.len()));
            }, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr!("Edit members")).clicked() { self.group_member_filter.clear(); self.group_members = Some((name.clone(), groups::members(&self.state, &name))); }
                    if ui.button(tr!("Toggle group")).clicked() { todo = Some(Do::Toggle(name.clone())); }
                    if ui.button(tr!("Rename")).clicked() { self.editing_group = Some(name.clone()); self.rename_text = name.clone(); }
                    if ui.button(tr!("Remove")).clicked() { todo = Some(Do::Delete(name.clone())); }
                });
            });
            ui.separator();
        }
        if let Some((group, selected)) = &mut self.group_members {
            section_heading(ui, group.as_str(), |_| ());
            ui.label(tr!("Mods can belong to one group. Adding a mod here moves it from its previous group."));
            ui.add(egui::TextEdit::singleline(&mut self.group_member_filter).hint_text(tr!("Search")).desired_width(f32::INFINITY));
            let query = self.group_member_filter.trim().to_lowercase();
            egui::ScrollArea::vertical().id_salt("group-members").max_height(360.0).show(ui, |ui| {
                for entry in self.state.mods.iter().filter(|entry| entry.name.to_lowercase().contains(&query)) {
                    let suffix = entry.group.as_deref().filter(|name| !name.eq_ignore_ascii_case(group));
                    let label = suffix.map_or_else(|| entry.name.clone(), |name| format!("{}  ({name})", entry.name));
                    let mut checked = selected.contains(&entry.name);
                    if ui.checkbox(&mut checked, label).changed() {
                        if checked { selected.insert(entry.name.clone()); } else { selected.remove(&entry.name); }
                    }
                }
            });
            let cancel = ui.horizontal(|ui| {
                if ui.button(tr!("Save")).clicked() { todo = Some(Do::Members(group.clone(), selected.clone())); }
                ui.button(tr!("Cancel")).clicked()
            }).inner;
            if cancel { self.group_members = None; }
        }
        if let Some(group) = self.editing_group.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("Rename {group_id} to", group_id = group)); ui.add(egui::TextEdit::singleline(&mut self.rename_text).desired_width(toolbar_field_width(ui)));
                if ui.button(tr!("Apply rename")).clicked() { todo = Some(Do::Rename(group.clone(), self.rename_text.clone())); }
                if ui.button(tr!("Cancel")).clicked() { self.editing_group = None; }
            });
        }
        if self.state.groups.is_empty() { ui.label(tr!("Create a group, then assign mods from the Mods page.")); }
        let result = match todo {
            None => return,
            Some(Do::Create(name)) => groups::create(&mut self.state, &self.state_file, &name).inspect(|_| self.group_name.clear()),
            Some(Do::Toggle(name)) => groups::toggle(&mut self.state, &self.state_file, &name),
            Some(Do::Rename(old, new)) => groups::rename(&mut self.state, &self.state_file, &old, &new).inspect(|_| self.editing_group = None),
            Some(Do::Members(group, selected)) => groups::edit_members(&mut self.state, &self.state_file, &group, &selected).inspect(|_| self.group_members = None),
            Some(Do::Delete(name)) => groups::delete(&mut self.state, &self.state_file, &name),
        };
        self.notice = result.unwrap_or_else(|error| format!("{error:#}"));
        self.refresh_health(health::Scan::Cheap);
    }
    /// Run a profile action, then do what it asks of the frontend: save, refresh the editors, redeploy.
    fn profile_do(&mut self, action: Action) -> bool {
        match profiles::perform_here(&mut self.state, &self.state_file, action) {
            Ok(done) => {
                self.save();
                if done.ini_changed { self.tweaks = None; self.tweak_prefix = None; self.pipboy = None; self.pipboy_prefix = None; self.ini_text.clear(); } // the INI changed under any open editor
                self.notice = done.message;
                if done.redeploy { if let Err(error) = self.deploy() { self.notice = tr!("{notice}. Deployment update failed: {error}", error = format!("{error:#}"), notice = self.notice); } }
                self.refresh_health(health::Scan::Cheap);
                true
            }
            Err(error) => { self.notice = format!("{error:#}"); false }
        }
    }

    fn profiles(&mut self, ui: &mut egui::Ui) {
        enum Act { Export(String), Do(ActionKind, String), AskDelete(String), CancelDelete, Rename(String, String), Branch(String, Option<launch::Branch>), CreateGroup(String, bool), Groups(String, std::collections::BTreeSet<String>) }
        section_heading(ui, tr!("Profiles"), |_| ());
        ui.label(RichText::new(tr!("A profile saves which mods are enabled and their load order, plus the tweak and Pip-Boy settings that are set in your INI files. Loading one applies all of it. Settings a profile does not list are left alone.")).weak());
        let mut act: Option<Act> = None;
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.profile_name).desired_width(toolbar_field_width(ui)).hint_text(tr!("Profile name (blank for the next free number)")));
            if ui.button(ActionKind::SaveNew.label()).clicked() { act = Some(Act::Do(ActionKind::SaveNew, self.profile_name.clone())); }
        });
        ui.separator();
        if self.state.profiles.is_empty() { ui.label(tr!("No profiles yet. Save the current setup to make one.")); }
        for profile in self.state.profiles.clone() {
            if let Some((renaming, typed)) = self.renaming_profile.as_mut().filter(|(renaming, _)| *renaming == profile.name) {
                ui.horizontal_wrapped(|ui| {
                    let field = ui.add(egui::TextEdit::singleline(typed).desired_width(toolbar_field_width(ui)));
                    let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button(tr!("Save name")).clicked() || enter { act = Some(Act::Rename(renaming.clone(), typed.clone())); }
                    if ui.button(tr!("Cancel")).clicked() { act = Some(Act::Rename(String::new(), String::new())); }
                });
                continue;
            }
            split_row(ui, 0.31, |ui| {
                ui.label(profiles::describe(&profile));
                if !profile.groups.is_empty() { ui.label(profile.groups.join(", ")); }
            }, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.confirm_profile_group.as_deref() == Some(&profile.name) {
                        ui.label(tr!("Some mods already belong to a group. Move them to the new group?"));
                        if ui.button(tr!("Confirm")).clicked() { act = Some(Act::CreateGroup(profile.name.clone(), true)); }
                        if ui.button(tr!("Cancel")).clicked() { self.confirm_profile_group = None; }
                    } else if ui.button(tr!("Create group from profile")).clicked() {
                        act = Some(Act::CreateGroup(profile.name.clone(), false));
                    }
                    if ui.button(tr!("Profile groups")).clicked() {
                        self.profile_groups = Some((profile.name.clone(), profile.groups.iter().cloned().collect()));
                    }
                    ui.menu_button("Advanced", |ui| {
                        if ui.button("Export profile for legacy catalogue…").clicked() {
                            act = Some(Act::Export(profile.name.clone()));
                            ui.close();
                        }
                    });
                    for kind in ActionKind::ALL {
                        match kind {
                            ActionKind::SaveNew => {} // the button next to the name box
                            ActionKind::Load | ActionKind::LoadModsOnly | ActionKind::Update => {
                                let hint = match kind { ActionKind::Load => tr!("Apply the mods, load order and settings"), ActionKind::LoadModsOnly => tr!("Apply only the mods and load order"), _ => tr!("Replace this profile with the current mods and settings"), };
                                if ui.button(kind.label()).on_hover_text(hint).clicked() { act = Some(Act::Do(kind, profile.name.clone())); }
                            }
                            ActionKind::Rename => { if ui.button(kind.label()).clicked() { self.renaming_profile = Some((profile.name.clone(), profile.name.clone())); } }
                            ActionKind::SetBranch => {
                                let mut chosen = profile.branch;
                                egui::ComboBox::from_id_salt(("profile-branch", profile.name.clone())).selected_text(profiles::branch_label(chosen)).show_ui(ui, |ui| {
                                    for option in [None, Some(launch::Branch::Live), Some(launch::Branch::Pts)] { ui.selectable_value(&mut chosen, option, profiles::branch_label(option)); }
                                }).response.on_hover_text(tr!("The install this profile is for. Loading or launching it switches to that install first"));
                                if chosen != profile.branch { act = Some(Act::Branch(profile.name.clone(), chosen)); }
                            }
                            ActionKind::Delete => {
                                if self.confirm_delete_profile.as_deref() == Some(profile.name.as_str()) {
                                    if ui.button(tr!("Confirm delete")).clicked() { act = Some(Act::Do(kind, profile.name.clone())); }
                                    if ui.button(tr!("Cancel")).clicked() { act = Some(Act::CancelDelete); }
                                } else if ui.button(kind.label()).clicked() { act = Some(Act::AskDelete(profile.name.clone())); }
                            }
                        }
                    }
                });
            });
            ui.separator();
        }
        if let Some((profile, selected)) = &mut self.profile_groups {
            section_heading(ui, profile.as_str(), |_| ());
            egui::ScrollArea::vertical().id_salt("profile-groups").max_height(260.0).show(ui, |ui| {
                for group in &self.state.groups {
                    let mut checked = selected.contains(group);
                    if ui.checkbox(&mut checked, group).changed() {
                        if checked { selected.insert(group.clone()); } else { selected.remove(group); }
                    }
                }
            });
            let cancel = ui.horizontal(|ui| {
                if ui.button(tr!("Save")).clicked() { act = Some(Act::Groups(profile.clone(), selected.clone())); }
                ui.button(tr!("Cancel")).clicked()
            }).inner;
            if cancel { self.profile_groups = None; }
        }
        match act {
            Some(Act::Export(name)) => {
                if let Some(path) = rfd::FileDialog::new().set_file_name(b_for_brahmin_tui::publisher_export::FILENAME).save_file() {
                    self.notice = b_for_brahmin_tui::publisher_export::export_to(&self.state, &self.state_file, &name, &path).unwrap_or_else(|error| format!("{error:#}"));
                }
            }
            Some(Act::CreateGroup(name, false)) if groups::profile_members_already_grouped(&self.state, &name) => {
                self.confirm_profile_group = Some(name);
            }
            Some(Act::CreateGroup(name, _)) => {
                self.confirm_profile_group = None;
                self.notice = groups::create_from_profile(&mut self.state, &self.state_file, &name).unwrap_or_else(|error| format!("{error:#}"));
            }
            Some(Act::Groups(name, selected)) => {
                self.notice = profiles::set_groups(&mut self.state, &self.state_file, &name, &selected)
                    .inspect(|_| self.profile_groups = None).unwrap_or_else(|error| format!("{error:#}"));
            }
            None => {}
            Some(Act::AskDelete(name)) => self.confirm_delete_profile = Some(name),
            Some(Act::CancelDelete) => self.confirm_delete_profile = None,
            Some(Act::Rename(name, typed)) => {
                // an empty name is Cancel; a failed rename keeps the field open with the error in the notice
                if name.is_empty() || self.profile_do(Action::Rename(&name, &typed)) { self.renaming_profile = None; }
            }
            Some(Act::Branch(name, branch)) => { self.profile_do(Action::SetBranch(&name, branch)); }
            Some(Act::Do(kind, name)) => {
                let typed = self.profile_name.clone();
                let action = match kind {
                    ActionKind::SaveNew => Action::SaveNew(&name),
                    ActionKind::Update => Action::Update(&name),
                    ActionKind::Rename => Action::Rename(&name, &typed),
                    ActionKind::SetBranch => Action::SetBranch(&name, profiles::next_branch(self.state.profiles.iter().find(|profile| profile.name == name).and_then(|profile| profile.branch))),
                    ActionKind::Delete => Action::Delete(&name),
                    ActionKind::Load => Action::Load { name: &name, mods_only: false },
                    ActionKind::LoadModsOnly => Action::Load { name: &name, mods_only: true },
                };
                self.confirm_delete_profile = None;
                if self.profile_do(action) && matches!(kind, ActionKind::SaveNew | ActionKind::Rename) { self.profile_name.clear(); }
            }
        }
    }
    fn ini(&mut self, ui: &mut egui::Ui) {
        control_group(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.add(navigation_tab(self.ini_is_custom, "Fallout76Custom.ini")).clicked() { self.ini_is_custom = true; self.load_ini(); }
                if ui.add(navigation_tab(!self.ini_is_custom, "Fallout76Prefs.ini")).clicked() { self.ini_is_custom = false; self.load_ini(); }
            });
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add(primary_button(ui, tr!("Save with backup"))).clicked() { self.save_ini(); }
            if ui.button(tr!("Reload")).clicked() { self.load_ini(); }
        });
        ui.separator();
        let rows = (ui.available_height() / ui.text_style_height(&egui::TextStyle::Monospace))
            .floor().max(3.0) as usize;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut self.ini_text).desired_rows(rows).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
        });
    }
    fn tweaks(&mut self, ui: &mut egui::Ui) {
        enum Act { None, Save, Reload, Preset(&'static str), Register(ArchiveList) }
        if self.state.prefix.is_none() { ui.label(tr!("Set the Proton/Wine prefix on the Dashboard first. Tweaks edit its Fallout76Custom.ini and Fallout76Prefs.ini.")); return; }
        if self.tweaks.is_none() { self.ensure_tweaks(); }
        let warn = self.warn_color();
        let backups = self.backups_dir();
        let mut category = self.tweak_category;
        let mut act = Act::None;
        let Some(session) = self.tweaks.as_mut() else { return };
        control_group(ui, |ui| {
            ui.strong(tr!("Presets:"));
            ui.horizontal_wrapped(|ui| {
                for preset in tweaks::PRESETS {
                    if ui.add(egui::Button::selectable(session.active_preset() == Some(preset.id), preset.display_name()).frame_when_inactive(true))
                        .on_hover_text(tr!("Stage every value of this preset; nothing is written until you save")).clicked()
                    {
                        act = Act::Preset(preset.id);
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            let changes = session.pending_count();
            if ui.add_enabled(session.is_dirty(), primary_button(ui, tr!("Save {changes} change(s) with backup", changes))).clicked() { act = Act::Save; }
            if ui.add_enabled(session.is_dirty(), egui::Button::new(tr!("Discard"))).clicked() { act = Act::Reload; }
            if ui.button(tr!("Reload from INI")).clicked() { act = Act::Reload; }
        });
        ui.separator();
        ui.strong(tr!("Settings"));
        ui.horizontal_wrapped(|ui| {
            for each in Category::ALL {
                if ui.add(navigation_tab(category == each, each.name())).clicked() { category = each; }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for tweak in tweaks::in_category(category) {
                let mut value = session.value(tweak.id);
                let original = value.clone();
                split_row(ui, 0.44, |ui| {
                    let label = if session.is_pending(tweak.id) { RichText::new(format!("{} *", tweak.name())).strong() } else { RichText::new(tweak.name()) };
                    ui.label(label);
                    ui.label(RichText::new(tweak.about()).weak().small());
                    if let Some(warning) = tweak.caution() { ui.label(RichText::new(warning).small().color(warn)); }
                }, |ui| {
                    match tweak.kind {
                        Kind::Toggle => { let mut on = value.as_bool(); let text = if on { tr!("On") } else { tr!("Off") }; if ui.checkbox(&mut on, text).changed() { value = Value::Bool(on); } }
                        Kind::Choice(options) => {
                            egui::ComboBox::from_id_salt(("tweak", tweak.id)).width(ui.available_width()).truncate().selected_text(tweak.display(&value)).show_ui(ui, |ui| {
                                for option in options { if ui.selectable_label(value.as_text() == *option, *option).clicked() { value = Value::choice(option); } }
                            });
                        }
                        Kind::Range { min, max, divisor, .. } => {
                            let mut number = value.as_number().clamp(min, max);
                            let mut slider = egui::Slider::new(&mut number, min..=max);
                            if divisor > 1 { slider = slider.custom_formatter(move |n, _| format!("{:.1}", n / divisor as f64)).custom_parser(move |text| text.trim().parse::<f64>().ok().map(|v| v * divisor as f64)); }
                            ui.spacing_mut().slider_width = (ui.available_width() - 88.0).max(0.0);
                            if ui.add(slider).changed() { value = Value::Number(number); }
                        }
                    }
                });
                if value != original { let _ = session.set(tweak.id, value); }
                ui.add_space(6.0);
            }
            if category == Category::Mods {
                ui.separator();
                ui.label(RichText::new(tr!("Register enabled BA2 aliases in Fallout76Custom.ini")).strong());
                ui.label(RichText::new(tr!("Deploying already does this automatically. Use these to register the aliases by hand, keeping whatever is already listed.")).weak().small());
                ui.horizontal(|ui| {
                    if ui.button("sResourceIndexFileList").clicked() { act = Act::Register(ArchiveList::Index); }
                    if ui.button("sResourceArchive2List").clicked() { act = Act::Register(ArchiveList::Archive2); }
                });
            }
        });
        let message = match act {
            Act::None => None,
            Act::Preset(id) => Some(match session.apply_preset(id) { Ok(count) => tr!("Staged {count} change(s) from the preset. Save to write them.", count), Err(error) => format!("{error:#}") }),
            Act::Save => Some(match activity::logged(&self.state_file, "Save tweaks", session.save(&backups), |summary| summary.message("option(s)")) { Ok(summary) => summary.message("option(s)"), Err(error) => tr!("Could not save tweaks: {error}", error = format!("{error:#}")) }),
            Act::Register(list) => Some(match tweaks::register_ba2_aliases(session.docs_mut(), &self.state.mods, list) { Ok(added) => tr!("Registered {added} new alias(es). Save to write them.", added), Err(error) => format!("{error:#}") }),
            Act::Reload => { if let Some(prefix) = self.state.prefix.as_deref() { session.reload(prefix); } Some(tr!("Reloaded the INI files").to_string()) }
        };
        self.tweak_category = category;
        if let Some(message) = message { self.notice = message; }
    }

    fn pipboy(&mut self, ui: &mut egui::Ui) {
        if self.state.prefix.is_none() { ui.label(tr!("Set the Proton/Wine prefix on the Dashboard first. Colors are saved in its Fallout76Custom.ini and Fallout76Prefs.ini.")); return; }
        if self.pipboy.is_none() { self.ensure_pipboy(); }
        let backups = self.backups_dir();
        let mut target = self.pipboy_target;
        let mut save = false;
        let mut discard = false;
        let Some(session) = self.pipboy.as_mut() else { return };
        section_heading(ui, tr!("Pip-Boy colors"), |_| ());
        ui.horizontal_wrapped(|ui| { for each in Target::ALL { let label = if session.is_pending(each) { format!("{} *", each.name()) } else { each.name().to_string() }; if ui.add(navigation_tab(target == each, label)).clicked() { target = each; } } });
        ui.separator();
        let color = session.color(target);
        let swatch = Color32::from_rgb(color.r, color.g, color.b);
        ui.add_space(6.0);
        split_row(ui, 0.46, |ui| {
            egui::Frame::NONE.fill(Color32::BLACK).inner_margin(18.0).corner_radius(6.0).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.colored_label(swatch, RichText::new(format!("{}  *  76  *  2102", target.name().to_uppercase())).monospace().strong().size(18.0));
                ui.colored_label(swatch, RichText::new("STATUS  SPECIAL  PERKS  INV  DATA  MAP  RADIO").monospace());
                ui.colored_label(swatch, RichText::new("HP ■■■■■■■■▫▫   AP ■■■■■■▫▫▫▫   LEVEL 76").monospace());
                ui.colored_label(swatch, RichText::new(format!("{}   RGB({}, {}, {})", color.to_hex(), color.r, color.g, color.b)).monospace().small());
            });
        }, |ui| {
            for channel in Channel::ALL {
                let (low, high) = (color.with_channel(channel, 0), color.with_channel(channel, 255));
                ui.label(channel.label());
                gradient_bar(ui, Color32::from_rgb(low.r, low.g, low.b), Color32::from_rgb(high.r, high.g, high.b));
                let mut value = color.channel(channel);
                ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(0.0);
                if ui.add(egui::Slider::new(&mut value, 0..=255)).changed() { session.set_channel(target, channel, value); }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let mut rgb = [color.r, color.g, color.b];
                ui.label(tr!("Picker"));
                if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).changed() { session.set_color(target, Rgb::new(rgb[0], rgb[1], rgb[2])); }
                ui.label(tr!("Hex"));
                let response = ui.add(egui::TextEdit::singleline(&mut self.pipboy_hex).desired_width(84.0));
                if response.lost_focus() {
                    match Rgb::parse_hex(&self.pipboy_hex) { Ok(parsed) => session.set_color(target, parsed), Err(error) => self.notice = format!("{error:#}") }
                    self.pipboy_hex = session.color(target).to_hex();
                } else if !response.has_focus() { self.pipboy_hex = color.to_hex(); }
            });
        });
        control_group(ui, |ui| {
            ui.strong(tr!("Presets"));
            ui.horizontal_wrapped(|ui| {
                for (name, preset) in pipboy::PRESETS {
                    let fill = Color32::from_rgb(preset.r, preset.g, preset.b);
                    if ui.add(egui::Button::new(RichText::new(pipboy::preset_name(name)).color(readable_on(fill))).fill(fill)).clicked() { session.set_color(target, *preset); }
                }
            });
        });
        ui.checkbox(&mut session.sync_all, tr!("Sync all colors: apply changes to the Pip-Boy, Quick-Boy and Power Armor together"));
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(session.pending_count() > 0, primary_button(ui, tr!("Save {pending_count} color(s) with backup", pending_count = session.pending_count()))).clicked() { save = true; }
            if ui.add_enabled(session.pending_count() > 0, egui::Button::new(tr!("Discard"))).clicked() { discard = true; }
        });
        ui.label(RichText::new(tr!("Written to both Fallout76Custom.ini and Fallout76Prefs.ini, because Custom.ini overrides Prefs.ini in game. Restart the game to see the change.")).weak().small());
        let message = if save { Some(match activity::logged(&self.state_file, "Save Pip-Boy colors", session.save(&backups), |summary| summary.message("color(s)")) { Ok(summary) => summary.message("color(s)"), Err(error) => tr!("Could not save colors: {error}", error = format!("{error:#}")) }) }
            else if discard { session.discard(); Some(tr!("Discarded unsaved colors").to_string()) } else { None };
        self.pipboy_target = target;
        if let Some(message) = message { self.notice = message; }
    }

    fn select_theme(&mut self, id: &str) {
        self.edit_theme = None;
        self.state.theme_id = id.to_string();
        if self.save() { self.notice = tr!("Theme: {name}", name = theme::find_or_default(&self.themes, id).name); }
    }

    fn themes_page(&mut self, ui: &mut egui::Ui) {
        let dir = theme::themes_dir(&self.state_file);
        let selected_id = self.state.active_theme_id().to_string();
        let selected = theme::find_or_default(&self.themes, &selected_id).clone();
        let mut working = self.active_theme();
        let mut changed = false;
        let mut pick: Option<String> = None;
        let mut save_new = false;
        let mut save_over = false;
        let mut delete = false;
        let mut import = false;
        let warn = self.warn_color();
        section_heading(ui, tr!("Themes"), |_| ());
        ui.label(tr!("Pick a theme, or change any color below to make your own. Changes preview live and are only kept when you save them."));
        // the list takes the page's height and a good share of its width, so every theme can be seen and picked at once
        let list_height = if ui.available_width() < 560.0 {
            220.0
        } else {
            (ui.clip_rect().bottom() - ui.cursor().top() - 48.0).max(240.0)
        };
        split_row(ui, 0.42, |ui| {
            egui::ScrollArea::vertical().id_salt("theme-list").max_height(list_height).auto_shrink([false, false]).show(ui, |ui| {
                for each in &self.themes {
                    ui.horizontal(|ui| {
                        for role in [Role::BackgroundDark, Role::Surface, Role::Primary, Role::Accent, Role::Text] {
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 24.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 3.0, solid(each.color(role), each.background));
                        }
                        let tag = if theme::is_builtin(&each.id) { "" } else { tr!(" (custom)") };
                        let label = egui::Button::selectable(each.id == selected_id, RichText::new(format!("{}{tag}", each.name)).size(17.0));
                        if ui.add_sized([ui.available_width(), 28.0], label).clicked() { pick = Some(each.id.clone()); }
                    });
                }
            });
            if ui.button(tr!("Import theme file…")).on_hover_text(tr!(".f76theme packages from the original F76Manager, or .json theme files")).clicked() { import = true; }
        }, |ui| {
            ui.horizontal(|ui| { ui.label(RichText::new(&working.name).strong()); if self.edit_theme.is_some() { ui.label(RichText::new(tr!("(unsaved changes)")).color(warn)); } });
            let label_width = ui.available_width() * 0.6;
            egui::Grid::new("theme-colors").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                for role in Role::ALL {
                    ui.add_sized([label_width, 0.0], egui::Label::new(role.label()).wrap());
                    let color = working.color(role);
                    let mut rgba = [color.r, color.g, color.b, color.a];
                    if ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed() { working.set_color(role, theme::Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3])); changed = true; }
                    ui.end_row();
                }
            });
            for problem in working.problems() { ui.label(RichText::new(problem).small().color(warn)); }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!("Name"));
                ui.add(egui::TextEdit::singleline(&mut self.theme_name).desired_width(toolbar_field_width(ui)).hint_text(working.name.clone()));
                if ui.add(primary_button(ui, tr!("Save as new theme"))).clicked() { save_new = true; }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let own = !theme::is_builtin(&selected.id);
                if ui.add_enabled(own && self.edit_theme.is_some(), egui::Button::new(tr!("Save changes"))).clicked() { save_over = true; }
                if ui.add_enabled(self.edit_theme.is_some(), egui::Button::new(tr!("Revert"))).clicked() { self.edit_theme = None; }
                if ui.add_enabled(own, egui::Button::new(tr!("Delete theme"))).clicked() { delete = true; }
            });
        });
        for warning in &self.theme_warnings { ui.label(RichText::new(warning).small().color(warn)); }

        if changed { working.name = if self.edit_theme.is_some() { working.name.clone() } else { selected.name.clone() }; self.edit_theme = Some(working.clone()); }
        let result = if let Some(id) = pick { self.select_theme(&id); None }
        else if save_new {
            Some(theme::copy_as(&dir, &working, &self.theme_name).map(|copy| (copy.id, tr!("Saved new theme"))))
        } else if save_over {
            Some(theme::save_user_theme(&dir, &working).map(|_| (working.id.clone(), tr!("Saved theme"))))
        } else if delete {
            Some(theme::delete_user_theme(&dir, &selected.id).map(|_| (theme::DEFAULT_THEME_ID.to_string(), tr!("Deleted theme"))))
        } else if import {
            rfd::FileDialog::new().add_filter(tr!("Theme files"), &["f76theme", "json"]).pick_file()
                .map(|path| theme::import_into(&dir, &path).map(|imported| (imported.id, tr!("Imported theme"))))
        } else { None };
        match result {
            Some(Ok((id, message))) => { self.reload_themes(); self.theme_name.clear(); self.select_theme(&id); self.notice = format!("{message}: {}", theme::find_or_default(&self.themes, &id).name); }
            Some(Err(error)) => self.notice = format!("{error:#}"),
            None => {}
        }
    }
}

/// egui's fonts plus, for Japanese, Korean or Chinese, a system font that has those characters (found with `fc-match`). Without one
/// the text shows as boxes, so the status line says so.
fn install_fonts(ctx: &egui::Context, language: i18n::Language) {
    let mut fonts = egui::FontDefinitions::default();
    if language.needs_cjk_font() {
        let lang = match language { i18n::Language::Japanese => "ja", i18n::Language::Korean => "ko", i18n::Language::ChineseTraditional => "zh-tw", _ => "zh-cn" };
        let file = std::process::Command::new("fc-match").args(["-f", "%{file}", &format!("sans-serif:lang={lang}")]).output().ok().filter(|output| output.status.success()).map(|output| PathBuf::from(String::from_utf8_lossy(&output.stdout).into_owned()));
        if let Some(bytes) = file.and_then(|file| fs::read(file).ok()) {
            fonts.font_data.insert("cjk".into(), egui::FontData::from_owned(bytes).into());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] { fonts.families.entry(family).or_default().push("cjk".into()); }
        }
    }
    ctx.set_fonts(fonts);
}

/// Text sizes about a fifth larger than egui's defaults, which are small on today's screens.
fn text_sizes(style: &mut egui::Style) {
    use egui::{FontFamily::{Monospace, Proportional}, FontId, TextStyle};
    style.text_styles = [(TextStyle::Small, FontId::new(12.0, Proportional)), (TextStyle::Body, FontId::new(15.5, Proportional)), (TextStyle::Button, FontId::new(15.5, Proportional)),
        (TextStyle::Monospace, FontId::new(14.5, Monospace)), (TextStyle::Heading, FontId::new(23.0, Proportional))].into();
}

struct PackPreview {
    source: String,
    draft: PackDraft,
    message: Option<String>,
}

struct PublisherDraft {
    directory: PathBuf,
}

impl PublisherDraft {
    fn new(draft: &PackDraft) -> anyhow::Result<Self> {
        use std::os::unix::fs::DirBuilderExt;

        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let directory = std::env::temp_dir().join(format!("brahmin-pack-{}-{stamp}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let staging = Self { directory };
        draft.save(&staging.path())?;
        Ok(staging)
    }

    fn path(&self) -> PathBuf {
        self.directory.join(publisher_export::PACK_DRAFT_FILENAME)
    }
}

impl Drop for PublisherDraft {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

#[derive(Clone)]
struct PackReview {
    draft: Arc<PublisherDraft>,
    review: Vec<u8>,
    files: Vec<(String, Option<bool>)>,
    seed: PathBuf,
    root: std::ffi::OsString,
    uploads: usize,
    reused: usize,
    removed: Vec<String>,
    upload_bytes: u64,
    staging_bytes: u64,
    metadata_only: bool,
    no_changes: bool,
}

#[derive(serde::Deserialize)]
struct ReviewPayload {
    manifest: ReviewManifest,
    changes: ReviewChanges,
}
#[derive(serde::Deserialize)]
struct ReviewManifest {
    files: Vec<ReviewFile>,
}
#[derive(serde::Deserialize)]
struct ReviewFile {
    root: String,
    destination: String,
    sha256: String,
}
#[derive(serde::Deserialize)]
struct ReviewChanges {
    uploads: Vec<ReviewFile>,
    reused: Vec<ReviewFile>,
    removed: Vec<ReviewFile>,
    upload_bytes: u64,
    staging_bytes: u64,
    metadata_only: bool,
    no_changes: bool,
}

fn run_pack_publisher(args: &[&std::ffi::OsStr]) -> anyhow::Result<std::process::Output> {
    for executable in ["brahmin-admin", "brahmin-admin-gui", "brahmin-admin-tui"] {
        match std::process::Command::new(executable).args(args).output() {
            Ok(output) => return Ok(output),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
    }
    anyhow::bail!("Install Brahmin Publisher 0.28.0 or newer.")
}

impl PackReview {
    fn prepare(draft: Arc<PublisherDraft>, seed: PathBuf, root: std::ffi::OsString) -> anyhow::Result<Self> {
        let draft_path = draft.path();
        let output = run_pack_publisher(&["pack-review".as_ref(), draft_path.as_os_str(), seed.as_os_str(), &root])?;
        anyhow::ensure!(output.status.success(), "Check Proton login, the pack Viewer link, signing seed, and Drive folder. This preview requires Brahmin Publisher 0.28.0 or newer.");
        let ReviewPayload { manifest, changes } = serde_json::from_slice(&output.stdout)?;
        let draft_json: serde_json::Value = serde_json::from_slice(&std::fs::read(&draft_path)?)?;
        let sources = draft_json["files"].as_array().context("draft has no source list")?;
        anyhow::ensure!(manifest.files.len() == sources.len(), "publisher file list does not match the draft");
        let uploads: std::collections::BTreeSet<_> = changes.uploads.iter().map(|file| &file.sha256).collect();
        let files = manifest.files.iter().zip(sources).map(|(file, source)| {
            let path = &file.destination;
            anyhow::ensure!(source["destination"] == path.as_str() && source["root"] == file.root.as_str(), "Publisher file does not match the draft: {path}");
            let source = source["source"].as_str().context("missing pack source")?;
            let action = if uploads.contains(&file.sha256) { "Upload" } else { "Reuse" };
            let executable = Path::new(path).extension().and_then(|ext| ext.to_str())
                .is_some_and(|ext| ["dll", "exe", "asi", "com", "bat", "cmd", "ps1"].iter().any(|kind| ext.eq_ignore_ascii_case(kind)));
            Ok((format!("{action} · {source} → {}/{}", file.root, path), executable.then_some(false)))
        }).collect::<anyhow::Result<Vec<_>>>()?;
        Ok(Self {
            draft, review: output.stdout, files, seed, root,
            uploads: changes.uploads.len(),
            reused: changes.reused.len(),
            removed: changes.removed.into_iter().map(|file| format!("{}/{}", file.root, file.destination)).collect(),
            upload_bytes: changes.upload_bytes,
            staging_bytes: changes.staging_bytes,
            metadata_only: changes.metadata_only,
            no_changes: changes.no_changes,
        })
    }

    fn publish(self) -> anyhow::Result<String> {
        let draft_path = self.draft.path();
        let path = draft_path.with_extension("reviewed.json");
        let mut file = std::fs::OpenOptions::new().create_new(true).write(true).open(&path)?;
        use std::io::Write;
        let result = (|| {
            file.write_all(&self.review)?;
            drop(file);
            let output = run_pack_publisher(&[
                "pack-publish".as_ref(), draft_path.as_os_str(), path.as_os_str(), self.seed.as_os_str(), &self.root,
            ])?;
            if !output.status.success() {
                let error = String::from_utf8_lossy(&output.stderr);
                if error.contains("Review the draft again") || error.contains("files changed since review") {
                    anyhow::bail!("The files or remote release changed. Refresh the preview before publishing.");
                }
                anyhow::bail!("Publishing failed. Check Proton and signing setup, then retry this review.");
            }
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        })();
        let _ = std::fs::remove_file(path);
        result
    }
}

fn window_icon() -> egui::IconData { eframe::icon_data::from_png_bytes(include_bytes!("../../share/icons/brahmin-gui-badge.png")).unwrap_or_default() }

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // started from a desktop menu nobody sees stderr, so a reason not to start is also shown in a dialog
    let started = (|| -> anyhow::Result<(directories::ProjectDirs, fs::File, State, bool)> {
        let data_dir = startup::project_dirs().context(tr!("user data directory unavailable"))?;
        fs::create_dir_all(data_dir.data_dir())?;
        let state_lock = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(data_dir.data_dir().join("manager.lock"))?;
        state_lock.try_lock_exclusive().context(tr!("B for Brahmin is already open; close the other GUI/TUI instance before starting this one"))?;
        let (state, existed) = b_for_brahmin_tui::load_state(&data_dir.data_dir().join("state.json"))?;
        Ok((data_dir, state_lock, state, existed))
    })();
    let (data_dir, state_lock, state, existed) = match started {
        Ok(started) => started,
        Err(error) => { rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(about::NAME).set_description(format!("{error:#}")).show(); return Err(error.into()); }
    };
    let options = eframe::NativeOptions { viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 760.0]).with_min_inner_size([760.0, 520.0]).with_drag_and_drop(true)
        // the app id matches the .desktop file so Wayland compositors show its icon; X11 takes the icon from the window itself
        .with_app_id("b-for-brahmin-gui").with_icon(window_icon()), ..Default::default() };
    eframe::run_native(about::NAME, options, Box::new(move |_cc| { let app = GuiApp::new(state_lock, &data_dir, state, existed); i18n::apply(&app.state); Ok(Box::new(app)) }))?;
    Ok(())
}
#[cfg(test)]
fn stamp() -> u128 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|value| value.as_nanos()).unwrap_or_default() }
#[cfg(test)]
mod gui_feature_tests {
    use super::*;
    use b_for_brahmin_tui::{archive, ModEntry};
    use b_for_brahmin_tui::archive::validate_archive_path;

    fn run_test_frame(
        ctx: &egui::Context,
        input: egui::RawInput,
        draw: impl FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(input, draw);
        // Headless tests inspect shapes without uploading any textures.
        output.textures_delta.clear();
        output
    }

    // ---- headless drag and drop: the real Mods page, driven with synthetic pointer events

    struct Headless { ctx: egui::Context, frame: u32 }
    impl Headless {
        fn new() -> Self { Self { ctx: egui::Context::default(), frame: 0 } }
        fn frame(&mut self, app: &mut GuiApp, events: Vec<egui::Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0))),
                time: Some(f64::from(self.frame) * 0.1),
                events,
                ..Default::default()
            };
            self.frame += 1;
            let _ = run_test_frame(&self.ctx, input, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Mods)); });
        }
    }
    fn moved(position: egui::Pos2) -> egui::Event { egui::Event::PointerMoved(position) }
    fn press(position: egui::Pos2, pressed: bool) -> egui::Event { egui::Event::PointerButton { pos: position, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE } }

    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!("b-for-brahmin-gui-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(path.join("lib")).unwrap();
            Self(path)
        }
        fn app(&self, names: &[&str]) -> GuiApp {
            let mods = names.iter().enumerate().map(|(index, name)| {
                let source = self.0.join(format!("lib/{name}.ba2"));
                fs::write(&source, b"x").unwrap();
                ModEntry { name: (*name).into(), source, enabled: true, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }
            }).collect();
            GuiApp::with_state(State { mods, ..State::default() }, self.0.join("state/state.json"), fs::File::create(self.0.join("lock")).unwrap())
        }
    }
    impl Drop for Sandbox { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
    #[test]
    fn the_archives_page_edits_a_text_entry_and_lists_the_repacked_archive() {
        let sandbox = Sandbox::new("ba2edit");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("src/Interface")).unwrap();
        fs::write(sandbox.0.join("src/Interface/Settings.ini"), "[A]\r\nx=1\r\n").unwrap();
        fs::write(sandbox.0.join("src/rock.nif"), "mesh").unwrap();
        let archive = app.mods_dir().join("Pack.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&sandbox.0.join("src"), Some(&archive), None).unwrap();
        app.state.mods.push(ModEntry { name: "Pack.ba2".into(), source: archive.clone(), enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.inspect_ba2(0).unwrap();
        let name = app.ba2_entries.iter().find(|entry| entry.ends_with("settings.ini")).unwrap().clone();
        assert!(app.open_ba2_text("rock.nif").is_err(), "only text entries open");
        app.open_ba2_text(&name).unwrap();
        let ctx = egui::Context::default();
        let _ = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Archives)); });
        assert!(app.ba2_edit.is_some(), "drawing the page keeps the open text");
        app.ba2_edit.as_mut().unwrap().1 = "[A]\nx=2\n".into();
        app.save_ba2_text().unwrap();
        assert!(app.notice.ends_with("Deploy to apply it"), "{}", app.notice);
        assert!(app.ba2_edit.is_none() && app.ba2_entries.contains(&name), "the repacked archive is listed again");
        assert_eq!(ba2edit::read_text(&archive, &name).unwrap(), "[A]\r\nx=2\r\n");
        assert!(app.state.deployment_pending);
    }

    #[test]
    fn the_archives_page_previews_a_texture_and_switches_to_its_alpha() {
        let sandbox = Sandbox::new("preview");
        let mut app = sandbox.app(&[]);
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        for (at, value) in [(4, 124u32), (12, 4), (16, 4), (28, 1), (76, 32), (80, 4)] { dds[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        dds[84..88].copy_from_slice(b"DXT1");
        dds.extend_from_slice(&[0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0]);
        fs::create_dir_all(sandbox.0.join("src/Textures")).unwrap();
        fs::write(sandbox.0.join("src/Textures/red_d.dds"), dds).unwrap();
        let archive = app.mods_dir().join("Pack - Textures.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&sandbox.0.join("src"), None, Some(&archive)).unwrap();
        app.state.mods.push(ModEntry { name: "Pack - Textures.ba2".into(), source: archive, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.inspect_ba2(0).unwrap();
        let name = app.ba2_entries[0].clone();
        app.preview_ba2_entry(&name).unwrap();
        assert!(app.notice.contains("BC1 4x4"), "{}", app.notice);
        let ctx = egui::Context::default();
        let _ = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Archives)); });
        assert_eq!(app.preview_texture.as_ref().map(|(view, _)| *view), Some(preview::View::Color), "the texture is uploaded when drawn");
        app.preview_view = preview::View::Alpha;
        let _ = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Archives)); });
        assert_eq!(app.preview_texture.as_ref().map(|(view, _)| *view), Some(preview::View::Alpha), "switching the view uploads it again");
    }

    #[test]
    fn the_archives_page_shows_a_mesh_and_dragging_turns_it() {
        let sandbox = Sandbox::new("mesh");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("src/Meshes")).unwrap();
        fs::write(sandbox.0.join("src/Meshes/tri.nif"), mesh::sample_nif(&[[0.0; 3], [10.0, 0.0, 0.0], [0.0, 0.0, 10.0]], &[[0, 1, 2]], 0.0)).unwrap();
        let archive = app.mods_dir().join("Pack - Main.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&sandbox.0.join("src"), Some(&archive), None).unwrap();
        app.state.mods.push(ModEntry { name: "Pack - Main.ba2".into(), source: archive, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.inspect_ba2(0).unwrap();
        let name = app.ba2_entries[0].clone();
        app.preview_ba2_entry(&name).unwrap();
        let ctx = egui::Context::default();
        let frame = |app: &mut GuiApp, events: Vec<egui::Event>| { let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0))), events, ..Default::default() }; let _ = run_test_frame(&ctx, input, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Archives)); }); };
        frame(&mut app, vec![]);
        assert_eq!(app.mesh_texture.as_ref().map(|(camera, _)| *camera), Some(mesh::Camera::default()), "drawn with the starting view");
        // the mesh image sits under the heading row; drag across its middle
        let start = egui::pos2(600.0, 400.0);
        frame(&mut app, vec![moved(start), press(start, true)]);
        frame(&mut app, vec![moved(start + egui::vec2(40.0, 0.0))]);
        frame(&mut app, vec![moved(start + egui::vec2(80.0, 0.0)), press(start + egui::vec2(80.0, 0.0), false)]);
        let camera = app.ba2_mesh.as_ref().unwrap().2;
        assert_ne!(camera.yaw, mesh::Camera::default().yaw, "dragging sideways turns the mesh");
    }

    #[test]
    fn the_archives_page_plays_an_hkx_with_a_pause_button() {
        let sandbox = Sandbox::new("anim");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("src/Meshes/Actors/Thing/CharacterAssets")).unwrap();
        fs::write(sandbox.0.join("src/Meshes/Actors/Thing/CharacterAssets/skeleton.hkx"), anim::sample_skeleton_tagfile()).unwrap();
        let archive = app.mods_dir().join("Pack - Main.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&sandbox.0.join("src"), Some(&archive), None).unwrap();
        app.state.mods.push(ModEntry { name: "Pack - Main.ba2".into(), source: archive, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        app.inspect_ba2(0).unwrap();
        let name = app.ba2_entries[0].clone();
        app.preview_ba2_entry(&name).unwrap();
        assert!(app.notice.contains("rest pose"), "{}", app.notice);
        let ctx = egui::Context::default();
        let _ = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Archives)); });
        assert_eq!(app.anim_texture.as_ref().map(|(drawn, _)| drawn.1), Some(0), "frame 0 is drawn");
        app.inspect_ba2(0).unwrap();
        assert!(app.ba2_anim.is_none() && app.anim_texture.is_none(), "inspecting again clears it");
    }

    #[test]
    fn the_attach_window_and_the_config_editor_draw_and_a_broken_file_is_not_saved() {
        let sandbox = Sandbox::new("attach-edit");
        let mut app = sandbox.app(&[]);
        let file = sandbox.0.join("lib/Data/x.json");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "{\"a\": 1}").unwrap();
        app.attach = Some((0, vec![attached::Choice { path: PathBuf::from("x.json"), directory: false, attached: true }]));
        app.config_edit = Some((file.clone(), configs::Kind::Json, "{\"a\": }".into()));
        app.state.profiles.push(b_for_brahmin_tui::Profile { name: "No mods".into(), enabled: Vec::new(), groups: Vec::new(), order: Vec::new(), settings: None, branch: None });
        let ctx = egui::Context::default();
        for _ in 0..2 { let _ = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::Panel::top("nav").show(ui, |ui| { let _ = &ui; }); app.attach_window(ui.ctx()); app.config_editor(ui.ctx()); }); }
        assert!(app.config_edit.is_some() && app.attach.is_some(), "both stay open until closed");
        assert_eq!(fs::read_to_string(&file).unwrap(), "{\"a\": 1}", "nothing is written by drawing");
    }

    #[test]
    fn the_theme_list_fills_the_page_with_large_rows() {
        let sandbox = Sandbox::new("theme-list");
        let mut app = sandbox.app(&[]);
        app.open(Feature::Themes);
        let ctx = egui::Context::default();
        let input = || egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))), ..Default::default() };
        let _ = run_test_frame(&ctx, input(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Themes)); });
        let output = run_test_frame(&ctx, input(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Themes)); });
        let mut texts = Vec::new();
        let mut widest_highlight: f32 = 0.0;
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::Shape::Text(text) => texts.push((text.galley.text().to_string(), text.galley.rect.height())),
                egui::Shape::Rect(rect) if rect.rect.height() >= 24.0 && rect.rect.height() <= 32.0 => widest_highlight = widest_highlight.max(rect.rect.width()),
                _ => {}
            }
        }
        for each in &app.themes { assert!(texts.iter().any(|(text, height)| text.starts_with(&each.name) && *height >= 17.0), "{} is listed in large text: {texts:?}", each.name); }
        assert!(widest_highlight >= 300.0, "the selected row spans the wide list, not a narrow corner: {widest_highlight}");
    }

    #[test]
    fn an_ini_that_is_not_text_is_not_shown_empty_and_cannot_be_saved_over() {
        let sandbox = Sandbox::new("ini-unreadable");
        let mut app = sandbox.app(&[]);
        let prefix = sandbox.0.join("prefix");
        fs::create_dir_all(prefix.join("drive_c")).unwrap();
        app.state.prefix = Some(prefix.clone());
        let path = custom_ini_path(&prefix);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"[Display]\r\nname=\xff\r\n").unwrap();
        app.ini_is_custom = true;
        app.load_ini();
        assert!(app.notice.contains("not UTF-8") && app.ini_text.is_empty(), "{}", app.notice);
        app.ini_text = "[Display]\nfGamma=1\n".into();
        app.save_ini();
        assert!(app.notice.contains("not opened successfully"), "{}", app.notice);
        assert_eq!(fs::read(&path).unwrap(), b"[Display]\r\nname=\xff\r\n", "the file is untouched");
        fs::write(&path, "[Display]\r\nfGamma=1.0\r\n").unwrap();
        app.load_ini();
        app.ini_text = app.ini_text.replace("1.0", "2.0");
        app.save_ini();
        assert_eq!(fs::read_to_string(&path).unwrap(), "[Display]\r\nfGamma=2.0\r\n", "a readable file saves as before");
    }

    #[test]
    fn a_huge_archive_listing_draws_quickly() {
        let sandbox = Sandbox::new("huge-list");
        let mut app = sandbox.app(&[]);
        app.ba2_entries = (0..300_000).map(|n| format!("sound/voice/line{n:06}.fuz")).collect();
        app.ba2_listed = Some("Voices.ba2".into());
        let ctx = egui::Context::default();
        let started = std::time::Instant::now();
        for _ in 0..3 { let _ = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Archives)); }); }
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "three frames took {:?}", started.elapsed());
    }

    #[test]
    fn the_mods_find_box_jumps_to_matching_mods_and_enter_goes_to_the_next() {
        let sandbox = Sandbox::new("find-mod");
        let (mut app, mut headless) = laid_out(&["Perk Loadout", "Better Inventory", "Clean HUD", "Better Map"], &sandbox);
        let enter = || egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        headless.ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique("mod-find")));
        headless.frame(&mut app, vec![]);
        headless.frame(&mut app, vec![egui::Event::Text("better".into())]);
        assert_eq!((app.mod_find.as_str(), app.mod_found.as_deref()), ("better", Some("Better Inventory")), "typing jumps to the first match");
        headless.frame(&mut app, vec![enter()]);
        assert_eq!(app.mod_found.as_deref(), Some("Better Map"), "Enter goes to the next match");
        headless.frame(&mut app, vec![enter()]);
        assert_eq!(app.mod_found.as_deref(), Some("Better Inventory"), "and wraps round, keeping the focus in the box");
        assert_eq!(order(&app), "Perk Loadout Better Inventory Clean HUD Better Map", "finding never reorders or hides mods");
        headless.frame(&mut app, vec![egui::Event::Text(" zzz".into())]);
        assert_eq!(app.mod_found, None, "no match clears the highlight");
    }

    fn order(app: &GuiApp) -> String { app.state.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(" ") }

    fn laid_out(names: &[&str], sandbox: &Sandbox) -> (GuiApp, Headless) {
        let mut app = sandbox.app(names);
        let mut headless = Headless::new();
        headless.frame(&mut app, vec![]);
        headless.frame(&mut app, vec![]);
        assert_eq!(app.row_handles.len(), names.len(), "one drag handle is drawn per mod");
        assert!(app.row_handles.windows(2).all(|pair| pair[1].y > pair[0].y), "rows run top to bottom: {:?}", app.row_handles);
        (app, headless)
    }
    /// Press on a row's handle, drag a little, move to `release_y`, then let go there.
    fn drag_row(headless: &mut Headless, app: &mut GuiApp, from: usize, release_y: f32) {
        let start = app.row_handles[from];
        headless.frame(app, vec![moved(start), press(start, true)]);
        headless.frame(app, vec![moved(start + egui::vec2(0.0, 10.0))]);
        let end = egui::Pos2::new(start.x, release_y);
        headless.frame(app, vec![moved(end)]);
        assert_eq!(app.drag_mod, Some(from), "the drag began on that row");
        headless.frame(app, vec![press(end, false)]);
        headless.frame(app, vec![]);
    }

    #[test]
    fn add_files_puts_files_into_the_typed_folder_and_reports_errors_in_the_notice() {
        let sandbox = Sandbox::new("add-files");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("in/Rocks")).unwrap();
        fs::write(sandbox.0.join("in/Rocks/a.txt"), "a").unwrap();
        app.import_folder(&sandbox.0.join("in/Rocks")).unwrap();
        fs::write(sandbox.0.join("pebble.nif"), "p").unwrap();
        app.add_into = "/Meshes/Small/".into();
        app.add_files(0, vec![sandbox.0.join("pebble.nif")]);
        assert!(app.notice.starts_with("Added 1 and replaced 0"), "{}", app.notice);
        assert!(sandbox.0.join("state/f76manager-mods/Rocks/Meshes/Small/pebble.nif").is_file());
        app.add_files(0, vec![]);
        assert!(app.notice.starts_with("Could not add files"), "{}", app.notice);
    }

    #[test]
    fn the_tweaks_page_notices_an_ini_edited_outside_the_manager() {
        let sandbox = Sandbox::new("ini-watch");
        let mut app = sandbox.app(&[]);
        let ini = sandbox.0.join("prefix/Documents/My Games/Fallout 76/Fallout76Custom.ini");
        fs::create_dir_all(ini.parent().unwrap()).unwrap();
        fs::write(&ini, "[Display]\r\n").unwrap();
        app.state.prefix = Some(sandbox.0.join("prefix"));
        app.open(Feature::Tweaks);
        fs::write(&ini, "[Display]\r\nbGodRays=0\r\n").unwrap();
        app.ini_checked -= b_for_brahmin_tui::ini_docs::WATCH_INTERVAL;
        app.watch_ini();
        assert!(app.notice.starts_with("The INI files changed outside the manager; tweaks were read again"), "{}", app.notice);
    }

    #[test]
    fn the_dashboard_lays_out_the_shared_quick_stats() {
        let sandbox = Sandbox::new("stats");
        let mut app = sandbox.app(&["A", "B"]);
        app.state.mods[1].enabled = false;
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0))), ..Default::default() };
        let output = run_test_frame(&ctx, input, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Dashboard)); });
        let texts: Vec<String> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some(text.galley.text().to_string()), _ => None }).collect();
        for expected in ["1 of 2 enabled", "Open Mods", "Open Groups", "Open Profiles"] { assert!(texts.iter().any(|text| text == expected), "{expected} missing from {texts:?}"); }
    }

    #[test]
    fn dropping_folders_and_files_onto_the_window_imports_them() {
        let sandbox = Sandbox::new("drop");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("drop/Rocks")).unwrap();
        fs::write(sandbox.0.join("drop/Rocks/rock.nif"), "mesh").unwrap();
        fs::write(sandbox.0.join("drop/readme.txt"), "x").unwrap();
        let ctx = egui::Context::default();
        #[derive(Debug)]
        struct DroppedPath(PathBuf);
        impl egui::DroppedFile for DroppedPath {
            fn path(&self) -> &Path { &self.0 }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                fs::read(&self.0).map_err(|error| error.to_string())
            }
        }
        let dropped = ["drop/Rocks", "drop/readme.txt"].into_iter()
            .map(|path| std::sync::Arc::new(DroppedPath(sandbox.0.join(path))) as egui::DroppedFileHandle)
            .collect();
        let _ = run_test_frame(&ctx, egui::RawInput { dropped_files: dropped, ..Default::default() }, |ui| app.handle_dropped_files(ui.ctx()));
        assert!(app.notice.starts_with("Imported Rocks. Not imported: readme.txt"), "{}", app.notice);
        assert_eq!(app.page, Feature::Mods);
        assert!(sandbox.0.join("state/f76manager-mods/Rocks/rock.nif").is_file());
        let _ = run_test_frame(&ctx, egui::RawInput { hovered_files: vec![egui::HoveredFile::default()], ..Default::default() }, |ui| app.handle_dropped_files(ui.ctx()));
        assert_eq!(app.state.mods.len(), 1, "hovering imports nothing");
    }

    #[test]
    fn the_sharing_export_reports_through_the_notice() {
        let sandbox = Sandbox::new("share");
        let mut app = sandbox.app(&["Better Inventory"]);
        app.export_for_sharing(&sandbox.0.join("out"));
        assert!(app.notice.starts_with("Sharing export failed") && app.notice.contains("Proton prefix"), "{}", app.notice);
        app.state.prefix = Some(sandbox.0.join("pfx"));
        app.export_for_sharing(&sandbox.0.join("out"));
        assert!(app.notice.starts_with("Wrote Fallout76Custom.ini and How to install.txt"), "{}", app.notice);
        assert!(fs::read_to_string(sandbox.0.join("out/Fallout76Custom.ini")).unwrap().contains("sResourceIndexFileList=Better Inventory.ba2"));
    }

    #[test]
    fn the_mod_list_exports_and_imports_through_the_notice() {
        let sandbox = Sandbox::new("modlist");
        let mut app = sandbox.app(&["A", "B"]);
        let path = sandbox.0.join("list.json");
        app.export_list(&path);
        assert!(app.notice.starts_with("Exported 2 mod(s)"), "{}", app.notice);
        app.state.mods.reverse();
        app.import_list(&path);
        assert_eq!(order(&app), "A B");
        app.import_list(&sandbox.0.join("missing.json"));
        assert!(app.notice.starts_with("Import failed"), "{}", app.notice);
    }

    #[test]
    fn switching_branches_outside_steam_explains_why() {
        let sandbox = Sandbox::new("branch");
        let mut app = sandbox.app(&[]);
        app.state.game_dir = Some(sandbox.0.join("game"));
        app.switch_branch(launch::Branch::Pts);
        assert!(app.notice.starts_with("Could not switch branch") && app.notice.contains("needs a Steam install"), "{}", app.notice);
        assert_eq!(app.state.game_dir, Some(sandbox.0.join("game")));
    }

    #[test]
    fn the_activity_page_shows_the_shared_log() {
        let sandbox = Sandbox::new("activity");
        let mut app = sandbox.app(&[]);
        app.launch_game(|_, _| Ok(()));
        app.open(Feature::Activity);
        assert_eq!(app.activity.len(), 1);
        assert!(!app.activity[0].ok && app.activity[0].action == "Launch");
        let ctx = egui::Context::default();
        let output = run_test_frame(&ctx, egui::RawInput::default(), |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Activity)); });
        let texts: Vec<String> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some(text.galley.text().to_string()), _ => None }).collect();
        assert!(texts.iter().any(|text| text == "Launch FAILED"), "{texts:?}");
    }

    #[test]
    fn dashboard_install_cards_use_the_width_and_stack_on_small_windows() {
        let sandbox = Sandbox::new("dashboard-width");
        let mut app = sandbox.app(&[]);
        for width in [390.0, 1200.0] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.0))),
                ..Default::default()
            };
            let output = run_test_frame(&ctx, input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Dashboard));
            });
            let position = |label| {
                output.shapes.iter().find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos),
                    _ => None,
                }).unwrap()
            };
            let game = position("Game install");
            let prefix = position("Proton / Wine prefix");
            if width > 500.0 {
                assert!(prefix.x - game.x > width * 0.3);
                assert!((prefix.y - game.y).abs() < 1.0);
            } else {
                assert!((prefix.x - game.x).abs() < 1.0);
                assert!(prefix.y > game.y);
            }
        }
    }

    #[test]
    fn tweak_presets_and_category_tabs_are_separate_controls() {
        let sandbox = Sandbox::new("tweak-control-groups");
        let mut app = sandbox.app(&[]);
        app.state.prefix = Some(sandbox.0.join("prefix"));
        let ctx = egui::Context::default();
        let render = |app: &mut GuiApp, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(520.0, 850.0))),
                events,
                ..Default::default()
            };
            run_test_frame(&ctx, input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Tweaks));
            })
        };
        let output = render(&mut app, vec![]);
        let position = |label| {
            output.shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            }).unwrap_or_else(|| panic!("missing control {label}"))
        };
        let preset = &tweaks::PRESETS[2];
        let preset_button = position(preset.display_name());
        let reload_button = position("Reload from INI");
        let graphics_tab = position(Category::Graphics.name());
        assert!(preset_button.y < reload_button.y && reload_button.y < graphics_tab.y);

        let click = |app: &mut GuiApp, at| {
            render(app, vec![moved(at), press(at, true)]);
            render(app, vec![press(at, false)]);
        };
        click(&mut app, preset_button);
        assert_eq!(app.tweaks.as_ref().unwrap().active_preset(), Some(preset.id));
        assert!(app.tweaks.as_ref().unwrap().is_dirty());
        click(&mut app, graphics_tab);
        assert_eq!(app.tweak_category, Category::Graphics);
        assert_eq!(app.tweaks.as_ref().unwrap().active_preset(), Some(preset.id));
    }

    #[test]
    fn in_game_tabs_display_mod_names_and_only_the_selected_config_path() {
        let sandbox = Sandbox::new("in-game");
        let mut app = sandbox.app(&[]);
        let data = sandbox.0.join("game/Data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("BetterInventoryConfig.json"), r#"{"debug": false}"#).unwrap();
        let second = data.join("ImprovedPipboyStatsConfig.json");
        fs::write(&second, r#"{"CurrentlyText":"Currently"}"#).unwrap();
        app.state.game_dir = Some(sandbox.0.join("game"));
        app.open(Feature::InGame);
        let ctx = egui::Context::default();
        let render = |app: &mut GuiApp| {
            let output = run_test_frame(&ctx, egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 850.0))),
                ..Default::default()
            }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::InGame)); });
            output.shapes.iter().filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()), _ => None
            }).collect::<Vec<_>>()
        };
        let first = data.join("BetterInventoryConfig.json");
        let texts = render(&mut app);
        for expected in ["Better Inventory", "Improved Pipboy Stats", "Invent-O-Matic Stash", "VATS Target Limb Priorities",
            "Show mod debug output", "Add setting", "Check format and values", "Full file"] {
            assert!(texts.iter().any(|text| text == expected), "{expected} missing from {texts:?}");
        }
        assert!(texts.iter().any(|text| text == &first.display().to_string()));
        assert!(!texts.iter().any(|text| text == &second.display().to_string()));
        app.config_tabs.active = Some(1);
        let texts = render(&mut app);
        assert!(texts.iter().any(|text| text == &second.display().to_string()));
        assert!(!texts.iter().any(|text| text == &first.display().to_string()));
    }

    #[test]
    fn the_about_page_shows_the_logo_and_the_shared_sections() {
        let sandbox = Sandbox::new("about");
        let mut app = sandbox.app(&[]);
        activity::record(&app.state_file, "Edit config", true, "Saved example config");
        app.open(Feature::About);
        let ctx = egui::Context::default();
        let output = run_test_frame(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1400.0))), ..Default::default() }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::About)); });
        let texts: Vec<String> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some(text.galley.text().to_string()), _ => None }).collect();
        for expected in ["ACTIVITY", "Activity log", "This build", "Version", "Built", "Where the manager keeps its files", "Credits", "Desktop (GUI)", about::UPSTREAM] { assert!(texts.iter().any(|text| text == expected), "{expected} missing from {texts:?}"); }
        assert!(app.logo.is_some(), "the logo texture is loaded");
        assert_eq!(app.brahmin_walk.len(), about::BRAHMIN_FRAMES);
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.fill_texture_id() != egui::TextureId::default())), "the logo is drawn");
    }

    #[test]
    fn the_settings_page_lays_out_every_setting_and_confirms_before_upkeep() {
        let sandbox = Sandbox::new("settings");
        let mut app = sandbox.app(&[]);
        app.open(Feature::Settings);
        let ctx = egui::Context::default();
        let output = run_test_frame(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1800.0))), ..Default::default() }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Settings)); });
        let texts: Vec<String> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some(text.galley.text().to_string()), _ => None }).collect();
        for setting in Setting::ALL { assert!(texts.iter().any(|text| text == setting.label()), "{} missing", setting.label()); }
        fs::create_dir_all(sandbox.0.join("game/Data")).unwrap();
        let result = settings::set_path(&mut app.state, &app.state_file, Setting::GameDir, Some(sandbox.0.join("game")));
        app.apply_setting(result);
        assert!(app.notice.starts_with("Game folder set to"), "{}", app.notice);
        assert!(app.settings.iter().any(|(setting, value)| *setting == Setting::GameDir && value.trim_end_matches(" (active)").ends_with("game")));
    }

    #[test]
    fn the_bundles_page_lists_bundles_and_builds_them_through_the_shared_code() {
        let sandbox = Sandbox::new("bundles");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("in/Rocks/Meshes")).unwrap();
        fs::write(sandbox.0.join("in/Rocks/Meshes/rock.nif"), "mesh").unwrap();
        app.import_folder(&sandbox.0.join("in/Rocks")).unwrap();
        let result = bundles::add_member(&mut app.state, &app.state_file, "Scenery", 0);
        app.bundle_result(result);
        assert!(app.notice.starts_with("Created the bundle Scenery and added Rocks"), "{}", app.notice);
        app.open(Feature::Bundles);
        let ctx = egui::Context::default();
        let output = run_test_frame(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0))), ..Default::default() }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Bundles)); });
        let texts: Vec<String> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some(text.galley.text().to_string()), _ => None }).collect();
        for expected in ["Scenery • 1 member(s) • not built yet", "Rocks (enabled)", "Build", "Dissolve…"] { assert!(texts.iter().any(|text| text == expected), "{expected} missing from {texts:?}"); }
        app.bundle_query = "nothing like it".into();
        let output = run_test_frame(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0))), ..Default::default() }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.bundles_page(ui)); });
        let texts: Vec<String> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some(text.galley.text().to_string()), _ => None }).collect();
        assert!(!texts.iter().any(|text| text.starts_with("Scenery •")), "the search hides bundles that do not match: {texts:?}");
        app.bundle_query = "rocks".into();
        let output = run_test_frame(&ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0))), ..Default::default() }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.bundles_page(ui)); });
        assert!(output.shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Text(text) if text.galley.text().starts_with("Scenery •"))), "a member's name finds its bundle");
        let result = bundles::build(&mut app.state, &app.state_file, "Scenery");
        app.bundle_result(result);
        assert!(app.notice.starts_with("Built the bundle Scenery"), "{}", app.notice);
    }

    #[test]
    fn the_search_picker_lists_only_matching_rows_and_reports_a_click() {
        let ctx = egui::Context::default();
        let rows: Vec<(usize, String)> = ["Big Rocks", "Pine Trees", "Rock Walls"].iter().enumerate().map(|(at, name)| (at, name.to_string())).collect();
        let mut query = "rock".to_string();
        let screen = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
        let draw = |ctx: &egui::Context, query: &mut String, events: Vec<egui::Event>| {
            let mut picked = None;
            let output = run_test_frame(ctx, egui::RawInput { screen_rect: screen, events, ..Default::default() }, |ui| {
                egui::CentralPanel::default().show(ui, |ui| { let id = ui.make_persistent_id("picker"); egui::Popup::open_id(ui.ctx(), id); picked = search_picker(ui, "picker", "Choose", query, &rows); });
            });
            let texts: Vec<(String, egui::Pos2)> = output.shapes.iter().filter_map(|clipped| match &clipped.shape { egui::Shape::Text(text) => Some((text.galley.text().to_string(), text.pos)), _ => None }).collect();
            (picked, texts)
        };
        draw(&ctx, &mut query, Vec::new());
        let (_, texts) = draw(&ctx, &mut query, Vec::new());
        let names: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
        assert!(names.contains(&"Big Rocks") && names.contains(&"Rock Walls") && !names.contains(&"Pine Trees") && names.contains(&"2 of 3"), "{names:?}");
        let at = texts.iter().find(|(text, _)| text == "Rock Walls").unwrap().1 + egui::vec2(4.0, 4.0);
        let click = vec![egui::Event::PointerMoved(at), egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }, egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }];
        let (picked, _) = draw(&ctx, &mut query, click);
        assert_eq!(picked, Some(2));
    }

    #[test]
    fn launching_a_game_outside_steam_explains_why_and_starts_nothing() {
        let sandbox = Sandbox::new("launch");
        let mut app = sandbox.app(&[]);
        fs::create_dir_all(sandbox.0.join("game/Data")).unwrap();
        app.state.game_dir = Some(sandbox.0.join("game"));
        let mut started = false;
        app.launch_game(|_, _| { started = true; Ok(()) });
        assert!(!started);
        assert!(app.notice.starts_with("Launch failed:") && app.notice.contains("not inside a Steam library"), "{}", app.notice);
    }

    #[test]
    fn dragging_a_mod_down_to_between_two_rows_reorders_the_list_and_saves_it() {
        let sandbox = Sandbox::new("drag-down");
        let (mut app, mut headless) = laid_out(&["a", "b", "c", "d"], &sandbox);
        let below_c = app.row_handles[2].y + 6.0;
        drag_row(&mut headless, &mut app, 0, below_c);
        assert_eq!(order(&app), "b c a d");
        assert_eq!(app.state.mods.iter().map(|m| m.load_order).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert_eq!(app.drag_mod, None, "the drag is over");
        assert!(app.state.deployment_pending && app.notice.contains("Moved a to load order 3"), "{}", app.notice);
        let saved: State = serde_json::from_slice(&fs::read(sandbox.0.join("state/state.json")).unwrap()).unwrap();
        assert_eq!(saved.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["b", "c", "a", "d"], "the new order was written to the state file");
    }

    #[test]
    fn dragging_to_above_the_first_row_or_below_the_last_jumps_to_the_ends() {
        let sandbox = Sandbox::new("drag-ends");
        let (mut app, mut headless) = laid_out(&["a", "b", "c", "d"], &sandbox);
        let above_first = app.row_handles[0].y - 8.0;
        drag_row(&mut headless, &mut app, 3, above_first);
        assert_eq!(order(&app), "d a b c", "dropped above the first row: to the very top");
        let below_last = app.row_handles[3].y + 40.0;
        drag_row(&mut headless, &mut app, 0, below_last);
        assert_eq!(order(&app), "a b c d", "dropped below the last row: to the very bottom");
    }

    #[test]
    fn dropping_a_mod_back_where_it_started_changes_nothing() {
        let sandbox = Sandbox::new("drag-same");
        let (mut app, mut headless) = laid_out(&["a", "b", "c"], &sandbox);
        app.state.deployment_pending = false;
        let on_itself = app.row_handles[1].y;
        drag_row(&mut headless, &mut app, 1, on_itself);
        assert_eq!(order(&app), "a b c");
        assert!(!app.state.deployment_pending, "no deployment is queued for a move that did not move anything");
        assert!(app.notice.contains("stays at load order 2"), "{}", app.notice);
    }

    #[test]
    fn escape_cancels_a_drag_without_changing_the_order() {
        let sandbox = Sandbox::new("drag-escape");
        let (mut app, mut headless) = laid_out(&["a", "b", "c"], &sandbox);
        let start = app.row_handles[0];
        headless.frame(&mut app, vec![moved(start), press(start, true)]);
        headless.frame(&mut app, vec![moved(start + egui::vec2(0.0, 10.0))]);
        let target = egui::Pos2::new(start.x, app.row_handles[2].y + 6.0);
        headless.frame(&mut app, vec![moved(target)]);
        assert_eq!(app.drag_mod, Some(0));
        let escape = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        headless.frame(&mut app, vec![escape]);
        assert_eq!(app.drag_mod, None, "the drag was cancelled");
        headless.frame(&mut app, vec![press(target, false)]);
        assert_eq!(order(&app), "a b c", "letting go after cancelling does not drop");
    }

    #[test]
    fn the_page_draws_without_a_drag_and_with_no_mods() {
        let sandbox = Sandbox::new("drag-none");
        let mut app = sandbox.app(&[]);
        let mut headless = Headless::new();
        headless.frame(&mut app, vec![]);
        assert!(app.row_handles.is_empty() && app.drag_mod.is_none());
    }

    #[test]
    fn every_ordering_action_has_a_place_and_the_row_buttons_are_distinct() {
        let mut row_texts = Vec::new();
        let mut toolbar = 0;
        for action in OrderAction::ALL {
            match order_placement(action) { Placement::Row => row_texts.push(row_button_text(action)), Placement::Toolbar => toolbar += 1 }
        }
        assert_eq!((row_texts.len(), toolbar), (4, 1), "up, down, top and end on each row; enabled-first in the toolbar");
        let unique = row_texts.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), row_texts.len(), "{row_texts:?}");
        assert!(matches!(order_placement(OrderAction::EnabledToTop), Placement::Toolbar), "an action about the whole list is not a per-row button");
    }

    #[test]
    fn every_health_level_has_a_distinct_readable_color_in_every_built_in_theme() {
        for theme in theme::builtin_themes() {
            let colors = health::Level::ALL.map(|level| health_color(&theme, level));
            for (index, color) in colors.iter().enumerate() { assert!(!colors[..index].contains(color) || theme.id == "black-white", "{} reuses a color for {:?}", theme.name, health::Level::ALL[index]); }
        }
    }

    #[test]
    fn the_navigation_offers_every_feature_the_shared_list_requires() {
        assert!(Feature::for_frontend(b_for_brahmin_tui::features::Frontend::Gui).into_iter().all(|feature| nav_features().contains(&feature)));
        assert_eq!(nav_features().len() + b_for_brahmin_tui::features::EXCEPTIONS.iter().filter(|(_, frontend, _)| *frontend == b_for_brahmin_tui::features::Frontend::Gui).count(), Feature::ALL.len());
    }

    #[test]
    fn every_theme_maps_to_readable_egui_visuals() {
        for theme in theme::builtin_themes() {
            let visuals = theme_visuals(&theme);
            assert_eq!(visuals.dark_mode, theme.is_dark(), "{}", theme.name);
            assert_eq!(visuals.panel_fill, color32(theme.background));
            assert_eq!(visuals.selection.bg_fill, color32(theme.primary));
            let panels = [visuals.panel_fill, visuals.window_fill, visuals.extreme_bg_color, visuals.faint_bg_color];
            for (what, front, minimum) in [("text", visuals.text_color(), 4.5), ("strong text", visuals.strong_text_color(), 4.5), ("weak text", visuals.weak_text_color(), 3.0),
                ("warnings", visuals.warn_fg_color, 3.0), ("errors", visuals.error_fg_color, 3.0), ("links", visuals.hyperlink_color, 3.0)] {
                for back in panels { let back = if back.a() == 255 { back } else { visuals.panel_fill }; let front = Color32::from_rgb(front.r(), front.g(), front.b()).lerp_to_gamma(back, 1.0 - f32::from(front.a()) / 255.0);
                    assert!(contrast(front, back) >= minimum, "{}: {what} {front:?} on {back:?} is {:.1}:1", theme.name, contrast(front, back)); }
            }
            let widgets = &visuals.widgets;
            for (what, state) in [("idle", &widgets.inactive), ("hovered", &widgets.hovered), ("pressed", &widgets.active), ("open", &widgets.open), ("static", &widgets.noninteractive)] {
                assert!(contrast(state.fg_stroke.color, state.bg_fill) >= 4.5, "{}: {what} widget text is {:.1}:1", theme.name, contrast(state.fg_stroke.color, state.bg_fill));
            }
            assert!(contrast(visuals.selection.stroke.color, visuals.selection.bg_fill) >= 4.5, "{}: selected text", theme.name);
            for level in health::Level::ALL { assert!(contrast(health_color(&theme, level), visuals.panel_fill) >= 3.0, "{}: {level:?} findings", theme.name); }
        }
        // a theme made unreadable on purpose still gets readable text
        let mut broken = theme::builtin_themes()[0].clone();
        for role in [theme::Role::Text, theme::Role::Warning, theme::Role::Danger, theme::Role::OnPrimary, theme::Role::BackgroundDark, theme::Role::Surface, theme::Role::SurfaceLight] { broken.set_color(role, theme::Color::rgb(5, 5, 5)); }
        let visuals = theme_visuals(&broken);
        assert!(contrast(visuals.text_color(), visuals.panel_fill) >= 4.5 && contrast(visuals.strong_text_color(), visuals.panel_fill) >= 4.5 && contrast(visuals.warn_fg_color, visuals.panel_fill) >= 3.0);
        assert!(theme::find_or_default(&theme::builtin_themes(), "red-black").is_dark());
    }

    #[test]
    fn every_symbol_the_interface_shows_exists_in_its_fonts() {
        // a character missing from the fonts is drawn as an empty box, as the old move-up and move-down arrows were
        let ctx = egui::Context::default();
        install_fonts(&ctx, i18n::Language::English);
        let _ = run_test_frame(&ctx, egui::RawInput::default(), |_| {});
        let source = include_str!("b-for-brahmin-gui.rs");
        let tests_start = source.find("#[cfg(test)]").unwrap_or(source.len());
        let mut missing: Vec<char> = source[..tests_start].chars().filter(|c| !c.is_ascii()).collect();
        missing.sort(); missing.dedup();
        missing.retain(|c| ![egui::FontId::proportional(15.0), egui::FontId::monospace(15.0)].iter().all(|font| ctx.fonts_mut(|fonts| fonts.has_glyph(font, *c))));
        assert!(missing.is_empty(), "no glyph for {missing:?}");
        for action in OrderAction::ALL { assert!(ctx.fonts_mut(|fonts| fonts.has_glyphs(&egui::FontId::proportional(15.0), row_button_text(action))), "{action:?}"); }
    }

    #[test]
    fn every_character_of_the_translations_exists_in_the_fonts() {
        // Japanese, Korean and Chinese use a system font loaded at run time (install_fonts); the others must work with egui's own
        let ctx = egui::Context::default();
        install_fonts(&ctx, i18n::Language::English);
        let _ = run_test_frame(&ctx, egui::RawInput::default(), |_| {});
        for (language, catalog) in i18n::ui_catalogs().into_iter().filter(|(language, _)| !language.needs_cjk_font()) {
            let mut missing: Vec<char> = catalog.values().flat_map(|text| text.chars()).filter(|c| !c.is_ascii()).collect();
            missing.sort(); missing.dedup();
            missing.retain(|c| !ctx.fonts_mut(|fonts| fonts.has_glyph(&egui::FontId::proportional(15.0), *c)));
            assert!(missing.is_empty(), "{language:?}: no glyph for {missing:?}");
        }
    }

    #[test]
    fn readable_text_color_flips_with_the_background() {
        assert_eq!(readable_on(Color32::BLACK), Color32::WHITE);
        assert_eq!(readable_on(Color32::WHITE), Color32::BLACK);
        assert_eq!(readable_on(Color32::from_rgb(255, 182, 66)), Color32::BLACK);
    }


    #[test]
    fn zip_and_7zip_paths_reject_traversal_and_links() {
        assert!(validate_archive_path(Path::new("Textures/armor.dds")).is_ok());
        assert!(validate_archive_path(Path::new("../escape.txt")).is_err());
        let listing = "----------\nPath = ../escape.txt\nSize = 12\nFolder = -\n\n";
        assert!(archive::parse_seven_zip_listing(listing, &archive::Limits::default()).is_err());
        let linked = "----------\nPath = data/link\nSize = 0\nFolder = -\nAttributes = lrwxrwxrwx\n\n";
        assert!(archive::parse_seven_zip_listing(linked, &archive::Limits::default()).is_err());
    }

    #[test]
    fn conflict_browser_finds_case_insensitive_loose_file_overlaps() {
        let root = std::env::temp_dir().join(format!("b-for-brahmin-gui-conflict-{}-{}", std::process::id(), stamp()));
        let one = root.join("one"); let two = root.join("two");
        fs::create_dir_all(one.join("Meshes")).unwrap(); fs::create_dir_all(two.join("meshes")).unwrap();
        fs::write(one.join("Meshes/armor.nif"), b"one").unwrap(); fs::write(two.join("meshes/ARMOR.NIF"), b"two").unwrap();
        let mods = vec![
            ModEntry { name: "First".into(), source: one, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index },
            ModEntry { name: "Second".into(), source: two, enabled: true, load_order: 2, group: None, deploy_name: None, archive_list: ArchiveList::Index },
        ];
        let conflicts = deploy::analyze_conflicts(&mods).unwrap();
        assert!(conflicts.iter().any(|item| item.mods.len() == 2 && item.mods[0] == "First" && item.mods[1] == "Second"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn make_winner_on_the_conflicts_page_reorders_saves_and_rescans() {
        let sandbox = Sandbox::new("make-winner");
        let mut app = sandbox.app(&[]);
        for (name, files) in [("First", [("Meshes/rock.nif", "aaaa"), ("same.txt", "same")]), ("Second", [("meshes/rock.nif", "bbbb"), ("SAME.txt", "same")])] {
            for (relative, body) in files { let target = sandbox.0.join("lib").join(name).join(relative); fs::create_dir_all(target.parent().unwrap()).unwrap(); fs::write(target, body).unwrap(); }
            let load_order = app.state.mods.len() + 1;
            app.state.mods.push(ModEntry { name: name.into(), source: sandbox.0.join("lib").join(name), enabled: true, load_order, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        app.refresh_conflicts().unwrap();
        assert_eq!(app.conflicts.counts(), (2, 2), "the rock overlaps differ, the same.txt ones are identical: {:?}", app.conflicts.all);
        assert!(app.notice.contains("2 conflict(s) with different contents"), "{}", app.notice);
        assert_eq!(app.conflicts.visible().len(), 2, "the Differs tab hides the harmless ones");
        let rock = app.conflicts.visible().into_iter().find(|c| c.path.starts_with("Data files")).unwrap().clone();
        assert_eq!(rock.winner.as_deref(), Some("Second"));

        let headless = Headless::new();
        for _ in 0..2 { let _ = run_test_frame(&headless.ctx, egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0))), ..Default::default() }, |ui| { egui::CentralPanel::default().show(ui, |ui| app.show(ui, Feature::Conflicts)); }); }

        app.conflict_make_winner(&rock.path, "First");
        assert_eq!(order(&app), "Second First");
        assert!(app.state.deployment_pending && app.notice.contains("Deploy on the Mods page"), "{}", app.notice);
        let after = app.conflicts.all.iter().find(|c| c.path.eq_ignore_ascii_case(&rock.path)).unwrap();
        assert_eq!(after.winner.as_deref(), Some("First"), "the page was scanned again after the move");
        let saved: State = serde_json::from_slice(&fs::read(sandbox.0.join("state/state.json")).unwrap()).unwrap();
        assert_eq!(saved.mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Second", "First"]);

        app.conflicts.set_tab(ConflictTab::Identical);
        let same = app.conflicts.current().unwrap().clone();
        app.conflict_make_winner(&same.path, "First");
        assert!(app.notice.contains("Make winner:"), "identical copies have no winner to pick: {}", app.notice);
        assert_eq!(order(&app), "Second First");
    }
}
