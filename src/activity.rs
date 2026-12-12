//! The activity log: a history of what the manager did to the game folder, the INI files and the mod library, shown on the Activity
//! page of both interfaces. Every operation that changes files records itself here (from the library, so the TUI and the GUI log
//! the same things), with whether it worked and the same message the status bar showed.
//!
//! The log is `activity.jsonl` next to the state file, one JSON object per line. Writing to it never makes an operation fail. It
//! is trimmed to the newest [`KEEP`] entries once it grows past [`MAX`].

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

/// Entry count above which the activity log is trimmed.
pub const MAX: usize = 2000;
/// Number of recent entries retained after trimming.
pub const KEEP: usize = 1000;

/// One recorded manager operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Seconds since the Unix epoch.
    pub at: u64,
    /// Operation name used in the activity view.
    pub action: String,
    /// Whether the operation succeeded.
    pub ok: bool,
    /// Description of the result or failure.
    pub detail: String,
    /// The specifics, one per line: the files a deploy added, updated or removed, the mods a profile turned on or off, and so on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")] pub items: Vec<String>,
}

impl Entry {
    /// `2026-11-25 21:04:05 UTC  Deploy  Deployed 3 files…`, with `FAILED` for failures.
    pub fn line(&self) -> String { format!("{}  {}{}  {}", format_time(self.at), self.action, if self.ok { "" } else { " FAILED" }, self.detail) }
    /// Up to `limit` of the specifics, then how many more there are, for the Activity page.
    pub fn item_lines(&self, limit: usize) -> Vec<String> {
        let mut lines: Vec<String> = self.items.iter().take(limit).cloned().collect();
        if self.items.len() > limit { lines.push(crate::tr!("and {count} more", count = self.items.len() - limit)); }
        lines
    }
}

/// The most specifics kept with one entry, so a deploy of hundreds of files keeps the log small.
pub const MAX_ITEMS: usize = 40;

/// Return the activity log path beside the state file.
pub fn log_path(state_file: &Path) -> PathBuf { state_file.parent().unwrap_or(Path::new(".")).join("activity.jsonl") }

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_secs()).unwrap_or_default() }

/// Add an entry. Errors are ignored: the log must never stop the operation it describes.
pub fn record(state_file: &Path, action: &str, ok: bool, detail: &str) { record_with(state_file, action, ok, detail, Vec::new()) }
/// [`record`] with the specifics of what was done (at most [`MAX_ITEMS`] are kept, with a count of the rest).
pub fn record_with(state_file: &Path, action: &str, ok: bool, detail: &str, mut items: Vec<String>) {
    if items.len() > MAX_ITEMS { let rest = items.len() - MAX_ITEMS + 1; items.truncate(MAX_ITEMS - 1); items.push(crate::tr!("and {count} more", count = rest)); }
    let _ = append(state_file, Entry { at: now(), action: action.into(), ok, detail: detail.into(), items });
}

fn append(state_file: &Path, entry: Entry) -> Result<()> {
    let path = log_path(state_file);
    let folder = crate::safe_files::Folder::open(path.parent().unwrap_or(Path::new(".")), true)?;
    let name = path.file_name().expect("activity log has a filename");
    let mut line = serde_json::to_string(&entry)?;
    line.push('\n');
    match folder.read(name) {
        Ok(bytes) => {
            let mut updated = String::from_utf8(bytes.clone())?;
            // A line cut short by a crash would swallow this entry.
            if !updated.is_empty() && !updated.ends_with('\n') { updated.push('\n'); }
            updated.push_str(&line);
            let lines: Vec<&str> = updated.lines().collect();
            if lines.len() > MAX { updated = lines[lines.len() - KEEP..].join("\n") + "\n"; }
            folder.replace(name, &bytes, updated.as_bytes())?;
        }
        Err(error) if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => folder.create(name, line.as_bytes())?,
        Err(error) => return Err(error),
    }
    Ok(())
}

/// Record how `result` went under `action` and hand it back unchanged: the message from `describe` on success, the error on failure.
pub fn logged<T>(state_file: &Path, action: &str, result: Result<T>, describe: impl FnOnce(&T) -> String) -> Result<T> {
    match &result { Ok(value) => record(state_file, action, true, &describe(value)), Err(error) => record(state_file, action, false, &format!("{error:#}")) }
    result
}
/// [`logged`] where `describe` also lists the specifics.
pub fn logged_with<T>(state_file: &Path, action: &str, result: Result<T>, describe: impl FnOnce(&T) -> (String, Vec<String>)) -> Result<T> {
    match &result { Ok(value) => { let (detail, items) = describe(value); record_with(state_file, action, true, &detail, items) } Err(error) => record(state_file, action, false, &format!("{error:#}")) }
    result
}

/// The newest `limit` entries, newest first. Lines that cannot be read (a crash mid-write) are skipped.
pub fn recent(state_file: &Path, limit: usize) -> Vec<Entry> {
    let path = log_path(state_file);
    let text = path.parent().and_then(|parent| crate::safe_files::Folder::open(parent, false).ok())
        .and_then(|folder| folder.read(path.file_name()?).ok()).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
    text.lines().rev().filter_map(|line| serde_json::from_str(line).ok()).take(limit).collect()
}

/// A Unix time as `YYYY-MM-DD HH:MM:SS UTC` (civil calendar from days since the epoch, so no time-zone database is needed).
pub fn format_time(at: u64) -> String {
    let (days, seconds) = ((at / 86_400) as i64, at % 86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::{fs, io::Write};

    #[test]
    fn specifics_are_kept_with_an_entry_up_to_a_limit_and_old_logs_still_read() {
        let dir = TempDir::new("activity-items");
        let state_file = dir.path().join("state/state.json");
        record_with(&state_file, "Deploy", true, "Deployed 2 files", vec!["added a.ba2".into(), "removed b.ini".into()]);
        record_with(&state_file, "Deploy", true, "Deployed 100 files", (0..100).map(|n| format!("added {n}.nif")).collect());
        let entries = recent(&state_file, 10);
        assert_eq!(entries[1].items, ["added a.ba2", "removed b.ini"]);
        assert_eq!(entries[0].items.len(), MAX_ITEMS, "a long list is cut");
        assert_eq!(entries[0].items.last().unwrap(), "and 61 more");
        assert_eq!(entries[1].item_lines(1), ["added a.ba2", "and 1 more"]);
        // a line written before entries had specifics still reads
        fs::write(log_path(&state_file), "{\"at\":1,\"action\":\"Deploy\",\"ok\":true,\"detail\":\"old\"}\n").unwrap();
        assert!(recent(&state_file, 1)[0].items.is_empty());
    }

    #[test]
    fn entries_come_back_newest_first_and_failures_are_marked() {
        let dir = TempDir::new("activity");
        let state_file = dir.path().join("state/state.json");
        assert!(recent(&state_file, 10).is_empty());
        record(&state_file, "Deploy", true, "Deployed 3 files");
        let failed: Result<()> = logged(&state_file, "Launch", Err(anyhow::anyhow!("steam missing")), |_| unreachable!());
        assert!(failed.is_err(), "the result is handed back unchanged");
        let entries = recent(&state_file, 10);
        assert_eq!(entries.iter().map(|entry| (entry.action.as_str(), entry.ok, entry.detail.as_str())).collect::<Vec<_>>(), [("Launch", false, "steam missing"), ("Deploy", true, "Deployed 3 files")]);
        assert!(entries[0].line().contains("  Launch FAILED  steam missing"), "{}", entries[0].line());
        assert_eq!(recent(&state_file, 1).len(), 1);
    }

    #[test]
    fn an_activity_log_symlink_cannot_receive_writes() {
        let dir = TempDir::new("activity-link");
        let state_file = dir.path().join("state/state.json");
        let outside = dir.write("outside.txt", b"keep me");
        fs::create_dir_all(state_file.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, log_path(&state_file)).unwrap();
        record(&state_file, "Edit config", true, "Updated");
        assert_eq!(fs::read(outside).unwrap(), b"keep me");
        assert!(recent(&state_file, 5).is_empty());
    }

    #[test]
    fn the_log_is_trimmed_and_a_damaged_line_is_skipped() {
        let dir = TempDir::new("activity-trim");
        let state_file = dir.path().join("state.json");
        for index in 0..=MAX { record(&state_file, "Step", true, &index.to_string()); }
        let entries = recent(&state_file, usize::MAX);
        assert_eq!(entries.len(), KEEP);
        assert_eq!(entries[0].detail, MAX.to_string(), "the newest entries are kept");
        fs::OpenOptions::new().append(true).open(log_path(&state_file)).unwrap().write_all(b"{\"at\":1,\"act").unwrap();
        record(&state_file, "After", true, "");
        assert_eq!(recent(&state_file, 2).iter().map(|entry| entry.action.as_str()).collect::<Vec<_>>(), ["After", "Step"]);
    }

    #[test]
    fn times_are_shown_as_utc_dates() {
        assert_eq!(format_time(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_time(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(format_time(1_795_640_645), "2026-11-25 21:04:05 UTC");
    }

    #[test]
    fn a_log_that_cannot_be_written_does_not_get_in_the_way() {
        let dir = TempDir::new("activity-blocked");
        dir.write("blocker", b"a file where the state folder should be");
        record(&dir.path().join("blocker/state.json"), "Deploy", true, "ok");
        assert!(recent(&dir.path().join("blocker/state.json"), 5).is_empty());
    }
}
