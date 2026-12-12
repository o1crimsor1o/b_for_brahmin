//! The list of things the manager can do. Both frontends are built from it: each one `match`es on [`Feature`] without a wildcard arm,
//! so adding a feature here is a compile error in the TUI and the GUI until both implement it. Anything that is deliberately missing
//! from one frontend must be listed in [`EXCEPTIONS`] with a reason, and a test checks the list stays honest.

use crate::tr;
/// Interface in which a feature can appear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frontend {
    /// Terminal interface.
    Tui,
    /// Desktop graphical interface.
    Gui,
}
impl Frontend {
    /// Return the short interface name used in diagnostics.
    pub fn name(self) -> &'static str { match self { Self::Tui => "TUI", Self::Gui => "GUI" } }
}

/// Navigation section containing related feature pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Overview and current status.
    Dashboard,
    /// Mod inventory and related management pages.
    Mods,
    /// Game and manager maintenance pages.
    System,
    /// Editors for in-game mod configuration.
    InGame,
    /// Manager preferences.
    Settings,
    /// Application and build information.
    About,
}

impl Section {
    /// Navigation sections in display order.
    pub const ALL: [Self; 6] = [Self::Dashboard, Self::Mods, Self::System, Self::InGame, Self::Settings, Self::About];

    /// Return the localized heading of the section.
    pub fn name(self) -> &'static str {
        match self {
            Self::System => tr!("Game config (system)"),
            _ => self.pages()[0].name(),
        }
    }

    /// Return the pages in this section in navigation order.
    pub fn pages(self) -> &'static [Feature] {
        use Feature::*;
        match self {
            Self::Dashboard => &[Dashboard],
            Self::Mods => &[Mods, Groups, Profiles, Archives, Bundles, Conflicts],
            Self::System => &[Tweaks, Pipboy, IniEditor],
            Self::InGame => &[InGame],
            Self::Settings => &[Settings, Themes, Backups],
            Self::About => &[About, Activity],
        }
    }
}

/// A page supported by one or both frontends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    /// Overview of the current setup.
    Dashboard,
    /// Installed mods and deployment controls.
    Mods,
    /// Named groups of mods.
    Groups,
    /// Saved mod and game setups.
    Profiles,
    /// Game INI tweaks.
    Tweaks,
    /// Pip-Boy and HUD colors.
    Pipboy,
    /// Interface palettes.
    Themes,
    /// Raw game INI editor.
    IniEditor,
    /// Archive browser and previews.
    Archives,
    /// Overlapping files and load-order resolution.
    Conflicts,
    /// Backup browser and restore controls.
    Backups,
    /// Recent operation history.
    Activity,
    /// Manager preferences and upkeep actions.
    Settings,
    /// Loose-file archive bundles.
    Bundles,
    /// Application and build information.
    About,
    /// Editors for installed mod configuration.
    InGame,
}

impl Feature {
    /// Every feature, in navigation order.
    pub const ALL: [Feature; 16] = [
        Feature::Dashboard,
        Feature::Mods, Feature::Groups, Feature::Profiles, Feature::Archives, Feature::Bundles, Feature::Conflicts,
        Feature::Tweaks, Feature::Pipboy, Feature::IniEditor,
        Feature::InGame,
        Feature::Settings, Feature::Themes, Feature::Backups,
        Feature::About, Feature::Activity,
    ];

    /// Return the localized page title.
    pub fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard", Self::Mods => "Mods", Self::Groups => "Groups", Self::Profiles => "Profiles", Self::Tweaks => "Tweaks", Self::Pipboy => "Pip-Boy",
            Self::Themes => "Themes", Self::IniEditor => "INI editor", Self::Archives => "Archives", Self::Conflicts => "Conflicts", Self::Backups => "Backups", Self::Activity => "Activity", Self::Settings => "Settings", Self::Bundles => "Bundles", Self::About => "About", Self::InGame => "In-game config",
        }
    }
    /// Return the localized short description of the page.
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
            Self::InGame => tr!("Edit installed Fallout 76 mod configuration files"),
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
            Self::InGame => return tr!("In-game config"),
        };
        crate::i18n::text(key, self.title())
    }
    /// Return the page's navigation section.
    pub fn section(self) -> Section {
        Section::ALL.into_iter().find(|section| section.pages().contains(&self)).expect("every feature has a section")
    }
    /// Whether a frontend offers this feature at all (see [`EXCEPTIONS`]).
    pub fn available(self, frontend: Frontend) -> bool { !EXCEPTIONS.iter().any(|(feature, missing_from, _)| *feature == self && *missing_from == frontend) }
    /// List the pages available in the requested frontend.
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
    fn sections_list_every_page_once_in_navigation_order() {
        let pages: Vec<_> = Section::ALL.into_iter().flat_map(Section::pages).copied().collect();
        assert_eq!(pages, Feature::ALL);
        let unique: std::collections::HashSet<_> = pages.into_iter().collect();
        assert_eq!(unique.len(), Feature::ALL.len());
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
