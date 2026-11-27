//! The list of things the manager can do. Both frontends are built from it: each one `match`es on [`Feature`] without a wildcard arm,
//! so adding a feature here is a compile error in the TUI and the GUI until both implement it. Anything that is deliberately missing
//! from one frontend must be listed in [`EXCEPTIONS`] with a reason, and a test checks the list stays honest.

use crate::tr;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frontend { Tui, Gui }
impl Frontend { pub fn name(self) -> &'static str { match self { Self::Tui => "TUI", Self::Gui => "GUI" } } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature { Dashboard, Mods, Groups, Profiles, Tweaks, Pipboy, Themes, IniEditor, Archives, Conflicts, Backups, Activity, Settings, Bundles, About }

impl Feature {
    /// Every feature, in navigation order.
    pub const ALL: [Feature; 15] = [Feature::Dashboard, Feature::Mods, Feature::Groups, Feature::Profiles, Feature::Tweaks, Feature::Pipboy, Feature::Themes, Feature::IniEditor, Feature::Archives, Feature::Conflicts, Feature::Backups, Feature::Activity, Feature::Settings, Feature::Bundles, Feature::About];

    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard", Self::Mods => "Mods", Self::Groups => "Groups", Self::Profiles => "Profiles", Self::Tweaks => "Tweaks", Self::Pipboy => "Pip-Boy",
            Self::Themes => "Themes", Self::IniEditor => "INI editor", Self::Archives => "Archives", Self::Conflicts => "Conflicts", Self::Backups => "Backups", Self::Activity => "Activity", Self::Settings => "Settings", Self::Bundles => "Bundles", Self::About => "About",
        }
    }
    pub fn summary(self) -> &'static str {
        match self {
            Self::Dashboard => tr!("Game, prefix and deployment status with a health check"),
            Self::Mods => tr!("Import, enable, order and deploy mods"),
            Self::Groups => tr!("Group mods and toggle a whole group at once"),
            Self::Profiles => tr!("Save and load sets of enabled mods"),
            Self::Tweaks => tr!("Performance, graphics and network options, with presets"),
            Self::Pipboy => tr!("True RGB colors for the Pip-Boy, Quick-Boy and Power Armor screens"),
            Self::Themes => tr!("Choose, import, copy and edit interface themes"),
            Self::IniEditor => tr!("Edit Fallout76Custom.ini and Fallout76Prefs.ini directly"),
            Self::Archives => tr!("Inspect, extract and pack BA2 archives, preview textures and sounds, and edit text files"),
            Self::Conflicts => tr!("Files provided by more than one enabled mod"),
            Self::Backups => tr!("Restore INI and deployment backups"),
            Self::Activity => tr!("What the manager did, newest first"),
            Self::Settings => tr!("Paths, 7-Zip, deployment mode, where files are kept, and upkeep"),
            Self::Bundles => tr!("Pack several loose-file mods into one shared BA2"),
            Self::About => tr!("Version, build, install, helper programs and where files are kept"),
        }
    }
    /// The title in the interface language (see [`crate::i18n`]); [`Feature::title`] stays English.
    pub fn name(self) -> &'static str {
        let key = match self {
            Self::Dashboard => "dashboard", Self::Mods => "mods", Self::Profiles => "profiles", Self::Tweaks => "tweaks", Self::Pipboy => "pip_boy", Self::IniEditor => "ini_editor_title",
            Self::Conflicts => "stat_conflicts", Self::Activity => "activity_log", Self::Settings => "settings", Self::Bundles => "mod_bundles",
            Self::Groups | Self::Themes | Self::Archives | Self::Backups => return self.title(),
            Self::About => return tr!("About"),
        };
        crate::i18n::text(key, self.title())
    }
    /// Position in [`Feature::ALL`]. The match is exhaustive on purpose: a new variant cannot compile until it gets a position here.
    pub fn index(self) -> usize {
        match self {
            Self::Dashboard => 0, Self::Mods => 1, Self::Groups => 2, Self::Profiles => 3, Self::Tweaks => 4, Self::Pipboy => 5, Self::Themes => 6,
            Self::IniEditor => 7, Self::Archives => 8, Self::Conflicts => 9, Self::Backups => 10, Self::Activity => 11, Self::Settings => 12, Self::Bundles => 13, Self::About => 14,
        }
    }
    /// Whether a frontend offers this feature at all (see [`EXCEPTIONS`]).
    pub fn available(self, frontend: Frontend) -> bool { !EXCEPTIONS.iter().any(|(feature, missing_from, _)| *feature == self && *missing_from == frontend) }
    pub fn for_frontend(frontend: Frontend) -> Vec<Feature> { Feature::ALL.into_iter().filter(|feature| feature.available(frontend)).collect() }
}

/// Features a frontend deliberately lacks, and why. Empty means full parity.
pub const EXCEPTIONS: &[(Feature, Frontend, &str)] = &[];

/// Capabilities that exist for a frontend's own medium and are not features to mirror (for example a color-picker widget). Listed so that
/// "the GUI has it, the TUI does not" is a recorded decision instead of an accident.
pub const MEDIUM_SPECIFIC: &[(&str, Frontend, &str)] = &[
    ("Pip-Boy colors: graphical color picker and hex entry", Frontend::Gui, "the TUI edits the same three RGB channels with keys and a typed hex code"),
    ("Themes: per-color picker", Frontend::Gui, "the TUI edits any color with a `role=#hex` command"),
    ("Mods: drag and drop reordering with the mouse", Frontend::Gui, "the TUI reorders with the move, top, bottom and enabled-first keys"),
    ("Mods: importing by dropping folders and archives onto the window", Frontend::Gui, "the TUI imports the same kinds with i, a and b and a typed path"),
    ("Archives: texture preview at full resolution", Frontend::Gui, "the TUI draws the texture with half-block characters, two pixels per cell"),
    ("Pip-Boy and theme live preview in 24-bit color", Frontend::Tui, "needs a truecolor terminal; the TUI says so when it is missing"),
    ("Mods: a built-in INI/JSON editor with syntax colors for attached config files", Frontend::Gui, "the TUI opens them in $VISUAL/$EDITOR, which colors them itself, and checks them the same way before saving"),
    ("Archives: turning mesh and animation previews by dragging with the mouse", Frontend::Gui, "the TUI turns, tilts and zooms with H/L, J/K and +/-"),
    ("Archives: PgUp/PgDn/Home/End to jump through long entry lists", Frontend::Tui, "the GUI's list scrolls with the mouse wheel and scroll bar"),
    ("A ? box with the keys of the open page", Frontend::Tui, "the GUI shows its actions as labelled buttons and explains them in hover text"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_lists_every_feature_exactly_once_in_index_order() {
        for (position, feature) in Feature::ALL.into_iter().enumerate() { assert_eq!(feature.index(), position, "{feature:?}"); }
        let mut seen = std::collections::HashSet::new();
        for feature in Feature::ALL { assert!(seen.insert(feature), "{feature:?} listed twice"); }
    }

    #[test]
    fn titles_and_summaries_are_filled_in_and_plain_text() {
        for feature in Feature::ALL { for text in [feature.title(), feature.summary()] { assert!(!text.is_empty() && text.is_ascii(), "{feature:?}"); } }
    }

    #[test]
    fn every_exception_is_explained_and_names_a_real_gap() {
        for (feature, frontend, reason) in EXCEPTIONS { assert!(reason.len() > 10, "{feature:?} on {frontend:?} needs a real reason"); assert!(!feature.available(*frontend)); }
        for (what, _, reason) in MEDIUM_SPECIFIC { assert!(!what.is_empty() && reason.len() > 10); }
    }

    #[test]
    fn both_frontends_currently_offer_everything() {
        assert_eq!(Feature::for_frontend(Frontend::Tui), Feature::ALL.to_vec());
        assert_eq!(Feature::for_frontend(Frontend::Gui), Feature::ALL.to_vec());
    }
}
