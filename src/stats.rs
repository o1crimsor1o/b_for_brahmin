//! Quick stats for the top of both Dashboards: a few counts, each linked to the page where it is acted on. They are worked out from
//! the state and the last health check only, with no disk access, so the interfaces can draw them on every frame.

use crate::tr;
use crate::{features::Feature, health, ArchiveList, State};
use std::path::Path;

/// A BA2 by its name alone (no disk access).
fn is_archive(path: &Path) -> bool { path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ba2")) }

/// A label and value for the dashboard's quick statistics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    /// Display label of the statistic.
    pub label: &'static str,
    /// Formatted statistic shown in the dashboard.
    pub value: String,
    /// A second line with more detail, when there is any.
    pub detail: Option<String>,
    /// The page to open from this stat.
    pub goto: Option<Feature>,
    /// True when the stat asks for attention (a queued deploy, health errors).
    pub attention: bool,
}

fn stat(label: &'static str, value: String, detail: Option<String>, goto: Option<Feature>) -> Stat { Stat { label, value, detail, goto, attention: false } }

/// The Dashboard's stats, in display order. `findings` is the last health check (empty when it has not run).
pub fn quick_stats(state: &State, findings: &[health::Finding]) -> Vec<Stat> {
    let enabled = state.mods.iter().filter(|entry| entry.enabled).count();
    let archives: Vec<_> = state.mods.iter().filter(|entry| is_archive(&entry.source)).collect();
    let loose = state.mods.len() - archives.len();
    let index = archives.iter().filter(|entry| entry.enabled && entry.archive_list == ArchiveList::Index).count();
    let archive2 = archives.iter().filter(|entry| entry.enabled && entry.archive_list == ArchiveList::Archive2).count();
    let mode = if state.virtual_mode { "symlinks" } else { "copies" };

    let mods = stat(tr!("Mods"), tr!("{enabled} of {mods} enabled", enabled, mods = state.mods.len()), Some(tr!("{loose} loose-file mod(s), {ba2} BA2(s)", loose, ba2 = archives.len())), Some(Feature::Mods));
    let ba2 = stat(tr!("Archives"), tr!("{index} index, {archive2} Archive2", index, archive2), Some(tr!("enabled BA2s per INI list").into()), Some(Feature::Archives));
    let mut deployment = stat(tr!("Deployment"), tr!("{count} file(s) deployed", count = state.deployed_files.len()),
        Some(if state.deployment_pending { tr!("changes queued; deploy to apply ({mode})", mode) } else { tr!("no changes queued ({mode})", mode) }), Some(Feature::Mods));
    deployment.attention = state.deployment_pending;
    let groups = stat(tr!("Groups"), state.groups.len().to_string(), None, Some(Feature::Groups));
    let profiles = stat(tr!("Profiles"), state.profiles.len().to_string(), None, Some(Feature::Profiles));
    let (errors, warnings) = health::counts(findings);
    let mut checked = if findings.is_empty() { stat(tr!("Health"), tr!("not run yet").into(), None, None) }
        else { stat(tr!("Health"), tr!("{errors} error(s), {warnings} warning(s)", errors, warnings), None, None) };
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
        assert_eq!(by_label("Mods").detail.as_deref(), Some("1 loose-file mod(s), 3 BA2(s)"));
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
        assert!(checked.attention && checked.value == "1 error(s), 2 warning(s)");
    }
}
