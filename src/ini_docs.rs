//! The `Fallout76Custom.ini` / `Fallout76Prefs.ini` pair held in memory, so tweaks can be applied, inspected and tested without
//! touching disk. Custom.ini overrides Prefs.ini in game, which is why most tweaks write to both files.

use crate::{atomic_write, backup_ini, custom_ini_path, ini_value, normalize_ini, remove_ini_value, set_ini_value};
use anyhow::Result;
use std::{fs, path::{Path, PathBuf}, time::SystemTime};

/// Select one of the game's two INI documents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IniTarget {
    /// User overrides in Fallout76Custom.ini.
    Custom,
    /// Game preferences in Fallout76Prefs.ini.
    Prefs,
}

/// In-memory INI pair with the original text retained for change detection.
pub struct IniDocs {
    custom_path: PathBuf,
    prefs_path: PathBuf,
    custom: String,
    prefs: String,
    original_custom: String,
    original_prefs: String,
    /// Files that exist but could not be read as UTF-8 text. They are loaded as empty, so saving is refused to avoid rewriting them.
    unreadable: Vec<String>,
    /// Size and modification time of both files when they were last read or written, to notice edits made outside the manager.
    disk: [Stamp; 2],
}

impl DiskSync {
    /// The status-bar line for this result, or `None` when there is nothing to say. `what` names what was re-read ("tweaks",
    /// "Pip-Boy colors") and `reload` says how to discard and re-read in this interface ("press d").
    pub fn notice(self, what: &str, reload: &str) -> Option<String> {
        match self {
            Self::Unchanged => None,
            Self::Reloaded { kept: 0 } => Some(format!("The INI files changed outside the manager; {what} were read again")),
            Self::Reloaded { kept } => Some(format!("The INI files changed outside the manager; {what} were read again and your {kept} unsaved change(s) still apply")),
            Self::Conflict => Some(format!("The INI files changed outside the manager while you have unsaved direct INI edits, which cannot be carried over. Saving is blocked; {reload} to read the files again")),
        }
    }
}

/// How often the frontends check the INI files while the Tweaks or Pip-Boy page is open.
pub const WATCH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Size and modification time of a file, or `None` when it does not exist.
type Stamp = Option<(u64, Option<SystemTime>)>;
fn stamp(path: &Path) -> Stamp { fs::metadata(path).ok().map(|metadata| (metadata.len(), metadata.modified().ok())) }

/// An INI file opened in an editor for the whole text, and when it was read: saving refuses to write over anything that changed it
/// since (a deploy rewriting the archive lists, a tweak or Pip-Boy save, a profile load, another program).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedIni {
    /// Path of the file loaded into the raw editor.
    pub path: PathBuf, stamp: Stamp,
}

impl OpenedIni {
    /// Read `path` (empty when it does not exist yet; see [`read_text`]).
    pub fn open(path: &Path) -> Result<(Self, String)> {
        let stamp = stamp(path);
        let text = read_text(path)?;
        Ok((Self { path: path.to_path_buf(), stamp }, text))
    }
    /// Whether the observed file stamp differs from the one recorded on open.
    pub fn changed_on_disk(&self) -> bool { stamp(&self.path) != self.stamp }
    /// Write `text` after a backup (see [`write_text`]), unless the file changed since it was read.
    pub fn save(&mut self, text: &str, backups_dir: &Path) -> Result<Option<PathBuf>> {
        anyhow::ensure!(!self.changed_on_disk(), "{}", crate::tr!("{path} changed since it was opened (by a deploy, a tweak save or another program); reload it, then make the change again", path = self.path.display()));
        let backup = write_text(&self.path, text, backups_dir)?;
        self.stamp = stamp(&self.path);
        Ok(backup)
    }
}

/// What [`TweakSession::sync_with_disk`](crate::tweaks::TweakSession::sync_with_disk) and the Pip-Boy equivalent found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskSync {
    /// The files are as they were read.
    Unchanged,
    /// The files changed outside the manager and were read again; `kept` unsaved choices still apply on top of them.
    Reloaded {
        /// Number of pending edits retained during reload.
        kept: usize,
    },
    /// The files changed outside the manager, but there are unsaved direct INI edits that cannot be re-applied, so nothing was re-read.
    /// Saving is refused until the edits are discarded. Reported once per change.
    Conflict,
}

/// A whole INI file for the full-file editors of both interfaces: its text, or nothing when it does not exist yet. A file that cannot
/// be read as UTF-8 text is an error, so an editor never shows it as empty and then saves over it.
pub fn read_text(path: &Path) -> Result<String> {
    match fs::read(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(anyhow::anyhow!("{}", crate::tr!("{path} cannot be read: {error}", path = path.display(), error))),
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{}", crate::tr!("{path} is not UTF-8 text; edit it with another program", path = path.display()))),
    }
}

/// Save a whole INI file edited as text: CRLF line endings, written atomically after a backup of the old file. Returns the backup.
pub fn write_text(path: &Path, text: &str, backups_dir: &Path) -> Result<Option<PathBuf>> {
    anyhow::ensure!(!text.contains('\0'), "{}", crate::tr!("INI content cannot contain NUL bytes"));
    let backup = backup_ini(path, backups_dir)?;
    let normalized = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n");
    atomic_write(path, normalized.as_bytes())?;
    Ok(backup)
}

impl IniDocs {
    /// Read both INI files of a Wine/Proton prefix (a missing file is an empty document).
    pub fn load(prefix: &Path) -> Self {
        let custom_path = custom_ini_path(prefix);
        let prefs_path = custom_path.with_file_name("Fallout76Prefs.ini");
        Self::load_paths(custom_path, prefs_path)
    }

    /// In-memory documents with no backing files (`save` is refused). Used by tests and previews.
    pub fn from_text(custom: &str, prefs: &str) -> Self {
        let (custom, prefs) = (normalize_ini(custom), normalize_ini(prefs));
        Self { custom_path: PathBuf::new(), prefs_path: PathBuf::new(), original_custom: custom.clone(), original_prefs: prefs.clone(), custom, prefs, unreadable: Vec::new(), disk: [None, None] }
    }

    /// Return the path for the selected INI.
    pub fn path(&self, target: IniTarget) -> &Path { match target { IniTarget::Custom => &self.custom_path, IniTarget::Prefs => &self.prefs_path } }
    /// Return the current in-memory text for the selected INI.
    pub fn text(&self, target: IniTarget) -> &str { match target { IniTarget::Custom => &self.custom, IniTarget::Prefs => &self.prefs } }
    fn text_mut(&mut self, target: IniTarget) -> &mut String { match target { IniTarget::Custom => &mut self.custom, IniTarget::Prefs => &mut self.prefs } }

    /// Look up a key in the selected INI without consulting the other document.
    pub fn get(&self, target: IniTarget, section: &str, key: &str) -> Option<String> { ini_value(self.text(target), section, key) }

    /// The value the game effectively sees: Custom.ini wins when it holds a non-empty value, otherwise Prefs.ini.
    pub fn merged(&self, section: &str, key: &str) -> Option<String> {
        match self.get(IniTarget::Custom, section, key) { Some(value) if !value.is_empty() => Some(value), _ => self.get(IniTarget::Prefs, section, key) }
    }

    /// Edit a key in memory in the selected INI.
    pub fn set(&mut self, target: IniTarget, section: &str, key: &str, value: &str) {
        let updated = set_ini_value(self.text(target), section, key, value);
        *self.text_mut(target) = updated;
    }
    /// Write to Custom.ini and Prefs.ini.
    pub fn set_both(&mut self, section: &str, key: &str, value: &str) { self.set(IniTarget::Custom, section, key, value); self.set(IniTarget::Prefs, section, key, value); }

    /// Remove a key in memory from the selected INI.
    pub fn remove(&mut self, target: IniTarget, section: &str, key: &str) {
        let updated = remove_ini_value(self.text(target), section, key);
        *self.text_mut(target) = updated;
    }
    /// Remove a key from both in-memory documents.
    pub fn remove_both(&mut self, section: &str, key: &str) { self.remove(IniTarget::Custom, section, key); self.remove(IniTarget::Prefs, section, key); }

    /// Whether the selected INI differs from its original text.
    pub fn is_changed(&self, target: IniTarget) -> bool { match target { IniTarget::Custom => self.custom != self.original_custom, IniTarget::Prefs => self.prefs != self.original_prefs } }
    /// Whether either INI has changed in memory.
    pub fn is_dirty(&self) -> bool { self.is_changed(IniTarget::Custom) || self.is_changed(IniTarget::Prefs) }

    fn backed_by_files(&self) -> bool { !self.custom_path.as_os_str().is_empty() }
    /// True when either file's size or modification time differs from when it was last read or written here.
    pub fn disk_changed(&self) -> bool { self.backed_by_files() && [stamp(&self.custom_path), stamp(&self.prefs_path)] != self.disk }
    /// The files as they are on disk now, or `None` for documents not backed by files.
    pub fn reread(&self) -> Option<IniDocs> { self.backed_by_files().then(|| IniDocs::load_paths(self.custom_path.clone(), self.prefs_path.clone())) }
    fn load_paths(custom_path: PathBuf, prefs_path: PathBuf) -> Self {
        let mut unreadable = Vec::new();
        let mut read = |path: &Path| match fs::read(path) {
            Ok(bytes) => match String::from_utf8(bytes) { Ok(text) => normalize_ini(&text), Err(_) => { unreadable.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned()); String::new() } },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => { unreadable.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned()); String::new() }
        };
        let (custom, prefs) = (read(&custom_path), read(&prefs_path));
        let disk = [stamp(&custom_path), stamp(&prefs_path)];
        Self { custom_path, prefs_path, original_custom: custom.clone(), original_prefs: prefs.clone(), custom, prefs, unreadable, disk }
    }
    /// True when `other` read the same file contents as these documents were based on.
    pub fn same_base(&self, other: &IniDocs) -> bool { self.original_custom == other.original_custom && self.original_prefs == other.original_prefs && self.unreadable == other.unreadable }
    /// Take `other`'s file stamps, after checking that only the stamps changed (a touch, or a save that wrote the same text).
    pub fn adopt_stamps(&mut self, other: &IniDocs) { self.disk = other.disk; }

    /// Write every changed file (CRLF, atomically), backing up the existing file first. Returns the backups that were made. Refused
    /// when a file changed on disk since it was read, so an edit made outside the manager is never silently overwritten.
    pub fn save(&mut self, backups_dir: &Path) -> Result<Vec<PathBuf>> {
        anyhow::ensure!(self.backed_by_files(), "these INI documents are not backed by files");
        anyhow::ensure!(self.unreadable.is_empty(), "{} could not be read as UTF-8 text, so saving would overwrite it with only the changed keys. Fix or remove the non-text bytes first", self.unreadable.join(" and "));
        if self.disk_changed() {
            let fresh = self.reread().expect("backed by files");
            anyhow::ensure!(self.same_base(&fresh), "the INI files changed outside the manager since they were read; discard your changes to re-read them, then make them again");
            self.adopt_stamps(&fresh);
        }
        let mut backups = Vec::new();
        for target in [IniTarget::Custom, IniTarget::Prefs] {
            if !self.is_changed(target) { continue; }
            let path = self.path(target).to_path_buf();
            if let Some(backup) = backup_ini(&path, backups_dir)? { backups.push(backup); }
            atomic_write(&path, self.text(target).replace('\n', "\r\n").as_bytes())?;
            match target { IniTarget::Custom => self.original_custom = self.custom.clone(), IniTarget::Prefs => self.original_prefs = self.prefs.clone() }
        }
        self.disk = [stamp(&self.custom_path), stamp(&self.prefs_path)];
        Ok(backups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn an_opened_ini_is_not_saved_over_a_change_made_since_it_was_read() {
        let dir = crate::test_util::TempDir::new("opened-ini");
        let path = dir.write("Fallout76Custom.ini", b"[Archive]\r\nsResourceIndexFileList=f76i1.ba2\r\n");
        let (mut opened, text) = OpenedIni::open(&path).unwrap();
        assert!(text.contains("f76i1.ba2") && !opened.changed_on_disk());
        opened.save("[Archive]\nsResourceIndexFileList=a.ba2\n", &dir.path().join("Backups")).unwrap();
        assert!(!opened.changed_on_disk(), "its own save is not a change from outside");
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&path, "[Archive]\r\nsResourceIndexFileList=f76i1.ba2,f76i2.ba2\r\n").unwrap();
        assert!(opened.changed_on_disk());
        assert!(opened.save("old text", &dir.path().join("Backups")).unwrap_err().to_string().contains("changed since it was opened"));
        assert!(fs::read_to_string(&path).unwrap().contains("f76i2.ba2"), "the newer file is kept");
    }

    #[test]
    fn disk_sync_notices_say_what_happened() {
        assert_eq!(DiskSync::Unchanged.notice("tweaks", "press d"), None);
        assert!(DiskSync::Reloaded { kept: 0 }.notice("tweaks", "press d").unwrap().ends_with("tweaks were read again"));
        assert!(DiskSync::Reloaded { kept: 2 }.notice("tweaks", "press d").unwrap().contains("your 2 unsaved change(s) still apply"));
        assert!(DiskSync::Conflict.notice("tweaks", "press d").unwrap().ends_with("press d to read the files again"));
    }

    #[test]
    fn merged_prefers_a_non_empty_custom_value_and_falls_back_to_prefs() {
        let docs = IniDocs::from_text("[Display]\nfGamma=1.2\nempty=\n", "[Display]\nfGamma=1.0\nempty=fallback\nonly=prefs\n");
        assert_eq!(docs.merged("Display", "fGamma").as_deref(), Some("1.2"));
        assert_eq!(docs.merged("Display", "empty").as_deref(), Some("fallback"), "an empty Custom value does not hide Prefs");
        assert_eq!(docs.merged("Display", "only").as_deref(), Some("prefs"));
        assert_eq!(docs.merged("Display", "nothing"), None);
    }

    #[test]
    fn set_and_remove_target_the_right_files_and_track_changes() {
        let mut docs = IniDocs::from_text("[A]\nk=1\n", "[A]\nk=1\n");
        assert!(!docs.is_dirty());
        docs.set(IniTarget::Prefs, "A", "k", "2");
        assert!(docs.is_changed(IniTarget::Prefs) && !docs.is_changed(IniTarget::Custom));
        docs.set_both("A", "z", "9");
        assert_eq!((docs.get(IniTarget::Custom, "A", "z").as_deref(), docs.get(IniTarget::Prefs, "A", "z").as_deref()), (Some("9"), Some("9")));
        docs.remove_both("A", "z");
        assert_eq!(docs.get(IniTarget::Custom, "A", "z"), None);
        assert_eq!(docs.get(IniTarget::Prefs, "A", "z"), None);
        docs.set(IniTarget::Prefs, "A", "k", "1");
        assert!(!docs.is_dirty(), "putting a value back leaves nothing to save");
    }

    #[test]
    fn save_writes_only_changed_files_as_crlf_with_a_backup_and_creates_missing_ones() {
        let dir = TempDir::new("ini-docs-save");
        let prefix = dir.path().join("prefix");
        dir.write("prefix/Documents/My Games/Fallout 76/Fallout76Custom.ini", b"[A]\r\nk=1\r\n");
        let mut docs = IniDocs::load(&prefix);
        let backups = dir.path().join("Backups");
        docs.set_both("A", "k", "2");
        let made = docs.save(&backups).unwrap();
        assert_eq!(made.len(), 1, "only the existing Custom.ini needed a backup");
        let custom = fs::read_to_string(docs.path(IniTarget::Custom)).unwrap();
        assert_eq!(custom, "[A]\r\nk=2\r\n");
        assert_eq!(fs::read_to_string(docs.path(IniTarget::Prefs)).unwrap(), "[A]\r\nk=2\r\n", "a missing Prefs.ini is created");
        assert!(!docs.is_dirty());
        assert!(docs.save(&backups).unwrap().is_empty(), "saving again writes nothing");
        let prefs_before = fs::metadata(docs.path(IniTarget::Prefs)).unwrap().modified().unwrap();
        docs.set(IniTarget::Custom, "A", "k", "3");
        docs.save(&backups).unwrap();
        assert_eq!(fs::metadata(docs.path(IniTarget::Prefs)).unwrap().modified().unwrap(), prefs_before, "an unchanged file is not rewritten");
    }

    #[test]
    fn in_memory_documents_refuse_to_save() {
        assert!(IniDocs::from_text("", "").save(Path::new("/tmp/nowhere")).is_err());
    }

    #[test]
    fn an_ini_that_is_not_utf8_is_never_rewritten_from_nothing() {
        let dir = TempDir::new("ini-docs-latin1");
        let prefix = dir.path().join("prefix");
        let path = dir.path().join("prefix/Documents/My Games/Fallout 76/Fallout76Custom.ini");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"[Display]\r\n; caf\xe9 note\r\nfGamma=1.2\r\n".to_vec();
        fs::write(&path, &original).unwrap();
        let mut docs = IniDocs::load(&prefix);
        docs.set(IniTarget::Custom, "Display", "iPresentInterval", "0");
        let error = docs.save(&dir.path().join("Backups")).unwrap_err().to_string();
        assert!(error.contains("Fallout76Custom.ini") && error.contains("UTF-8"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), original, "the file is untouched");
    }

    #[test]
    fn a_missing_file_is_simply_empty_and_can_be_created() {
        let dir = TempDir::new("ini-docs-missing");
        let mut docs = IniDocs::load(&dir.path().join("prefix"));
        docs.set_both("A", "k", "v");
        assert_eq!(docs.save(&dir.path().join("Backups")).unwrap().len(), 0);
        assert!(docs.path(IniTarget::Custom).is_file());
    }
}
