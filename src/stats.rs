//! Quick stats for the top of both Dashboards: a few counts, each linked to the page where it is acted on. They are worked out from
//! the state and the last health check only, with no disk access, so the interfaces can draw them on every frame.

use crate::{features::Feature, health, ArchiveList, State};
use std::path::Path;

/// A BA2 by its name alone (no disk access).
fn is_archive(path: &Path) -> bool { path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ba2")) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    pub label: &'static str,
    pub value: String,
    /// A second line with more detail, when there is any.
    pub detail: Option<String>,
    /// The page to open from this stat.
    pub goto: Option<Feature>,
    /// True when the stat asks for attention (a queued deploy, health errors).
    pub attention: bool,
}

fn stat(label: &'static str, value: String, detail: Option<String>, goto: Option<Feature>) -> Stat { Stat { label, value, detail, goto, attention: false } }
fn plural(count: usize, one: &str, many: &str) -> String { format!("{count} {}", if count == 1 { one } else { many }) }

/// The Dashboard's stats, in display order. `findings` is the last health check (empty when it has not run).
pub fn quick_stats(state: &State, findings: &[health::Finding]) -> Vec<Stat> {
    let enabled = state.mods.iter().filter(|entry| entry.enabled).count();
    let archives: Vec<_> = state.mods.iter().filter(|entry| is_archive(&entry.source)).collect();
    let loose = state.mods.len() - archives.len();
    let index = archives.iter().filter(|entry| entry.enabled && entry.archive_list == ArchiveList::Index).count();
    let archive2 = archives.iter().filter(|entry| entry.enabled && entry.archive_list == ArchiveList::Archive2).count();
    let mode = if state.virtual_mode { "symlinks" } else { "copies" };

    let mods = stat("Mods", format!("{enabled} of {} enabled", state.mods.len()), Some(format!("{}, {}", plural(loose, "loose-file mod", "loose-file mods"), plural(archives.len(), "BA2", "BA2s"))), Some(Feature::Mods));
    let ba2 = stat("Archives", format!("{index} index, {archive2} Archive2"), Some("enabled BA2s per INI list".into()), Some(Feature::Archives));
    let mut deployment = stat("Deployment", plural(state.deployed_files.len(), "file deployed", "files deployed"),
        Some(if state.deployment_pending { format!("changes queued; deploy to apply ({mode})") } else { format!("no changes queued ({mode})") }), Some(Feature::Mods));
    deployment.attention = state.deployment_pending;
    let groups = stat("Groups", state.groups.len().to_string(), None, Some(Feature::Groups));
    let profiles = stat("Profiles", state.profiles.len().to_string(), None, Some(Feature::Profiles));
    let (errors, warnings) = health::counts(findings);
    let mut checked = if findings.is_empty() { stat("Health", "not run yet".into(), None, None) }
        else { stat("Health", format!("{}, {}", plural(errors, "error", "errors"), plural(warnings, "warning", "warnings")), None, None) };
    checked.attention = errors > 0;
    vec![mods, ba2, deployment, groups, profiles, checked]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{health::{Finding, Level}, ModEntry};
    use std::path::PathBuf;

    fn entry(name: &str, enabled: bool, list: ArchiveList) -> ModEntry {
        ModEntry { name: name.into(), source: PathBuf::from(format!("/library/{name}")), enabled, load_order: 0, group: None, deploy_name: None, archive_list: list }
    }

    #[test]
    fn counts_come_from_the_state_and_each_stat_opens_its_page() {
        let mut state = State { mods: vec![entry("Loose", true, ArchiveList::Index), entry("a.ba2", true, ArchiveList::Index), entry("b.ba2", true, ArchiveList::Archive2), entry("c.ba2", false, ArchiveList::Index)], ..State::default() };
        state.groups = vec!["Scenery".into()];
        let stats = quick_stats(&state, &[]);
        let by_label = |label: &str| stats.iter().find(|stat| stat.label == label).unwrap().clone();
        assert_eq!(by_label("Mods").value, "3 of 4 enabled");
        assert_eq!(by_label("Mods").detail.as_deref(), Some("1 loose-file mod, 3 BA2s"));
        assert_eq!(by_label("Archives").value, "1 index, 1 Archive2", "only enabled archives count toward an INI list");
        assert_eq!(by_label("Groups").value, "1");
        assert_eq!(by_label("Health").value, "not run yet");
        assert!(!by_label("Deployment").attention);
        for stat in &stats { if stat.label != "Health" { assert!(stat.goto.is_some(), "{} links to a page", stat.label); } }
    }

    #[test]
    fn a_queued_deploy_and_health_errors_ask_for_attention() {
        let state = State { deployment_pending: true, ..State::default() };
        let findings = vec![Finding::new(Level::Error, "Game", "missing"), Finding::new(Level::Warn, "INI", "odd"), Finding::new(Level::Warn, "INI", "odd")];
        let stats = quick_stats(&state, &findings);
        let deployment = stats.iter().find(|stat| stat.label == "Deployment").unwrap();
        assert!(deployment.attention && deployment.detail.as_deref().unwrap().starts_with("changes queued"));
        let checked = stats.iter().find(|stat| stat.label == "Health").unwrap();
        assert!(checked.attention && checked.value == "1 error, 2 warnings");
    }
}
