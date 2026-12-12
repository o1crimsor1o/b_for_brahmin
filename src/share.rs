//! The sharing export: a setup to give to someone else, who may not use this manager. Into a folder of your choice it writes a copy
//! of `Fallout76Custom.ini` whose archive lists name the real archive files instead of the manager's short `f76i<N>.ba2` aliases,
//! and a text file saying where each enabled mod's files go in the game. With a zip of the mod library, that is the whole setup.
//! Neither file names a path of this computer.

use crate::{active_ba2s, atomic_write, custom_ini_path, deploy, library, merge, shared_config, tr, ArchiveList, ModEntry, State};
use anyhow::{Context, Result};
use std::{fs, path::{Path, PathBuf}};

/// Name of the INI included in a sharing export.
pub const INI_NAME: &str = "Fallout76Custom.ini";
/// Name of the installation guide included in a sharing export.
pub const GUIDE_NAME: &str = "How to install.txt";

/// What the export wrote, and a line for the status bar.
#[derive(Debug)]
pub struct Exported {
    /// Path to the generated INI.
    pub ini: PathBuf,
    /// Path to the generated installation guide.
    pub guide: PathBuf,
    /// Message reporting where the export was written.
    pub message: String,
}

/// Write the sharing copy of `Fallout76Custom.ini` and the install guide into `folder` (created when missing). Earlier exports in it
/// are replaced; the prefix's own `Fallout76Custom.ini` never is.
pub fn export(state: &State, state_file: &Path, folder: &Path) -> Result<Exported> {
    let result = export_unlogged(state, state_file, folder);
    crate::activity::logged(state_file, "Sharing export", result, |value| value.message.clone())
}

/// The real file names of the enabled archives of one list, in load order.
fn real_names(state: &State, list: ArchiveList) -> Vec<String> { active_ba2s(&state.mods, list).iter().filter_map(|entry| entry.source.file_name()).map(|name| name.to_string_lossy().into_owned()).collect() }

fn export_unlogged(state: &State, state_file: &Path, folder: &Path) -> Result<Exported> {
    let prefix = state.prefix.as_deref().context(tr!("the sharing export needs the Proton prefix, which holds Fallout76Custom.ini; set it in Settings"))?;
    let live = custom_ini_path(prefix);
    let original = match fs::read(&live) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| live.display().to_string()),
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("{}", tr!("{path} is not UTF-8 text, so it cannot be exported", path = live.display())))?,
    };
    let (index, archive2) = (real_names(state, ArchiveList::Index), real_names(state, ArchiveList::Archive2));
    // the lists are comma separated and trimmed by the game, so such names cannot be written into them
    let unlistable: Vec<&String> = index.iter().chain(&archive2).filter(|name| name.contains(',') || name.trim() != name.as_str() || name.chars().any(char::is_control)).collect();
    anyhow::ensure!(unlistable.is_empty(), "{}", tr!("rename these archives first; an INI archive list cannot hold a name with a comma or with spaces at either end: {names}", names = unlistable.iter().map(|name| name.as_str()).collect::<Vec<_>>().join(", ")));
    let ini = folder.join(INI_NAME);
    // compared by folder, so the guard holds when the game has no Fallout76Custom.ini yet
    let resolved = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    anyhow::ensure!(!live.parent().is_some_and(|parent| resolved(parent) == resolved(folder)), "{}", tr!("choose another folder: this one holds the game's own Fallout76Custom.ini, which the export must not replace"));
    fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    let text = shared_config::with_archive_lists(state, &original, &index, &archive2);
    let guide_text = guide(state, state_file, &index, &archive2);
    let crlf = |text: &str| text.replace("\r\n", "\n").replace('\n', "\r\n");
    atomic_write(&ini, crlf(&text).as_bytes())?;
    let guide = folder.join(GUIDE_NAME);
    atomic_write(&guide, crlf(&guide_text).as_bytes())?;
    let line = shared_config::index_file_list_line_chars(&text);
    let mut message = tr!("Wrote {ini} and {guide} into {folder}: {count} archive(s) under their real names (the sResourceIndexFileList line is {line} characters). Give them to the other player with a zip of the mod library", ini = INI_NAME, guide = GUIDE_NAME, folder = folder.display(), count = index.len() + archive2.len(), line);
    // Fallout76Custom.ini is the user's own file and may name their home folder (a custom screenshot path, say)
    if let Some(home) = directories::BaseDirs::new().map(|dirs| dirs.home_dir().display().to_string()).filter(|home| home.len() > 1 && text.contains(home.as_str())) {
        message.push_str(&tr!(". Note: {file} mentions your home folder ({home}); check it before you share it", file = INI_NAME, home));
    }
    Ok(Exported { ini, guide, message })
}

/// A path for the guide: relative to the mod library, with `/` between folders.
fn shown(path: &Path, library: &Path) -> String {
    // either side may reach the library through a symlink, so compare resolved paths when the plain ones do not match
    let resolved = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let relative = path.strip_prefix(library).map(Path::to_path_buf).or_else(|_| resolved(path).strip_prefix(resolved(library)).map(Path::to_path_buf));
    relative.unwrap_or_else(|_| PathBuf::from(path.file_name().unwrap_or_default())).to_string_lossy().replace('\\', "/")
}
/// Where a deployed path goes, for the guide: `Data/…`, or the game folder for `@game/…`.
fn destination(relative: &Path) -> String {
    match relative.strip_prefix(deploy::GAME_ROOT) {
        Ok(rest) => tr!("the game folder/{path}", path = rest.to_string_lossy().replace('\\', "/")),
        Err(_) => format!("Data/{}", relative.to_string_lossy().replace('\\', "/")),
    }
}

/// What to copy where for one loose-file mod, by the rules deploy follows (see `deploy::plan`): its `Data` folder (or the mod itself
/// when it has none) into `Data`; a `Root` folder, and with a `Data` folder the other files beside it, into the game folder.
fn loose_steps(entry: &ModEntry, library: &Path) -> Vec<String> {
    let name = shown(&entry.source, library);
    let items: Vec<(String, bool)> = fs::read_dir(&entry.source).into_iter().flatten().flatten().map(|item| (item.file_name().to_string_lossy().into_owned(), item.path().is_dir())).collect();
    let is = |item: &str, wanted: &str| item.eq_ignore_ascii_case(wanted);
    let mut steps = Vec::new();
    let has_data = items.iter().any(|(item, dir)| *dir && is(item, "Data"));
    if has_data { steps.push(tr!("{name}/Data/ -> everything inside it into Data/", name)); } else { steps.push(tr!("{name}/ -> everything inside it into Data/", name)); }
    for (item, dir) in &items {
        if *dir && is(item, "Root") { steps.push(tr!("{name}/{item}/ -> everything inside it into the game folder", name, item)); continue; }
        if merge::game_ini_target(item).is_some() && !dir { steps.push(tr!("{name}/{item}: its settings are already in this Fallout76Custom.ini, or belong in your own {item}", name, item)); continue; }
        let document = !dir && Path::new(item).extension().is_some_and(|ext| deploy::DOCUMENT_EXTENSIONS.iter().any(|doc| ext.eq_ignore_ascii_case(doc)));
        if has_data && !is(item, "Data") && !document { steps.push(tr!("{name}/{item} -> the game folder/{item}", name, item)); }
    }
    steps
}

/// The install guide: where each enabled mod's files go, in load order, and where the INI goes.
fn guide(state: &State, state_file: &Path, index: &[String], archive2: &[String]) -> String {
    let library = library::mods_dir(state, state_file);
    let mut enabled: Vec<&ModEntry> = state.mods.iter().filter(|entry| entry.enabled && entry.source.exists()).collect();
    enabled.sort_by_key(|entry| entry.load_order);
    let mut steps = Vec::new();
    for entry in &enabled {
        let mut lines = if entry.source.is_file() { vec![tr!("{path} -> Data/{file}", path = shown(&entry.source, &library), file = entry.source.file_name().unwrap_or_default().to_string_lossy())] } else { loose_steps(entry, &library) };
        lines.extend(crate::attached::of(state, &entry.name).iter().map(|file| tr!("{path} -> {target}", path = shown(&file.source, &library), target = destination(&file.path))));
        steps.push((entry.name.as_str(), lines));
    }
    let loose = enabled.iter().filter(|entry| entry.source.is_dir()).count();
    let mut out = vec![
        tr!("Fallout 76 mods shared with B for Brahmin {version}", version = crate::about::VERSION),
        String::new(),
        tr!("{archives} archive(s) and {loose} loose-file mod(s). The paths on the left are inside the zip of the mod library that came with this file. \"The game folder\" is where Fallout 76 is installed (with Steam: steamapps/common/Fallout76); Data is the folder inside it.", archives = index.len() + archive2.len(), loose),
        String::new(),
        tr!("1. Close Fallout 76.").into(),
        tr!("2. Copy the files into the game, in this order. When two mods have the same file, the later one wins, so let it replace the earlier copy.").into(),
    ];
    for (number, (name, lines)) in steps.iter().enumerate() {
        out.push(format!("   {}. {name}", number + 1));
        out.extend(lines.iter().map(|line| format!("        {line}")));
    }
    out.extend([
        tr!("3. Back up your own Fallout76Custom.ini, then put the one that came with this file in its place: Documents/My Games/Fallout 76 on Windows; with Steam on Linux, steamapps/compatdata/1151340/pfx/drive_c/users/steamuser/Documents/My Games/Fallout 76. To keep your own settings, copy just its sResourceIndexFileList and sResourceArchive2List lines (under [Archive]) into your file instead.").into(),
        tr!("4. Start the game.").into(),
        String::new(),
        tr!("Archive lists in this Fallout76Custom.ini:").into(),
        format!("   sResourceIndexFileList: {}", if index.is_empty() { "-".into() } else { index.join(", ") }),
        format!("   sResourceArchive2List: {}", if archive2.is_empty() { "-".into() } else { archive2.join(", ") }),
    ]);
    out.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn ba2(dir: &TempDir, state: &mut State, name: &str, list: ArchiveList, enabled: bool) {
        let source = dir.write(&format!("library/{name}"), b"BTDX");
        let load_order = state.mods.len() + 1;
        state.mods.push(ModEntry { name: name.into(), source, enabled, load_order, group: None, deploy_name: None, archive_list: list });
    }
    fn setup(dir: &TempDir) -> (State, PathBuf) {
        let mut state = State { prefix: Some(dir.path().join("pfx")), library_dir: Some(dir.path().join("library")), ..State::default() };
        let live = custom_ini_path(state.prefix.as_deref().unwrap());
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        fs::write(&live, "[Archive]\r\nsResourceIndexFileList=SeventySix - Textures01.ba2,f76i1.ba2,f76i2.ba2\r\nsResourceArchive2List=f76a1.ba2\r\n[Display]\r\niSize W=1920\r\n").unwrap();
        state.managed_archive_aliases = ["f76i1.ba2", "f76i2.ba2", "f76a1.ba2"].map(String::from).to_vec();
        ba2(dir, &mut state, "Better Inventory.ba2", ArchiveList::Index, true);
        ba2(dir, &mut state, "Off.ba2", ArchiveList::Index, false);
        ba2(dir, &mut state, "Perk Loadouts.ba2", ArchiveList::Index, true);
        ba2(dir, &mut state, "Textures.ba2", ArchiveList::Archive2, true);
        (state, dir.path().join("state/state.json"))
    }

    #[test]
    fn the_shared_ini_names_the_real_archives_in_load_order_and_keeps_everything_else() {
        let dir = TempDir::new("share-ini");
        let (state, state_file) = setup(&dir);
        let exported = export(&state, &state_file, &dir.path().join("out")).unwrap();
        let text = fs::read_to_string(&exported.ini).unwrap();
        assert!(text.contains("sResourceIndexFileList=SeventySix - Textures01.ba2,Better Inventory.ba2,Perk Loadouts.ba2\r\n"), "{text}");
        assert!(text.contains("sResourceArchive2List=Textures.ba2\r\n") && text.contains("iSize W=1920") && !text.contains("f76i") && !text.contains("Off.ba2"), "{text}");
        assert!(exported.message.contains("3 archive(s)"), "{}", exported.message);
        let live = fs::read_to_string(custom_ini_path(state.prefix.as_deref().unwrap())).unwrap();
        assert!(live.contains("f76i1.ba2"), "the game's own file is untouched");
    }

    #[test]
    fn the_guide_says_where_every_enabled_mod_and_attached_file_goes_without_local_paths() {
        let dir = TempDir::new("share-guide");
        let (mut state, state_file) = setup(&dir);
        dir.write("library/Loose/Data/Interface/x.swf", b"x");
        dir.write("library/Loose/Root/dxgi.dll", b"x");
        dir.write("library/Loose/readme.txt", b"x");
        state.mods.push(ModEntry { name: "Loose".into(), source: dir.path().join("library/Loose"), enabled: true, load_order: 9, group: None, deploy_name: None, archive_list: ArchiveList::Index });
        let attached = dir.write("library/Data/MCM/Settings/a.ini", b"x");
        state.attached_files.insert("Perk Loadouts.ba2".into(), vec![crate::attached::Attached { source: attached, path: "MCM/Settings/a.ini".into() }]);
        let exported = export(&state, &state_file, &dir.path().join("out")).unwrap();
        let guide = fs::read_to_string(&exported.guide).unwrap();
        for expected in ["Better Inventory.ba2 -> Data/Better Inventory.ba2", "Data/MCM/Settings/a.ini -> Data/MCM/Settings/a.ini", "Loose/Data/ -> everything inside it into Data/", "Loose/Root/ -> everything inside it into the game folder", "sResourceArchive2List: Textures.ba2"] {
            assert!(guide.contains(expected), "{expected} missing from:\n{guide}");
        }
        assert!(!guide.contains("Off.ba2") && !guide.contains("readme.txt"), "disabled mods and readme files are left out:\n{guide}");
        assert!(guide.find("Better Inventory").unwrap() < guide.find("Perk Loadouts").unwrap(), "load order is kept");
        assert!(!guide.contains(&dir.path().display().to_string()), "no path of this computer:\n{guide}");
    }

    #[test]
    fn names_a_list_cannot_hold_and_the_live_ini_folder_are_refused() {
        let dir = TempDir::new("share-refuse");
        let (mut state, state_file) = setup(&dir);
        let live_folder = custom_ini_path(state.prefix.as_deref().unwrap()).parent().unwrap().to_path_buf();
        assert!(export(&state, &state_file, &live_folder).unwrap_err().to_string().contains("choose another folder"));
        fs::remove_file(custom_ini_path(state.prefix.as_deref().unwrap())).unwrap();
        assert!(export(&state, &state_file, &live_folder).unwrap_err().to_string().contains("choose another folder"), "also when the game has no Fallout76Custom.ini yet");
        assert!(!live_folder.join(INI_NAME).exists());
        ba2(&dir, &mut state, "A, B.ba2", ArchiveList::Index, true);
        assert!(export(&state, &state_file, &dir.path().join("out")).unwrap_err().to_string().contains("A, B.ba2"));
        state.prefix = None;
        assert!(export(&state, &state_file, &dir.path().join("out")).unwrap_err().to_string().contains("Proton prefix"));
    }
}
