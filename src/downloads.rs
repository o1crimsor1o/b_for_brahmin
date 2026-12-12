//! A downloads folder (chosen in Settings) watched for mod archives: `.zip`, `.7z`, `.rar` and `.ba2` files directly in it that were
//! not imported or skipped yet are offered for import. Each handled file is remembered by name, size and modification time, so a new
//! download with the same name is offered again.

use crate::{library, tr, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}, time::UNIX_EPOCH};

/// A mod archive waiting in the downloads folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    /// Path to the candidate archive.
    pub path: PathBuf,
    /// Filename shown in the downloads view.
    pub name: String,
    /// Archive size in bytes.
    pub size: u64,
}

fn is_mod_archive(path: &Path) -> bool { path.extension().is_some_and(|ext| ["zip", "7z", "rar", "ba2"].iter().any(|known| ext.eq_ignore_ascii_case(known))) }
/// What a handled download is remembered by: its name, size and modification time.
fn fingerprint(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(format!("{}|{}|{modified}", path.file_name()?.to_string_lossy(), metadata.len()))
}

/// The archives in the downloads folder not handled yet, by name. Unfinished downloads (`.part`, `.crdownload`) do not match.
pub fn pending(state: &State) -> Vec<Download> {
    let Some(dir) = &state.downloads_dir else { return Vec::new() };
    let mut found: Vec<Download> = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|entry| {
        let path = entry.path();
        if !entry.file_type().ok()?.is_file() || !is_mod_archive(&path) { return None; }
        if state.handled_downloads.contains(&fingerprint(&path)?) { return None; }
        Some(Download { name: path.file_name()?.to_string_lossy().into_owned(), size: entry.metadata().ok()?.len(), path })
    }).collect();
    found.sort_by_key(|download| download.name.to_lowercase());
    found
}

fn remember(state: &mut State, paths: &[PathBuf]) {
    for path in paths { if let Some(print) = fingerprint(path) { if !state.handled_downloads.contains(&print) { state.handled_downloads.push(print); } } }
}

/// Import every pending download into the library. A file that fails stays pending (it is offered again); the others are remembered.
pub fn import_all(state: &mut State, state_file: &Path) -> Result<library::Imports> {
    let downloads = pending(state);
    anyhow::ensure!(!downloads.is_empty(), "{}", tr!("No new downloads to import"));
    let mut imports = library::Imports { imported: Vec::new(), failed: Vec::new() };
    let mut done = Vec::new();
    for download in &downloads {
        match library::import_any(state, state_file, &download.path) {
            Ok(added) => { imports.imported.extend(added.names); done.push(download.path.clone()); }
            Err(error) => imports.failed.push((download.name.clone(), format!("{error:#}"))),
        }
    }
    remember(state, &done);
    state.save_to(state_file)?;
    Ok(imports)
}

/// Stop offering the pending downloads (they stay in the folder).
pub fn skip_all(state: &mut State, state_file: &Path) -> Result<String> {
    let downloads = pending(state);
    anyhow::ensure!(!downloads.is_empty(), "{}", tr!("No new downloads to import"));
    // Remembering downloads only appends to the list. Restore its old length if persistence fails.
    let previous_len = state.handled_downloads.len();
    remember(state, &downloads.iter().map(|download| download.path.clone()).collect::<Vec<_>>());
    if let Err(error) = state.save_to(state_file).context("saving the skipped downloads") {
        state.handled_downloads.truncate(previous_len);
        return Err(error);
    }
    Ok(tr!("Skipped {count} download(s); they will not be offered again", count = downloads.len()))
}

/// One line for the interfaces: how many downloads are waiting and which.
pub fn summary(downloads: &[Download]) -> String {
    let names = downloads.iter().take(3).map(|download| format!("{} ({})", download.name, library::format_size(download.size))).collect::<Vec<_>>().join(", ");
    let more = if downloads.len() > 3 { format!(", +{}", downloads.len() - 3) } else { String::new() };
    tr!("{count} new download(s): {names}{more}", count = downloads.len(), names, more)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn failed_skip_leaves_downloads_pending() {
        let dir = TempDir::new("downloads-skip-save-fails");
        dir.write("Downloads/Rocks.zip", b"archive");
        let state_file = dir.path().join("state.json");
        fs::create_dir(&state_file).unwrap();
        let mut state = State {
            downloads_dir: Some(dir.path().join("Downloads")),
            ..State::default()
        };

        assert!(skip_all(&mut state, &state_file).is_err());
        assert_eq!(pending(&state)[0].name, "Rocks.zip");
    }

    #[test]
    fn new_archives_in_the_downloads_folder_are_offered_once_and_imported_or_skipped() {
        let dir = TempDir::new("downloads");
        let state_file = dir.path().join("state/state.json");
        let mut state = State::default();
        assert!(pending(&state).is_empty(), "no folder chosen, nothing offered");
        state.downloads_dir = Some(dir.path().join("Downloads"));
        let mut zip = zip::ZipWriter::new(fs::File::create({ fs::create_dir_all(dir.path().join("Downloads")).unwrap(); dir.path().join("Downloads/Rocks.zip") }).unwrap());
        zip.start_file("Meshes/rock.nif", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, b"mesh").unwrap();
        zip.finish().unwrap();
        dir.write("Downloads/notes.txt", b"not a mod");
        dir.write("Downloads/Big.zip.part", b"still downloading");
        dir.write("Downloads/Broken.7z", b"not really 7z");
        let offered: Vec<String> = pending(&state).into_iter().map(|download| download.name).collect();
        assert_eq!(offered, vec!["Broken.7z", "Rocks.zip"]);
        assert!(summary(&pending(&state)).contains("Rocks.zip"));
        let imports = import_all(&mut state, &state_file).unwrap();
        assert_eq!(imports.imported, vec!["Rocks"]);
        assert_eq!(imports.failed.len(), 1, "the broken archive fails without stopping the other");
        assert!(state.mods.iter().any(|entry| entry.name == "Rocks"));
        assert_eq!(pending(&state).into_iter().map(|download| download.name).collect::<Vec<_>>(), vec!["Broken.7z"], "a failed one is offered again");
        skip_all(&mut state, &state_file).unwrap();
        assert!(pending(&state).is_empty());
        assert!(import_all(&mut state, &state_file).is_err(), "nothing left");
        // a new download under the same name is a different file
        std::thread::sleep(std::time::Duration::from_millis(1100));
        dir.write("Downloads/Broken.7z", b"a newer download");
        assert_eq!(pending(&state).len(), 1);
    }
}
