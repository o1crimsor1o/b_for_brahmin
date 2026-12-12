//! The About page: what this build is, the install and library it is working with, the helper programs it found, and where it keeps
//! its files. Both frontends draw these sections as they are, beside the app logo; a frontend may add rows about its own medium.

use crate::{archive, branches, i18n, is_ba2_file, preview, settings, tr, updates, State};
use std::path::Path;

/// A heading and its label/value rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Localized section heading.
    pub title: &'static str,
    /// Display labels and values in presentation order.
    pub rows: Vec<(&'static str, String)>,
}

/// Application display name.
pub const NAME: &str = "B for Brahmin";
/// Version from the Cargo package manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Repository URL from the Cargo package manifest.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// Repository URL of the original F76Manager.
pub const UPSTREAM: &str = "https://github.com/ModdedWolf/F76Manager";

/// The build time as `YYYY-MM-DD HH:MM UTC`, from the seconds since 1970 recorded by `build.rs`.
pub fn build_time() -> String { format_utc(env!("F76_BUILD_EPOCH").parse().unwrap_or(0)) }

/// `YYYY-MM-DD HH:MM UTC` for seconds since 1970 (days to a civil date by Howard Hinnant's algorithm).
pub fn format_utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02} UTC", rest / 3600, rest % 3600 / 60)
}

fn or_none(value: &str) -> String { if value.is_empty() { tr!("unknown").into() } else { value.to_string() } }
fn path_or(path: Option<&Path>, missing: &str) -> String { path.map_or_else(|| missing.to_string(), |path| path.display().to_string()) }

/// Everything the About page shows, in order. `extra` rows (about the frontend itself) end the build section.
pub fn sections(state: &State, state_file: &Path, extra: Vec<(&'static str, String)>) -> Vec<Section> {
    let commit = env!("F76_GIT_COMMIT");
    let mut build = vec![
        (tr!("Version"), VERSION.to_string()), (tr!("Built"), build_time()),
        (tr!("Commit"), if commit.is_empty() { tr!("not built from a git checkout").into() } else { commit.to_string() }),
        (tr!("Target"), or_none(env!("F76_TARGET"))), (tr!("Build profile"), or_none(env!("F76_PROFILE"))), (tr!("Compiler"), or_none(env!("F76_RUSTC"))),
    ];
    build.extend(extra);
    let not_set = tr!("not set");
    let game = vec![
        (tr!("Active install"), branches::active(state).map_or_else(|_| tr!("not a Steam install").to_string(), |branch| branch.name().to_string())),
        (tr!("Game folder"), path_or(state.game_dir.as_deref(), not_set)),
        (tr!("Proton prefix"), path_or(state.prefix.as_deref(), not_set)),
        (tr!("Steam build"), updates::current(state).unwrap_or_else(|| tr!("unknown").into())),
        (tr!("Deploy mode"), if state.virtual_mode { tr!("symlinks").into() } else { tr!("copies").into() }),
        (tr!("Deployed files"), if state.deployment_pending { tr!("{count} (a deploy is waiting)", count = state.deployed_files.len()) } else { state.deployed_files.len().to_string() }),
    ];
    let archives = state.mods.iter().filter(|entry| is_ba2_file(&entry.source)).count();
    let library = vec![
        (tr!("Mods"), tr!("{total}: {enabled} enabled, {archives} BA2, {loose} loose", total = state.mods.len(), enabled = state.mods.iter().filter(|entry| entry.enabled).count(), archives, loose = state.mods.len() - archives)),
        (tr!("Attached files"), state.attached_files.values().map(Vec::len).sum::<usize>().to_string()),
        (tr!("Bundles"), state.bundles.len().to_string()), (tr!("Profiles"), state.profiles.len().to_string()), (tr!("Groups"), state.groups.len().to_string()),
        (tr!("Language"), i18n::current().native_name().to_string()),
    ];
    let path = std::env::var_os("PATH").unwrap_or_default();
    let tools = vec![
        (tr!("7-Zip"), path_or(archive::archive_tool(state.seven_zip.as_deref()).as_deref(), tr!("not found; .7z and .rar imports need 7zz, 7z or 7za"))),
        (tr!("Sound player"), preview::find_player("fuz", &path).map_or_else(|_| tr!("not found; sound previews need mpv or ffplay").to_string(), |player| player.program.display().to_string())),
    ];
    let files = settings::locations(state, state_file).into_iter().map(|(label, path)| (label, path.display().to_string())).collect();
    let credits = vec![(tr!("Project"), REPOSITORY.to_string()), (tr!("Port of"), UPSTREAM.to_string()), (tr!("License"), env!("CARGO_PKG_LICENSE").to_string())];
    vec![
        Section { title: tr!("This build"), rows: build }, Section { title: tr!("Game"), rows: game }, Section { title: tr!("Library"), rows: library },
        Section { title: tr!("Helper programs"), rows: tools }, Section { title: tr!("Where the manager keeps its files"), rows: files }, Section { title: tr!("Credits"), rows: credits },
    ]
}

/// Animation frame width in pixels.
pub const BRAHMIN_WIDTH: usize = 64;
/// Animation frame height in pixels.
pub const BRAHMIN_HEIGHT: usize = 32;
/// Number of frames in the mascot animation loop.
pub const BRAHMIN_FRAMES: usize = 8;
const BRAHMIN_FRAME_BYTES: usize = BRAHMIN_WIDTH * BRAHMIN_HEIGHT * 4;
const BRAHMIN_WALK: &[u8; BRAHMIN_FRAME_BYTES * BRAHMIN_FRAMES] =
    include_bytes!("../share/icons/brahmin-walk.rgba");

/// Return the RGBA bytes of one frame, wrapping the index through the animation loop.
pub fn brahmin_frame(index: usize) -> &'static [u8] {
    let start = index % BRAHMIN_FRAMES * BRAHMIN_FRAME_BYTES;
    &BRAHMIN_WALK[start..start + BRAHMIN_FRAME_BYTES]
}

/// Walk a path and turn back at its ends. The gait and the path advance independently.
pub fn brahmin_step(seconds: f64, pace: f64, offset: f64) -> (usize, f32, bool) {
    let stride = ((seconds / 0.14 + offset * BRAHMIN_FRAMES as f64) as usize) % BRAHMIN_FRAMES;
    let along = (seconds * pace + offset).rem_euclid(2.0);
    let facing_left = along >= 1.0;
    let position = if facing_left { 2.0 - along } else { along };
    (stride, position as f32, facing_left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn the_brahmin_changes_gait_and_reverses_at_the_end_of_the_track() {
        let first = brahmin_step(0.0, 0.25, 0.0);
        let walking = brahmin_step(0.20, 0.25, 0.0);
        let turning = brahmin_step(4.0, 0.25, 0.0);
        assert_ne!(brahmin_frame(first.0), brahmin_frame(walking.0));
        assert!(walking.1 > first.1 && !walking.2);
        assert_eq!((turning.1, turning.2), (1.0, true));
        assert!(brahmin_step(5.0, 0.25, 0.0).1 < turning.1);
    }

    #[test]
    fn utc_dates_come_out_right_across_leap_years_and_centuries() {
        assert_eq!(format_utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(format_utc(1_798_761_599), "2026-12-31 23:59 UTC");
        assert_eq!(format_utc(4_107_542_400), "2100-03-01 00:00 UTC");
    }

    #[test]
    fn every_section_is_filled_and_the_build_facts_come_from_the_build_script() {
        let dir = TempDir::new("about");
        let state_file = dir.path().join("state.json");
        let sections = sections(&State::default(), &state_file, vec![("Terminal", "24-bit color".into())]);
        assert!(sections.iter().all(|section| !section.rows.is_empty() && section.rows.iter().all(|(label, value)| !label.is_empty() && !value.is_empty())), "{sections:?}");
        let build = &sections[0].rows;
        assert_eq!(build[0], ("Version", VERSION.to_string()));
        assert!(build[1].1.ends_with(" UTC") && !build[1].1.starts_with("1970"), "{build:?}");
        assert_eq!(build.last().unwrap().0, "Terminal", "a frontend's own rows end the build section");
        assert!(sections.iter().any(|section| section.rows.iter().any(|(_, value)| value == &state_file.display().to_string())));
    }
}
