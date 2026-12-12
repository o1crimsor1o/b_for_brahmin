//! What the Conflicts page shows and does, shared by the TUI and the GUI so they cannot drift. The page has two tabs, like the
//! original app: overlaps whose contents differ (they need a look) and identical copies (harmless). An overlap decided by load
//! order can be resolved by making one of its mods the winner, which moves that mod below the others in the list.

use crate::tr;
use crate::{
    deploy::{self, Conflict},
    modorder::{self, Outcome},
    State,
};
use anyhow::{Context, Result};

/// Select which overlaps the conflict browser shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// Contents differ or could not be compared.
    #[default]
    Differs,
    /// Every copy is byte for byte the same, so load order does not matter.
    Identical,
}

impl Tab {
    /// Return the localized tab label.
    pub fn label(self) -> &'static str { match self { Self::Differs => tr!("Differs"), Self::Identical => tr!("Identical (harmless)") } }
    /// Switch between the two conflict categories.
    pub fn other(self) -> Self { match self { Self::Differs => Self::Identical, Self::Identical => Self::Differs } }
    /// Whether this conflict belongs on the tab.
    pub fn holds(self, conflict: &Conflict) -> bool { conflict.status.is_harmless() == (self == Self::Identical) }
}

/// The list, the tab, the selected overlap and the mod chosen to become the winner.
#[derive(Clone, Debug, Default)]
pub struct ConflictBrowser {
    /// All conflicts from the last scan.
    pub all: Vec<Conflict>,
    /// Current filter tab.
    pub tab: Tab,
    /// Index into [`ConflictBrowser::visible`].
    pub selected: usize,
    /// Index into [`ConflictBrowser::candidates`].
    pub candidate: usize,
}

impl ConflictBrowser {
    /// Replace the findings after a scan. The tab stays unless it is empty and the other one is not.
    pub fn load(&mut self, all: Vec<Conflict>) {
        self.all = all;
        if self.visible().is_empty() && self.all.iter().any(|conflict| self.tab.other().holds(conflict)) { self.tab = self.tab.other(); }
        self.clamp();
    }

    /// Overlaps with differing or unknown contents, and identical ones.
    pub fn counts(&self) -> (usize, usize) { deploy::conflict_counts(&self.all) }

    /// Return the conflicts that belong on the selected tab.
    pub fn visible(&self) -> Vec<&Conflict> { self.all.iter().filter(|conflict| self.tab.holds(conflict)).collect() }

    /// Return the selected conflict in the filtered list, if present.
    pub fn current(&self) -> Option<&Conflict> { self.visible().get(self.selected).copied() }

    /// Change the filter tab and reset the selection.
    pub fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab { self.tab = tab; self.selected = 0; self.candidate = 0; }
    }

    /// Move the selected conflict by a signed row offset.
    pub fn move_selection(&mut self, delta: isize) {
        let count = self.visible().len();
        if count == 0 { self.selected = 0; return; }
        self.selected = self.selected.saturating_add_signed(delta).min(count - 1);
        self.candidate = 0;
    }

    /// Mods that could be made the winner of the selected overlap: every one that is not already winning. Empty when load order
    /// does not decide the overlap (a BA2 is involved) or the copies are identical.
    pub fn candidates(&self) -> Vec<String> {
        match self.current() { Some(conflict) => candidates_of(conflict), None => Vec::new() }
    }

    /// Move the candidate selection by a signed offset.
    pub fn move_candidate(&mut self, delta: isize) {
        let count = self.candidates().len();
        if count == 0 { self.candidate = 0; return; }
        self.candidate = self.candidate.saturating_add_signed(delta).min(count - 1);
    }

    /// Return the selected candidate's mod name, if present.
    pub fn candidate_name(&self) -> Option<String> { self.candidates().get(self.candidate).cloned() }

    /// One line for the status bar.
    pub fn summary(&self) -> String {
        let (real, harmless) = self.counts();
        match (real, harmless) {
            (0, 0) => "No overlapping files among enabled mods".to_string(),
            (0, harmless) => tr!("No conflicts; {harmless} identical copies are harmless", harmless),
            (real, 0) => tr!("{real} conflict(s) with different contents", real),
            (real, harmless) => tr!("{real} conflict(s) with different contents; {harmless} identical copies are harmless", real, harmless),
        }
    }

    /// Make `winner` load after the other mods that provide the overlap at `path`. The caller saves the state and scans again,
    /// because moving a mod can change who wins other overlaps.
    pub fn promote(&self, state: &mut State, path: &str, winner: &str) -> Result<Outcome> {
        let conflict = self.all.iter().find(|conflict| conflict.path.eq_ignore_ascii_case(path)).with_context(|| format!("no overlap named {path}"))?;
        let others = conflict.others_than(winner).context(tr!("load order does not decide this overlap, so moving a mod will not change who wins"))?;
        modorder::make_winner_in_state(state, winner, &others)
    }

    /// [`ConflictBrowser::promote`] for the selected overlap and the chosen candidate. This is what the TUI key does.
    pub fn promote_selected(&self, state: &mut State) -> Result<Outcome> {
        let path = self.current().map(|conflict| conflict.path.clone()).context(tr!("select an overlap first"))?;
        let winner = self.candidate_name().context(tr!("nothing to promote here: the mods are identical, or a BA2 decides the winner"))?;
        self.promote(state, &path, &winner)
    }

    /// Make `winner` win the overlap at `path` (`None`: the selected overlap and candidate), save, and scan again. On a failed save
    /// the load order is put back.
    pub fn make_winner(&mut self, state: &mut State, state_file: &std::path::Path, choice: Option<(&str, &str)>) -> Result<Outcome> {
        let before = state.mods.clone();
        let outcome = match choice { Some((path, winner)) => self.promote(state, path, winner)?, None => self.promote_selected(state)? };
        if let Err(error) = state.save_to(state_file) { state.mods = before; return Err(error); }
        self.load(deploy::analyze_conflicts(&state.mods)?);
        Ok(outcome)
    }

    fn clamp(&mut self) {
        let count = self.visible().len();
        self.selected = self.selected.min(count.saturating_sub(1));
        self.candidate = self.candidate.min(self.candidates().len().saturating_sub(1));
    }
}

/// Every mod of `conflict` except the current winner, when load order decides it.
pub fn candidates_of(conflict: &Conflict) -> Vec<String> {
    match &conflict.winner { Some(winner) => conflict.mods.iter().filter(|name| *name != winner).cloned().collect(), None => Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::ConflictStatus;

    fn conflict(path: &str, mods: &[&str], status: ConflictStatus, winner: Option<&str>) -> Conflict {
        Conflict { path: path.into(), mods: mods.iter().map(|name| name.to_string()).collect(), resolution: String::new(), status, winner: winner.map(String::from) }
    }

    fn sample() -> ConflictBrowser {
        let mut browser = ConflictBrowser::default();
        browser.load(vec![
            conflict("Data files: a.txt", &["A", "B", "C"], ConflictStatus::Differs, Some("C")),
            conflict("Data files: b.txt", &["A", "B"], ConflictStatus::Identical, None),
            conflict("Contained assets: c.txt", &["A", "B"], ConflictStatus::Differs, None),
            conflict("Data files: d.txt", &["B", "C"], ConflictStatus::Unknown, Some("C")),
        ]);
        browser
    }

    #[test]
    fn tabs_split_harmless_from_real_overlaps() {
        let mut browser = sample();
        assert_eq!(browser.counts(), (3, 1));
        assert_eq!(browser.visible().len(), 3, "unknown counts with the ones that need a look");
        browser.set_tab(Tab::Identical);
        assert_eq!(browser.visible().len(), 1);
        assert_eq!(browser.current().unwrap().path, "Data files: b.txt");
        assert!(browser.candidates().is_empty(), "identical copies have nothing to resolve");
    }

    #[test]
    fn an_empty_tab_gives_way_to_the_other_one() {
        let mut browser = ConflictBrowser::default();
        browser.load(vec![conflict("Data files: b.txt", &["A", "B"], ConflictStatus::Identical, None)]);
        assert_eq!(browser.tab, Tab::Identical, "only harmless copies, so show them");
        browser.load(vec![conflict("Data files: a.txt", &["A", "B"], ConflictStatus::Differs, Some("B"))]);
        assert_eq!(browser.tab, Tab::Differs, "a real conflict pulls the view back");
    }

    #[test]
    fn candidates_exclude_the_winner_and_cycle_inside_bounds() {
        let mut browser = sample();
        assert_eq!(browser.candidates(), vec!["A", "B"]);
        browser.move_candidate(5);
        assert_eq!(browser.candidate_name().as_deref(), Some("B"));
        browser.move_candidate(-9);
        assert_eq!(browser.candidate_name().as_deref(), Some("A"));
        browser.move_selection(1);
        assert!(browser.candidates().is_empty(), "a BA2 overlap is decided by the game");
        assert!(browser.candidate_name().is_none());
        browser.move_selection(1);
        assert_eq!(browser.current().unwrap().path, "Data files: d.txt");
        browser.move_selection(10);
        assert_eq!(browser.selected, 2, "stops at the last row");
    }

    #[test]
    fn summary_says_what_needs_attention() {
        let mut browser = sample();
        assert_eq!(browser.summary(), "3 conflict(s) with different contents; 1 identical copies are harmless");
        browser.load(vec![]);
        assert_eq!(browser.summary(), "No overlapping files among enabled mods");
    }
}
