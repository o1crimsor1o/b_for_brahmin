//! Editing text files inside a BA2, as the original F76Manager does: open a text entry (an `.ini`, `.json`, `.xml`, `.txt` and the
//! like) of a general archive in the library, change it, and repack the archive. The repack happens in a staging folder; the old
//! archive is backed up and only then replaced, so a failure leaves it as it was.

use crate::tr;
use crate::{activity, ba2, bundles, fold_path, library, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

/// Extensions of entries the editor offers.
pub const TEXT_EXTENSIONS: [&str; 15] = ["txt", "ini", "json", "xml", "csv", "cfg", "lst", "psc", "html", "htm", "css", "js", "yaml", "yml", "toml"];
/// Bigger text than this is not something to edit by hand in the manager.
pub const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;

/// Whether the entry extension is supported by the text editor, ignoring case.
pub fn is_text_entry(name: &str) -> bool { Path::new(&name.replace('\\', "/")).extension().is_some_and(|ext| TEXT_EXTENSIONS.iter().any(|text| ext.eq_ignore_ascii_case(text))) }

/// The text entries of an archive, sorted. A texture archive has none.
pub fn text_entries(archive: &Path) -> Result<Vec<String>> {
    let (kind, names) = ba2::list(archive)?;
    if kind != "GNRL" { return Ok(Vec::new()); }
    let mut names: Vec<String> = names.into_iter().filter(|name| is_text_entry(name)).collect();
    names.sort_by_key(|name| name.to_lowercase());
    Ok(names)
}

/// The contents of a text entry, refused when it is not UTF-8 text or too big to edit.
pub fn read_text(archive: &Path, name: &str) -> Result<String> {
    anyhow::ensure!(is_text_entry(name), "{name} is not a text file the editor opens");
    let bytes = ba2::read_entry(archive, name)?;
    anyhow::ensure!(bytes.len() <= MAX_TEXT_BYTES, "{name} is larger than 4 MiB; extract the archive to edit it");
    String::from_utf8(bytes).with_context(|| format!("{name} is not UTF-8 text"))
}

fn nanos() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default() }

/// Replace the entry `name` of the BA2 mod at `index` with `text` and repack the archive. Line endings follow the original entry
/// (text typed in with `\n` is written with `\r\n` when the entry used them). The previous archive is kept under
/// `Backups/ba2-edit-<stamp>`. A deploy is queued when the mod is enabled.
pub fn save_text(state: &mut State, state_file: &Path, index: usize, name: &str, text: &str) -> Result<String> {
    let result = save_text_unlogged(state, state_file, index, name, text);
    activity::logged(state_file, "Edit BA2", result, |message| message.clone())
}
fn save_text_unlogged(state: &mut State, state_file: &Path, index: usize, name: &str, text: &str) -> Result<String> {
    let entry = state.mods.get(index).context(tr!("no mod is selected"))?.clone();
    anyhow::ensure!(entry.source.is_file() && crate::is_ba2_file(&entry.source), "{}", tr!("{name} is not a BA2 archive", name = entry.name));
    let library_dir = library::mods_dir(state, state_file);
    let archive = entry.source.canonicalize().context(tr!("the archive is missing from the library"))?;
    anyhow::ensure!(archive.starts_with(library_dir.canonicalize().context(tr!("the mod library is missing"))?), tr!("refusing to change an archive outside the manager library"));
    anyhow::ensure!(text.len() <= MAX_TEXT_BYTES, "{}", tr!("the text is larger than 4 MiB"));
    let original = read_text(&archive, name)?;
    let text = if original.contains("\r\n") && !text.contains("\r\n") { text.replace('\n', "\r\n") } else { text.to_string() };
    if text == original { return Ok(tr!("{name} is unchanged", name)); }

    let staging = library_dir.join(format!(".ba2-edit-{}", nanos()));
    fs::create_dir_all(&staging)?;
    let outcome = (|| -> Result<PathBuf> {
        let tree = staging.join("tree");
        ba2::extract(&archive, &tree)?;
        let wanted = fold_path(Path::new(&name.replace('\\', "/")));
        let file = walkdir::WalkDir::new(&tree).into_iter().flatten().find(|item| item.file_type().is_file() && item.path().strip_prefix(&tree).is_ok_and(|relative| fold_path(relative) == wanted))
            .with_context(|| format!("{name} was not found after extracting the archive"))?;
        fs::write(file.path(), text.as_bytes())?;
        let (_, has_textures) = ba2::source_kinds(&tree)?;
        anyhow::ensure!(!has_textures, "{}", tr!("the archive holds textures as well as general files, which a repack would split into two archives; extract it to edit it instead"));
        let rebuilt = staging.join("rebuilt.ba2");
        ba2::pack(&tree, Some(&rebuilt), None)?;
        let backup = state_file.parent().unwrap_or(Path::new(".")).join("Backups").join(format!("ba2-edit-{}", nanos())).join(archive.file_name().context(tr!("the archive has no name"))?);
        fs::create_dir_all(backup.parent().context(tr!("backup has no folder"))?)?;
        fs::copy(&archive, &backup)?;
        fs::rename(&rebuilt, &archive)?;
        Ok(backup)
    })();
    let _ = fs::remove_dir_all(&staging);
    let backup = outcome?;
    let mut message = tr!("Saved {name} in {name2} and repacked it; the previous archive is kept at {backup}", name, name2 = entry.name, backup = backup.display());
    if entry.enabled { state.deployment_pending = true; state.save_to(state_file)?; message += tr!(". Deploy to apply it"); }
    if bundles::is_bundle_archive(state, &entry.name) { message += tr!(". This is a bundle's archive: rebuilding the bundle replaces it and drops this edit; edit the member mod instead to keep it"); }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_util::TempDir, ArchiveList, ModEntry};

    /// A library with one GNRL archive built from `files`, registered as a mod.
    fn library_with_archive(dir: &TempDir, files: &[(&str, &[u8])]) -> (State, PathBuf) {
        let state_file = dir.path().join("state/state.json");
        for (relative, contents) in files { dir.write(&format!("src/{relative}"), contents); }
        let archive = library::legacy_mods_dir(&state_file).join("Pack.ba2");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        ba2::pack(&dir.path().join("src"), Some(&archive), None).unwrap();
        let state = State { mods: vec![ModEntry { name: "Pack.ba2".into(), source: archive, enabled: true, load_order: 1, group: None, deploy_name: None, archive_list: ArchiveList::Index }], ..State::default() };
        (state, state_file)
    }

    #[test]
    fn only_text_entries_are_offered_and_read() {
        let dir = TempDir::new("ba2edit-list");
        let (state, _) = library_with_archive(&dir, &[("Interface/Settings.ini", b"[A]\r\nx=1\r\n"), ("Meshes/rock.nif", b"mesh"), ("Strings/names.json", b"{}")]);
        let archive = &state.mods[0].source;
        let entries = text_entries(archive).unwrap();
        assert_eq!(entries.iter().map(|name| name.replace('\\', "/")).collect::<Vec<_>>(), ["interface/settings.ini", "strings/names.json"]);
        assert_eq!(read_text(archive, "Interface/SETTINGS.ini").unwrap(), "[A]\r\nx=1\r\n", "names match without case or slash direction");
        assert!(read_text(archive, "meshes/rock.nif").unwrap_err().to_string().contains("not a text file"));
        assert!(read_text(archive, "interface/missing.ini").is_err());
    }

    #[test]
    fn saving_repacks_the_archive_keeps_the_other_entries_and_backs_up_the_old_one() {
        let dir = TempDir::new("ba2edit-save");
        let (mut state, state_file) = library_with_archive(&dir, &[("Interface/Settings.ini", b"[A]\r\nx=1\r\n"), ("Meshes/rock.nif", b"mesh")]);
        let archive = state.mods[0].source.clone();
        let message = save_text(&mut state, &state_file, 0, "interface/settings.ini", "[A]\nx=2\n").unwrap();
        assert!(message.starts_with("Saved interface/settings.ini in Pack.ba2 and repacked it") && message.ends_with("Deploy to apply it"), "{message}");
        assert_eq!(read_text(&archive, "interface/settings.ini").unwrap(), "[A]\r\nx=2\r\n", "the entry's CRLF line endings are kept");
        assert_eq!(ba2::read_entry(&archive, "meshes/rock.nif").unwrap(), b"mesh");
        assert!(state.deployment_pending);
        let backups: Vec<_> = walkdir::WalkDir::new(dir.path().join("state/Backups")).into_iter().flatten().filter(|item| item.file_type().is_file()).collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(read_text(backups[0].path(), "interface/settings.ini").unwrap(), "[A]\r\nx=1\r\n", "the backup is the archive as it was");
        assert!(fs::read_dir(library::legacy_mods_dir(&state_file)).unwrap().flatten().all(|item| !item.file_name().to_string_lossy().starts_with('.')), "no staging folder is left behind");
        assert_eq!(save_text(&mut state, &state_file, 0, "interface/settings.ini", "[A]\r\nx=2\r\n").unwrap(), "interface/settings.ini is unchanged");
    }

    #[test]
    fn archives_outside_the_library_or_that_are_not_archives_are_refused() {
        let dir = TempDir::new("ba2edit-refuse");
        let (mut state, state_file) = library_with_archive(&dir, &[("a.txt", b"a")]);
        let outside = dir.path().join("elsewhere.ba2");
        fs::copy(&state.mods[0].source, &outside).unwrap();
        state.mods[0].source = outside;
        assert!(save_text(&mut state, &state_file, 0, "a.txt", "b").unwrap_err().to_string().contains("outside the manager library"));
        dir.write("state/f76manager-mods/Loose/a.txt", b"a");
        state.mods.push(ModEntry { name: "Loose".into(), source: library::legacy_mods_dir(&state_file).join("Loose"), enabled: true, load_order: 2, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        assert!(save_text(&mut state, &state_file, 1, "a.txt", "b").unwrap_err().to_string().contains("not a BA2 archive"));
    }
}
