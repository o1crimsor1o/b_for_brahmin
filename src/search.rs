//! Narrowing a long list by typed text, the same way in both frontends: the text is split into words, and a row is shown when it
//! contains every word, ignoring case. [`Filter`] keeps the positions of the shown rows, worked out once when the text or the list
//! changes rather than on every frame, so an archive with hundreds of thousands of entries stays quick to draw. [`find`] and [`find_next`]
//! jump to a matching row instead (and [`match_rank`] says which match it is), for lists that stay whole, such as the mods in load order.

/// Whether `text` contains every word of `query`, ignoring case. An empty query matches everything.
pub fn matches(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
}

/// Jumping to a row by typed text instead of hiding the others: the position of the first row matching `query`, searching from `start`
/// (included) towards the end when `forward`, else towards the top, and wrapping round. `None` for blank text, an empty list or no match.
pub fn find<S: AsRef<str>>(query: &str, rows: &[S], start: usize, forward: bool) -> Option<usize> {
    let len = rows.len();
    if query.trim().is_empty() || len == 0 { return None; }
    let start = start.min(len - 1);
    (0..len).map(|step| if forward { (start + step) % len } else { (start + len - step) % len }).find(|&at| matches(query, rows[at].as_ref()))
}

/// The match after `current` (before it when not `forward`), wrapping round; `current` itself when it is the only one.
pub fn find_next<S: AsRef<str>>(query: &str, rows: &[S], current: usize, forward: bool) -> Option<usize> {
    let len = rows.len();
    if len == 0 { return None; }
    let current = current.min(len - 1);
    find(query, rows, if forward { (current + 1) % len } else { (current + len - 1) % len }, forward)
}

/// Where row `at` stands among the rows matching `query`: its 1-based place in list order and how many rows match, for a
/// "match 2 of 5" notice. `None` when `at` does not match, is past the end, or the query is blank.
pub fn match_rank<S: AsRef<str>>(query: &str, rows: &[S], at: usize) -> Option<(usize, usize)> {
    if query.trim().is_empty() || !rows.get(at).is_some_and(|row| matches(query, row.as_ref())) { return None; }
    let place = rows[..at].iter().filter(|row| matches(query, row.as_ref())).count() + 1;
    Some((place, place + rows[at + 1..].iter().filter(|row| matches(query, row.as_ref())).count()))
}

/// A query and the positions in the list (in list order) of the rows it shows. With no query every row is shown and no positions are
/// kept, so the methods take the list's length.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter { query: String, shown: Option<Vec<usize>> }

impl Filter {
    /// Return the filter's current query.
    pub fn query(&self) -> &str { &self.query }
    /// Whether the filter keeps a separate list of matching row positions.
    pub fn is_active(&self) -> bool { self.shown.is_some() }
    /// How many rows of a list of `len` are shown.
    pub fn count(&self, len: usize) -> usize { self.shown.as_ref().map_or(len, Vec::len) }
    /// The list position of the `row`-th shown row.
    pub fn position(&self, row: usize, len: usize) -> Option<usize> { match &self.shown { Some(shown) => shown.get(row).copied().filter(|at| *at < len), None => (row < len).then_some(row) } }
    /// Where the list position `position` is among the shown rows, if it is shown.
    pub fn row_of(&self, position: usize, len: usize) -> Option<usize> { match &self.shown { Some(shown) => shown.binary_search(&position).ok(), None => (position < len).then_some(position) } }
    /// The shown row nearest to list position `position`: itself, else the next shown one, else the last one.
    pub fn nearest_row(&self, position: usize, len: usize) -> Option<usize> {
        let count = self.count(len);
        if count == 0 { return None; }
        Some(match &self.shown { Some(shown) => shown.partition_point(|at| *at < position).min(count - 1), None => position.min(count - 1) })
    }
    /// The list position `delta` shown rows away from `position` (or from the shown row nearest it), kept within the shown rows;
    /// `position` itself when nothing is shown.
    pub fn step(&self, position: usize, len: usize, delta: isize) -> usize {
        let Some(row) = self.nearest_row(position, len) else { return position };
        let target = row.saturating_add_signed(delta).min(self.count(len) - 1);
        self.position(target, len).unwrap_or(position)
    }
    /// Set the query and work out the shown rows again from `rows` (the whole list).
    pub fn set<S: AsRef<str>>(&mut self, query: &str, rows: &[S]) {
        self.query = query.to_string();
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.shown = (!words.is_empty()).then(|| rows.iter().enumerate().filter(|(_, row)| { let row = row.as_ref().to_lowercase(); words.iter().all(|word| row.contains(word.as_str())) }).map(|(position, _)| position).collect());
    }
    /// Keep the query and apply it to a changed list.
    pub fn refresh<S: AsRef<str>>(&mut self, rows: &[S]) { let query = std::mem::take(&mut self.query); self.set(&query, rows); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_must_be_in_the_row_ignoring_case() {
        assert!(matches("", "anything") && matches("  ", ""));
        assert!(matches("TEX dds", "Textures/Armor/Plate.DDS"));
        assert!(!matches("tex nif", "Textures/Armor/Plate.dds"));
        assert!(matches("ÄRM", "rüstung/ärmel.nif"), "case folding is not limited to ASCII");
    }

    #[test]
    fn find_jumps_to_the_next_or_previous_match_and_wraps() {
        let rows = ["Better Inventory", "Perk Loadout", "better map", "Clean HUD"];
        assert_eq!(find("better", &rows, 0, true), Some(0), "the start row itself counts");
        assert_eq!(find("better", &rows, 1, true), Some(2));
        assert_eq!(find("BETTER", &rows, 3, true), Some(0), "wraps to the top");
        assert_eq!(find("better", &rows, 1, false), Some(0));
        assert_eq!(find("better", &rows, 0, false), Some(0));
        assert_eq!((find_next("better", &rows, 0, true), find_next("better", &rows, 2, true)), (Some(2), Some(0)), "the next match, wrapping to the top");
        assert_eq!((find_next("better", &rows, 2, false), find_next("better", &rows, 0, false)), (Some(0), Some(2)), "the previous match, wrapping to the bottom");
        assert_eq!(find_next("perk", &rows, 1, true), Some(1), "the only match stays selected");
        assert_eq!(find_next("x", &[] as &[&str], 0, true), None);
        assert_eq!(find("map better", &rows, 0, true), Some(2), "every word, in any order");
        assert_eq!(find("better", &rows, 99, true), Some(0), "a start past the end is the last row");
        assert_eq!((find("nothing", &rows, 0, true), find("  ", &rows, 0, true), find("a", &[] as &[&str], 0, true)), (None, None, None));
    }

    /// Guards the "match N of M" numbers shown when jumping between mod search matches.
    #[test]
    fn match_rank_counts_the_place_among_the_matches() {
        let rows = ["Better Inventory", "Perk Loadout", "better map", "Clean HUD"];
        assert_eq!((match_rank("better", &rows, 0), match_rank("better", &rows, 2)), (Some((1, 2)), Some((2, 2))));
        assert_eq!((match_rank("better", &rows, 1), match_rank("better", &rows, 9), match_rank(" ", &rows, 0)), (None, None, None), "a row that does not match, is past the end, or a blank query");
    }

    #[test]
    fn a_filter_keeps_list_positions_and_maps_back_and_forth() {
        let rows = ["meshes/a.nif", "textures/a.dds", "meshes/b.nif", "sound/c.fuz"];
        let mut filter = Filter::default();
        assert!(!filter.is_active());
        assert_eq!((filter.count(4), filter.position(3, 4), filter.position(4, 4), filter.row_of(2, 4)), (4, Some(3), None, Some(2)));
        filter.set("Meshes", &rows);
        assert_eq!((filter.count(4), filter.position(1, 4), filter.row_of(2, 4), filter.row_of(1, 4)), (2, Some(2), Some(1), None));
        assert_eq!((filter.nearest_row(1, 4), filter.nearest_row(3, 4)), (Some(1), Some(1)), "a hidden selection moves to the next shown row, or the last");
        assert!(filter.is_active() && filter.query() == "Meshes");
        assert_eq!((filter.step(0, 4, 1), filter.step(2, 4, 5), filter.step(2, 4, -9), filter.step(1, 4, 0)), (2, 2, 0, 2), "steps go through shown rows only");
        filter.set("nothing here", &rows);
        assert_eq!(filter.step(3, 4, 1), 3);
        assert!(filter.count(4) == 0 && filter.position(0, 4).is_none() && filter.nearest_row(0, 4).is_none());
        filter.set("a", &rows);
        filter.refresh(&["x", "ya"]);
        assert_eq!((filter.query(), filter.position(0, 2), filter.count(2)), ("a", Some(1), 1), "a new list keeps the query");
        filter.set("s", &rows);
        assert_eq!(filter.position(3, 2), None, "a list that shrank since the search never yields a position past its end");
        filter.set("  ", &rows);
        assert!(!filter.is_active(), "blank text shows everything");
    }

    #[test]
    fn filtering_a_huge_list_is_quick() {
        let rows: Vec<String> = (0..300_000).map(|n| format!("sound/voice/line{n:06}.fuz")).collect();
        let started = std::time::Instant::now();
        let mut filter = Filter::default();
        filter.set("line29999", &rows);
        assert_eq!(filter.count(rows.len()), 10);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    }
}
