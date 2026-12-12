//! Game updates: the Steam build id each install had when the manager last deployed to it (or first saw it), so a new build is
//! noticed at startup and by the health check until the next deploy, which checks archive lists and replaced game files again.

use crate::{tr, State};

/// A game update since the last deploy: the build ids before and now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    /// Previously recorded Steam build ID.
    pub from: String,
    /// Current Steam build ID.
    pub to: String,
}
impl Update {
    /// Format the build change for display.
    pub fn message(&self) -> String {
        tr!("Fallout 76 was updated (build {from} to {to}). Deploy again so the archive lists and replaced game files are checked; some mods may need an update too", from = self.from, to = self.to)
    }
}

/// The install's current Steam build id, if it is a Steam install.
pub fn current(state: &State) -> Option<String> { state.data_dir().ok()?.parent().and_then(crate::launch::build_id) }
/// Builds are remembered per install folder, so switching between Live and PTS is not taken for an update.
fn key(state: &State) -> Option<String> { state.game_dir.as_ref().map(|dir| dir.to_string_lossy().into_owned()) }

/// The update since the build last recorded for this install, if the build changed.
pub fn pending(state: &State) -> Option<Update> {
    let seen = state.seen_builds.get(&key(state)?)?;
    current(state).filter(|now| now != seen).map(|to| Update { from: seen.clone(), to })
}
/// Record the current build for an install the manager has not seen yet (nothing to report on a first run). Returns whether the state
/// changed and should be saved.
pub fn note(state: &mut State) -> bool {
    let (Some(key), Some(now)) = (key(state), current(state)) else { return false };
    if state.seen_builds.contains_key(&key) { return false; }
    state.seen_builds.insert(key, now);
    true
}
/// Take the current build as seen (after a deploy).
pub fn acknowledge(state: &mut State) { if let (Some(key), Some(now)) = (key(state), current(state)) { state.seen_builds.insert(key, now); } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    fn set_build(dir: &TempDir, folder: &str, app: &str, build: &str) { dir.write(&format!("steamapps/appmanifest_{app}.acf"), format!("\"AppState\"\n{{\n\t\"installdir\"\t\t\"{folder}\"\n\t\"buildid\"\t\t\"{build}\"\n}}\n").as_bytes()); }

    #[test]
    fn a_new_build_is_reported_until_the_next_deploy_and_other_installs_are_kept_apart() {
        let dir = TempDir::new("updates");
        std::fs::create_dir_all(dir.path().join("steamapps/common/Fallout76/Data")).unwrap();
        set_build(&dir, "Fallout76", "1151340", "100");
        let mut state = State { game_dir: Some(dir.path().join("steamapps/common/Fallout76")), ..State::default() };
        assert_eq!(pending(&state), None, "nothing is known before the first look");
        assert!(note(&mut state) && !note(&mut state), "the first build is recorded once");
        assert_eq!(pending(&state), None);
        set_build(&dir, "Fallout76", "1151340", "101");
        let update = pending(&state).unwrap();
        assert_eq!((update.from.as_str(), update.to.as_str()), ("100", "101"));
        assert!(update.message().contains("100") && update.message().contains("101"));
        acknowledge(&mut state);
        assert_eq!(pending(&state), None, "a deploy takes the new build as seen");
        // the PTS install has its own build, which is not an update of the Live one
        std::fs::create_dir_all(dir.path().join("steamapps/common/Fallout76 PTS/Data")).unwrap();
        set_build(&dir, "Fallout76 PTS", "1836200", "555");
        state.game_dir = Some(dir.path().join("steamapps/common/Fallout76 PTS"));
        assert!(note(&mut state));
        assert_eq!(pending(&state), None);
        state.game_dir = Some(dir.path().join("steamapps/common/Fallout76"));
        assert_eq!(pending(&state), None);
    }
}
