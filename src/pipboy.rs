//! Pip-Boy screen colors: true 24-bit RGB for the Pip-Boy, Quick-Boy and Power Armor displays, stored as 0 to 1 floats in the
//! `[Pipboy]` section of both INI files. Both frontends edit a [`PipboySession`], so the GUI sliders and the TUI bars always agree.

use crate::ini_docs::{DiskSync, IniDocs};
use crate::tweaks::SaveSummary;
use anyhow::{Context, Result};
use std::path::Path;

/// Game interface whose display color can be adjusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Standard Pip-Boy screen.
    Pipboy,
    /// Quick-Boy overlay.
    QuickBoy,
    /// Power Armor HUD.
    PowerArmor,
}
impl Target {
    /// Color targets in UI and storage index order.
    pub const ALL: [Target; 3] = [Target::Pipboy, Target::QuickBoy, Target::PowerArmor];
    /// Return the English target label.
    pub fn label(self) -> &'static str { match self { Self::Pipboy => "Pip-Boy", Self::QuickBoy => "Quick-Boy", Self::PowerArmor => "Power Armor" } }
    /// [`Target::label`] in the interface language.
    pub fn name(self) -> &'static str { crate::i18n::text(match self { Self::Pipboy => "interface_tab_pipboy", Self::QuickBoy => "interface_tab_quickboy", Self::PowerArmor => "interface_tab_pa" }, self.label()) }
    /// Return the target's slot in the session's color arrays.
    pub fn index(self) -> usize { match self { Self::Pipboy => 0, Self::QuickBoy => 1, Self::PowerArmor => 2 } }
    /// Stable name used in saved profiles.
    pub fn slug(self) -> &'static str { match self { Self::Pipboy => "pipboy", Self::QuickBoy => "quickboy", Self::PowerArmor => "power_armor" } }
    /// Find a target by its exact persisted identifier.
    pub fn from_slug(slug: &str) -> Option<Target> { Target::ALL.into_iter().find(|target| target.slug() == slug) }
    fn key_prefix(self) -> &'static str { match self { Self::Pipboy => "fPipboyEffectColor", Self::QuickBoy => "fQuickBoyEffectColor", Self::PowerArmor => "fPAEffectColor" } }
}

/// An RGB color with eight bits per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    /// Red intensity.
    pub r: u8,
    /// Green intensity.
    pub g: u8,
    /// Blue intensity.
    pub b: u8,
}
impl Rgb {
    /// Construct a color from its channel intensities.
    pub const fn new(r: u8, g: u8, b: u8) -> Self { Self { r, g, b } }
    /// The game's own default Pip-Boy green.
    pub const GAME_DEFAULT: Rgb = Rgb::new(26, 255, 128);
    /// Return the intensity of the selected channel.
    pub fn channel(self, channel: Channel) -> u8 { match channel { Channel::Red => self.r, Channel::Green => self.g, Channel::Blue => self.b } }
    /// Return a color with one channel replaced.
    pub fn with_channel(mut self, channel: Channel, value: u8) -> Self { match channel { Channel::Red => self.r = value, Channel::Green => self.g = value, Channel::Blue => self.b = value } self }
    /// Move one channel by `delta`, stopping at 0 and 255.
    pub fn nudge(self, channel: Channel, delta: i16) -> Self { self.with_channel(channel, (i16::from(self.channel(channel)) + delta).clamp(0, 255) as u8) }
    /// Closest color in the 256-color palette, for terminals without 24-bit color.
    pub fn ansi256(self) -> u8 { crate::theme::nearest_ansi256(self.r, self.g, self.b) }
    /// Format the color as uppercase #RRGGBB.
    pub fn to_hex(self) -> String { format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b) }
    /// Accepts `#1EFF00`, `1eff00` and the short `#0f8` form.
    pub fn parse_hex(text: &str) -> Result<Self> {
        let digits = text.trim().trim_start_matches('#');
        let expanded = match digits.len() { 3 => digits.chars().flat_map(|c| [c, c]).collect::<String>(), 6 => digits.to_string(), _ => anyhow::bail!("a color needs 3 or 6 hex digits, like #1EFF00") };
        let byte = |range: std::ops::Range<usize>| u8::from_str_radix(&expanded[range], 16).context("not a hex color");
        Ok(Self::new(byte(0..2)?, byte(2..4)?, byte(4..6)?))
    }
}

/// A component of an RGB color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    /// Red component.
    Red,
    /// Green component.
    Green,
    /// Blue component.
    Blue,
}
impl Channel {
    /// Channels in display order.
    pub const ALL: [Channel; 3] = [Channel::Red, Channel::Green, Channel::Blue];
    /// Return the English channel name.
    pub fn label(self) -> &'static str { match self { Self::Red => "Red", Self::Green => "Green", Self::Blue => "Blue" } }
    fn suffix(self) -> &'static str { match self { Self::Red => "R", Self::Green => "G", Self::Blue => "B" } }
}

/// Named colors offered by the editor as presets.
pub const PRESETS: &[(&str, Rgb)] = &[
    ("Classic green", Rgb::new(30, 255, 0)),
    ("Amber", Rgb::new(255, 182, 66)),
    ("Blue", Rgb::new(70, 199, 255)),
    ("White", Rgb::new(255, 255, 255)),
];

/// A [`PRESETS`] name in the interface language.
pub fn preset_name(name: &'static str) -> &'static str {
    let key = match name { "Classic green" => "preset_classic", "Amber" => "preset_amber", "Blue" => "preset_blue", "White" => "preset_white", _ => return name };
    crate::i18n::text(key, name)
}

fn to_float_text(value: u8) -> String { format!("{:.3}", f64::from(value) / 255.0) }
fn from_float(text: &str) -> Option<u8> { text.trim().parse::<f64>().ok().map(|value| (value * 255.0).round().clamp(0.0, 255.0) as u8) }

/// The color stored in the INI files for a target, or `None` when any channel is missing.
pub fn read_color(docs: &IniDocs, target: Target) -> Option<Rgb> {
    let channel = |channel: Channel| docs.merged("Pipboy", &format!("{}{}", target.key_prefix(), channel.suffix())).and_then(|text| from_float(&text));
    Some(Rgb::new(channel(Channel::Red)?, channel(Channel::Green)?, channel(Channel::Blue)?))
}

/// Write a target's color to both INI files (Custom.ini overrides Prefs.ini, so both must agree).
pub fn write_color(docs: &mut IniDocs, target: Target, color: Rgb) {
    for channel in Channel::ALL { docs.set_both("Pipboy", &format!("{}{}", target.key_prefix(), channel.suffix()), &to_float_text(color.channel(channel))); }
}

/// Editable colors staged over the game INI pair.
pub struct PipboySession {
    docs: IniDocs,
    saved: [Option<Rgb>; 3],
    staged: [Option<Rgb>; 3],
    /// When on, a change to any display is applied to all three.
    pub sync_all: bool,
}

impl PipboySession {
    /// Load the game INIs and read their current colors.
    pub fn load(prefix: &Path) -> Self { Self::from_docs(IniDocs::load(prefix)) }
    /// Start an editing session using already loaded INIs.
    pub fn from_docs(docs: IniDocs) -> Self {
        let saved = Target::ALL.map(|target| read_color(&docs, target));
        Self { docs, saved, staged: [None; 3], sync_all: false }
    }
    /// Reload the prefix's INIs and discard staged colors while preserving the synchronization option.
    pub fn reload(&mut self, prefix: &Path) { let sync_all = self.sync_all; *self = Self::load(prefix); self.sync_all = sync_all; }
    /// Borrow the INI pair used by the session.
    pub fn docs(&self) -> &IniDocs { &self.docs }

    /// The color stored in the INI files, if any.
    pub fn saved(&self, target: Target) -> Option<Rgb> { self.saved[target.index()] }
    /// What to show: the staged color, else the stored one, else the game's default green.
    pub fn color(&self, target: Target) -> Rgb { self.staged[target.index()].or(self.saved[target.index()]).unwrap_or(Rgb::GAME_DEFAULT) }
    /// Whether this target has a staged color.
    pub fn is_pending(&self, target: Target) -> bool { self.staged[target.index()].is_some() }
    /// Number of targets with staged colors.
    pub fn pending_count(&self) -> usize { self.staged.iter().flatten().count() }

    /// Stage the color for the target, or for all targets when synchronization is enabled.
    pub fn set_color(&mut self, target: Target, color: Rgb) {
        let targets: &[Target] = if self.sync_all { &Target::ALL } else { std::slice::from_ref(&target) };
        for &each in targets { self.stage(each, color); }
    }
    /// Stage an edit to one channel using the target's current editor color.
    pub fn set_channel(&mut self, target: Target, channel: Channel, value: u8) { self.set_color(target, self.color(target).with_channel(channel, value)); }
    fn stage(&mut self, target: Target, color: Rgb) {
        // choosing what is already stored clears the change, the same way tweaks behave
        self.staged[target.index()] = if self.saved[target.index()] == Some(color) { None } else { Some(color) };
    }
    /// Drop the staged colors and return to the loaded values.
    pub fn discard(&mut self) { self.staged = [None; 3]; }

    /// Notice INI edits made outside the manager: read the files again and keep the staged colors on top of them (a staged color that
    /// now matches the file is dropped). The Pip-Boy page never edits INI text directly (a half-finished save is simply redone), so there is nothing that could conflict.
    pub fn sync_with_disk(&mut self) -> DiskSync {
        if !self.docs.disk_changed() { return DiskSync::Unchanged; }
        let Some(fresh) = self.docs.reread() else { return DiskSync::Unchanged };
        if self.docs.same_base(&fresh) { self.docs.adopt_stamps(&fresh); return DiskSync::Unchanged; }
        self.docs = fresh;
        self.saved = Target::ALL.map(|target| read_color(&self.docs, target));
        for target in Target::ALL { if self.staged[target.index()] == self.saved[target.index()] { self.staged[target.index()] = None; } }
        DiskSync::Reloaded { kept: self.pending_count() }
    }

    /// Write staged colors to the game INIs with backups and report the changes.
    pub fn save(&mut self, backups_dir: &Path) -> Result<SaveSummary> {
        self.sync_with_disk();
        let mut applied = 0;
        for target in Target::ALL {
            if let Some(color) = self.staged[target.index()] { write_color(&mut self.docs, target, color); applied += 1; }
        }
        let backups = self.docs.save(backups_dir)?;
        self.saved = Target::ALL.map(|target| read_color(&self.docs, target));
        self.staged = [None; 3];
        Ok(SaveSummary { applied, backups })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ini_docs::IniTarget, test_util::TempDir};

    #[test]
    fn an_outside_color_change_is_read_again_and_staged_colors_are_kept() {
        let dir = TempDir::new("pipboy-watch");
        let prefix = dir.path().join("prefix");
        dir.write("prefix/Documents/My Games/Fallout 76/Fallout76Custom.ini", b"[Pipboy]\r\n");
        let mut ours = PipboySession::load(&prefix);
        ours.set_color(Target::QuickBoy, Rgb { r: 1, g: 2, b: 3 });
        let mut outside = PipboySession::load(&prefix);
        outside.set_color(Target::Pipboy, Rgb { r: 255, g: 176, b: 0 });
        outside.save(&dir.path().join("Backups")).unwrap();
        assert_eq!(ours.sync_with_disk(), DiskSync::Reloaded { kept: 1 });
        assert_eq!(ours.saved(Target::Pipboy), Some(Rgb { r: 255, g: 176, b: 0 }));
        ours.save(&dir.path().join("Backups")).unwrap();
        let both = PipboySession::load(&prefix);
        assert_eq!((both.saved(Target::Pipboy), both.saved(Target::QuickBoy)), (Some(Rgb { r: 255, g: 176, b: 0 }), Some(Rgb { r: 1, g: 2, b: 3 })));
    }

    #[test]
    fn every_one_of_the_256_values_survives_the_three_decimal_float_round_trip() {
        for value in 0..=255u8 { assert_eq!(from_float(&to_float_text(value)), Some(value), "{value}"); }
    }

    #[test]
    fn colors_are_written_as_floats_with_the_original_keys_to_both_files() {
        let mut docs = IniDocs::from_text("", "");
        write_color(&mut docs, Target::Pipboy, Rgb::new(255, 0, 128));
        for target in [IniTarget::Custom, IniTarget::Prefs] {
            assert_eq!(docs.get(target, "Pipboy", "fPipboyEffectColorR").as_deref(), Some("1.000"));
            assert_eq!(docs.get(target, "Pipboy", "fPipboyEffectColorG").as_deref(), Some("0.000"));
            assert_eq!(docs.get(target, "Pipboy", "fPipboyEffectColorB").as_deref(), Some("0.502"));
        }
        write_color(&mut docs, Target::QuickBoy, Rgb::new(30, 255, 0));
        write_color(&mut docs, Target::PowerArmor, Rgb::new(70, 199, 255));
        assert!(docs.get(IniTarget::Custom, "Pipboy", "fQuickBoyEffectColorR").is_some() && docs.get(IniTarget::Prefs, "Pipboy", "fPAEffectColorB").is_some());
        assert_eq!(read_color(&docs, Target::QuickBoy), Some(Rgb::new(30, 255, 0)));
        assert_eq!(read_color(&docs, Target::PowerArmor), Some(Rgb::new(70, 199, 255)));
    }

    #[test]
    fn reading_needs_all_three_channels_clamps_and_prefers_custom_ini() {
        assert_eq!(read_color(&IniDocs::from_text("", ""), Target::Pipboy), None);
        assert_eq!(read_color(&IniDocs::from_text("[Pipboy]\nfPipboyEffectColorR=1\nfPipboyEffectColorG=1\n", ""), Target::Pipboy), None, "a missing channel means no stored color");
        let docs = IniDocs::from_text("[Pipboy]\nfPipboyEffectColorR=2.5\nfPipboyEffectColorG=-1\nfPipboyEffectColorB=0.5\n", "[Pipboy]\nfPipboyEffectColorR=0\nfPipboyEffectColorG=1\nfPipboyEffectColorB=1\n");
        assert_eq!(read_color(&docs, Target::Pipboy), Some(Rgb::new(255, 0, 128)), "out-of-range values clamp; Custom wins over Prefs");
    }

    #[test]
    fn hex_parsing_and_formatting() {
        assert_eq!(Rgb::parse_hex("#1EFF00").unwrap(), Rgb::new(30, 255, 0));
        assert_eq!(Rgb::parse_hex(" 1eff00 ").unwrap(), Rgb::new(30, 255, 0));
        assert_eq!(Rgb::parse_hex("#0f8").unwrap(), Rgb::new(0, 255, 136));
        for bad in ["", "#12", "#12345", "#GG0000", "#1234567"] { assert!(Rgb::parse_hex(bad).is_err(), "{bad}"); }
        assert_eq!(Rgb::new(30, 255, 0).to_hex(), "#1EFF00");
        for preset in PRESETS { assert_eq!(Rgb::parse_hex(&preset.1.to_hex()).unwrap(), preset.1); }
    }

    #[test]
    fn presets_match_the_original_app() {
        assert_eq!(PRESETS.iter().map(|(name, _)| *name).collect::<Vec<_>>(), vec!["Classic green", "Amber", "Blue", "White"]);
        assert_eq!(PRESETS[1].1, Rgb::new(255, 182, 66));
    }

    #[test]
    fn session_stages_channels_clears_when_back_to_saved_and_shows_the_default_when_unset() {
        let mut session = PipboySession::from_docs(IniDocs::from_text("", ""));
        assert_eq!(session.color(Target::Pipboy), Rgb::GAME_DEFAULT);
        assert_eq!(session.saved(Target::Pipboy), None);
        session.set_channel(Target::Pipboy, Channel::Red, 200);
        assert_eq!(session.color(Target::Pipboy), Rgb::new(200, 255, 128));
        assert!(session.is_pending(Target::Pipboy) && !session.is_pending(Target::QuickBoy) && session.pending_count() == 1);
        session.discard();
        assert_eq!(session.pending_count(), 0);

        let docs = { let mut d = IniDocs::from_text("", ""); write_color(&mut d, Target::Pipboy, Rgb::new(10, 20, 30)); IniDocs::from_text(d.text(IniTarget::Custom), d.text(IniTarget::Prefs)) };
        let mut session = PipboySession::from_docs(docs);
        session.set_channel(Target::Pipboy, Channel::Blue, 99);
        session.set_channel(Target::Pipboy, Channel::Blue, 30);
        assert_eq!(session.pending_count(), 0, "putting the stored value back leaves nothing to save");
    }

    #[test]
    fn sync_all_applies_one_color_to_every_display() {
        let mut session = PipboySession::from_docs(IniDocs::from_text("", ""));
        session.sync_all = true;
        session.set_color(Target::QuickBoy, Rgb::new(255, 182, 66));
        for target in Target::ALL { assert_eq!(session.color(target), Rgb::new(255, 182, 66), "{target:?}"); }
        assert_eq!(session.pending_count(), 3);
        session.sync_all = false;
        session.set_color(Target::Pipboy, Rgb::new(1, 2, 3));
        assert_eq!(session.color(Target::PowerArmor), Rgb::new(255, 182, 66), "with sync off only the chosen display changes");
    }

    #[test]
    fn saving_writes_both_ini_files_with_a_backup_and_reads_back() {
        let dir = TempDir::new("pipboy-save");
        let prefix = dir.path().join("prefix");
        dir.write("prefix/Documents/My Games/Fallout 76/Fallout76Prefs.ini", b"[Pipboy]\r\nfPipboyEffectColorR=0.1\r\n");
        let mut session = PipboySession::load(&prefix);
        session.set_color(Target::Pipboy, Rgb::new(70, 199, 255));
        let summary = session.save(&dir.path().join("Backups")).unwrap();
        assert_eq!((summary.applied, summary.backups.len()), (1, 1));
        assert_eq!(session.saved(Target::Pipboy), Some(Rgb::new(70, 199, 255)));
        assert!(!session.is_pending(Target::Pipboy));
        let reloaded = PipboySession::load(&prefix);
        assert_eq!(reloaded.saved(Target::Pipboy), Some(Rgb::new(70, 199, 255)));
        assert!(reloaded.docs().path(IniTarget::Custom).exists(), "Custom.ini is created because it is the file that overrides Prefs.ini");
    }

    #[test]
    fn nudging_a_channel_stops_at_both_ends() {
        let color = Rgb::new(250, 5, 100);
        assert_eq!(color.nudge(Channel::Red, 10), Rgb::new(255, 5, 100));
        assert_eq!(color.nudge(Channel::Green, -10), Rgb::new(250, 0, 100));
        assert_eq!(color.nudge(Channel::Blue, 25), Rgb::new(250, 5, 125));
        assert_eq!(Rgb::new(255, 0, 0).ansi256(), 196);
    }
}
