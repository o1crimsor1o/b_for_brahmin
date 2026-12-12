//! Reordering the mod list. The position in the list is the load order: mods are deployed first to last and a later mod wins a conflict,
//! so the top of the list has the lowest priority and the bottom the highest. Everything that moves a mod lives here so the TUI keys, the
//! GUI buttons and GUI drag and drop all behave the same way.

use crate::tr;
use crate::{ModEntry, State};
use anyhow::{Context, Result};

/// The ways to reorder from a button or a key. Frontends `match` on this without a wildcard arm, so a new action cannot be forgotten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderAction {
    /// Move the selected mod one row earlier.
    Up,
    /// Move the selected mod one row later.
    Down,
    /// Move the selected mod to the start of the list.
    ToTop,
    /// Move the selected mod to the end of the list.
    ToBottom,
    /// Place enabled mods before disabled mods.
    EnabledToTop,
}
impl OrderAction {
    /// Reorder actions in interface menu order.
    pub const ALL: [OrderAction; 5] = [OrderAction::Up, OrderAction::Down, OrderAction::ToTop, OrderAction::ToBottom, OrderAction::EnabledToTop];
    /// Return the localized action label.
    pub fn label(self) -> &'static str {
        match self { Self::Up => tr!("Move up"), Self::Down => tr!("Move down"), Self::ToTop => tr!("Move to top"), Self::ToBottom => tr!("Move to bottom"), Self::EnabledToTop => tr!("Enabled mods to top") }
    }
    /// Explain how the action changes load order.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Up => tr!("One step earlier in the load order"),
            Self::Down => tr!("One step later in the load order"),
            Self::ToTop => tr!("Jump to the top of the whole list: loads first, so every mod below it wins conflicts"),
            Self::ToBottom => tr!("Jump to the bottom of the whole list: loads last, so it wins conflicts"),
            Self::EnabledToTop => tr!("Move every enabled mod to the top, keeping their order, so the list is one continuous run of enabled mods"),
        }
    }
    /// Return the action's position in the menu.
    pub fn index(self) -> usize { match self { Self::Up => 0, Self::Down => 1, Self::ToTop => 2, Self::ToBottom => 3, Self::EnabledToTop => 4 } }
}

/// Result of requesting a mod reorder.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Message describing the outcome.
    pub message: String,
    /// Where the mod you acted on is now (the list is renumbered 1 to n, so its load order is `index + 1`).
    pub index: usize,
    /// Whether the order actually changed.
    pub changed: bool,
}

/// Put the list in load-order sequence. Stable, so equal numbers keep their current order.
pub fn sort_by_load_order(mods: &mut [ModEntry]) { mods.sort_by_key(|entry| entry.load_order); }
/// Number the list 1 to n in its current sequence.
/// Sort by load order and number the mods 1, 2, 3… with no gaps or repeats; mods without a position (0) go last, by name.
pub fn normalize(mods: &mut [ModEntry]) {
    mods.sort_by(|a, b| match (a.load_order, b.load_order) {
        (0, 0) => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        (0, _) => std::cmp::Ordering::Greater,
        (_, 0) => std::cmp::Ordering::Less,
        (a_order, b_order) => a_order.cmp(&b_order),
    });
    renumber(mods);
}
/// Rewrite one-based load-order values from the slice order.
pub fn renumber(mods: &mut [ModEntry]) { for (position, entry) in mods.iter_mut().enumerate() { entry.load_order = position + 1; } }

fn identity(entry: &ModEntry) -> (&str, &std::path::Path) { (entry.name.as_str(), entry.source.as_path()) }
fn order_of(mods: &[ModEntry]) -> Vec<(String, std::path::PathBuf)> { mods.iter().map(|entry| (entry.name.clone(), entry.source.clone())).collect() }

/// Move the element at `from` to `to`, shifting the ones in between by one. Works on a slice, no allocation.
fn relocate(mods: &mut [ModEntry], from: usize, to: usize) {
    if from < to { mods[from..=to].rotate_left(1); } else if to < from { mods[to..=from].rotate_right(1); }
}

fn finish(mods: &mut [ModEntry], tracked: (String, std::path::PathBuf), before: Vec<(String, std::path::PathBuf)>) -> (usize, bool) {
    renumber(mods);
    let index = mods.iter().position(|entry| identity(entry) == (tracked.0.as_str(), tracked.1.as_path())).unwrap_or(0);
    (index, order_of(mods) != before)
}

/// Reorder `mods` (which is first put in load-order sequence) and renumber it. `index` is the mod being acted on; for
/// [`OrderAction::EnabledToTop`] it is only used to report where that mod ended up.
pub fn apply(mods: &mut [ModEntry], action: OrderAction, index: usize) -> Result<Outcome> {
    anyhow::ensure!(!mods.is_empty(), "{}", tr!("there are no mods to move"));
    sort_by_load_order(mods);
    let index = index.min(mods.len() - 1);
    let last = mods.len() - 1;
    let name = mods[index].name.clone();
    let tracked = (mods[index].name.clone(), mods[index].source.clone());
    let before = order_of(mods);
    match action {
        OrderAction::Up => relocate(mods, index, index.saturating_sub(1)),
        OrderAction::Down => relocate(mods, index, (index + 1).min(last)),
        OrderAction::ToTop => relocate(mods, index, 0),
        OrderAction::ToBottom => relocate(mods, index, last),
        OrderAction::EnabledToTop => mods.sort_by_key(|entry| !entry.enabled), // stable: enabled mods first, both groups keep their order
    }
    let (new_index, changed) = finish(mods, tracked, before);
    let enabled = mods.iter().filter(|entry| entry.enabled).count();
    let message = match (action, changed) {
        (OrderAction::Up, false) => tr!("{name} is already first", name),
        (OrderAction::Down, false) => tr!("{name} is already last", name),
        (OrderAction::ToTop, false) => tr!("{name} is already at the top", name),
        (OrderAction::ToBottom, false) => tr!("{name} is already at the bottom", name),
        (OrderAction::EnabledToTop, false) => if enabled == 0 { tr!("No mods are enabled, so there is nothing to move").to_string() } else { tr!("The {enabled} enabled mod(s) are already together at the top", enabled) },
        (OrderAction::Up | OrderAction::Down, true) => tr!("Moved {name} to load order {new_index}", name, new_index = new_index + 1),
        (OrderAction::ToTop, true) => tr!("Moved {name} to the top; it loads first, so every mod below it wins conflicts", name),
        (OrderAction::ToBottom, true) => tr!("Moved {name} to the bottom; it loads last, so it wins conflicts", name),
        (OrderAction::EnabledToTop, true) => tr!("Moved the {enabled} enabled mod(s) to the top in their current order; disabled mods follow", enabled),
    };
    Ok(Outcome { message, index: new_index, changed })
}

/// Move the mod at `from` so it ends up at position `to` (0-based, in the final list). This is what drag and drop does.
pub fn move_to(mods: &mut [ModEntry], from: usize, to: usize) -> Result<Outcome> {
    anyhow::ensure!(!mods.is_empty(), "{}", tr!("there are no mods to move"));
    sort_by_load_order(mods);
    anyhow::ensure!(from < mods.len() && to < mods.len(), "{}", tr!("that position is outside the mod list"));
    let name = mods[from].name.clone();
    let tracked = (mods[from].name.clone(), mods[from].source.clone());
    let before = order_of(mods);
    relocate(mods, from, to);
    let (index, changed) = finish(mods, tracked, before);
    Ok(Outcome { message: if changed { tr!("Moved {name} to load order {index}", name, index = index + 1) } else { tr!("{name} stays at load order {index}", name, index = index + 1) }, index, changed })
}

/// Make `winner` load after every mod in `others` by moving only `winner`, to just below the lowest of them. This is the
/// "make winner" action on the Conflicts page. Moving a mod changes every overlap it takes part in, not only this one.
pub fn make_winner(mods: &mut [ModEntry], winner: &str, others: &[String]) -> Result<Outcome> {
    anyhow::ensure!(!mods.is_empty(), "{}", tr!("there are no mods to move"));
    sort_by_load_order(mods);
    let from = mods.iter().position(|entry| entry.name == winner).with_context(|| format!("no mod named {winner}"))?;
    let lowest = others.iter().filter_map(|name| mods.iter().position(|entry| &entry.name == name)).max();
    let Some(lowest) = lowest else { anyhow::bail!("{}", tr!("none of the other mods are in the list")) };
    let tracked = (mods[from].name.clone(), mods[from].source.clone());
    let before = order_of(mods);
    if from < lowest { relocate(mods, from, lowest); }
    let (index, changed) = finish(mods, tracked, before);
    let message = if changed { tr!("Moved {winner} to load order {index}; it now loads after {others}", winner, index = index + 1, others = others.join(", ")) } else { format!("{winner} already loads after {}", others.join(", ")) };
    Ok(Outcome { message, index, changed })
}

/// [`make_winner`] on the state: it also queues a deployment when the order really changed. The caller saves the state.
pub fn make_winner_in_state(state: &mut State, winner: &str, others: &[String]) -> Result<Outcome> {
    let outcome = make_winner(&mut state.mods, winner, others)?;
    if outcome.changed { state.deployment_pending = true; }
    Ok(outcome)
}

/// Which slot a drop at `pointer_y` would insert into, given the vertical centers of the rows from top to bottom:
/// 0 is above the first row and `centers.len()` is below the last.
pub fn drop_slot(row_centers: &[f32], pointer_y: f32) -> usize { row_centers.iter().filter(|center| **center < pointer_y).count() }

/// The final position of a mod dragged from `from` and dropped into insertion `slot` (the slot counts the dragged row itself, so
/// dropping below its own position shifts everything up by one).
pub fn drop_target(from: usize, slot: usize) -> usize { if slot > from { slot - 1 } else { slot } }

/// [`apply`] on the state: it also queues a deployment when the order really changed. The caller saves the state.
pub fn apply_to_state(state: &mut State, action: OrderAction, index: usize) -> Result<Outcome> {
    let outcome = apply(&mut state.mods, action, index)?;
    if outcome.changed { state.deployment_pending = true; }
    Ok(outcome)
}

/// [`move_to`] on the state: it also queues a deployment when the order really changed. The caller saves the state.
pub fn move_to_in_state(state: &mut State, from: usize, to: usize) -> Result<Outcome> {
    let outcome = move_to(&mut state.mods, from, to)?;
    if outcome.changed { state.deployment_pending = true; }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploy, ArchiveList};
    use std::path::PathBuf;

    /// `a+` is enabled, `b-` is disabled; numbered 1..n in the order given.
    fn list(spec: &str) -> Vec<ModEntry> {
        spec.split_whitespace().enumerate().map(|(index, token)| {
            let (name, enabled) = (&token[..token.len() - 1], token.ends_with('+'));
            ModEntry { name: name.into(), source: PathBuf::from(format!("/lib/{name}")), enabled, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }
        }).collect()
    }
    fn names(mods: &[ModEntry]) -> String { mods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(" ") }
    fn orders(mods: &[ModEntry]) -> Vec<usize> { mods.iter().map(|m| m.load_order).collect() }

    #[test]
    fn up_and_down_move_one_step_stop_at_the_ends_and_renumber() {
        let mut mods = list("a+ b+ c+ d+");
        let out = apply(&mut mods, OrderAction::Up, 2).unwrap();
        assert_eq!((names(&mods).as_str(), out.index, out.changed), ("a c b d", 1, true));
        assert_eq!(orders(&mods), vec![1, 2, 3, 4]);
        assert_eq!(out.message, "Moved c to load order 2");
        let out = apply(&mut mods, OrderAction::Down, 1).unwrap();
        assert_eq!((names(&mods).as_str(), out.index), ("a b c d", 2));
        let first = apply(&mut mods, OrderAction::Up, 0).unwrap();
        assert!(!first.changed && first.message == "a is already first" && names(&mods) == "a b c d");
        let last = apply(&mut mods, OrderAction::Down, 3).unwrap();
        assert!(!last.changed && last.message == "d is already last");
    }

    #[test]
    fn to_top_and_to_bottom_jump_across_the_whole_list_and_keep_everyone_elses_order() {
        let mut mods = list("a+ b- c+ d+ e-");
        let out = apply(&mut mods, OrderAction::ToTop, 3).unwrap();
        assert_eq!((names(&mods).as_str(), out.index, out.changed), ("d a b c e", 0, true));
        assert!(out.message.contains("loads first") && out.message.contains("below it wins"));
        assert_eq!(orders(&mods), vec![1, 2, 3, 4, 5]);
        let out = apply(&mut mods, OrderAction::ToBottom, 1).unwrap();
        assert_eq!((names(&mods).as_str(), out.index), ("d b c e a", 4), "the disabled and enabled mods alike keep their relative order");
        assert!(out.message.contains("wins conflicts"));
        assert!(!apply(&mut mods, OrderAction::ToBottom, 4).unwrap().changed);
        assert!(apply(&mut mods, OrderAction::ToTop, 0).unwrap().message.contains("already at the top"));
        assert!(apply(&mut mods, OrderAction::ToBottom, 4).unwrap().message.contains("already at the bottom"));
    }

    #[test]
    fn enabled_to_top_makes_one_continuous_run_and_keeps_both_groups_in_order() {
        let mut mods = list("a+ b- c+ d- e+ f-");
        let out = apply(&mut mods, OrderAction::EnabledToTop, 2).unwrap();
        assert_eq!(names(&mods), "a c e b d f");
        assert_eq!(orders(&mods), vec![1, 2, 3, 4, 5, 6], "the load order is continuous again");
        assert!(out.changed && out.message.contains("3 enabled") && out.message.contains("disabled mods follow"), "{}", out.message);
        assert_eq!(out.index, 1, "the mod you had selected is reported at its new place");
        assert!(mods[..3].iter().all(|m| m.enabled) && mods[3..].iter().all(|m| !m.enabled));
    }

    #[test]
    fn enabled_to_top_after_unchecking_one_closes_the_gap() {
        let mut mods = list("a+ b+ c+ d+");
        mods[1].enabled = false; // the user unchecks b
        apply(&mut mods, OrderAction::EnabledToTop, 0).unwrap();
        assert_eq!(names(&mods), "a c d b", "the disabled mod drops below the enabled run");
        mods[1].enabled = false; // and unchecks c as well
        apply(&mut mods, OrderAction::EnabledToTop, 0).unwrap();
        assert_eq!(names(&mods), "a d c b", "c joins the disabled mods, keeping its place among them");
    }

    #[test]
    fn enabled_to_top_does_nothing_when_already_grouped_or_when_nothing_is_enabled_and_is_idempotent() {
        let mut grouped = list("a+ b+ c- d-");
        let out = apply(&mut grouped, OrderAction::EnabledToTop, 0).unwrap();
        assert!(!out.changed && out.message == "The 2 enabled mod(s) are already together at the top");
        let mut none = list("a- b-");
        assert_eq!(apply(&mut none, OrderAction::EnabledToTop, 0).unwrap().message, "No mods are enabled, so there is nothing to move");
        let mut all = list("a+ b+ c+");
        assert!(!apply(&mut all, OrderAction::EnabledToTop, 0).unwrap().changed);
        let mut mixed = list("a- b+ c- d+");
        apply(&mut mixed, OrderAction::EnabledToTop, 0).unwrap();
        let once = names(&mixed);
        assert!(!apply(&mut mixed, OrderAction::EnabledToTop, 0).unwrap().changed);
        assert_eq!(names(&mixed), once);
    }

    #[test]
    fn the_list_is_first_put_in_load_order_sequence_so_a_stale_vector_order_cannot_matter() {
        let mut mods = list("a+ b+ c+");
        mods[0].load_order = 3; mods[1].load_order = 1; mods[2].load_order = 2; // vector order is a b c, but the load order is b c a
        let out = apply(&mut mods, OrderAction::ToBottom, 0).unwrap();
        assert_eq!(names(&mods), "c a b", "index 0 means the first mod in load order (b), which moved to the bottom");
        assert_eq!((orders(&mods), out.index), (vec![1, 2, 3], 2));
        let mut again = list("a+ b+ c+");
        again[0].load_order = 3; again[1].load_order = 1; again[2].load_order = 2;
        let top = apply(&mut again, OrderAction::Up, 0).unwrap();
        assert!(!top.changed && top.message == "b is already first", "{}", top.message);
    }

    #[test]
    fn an_enabled_to_top_does_not_change_which_mod_wins_a_conflict() {
        let dir = crate::test_util::TempDir::new("modorder-winners");
        let mut mods = Vec::new();
        for (index, (name, enabled)) in [("First", true), ("Off", false), ("Second", true), ("Off2", false), ("Third", true)].into_iter().enumerate() {
            dir.write(&format!("lib/{name}/Meshes/rock.nif"), name.as_bytes());
            mods.push(ModEntry { name: name.into(), source: dir.path().join("lib").join(name), enabled, load_order: index + 1, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        }
        let winner = |mods: &[ModEntry]| deploy::analyze_conflicts(mods).unwrap().into_iter().find(|c| c.path.starts_with("Data files")).unwrap().resolution;
        let before = winner(&mods);
        apply(&mut mods, OrderAction::EnabledToTop, 0).unwrap();
        assert_eq!(winner(&mods), before, "the relative order of the enabled mods did not change");
        assert!(before.contains("Third"));
        apply(&mut mods, OrderAction::ToBottom, 0).unwrap();
        assert!(winner(&mods).contains("First"), "moving First to the bottom makes it win");
    }

    #[test]
    fn empty_lists_and_out_of_range_positions_are_handled() {
        assert!(apply(&mut [], OrderAction::Up, 0).unwrap_err().to_string().contains("no mods"));
        assert!(move_to(&mut [], 0, 0).is_err());
        let mut mods = list("a+ b+");
        assert_eq!(apply(&mut mods, OrderAction::ToBottom, 99).unwrap().index, 1, "an index past the end means the last mod");
        assert!(move_to(&mut mods, 0, 5).is_err() && move_to(&mut mods, 5, 0).is_err());
    }

    #[test]
    fn move_to_places_the_mod_at_the_requested_final_position() {
        let mut mods = list("a+ b+ c+ d+ e+");
        let out = move_to(&mut mods, 0, 3).unwrap();
        assert_eq!((names(&mods).as_str(), out.index, out.message.as_str()), ("b c d a e", 3, "Moved a to load order 4"));
        move_to(&mut mods, 4, 1).unwrap();
        assert_eq!(names(&mods), "b e c d a");
        let same = move_to(&mut mods, 2, 2).unwrap();
        assert!(!same.changed && same.message == "c stays at load order 3");
        assert_eq!(orders(&mods), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn dropping_onto_a_slot_translates_to_the_right_final_position() {
        let centers = [10.0, 30.0, 50.0, 70.0];
        assert_eq!([drop_slot(&centers, 0.0), drop_slot(&centers, 25.0), drop_slot(&centers, 31.0), drop_slot(&centers, 999.0)], [0, 1, 2, 4]);
        assert_eq!(drop_slot(&[], 5.0), 0);
        // dragging row 1 of 4
        assert_eq!([drop_target(1, 0), drop_target(1, 1), drop_target(1, 2), drop_target(1, 4)], [0, 1, 1, 3], "slots just above and just below the row itself change nothing");
        for from in 0..4 { for slot in 0..=4 {
            let mut mods = list("a+ b+ c+ d+");
            let to = drop_target(from, slot);
            assert!(to < 4, "from {from} slot {slot}");
            let name = mods[from].name.clone();
            move_to(&mut mods, from, to).unwrap();
            let expected_position = if slot > from { slot - 1 } else { slot };
            assert_eq!(mods[expected_position].name, name, "from {from} dropped in slot {slot}");
        } }
    }

    #[test]
    fn the_state_helpers_queue_a_deployment_only_when_the_order_really_changed() {
        let mut state = State { mods: list("a+ b+ c+"), ..State::default() };
        assert!(!apply_to_state(&mut state, OrderAction::Up, 0).unwrap().changed && !state.deployment_pending);
        assert!(apply_to_state(&mut state, OrderAction::ToTop, 2).unwrap().changed && state.deployment_pending);
        state.deployment_pending = false;
        assert!(!move_to_in_state(&mut state, 1, 1).unwrap().changed && !state.deployment_pending);
        assert!(move_to_in_state(&mut state, 0, 2).unwrap().changed && state.deployment_pending);
    }

    #[test]
    fn every_action_is_listed_once_with_text_for_the_ui() {
        for (position, action) in OrderAction::ALL.into_iter().enumerate() {
            assert_eq!(action.index(), position, "{action:?}");
            for text in [action.label(), action.hint()] { assert!(!text.is_empty() && text.is_ascii() && !text.contains('\u{2014}'), "{action:?}: {text}"); }
        }
        let labels = OrderAction::ALL.map(OrderAction::label);
        assert_eq!(labels.iter().collect::<std::collections::HashSet<_>>().len(), labels.len());
    }

    fn strings(names: &[&str]) -> Vec<String> { names.iter().map(|name| name.to_string()).collect() }

    #[test]
    fn make_winner_moves_one_mod_below_the_lowest_of_the_others() {
        let mut mods = list("a+ b+ c+ d+");
        let outcome = make_winner(&mut mods, "a", &strings(&["b", "c"])).unwrap();
        assert_eq!(names(&mods), "b c a d", "only a moves, to just below c");
        assert_eq!(orders(&mods), vec![1, 2, 3, 4]);
        assert!(outcome.changed && outcome.index == 2, "{outcome:?}");
        assert!(outcome.message.contains("loads after b, c"), "{}", outcome.message);
    }

    #[test]
    fn make_winner_leaves_the_list_alone_when_the_mod_already_wins() {
        let mut mods = list("a+ b+ c+");
        let outcome = make_winner(&mut mods, "c", &strings(&["a", "b"])).unwrap();
        assert_eq!(names(&mods), "a b c");
        assert!(!outcome.changed);
        assert!(outcome.message.contains("already loads after"));
    }

    #[test]
    fn make_winner_does_not_move_a_mod_up() {
        let mut mods = list("a+ b+ c+ d+");
        make_winner(&mut mods, "d", &strings(&["a"])).unwrap();
        assert_eq!(names(&mods), "a b c d", "d already loads after a");
    }

    #[test]
    fn make_winner_rejects_names_that_are_not_in_the_list() {
        let mut mods = list("a+ b+");
        assert!(make_winner(&mut mods, "ghost", &strings(&["a"])).is_err());
        assert!(make_winner(&mut mods, "a", &strings(&["ghost"])).is_err());
        assert!(make_winner(&mut [], "a", &strings(&["b"])).is_err());
        assert_eq!(names(&mods), "a b");
    }

    #[test]
    fn make_winner_in_state_queues_a_deployment_only_when_the_order_changed() {
        let mut state = State { mods: list("a+ b+"), ..State::default() };
        make_winner_in_state(&mut state, "b", &strings(&["a"])).unwrap();
        assert!(!state.deployment_pending, "b already wins");
        make_winner_in_state(&mut state, "a", &strings(&["b"])).unwrap();
        assert!(state.deployment_pending);
        assert_eq!(names(&state.mods), "b a");
    }
}
