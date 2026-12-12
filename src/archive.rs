//! Mod archive import: `.zip` through the `zip` crate, `.7z`/`.rar` through an external 7-Zip. Every format goes through the same
//! validation (safe relative paths, no links, no case-only duplicates, bounded entry count and expanded size) and the same staging flow.

use crate::{fold_path, validate_relative};
use anyhow::{Context, Result};
use std::{collections::HashSet, ffi::OsString, fs, io::{self, Read}, path::{Component, Path, PathBuf}, process::{Command, Stdio}, time::{SystemTime, UNIX_EPOCH}};
use zip::ZipArchive;

const GIB: u64 = 1024 * 1024 * 1024;

/// Safety limits applied to every archive. The defaults are what the frontends use; tests inject small values.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum expanded size in bytes of an individual file.
    pub max_file: u64,
    /// Maximum expanded size in bytes of all files.
    pub max_total: u64,
    /// Maximum number of archive entries accepted.
    pub max_entries: usize,
}
impl Default for Limits { fn default() -> Self { Self { max_file: 2 * GIB, max_total: 8 * GIB, max_entries: 30_000 } } }
impl Limits {
    /// Reject a file or cumulative total that exceeds its expanded-size limit.
    pub fn check(&self, file_size: u64, total_size: u64) -> Result<()> {
        anyhow::ensure!(file_size <= self.max_file && total_size <= self.max_total, "archive expands beyond the configured safety limit");
        Ok(())
    }
}

/// An archive that was extracted into the mod library.
#[derive(Debug)]
pub struct Imported {
    /// Name assigned to the imported mod.
    pub name: String,
    /// Path to the extracted mod directory.
    pub target: PathBuf,
}

/// Extract `archive_path` (.zip/.7z/.rar) into a new `<mods_dir>/<archive stem>` directory. A single top-level folder is flattened.
/// Extraction happens in a staging directory that is removed on every failure, so nothing partial is ever left in the library.
pub fn import_archive(archive_path: &Path, mods_dir: &Path) -> Result<Imported> { import_archive_with(archive_path, mods_dir, &Limits::default(), None) }
/// [`import_archive`] with a chosen 7-Zip program (`None` looks on `PATH`).
pub fn import_archive_using(archive_path: &Path, mods_dir: &Path, tool: Option<&Path>) -> Result<Imported> { import_archive_with(archive_path, mods_dir, &Limits::default(), tool) }

/// Import an archive using caller-supplied limits and an optional 7-Zip executable.
pub fn import_archive_with(archive_path: &Path, mods_dir: &Path, limits: &Limits, tool: Option<&Path>) -> Result<Imported> {
    let archive_path = archive_path.canonicalize().context("archive not found")?;
    anyhow::ensure!(archive_path.is_file(), "archive path is not a file");
    let extension = archive_path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    anyhow::ensure!(matches!(extension.as_str(), "zip" | "7z" | "rar"), "supported archive types are .zip, .7z, and .rar");
    let name = archive_path.file_stem().context("archive has no filename")?.to_string_lossy().trim().to_string();
    anyhow::ensure!(!name.is_empty(), "archive name is empty");
    anyhow::ensure!(!crate::library::is_reserved_name(&name), "{}", crate::tr!("a mod cannot be called {name}: the library keeps attached files in its attachment folder and its own work in hidden folders", name));
    fs::create_dir_all(mods_dir)?;
    let target = mods_dir.join(&name);
    anyhow::ensure!(!target.exists(), "a mod named '{name}' already exists");
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let staging = mods_dir.join(format!(".importing-{nonce}"));
    let mut staging_builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        staging_builder.mode(0o700);
    }
    staging_builder.create(&staging)?;
    let result = (|| -> Result<()> {
        if extension == "zip" { extract_zip(&archive_path, &staging, limits)?; } else { extract_seven_zip(&archive_path, &staging, limits, tool)?; }
        let roots = fs::read_dir(&staging)?.collect::<std::result::Result<Vec<_>, _>>()?;
        if roots.len() == 1 && roots[0].file_type()?.is_dir() { fs::rename(roots[0].path(), &target)?; } else { fs::rename(&staging, &target)?; }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging); // already gone when the whole staging dir was renamed into place
    result?;
    Ok(Imported { name, target })
}

/// Safe, relative, drive-free archive entry path (backslashes are treated as separators).
pub fn validate_archive_path(path: &Path) -> Result<()> {
    let normalized = path.to_string_lossy().replace('\\', "/");
    let normalized = Path::new(&normalized);
    validate_relative(normalized)?;
    anyhow::ensure!(!normalized.components().any(|c| c.as_os_str().to_string_lossy().contains(':')), "archive path contains a drive separator");
    Ok(())
}

/// Validate an entry name exactly as stored in the archive. A leading `./` is harmless and tolerated; everything else must be a plain
/// relative path (no `..`, no root, no drive letter).
fn validate_raw_entry_name(raw: &[u8]) -> Result<()> {
    let name = String::from_utf8_lossy(raw).replace('\\', "/");
    let cleaned: PathBuf = Path::new(&name).components().filter(|component| !matches!(component, Component::CurDir)).collect();
    validate_archive_path(&cleaned)
}

/// Extract a ZIP into `target`, which must be an empty staging directory: on error it is left partially populated.
pub fn extract_zip(archive_path: &Path, target: &Path, limits: &Limits) -> Result<()> {
    let file = fs::File::open(archive_path)?;
    let mut zip = ZipArchive::new(file).context("invalid ZIP archive")?;
    anyhow::ensure!(!zip.is_empty(), "archive is empty");
    anyhow::ensure!(zip.len() <= limits.max_entries, "archive contains too many entries");
    let mut declared_total = 0_u64;
    let mut written_total = 0_u64;
    let mut seen = HashSet::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        // `enclosed_name` *sanitizes* hostile names (zip 9 turns `/etc/passwd` into `etc/passwd` and `C:/x` into `x`) instead of
        // rejecting them, so the raw name is validated first: a malformed archive is refused, never silently rewritten.
        validate_raw_entry_name(entry.name_raw()).context("archive contains an unsafe path")?;
        let enclosed = entry.enclosed_name().context("archive contains an unsafe path")?.to_path_buf();
        validate_archive_path(&enclosed)?;
        if entry.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o120000) {
            anyhow::bail!("archive contains a symbolic link: {}", enclosed.display());
        }
        anyhow::ensure!(seen.insert(fold_path(&enclosed)), "archive contains duplicate paths differing only by case: {}", enclosed.display());
        let declared = entry.size();
        declared_total = declared_total.checked_add(declared).context("archive expanded size overflow")?;
        limits.check(declared, declared_total)?;
        let output = target.join(&enclosed);
        if entry.is_dir() { fs::create_dir_all(&output)?; continue; }
        if let Some(parent) = output.parent() { fs::create_dir_all(parent)?; }
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&output)
            .with_context(|| format!("writing archive entry {}", enclosed.display()))?;
        // The declared size comes from the (attacker-controlled) header, so bound what is actually decompressed instead of trusting it.
        let budget = limits.max_file.min(limits.max_total.saturating_sub(written_total));
        let copied = io::copy(&mut entry.by_ref().take(budget.saturating_add(1)), &mut out)?;
        anyhow::ensure!(copied <= budget, "archive expands beyond the configured safety limit");
        anyhow::ensure!(copied == declared, "archive entry does not match its declared size: {}", enclosed.display());
        written_total += copied;
    }
    Ok(())
}

/// Extract a .7z/.rar with an external 7-Zip into `target` (an empty staging directory). The listing is validated before extraction
/// and the extracted tree is validated again afterwards.
pub fn extract_seven_zip(archive_path: &Path, target: &Path, limits: &Limits, tool: Option<&Path>) -> Result<()> {
    let tool = archive_tool(tool).context("7-Zip was not found. Install 7zz/7z to import .7z and .rar archives")?;
    let listing = Command::new(&tool).arg("l").arg("-slt").arg(archive_path).output()
        .with_context(|| format!("running {} to inspect archive", tool.display()))?;
    anyhow::ensure!(listing.status.success(), "{} could not read the archive: {}", tool.display(), String::from_utf8_lossy(&listing.stderr).trim());
    let (items, declared_total) = parse_seven_zip_listing(&String::from_utf8_lossy(&listing.stdout), limits)?;
    anyhow::ensure!(!items.is_empty(), "archive is empty");
    anyhow::ensure!(items.len() <= limits.max_entries, "archive contains too many entries");
    limits.check(0, declared_total)?;
    let mut output_switch = OsString::from("-o");
    output_switch.push(target.as_os_str());
    let output = Command::new(&tool).arg("x").arg("-y").arg(output_switch).arg(archive_path)
        .stdout(Stdio::null()).output().with_context(|| format!("extracting archive with {}", tool.display()))?;
    anyhow::ensure!(output.status.success(), "{} extraction failed: {}", tool.display(), String::from_utf8_lossy(&output.stderr).trim());
    let mut actual_total = 0_u64;
    let mut count = 0_usize;
    for result in walkdir::WalkDir::new(target).follow_links(false) {
        let entry = result?;
        if entry.path() == target { continue; }
        count += 1;
        anyhow::ensure!(count <= limits.max_entries, "archive contains too many extracted entries");
        anyhow::ensure!(
            entry.file_type().is_file() || entry.file_type().is_dir(),
            "archive extractor created a link or special file: {}",
            entry.path().display()
        );
        let relative = entry.path().strip_prefix(target)?;
        validate_archive_path(relative)?;
        if entry.file_type().is_file() {
            let metadata = entry.metadata()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                anyhow::ensure!(metadata.nlink() == 1, "archive extractor created a hard link: {}", entry.path().display());
            }
            let size = metadata.len();
            actual_total = actual_total.checked_add(size).context("archive expanded size overflow")?;
            limits.check(size, actual_total)?;
        }
    }
    Ok(())
}

/// Parse `7z l -slt` output, validating every entry. Returns the entry names as listed and the declared expanded size.
pub fn parse_seven_zip_listing(listing: &str, limits: &Limits) -> Result<(Vec<String>, u64)> {
    let mut in_entries = false;
    let mut current_path: Option<String> = None;
    let mut current_size: Option<u64> = None;
    let mut current_folder = false;
    let mut current_link = false;
    let mut entries = Vec::new();
    let mut total_size = 0_u64;
    let mut seen = HashSet::new();
    let flush = |path: &mut Option<String>, size: &mut Option<u64>, folder: &mut bool, link: &mut bool, entries: &mut Vec<String>, seen: &mut HashSet<String>, total: &mut u64| -> Result<()> {
        if let Some(name) = path.take() {
            anyhow::ensure!(size.is_some() || *folder, "7-Zip listing has an incomplete entry: {name}");
            let relative = PathBuf::from(name.replace('\\', "/"));
            validate_archive_path(&relative)?;
            anyhow::ensure!(!*link, "archive contains a symbolic or hard link: {name}");
            anyhow::ensure!(seen.insert(fold_path(&relative)), "archive contains duplicate paths differing only by case: {name}");
            let file_size = size.take().unwrap_or(0);
            *total = total.checked_add(file_size).context("archive expanded size overflow")?;
            limits.check(file_size, *total)?;
            entries.push(name);
        }
        *size = None; *folder = false; *link = false;
        Ok(())
    };
    for line in listing.lines() {
        if line.trim() == "----------" { in_entries = true; continue; }
        if !in_entries { continue; }
        if line.trim().is_empty() { flush(&mut current_path, &mut current_size, &mut current_folder, &mut current_link, &mut entries, &mut seen, &mut total_size)?; continue; }
        if let Some(value) = line.strip_prefix("Path = ") {
            anyhow::ensure!(current_path.is_none(), "7-Zip listing contains multiple paths in one entry");
            current_path = Some(value.to_string());
        }
        else if let Some(value) = line.strip_prefix("Size = ") { current_size = Some(value.parse::<u64>().with_context(|| format!("invalid archive entry size: {value}"))?); }
        else if let Some(value) = line.strip_prefix("Folder = ") { current_folder = value.trim() == "+"; }
        else if line.starts_with("Symbolic Link = ") || line.starts_with("Hard Link = ") { current_link = true; }
        else if let Some(value) = line.strip_prefix("Attributes = ") {
            // a Unix mode string whose file type is `l` is a link whatever its permissions (`lrwxrwxrwx`, `lr-xr-xr-x`)
            let is_link_mode = |part: &str| part.len() == 10 && part.starts_with('l') && part[1..].chars().all(|c| "rwxsStT-".contains(c));
            if value.split_whitespace().any(|part| is_link_mode(part) || part.starts_with("link")) { current_link = true; }
        }
    }
    flush(&mut current_path, &mut current_size, &mut current_folder, &mut current_link, &mut entries, &mut seen, &mut total_size)?;
    Ok((entries, total_size))
}

/// Find a supported 7-Zip executable on the process search path.
pub fn find_archive_tool() -> Option<PathBuf> { archive_tool(None) }

/// The 7-Zip program to use: `preferred` when it is an executable file, otherwise the first `7zz`, `7z` or `7za` on `PATH`.
pub fn archive_tool(preferred: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = preferred.filter(|path| is_executable(path)) { return Some(path.to_path_buf()); }
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for name in ["7zz", "7z", "7za"] {
            let candidate = dir.join(name);
            if candidate.is_file() { return Some(candidate); }
        }
    }
    None
}

/// A regular file with an execute bit.
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};

    const GIB: u64 = 1024 * 1024 * 1024;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        let options = SimpleFileOptions::default();
        for (name, data) in entries {
            if name.ends_with('/') { zip.add_directory(*name, options).unwrap(); } else { zip.start_file(*name, options).unwrap(); zip.write_all(data).unwrap(); }
        }
        zip.finish().unwrap();
    }
    fn zip_err(dir: &TempDir, entries: &[(&str, &[u8])], limits: &Limits) -> String {
        let archive = dir.path().join("case.zip");
        write_zip(&archive, entries);
        let target = dir.path().join("out");
        fs::create_dir_all(&target).unwrap();
        extract_zip(&archive, &target, limits).unwrap_err().to_string()
    }
    fn count_files(dir: &Path) -> usize { walkdir::WalkDir::new(dir).into_iter().flatten().filter(|e| e.file_type().is_file()).count() }
    fn patch_u32(bytes: &mut [u8], signature: &[u8], offset: usize, value: u32) -> usize {
        let mut patched = 0;
        let mut index = 0;
        while index + 4 <= bytes.len() {
            if &bytes[index..index + 4] == signature { bytes[index + offset..index + offset + 4].copy_from_slice(&value.to_le_bytes()); patched += 1; }
            index += 1;
        }
        patched
    }

    // ---- 7z listing parser (moved from the TUI)

    fn listing(entries: &str) -> String { format!("7-Zip 23.01 (x64)\n\nPath = mod.7z\nType = 7z\nPhysical Size = 100\n\n----------\n{entries}") }
    fn list_err(entries: &str) -> String { parse_seven_zip_listing(&listing(entries), &Limits::default()).unwrap_err().to_string() }

    #[test]
    fn listing_parses_files_folders_and_total_size_and_ignores_the_header_block() {
        let (entries, total) = parse_seven_zip_listing(&listing("Path = Data\nFolder = +\nAttributes = D drwxr-xr-x\n\nPath = Data\\mod.ba2\nSize = 1234\nFolder = -\nAttributes = A -rw-r--r--\n\nPath = readme.txt\nSize = 6\n"), &Limits::default()).unwrap();
        assert_eq!(entries, vec!["Data", "Data\\mod.ba2", "readme.txt"], "names are returned as listed; the archive's own header entry is skipped");
        assert_eq!(total, 1240);
    }

    #[test]
    fn listing_with_no_entries_parses_to_nothing() {
        assert_eq!(parse_seven_zip_listing("7-Zip\n\nPath = x.7z\n", &Limits::default()).unwrap(), (vec![], 0));
    }

    #[test]
    fn listing_rejects_traversal_absolute_and_drive_paths() {
        assert!(list_err("Path = ../evil.txt\nSize = 1\n").contains("unsafe"));
        assert!(list_err("Path = a/../../evil.txt\nSize = 1\n").contains("unsafe"));
        assert!(list_err("Path = /etc/passwd\nSize = 1\n").contains("unsafe"));
        assert!(list_err("Path = ..\\evil.txt\nSize = 1\n").contains("unsafe"));
        assert!(list_err("Path = C:/x.txt\nSize = 1\n").contains("drive separator"));
    }

    #[test]
    fn listing_rejects_symbolic_and_hard_links_however_they_are_reported() {
        assert!(list_err("Path = l\nSize = 1\nSymbolic Link = target\n").contains("link"));
        assert!(list_err("Path = l\nSize = 1\nHard Link = target\n").contains("link"));
        assert!(list_err("Path = l\nSize = 1\nAttributes = A lrwxrwxrwx\n").contains("link"));
        assert!(list_err("Path = l\nSize = 1\nAttributes =  lr-xr-xr-x\n").contains("link"), "a link without write permission is still a link");
    }

    #[test]
    fn listing_rejects_case_only_duplicates_incomplete_entries_and_malformed_sizes() {
        assert!(list_err("Path = A.txt\nSize = 1\n\nPath = a.TXT\nSize = 1\n").contains("duplicate"));
        assert!(list_err("Path = x\n").contains("incomplete"));
        assert!(list_err("Path = x\nSize = abc\n").contains("invalid archive entry size"));
        assert!(list_err("Path = x\nSize = 1\nPath = y\nSize = 1\n").contains("multiple paths"));
    }

    #[test]
    fn listing_enforces_per_file_and_total_limits_at_their_boundaries() {
        let default = Limits::default();
        assert!(parse_seven_zip_listing(&listing(&format!("Path = ok.bin\nSize = {}\n", 2 * GIB)), &default).is_ok());
        assert!(list_err(&format!("Path = big.bin\nSize = {}\n", 2 * GIB + 1)).contains("safety limit"));
        let entries = |n: u64| (0..n).map(|i| format!("Path = f{i}.bin\nSize = {}\n\n", 2 * GIB)).collect::<String>();
        assert_eq!(parse_seven_zip_listing(&listing(&entries(4)), &default).unwrap().1, 8 * GIB);
        assert!(list_err(&entries(5)).contains("safety limit"));
        let unbounded = Limits { max_file: u64::MAX, max_total: u64::MAX, max_entries: usize::MAX };
        let overflow = parse_seven_zip_listing(&listing(&format!("Path = a\nSize = {}\n\nPath = b\nSize = 1\n", u64::MAX)), &unbounded).unwrap_err();
        assert!(overflow.to_string().contains("overflow"), "u64 overflow is an error, not a wrap: {overflow}");
    }

    #[test]
    fn validate_archive_path_and_limit_checks_match_the_listing_rules() {
        assert!(validate_archive_path(Path::new("Data/Textures/a.dds")).is_ok());
        assert!(validate_archive_path(Path::new("Data\\Textures\\a.dds")).is_ok(), "backslashes are normalized");
        assert!(validate_archive_path(Path::new("")).is_err());
        assert!(validate_archive_path(Path::new("D:/x")).is_err());
        let limits = Limits::default();
        assert!(limits.check(2 * GIB, 8 * GIB).is_ok());
        assert!(limits.check(2 * GIB + 1, 0).is_err());
        assert!(limits.check(0, 8 * GIB + 1).is_err());
    }

    // ---- ZIP extraction

    #[test]
    fn zip_extracts_files_and_directories_with_exact_bytes() {
        let dir = TempDir::new("zip-ok");
        let archive = dir.path().join("mod.zip");
        write_zip(&archive, &[("Data/", b""), ("Data/Meshes/a.nif", b"mesh"), ("Data/empty.txt", b""), ("readme.txt", &[0u8, 255, 1])]);
        let target = dir.path().join("out");
        fs::create_dir_all(&target).unwrap();
        extract_zip(&archive, &target, &Limits::default()).unwrap();
        assert_eq!(fs::read(target.join("Data/Meshes/a.nif")).unwrap(), b"mesh");
        assert_eq!(fs::read(target.join("Data/empty.txt")).unwrap(), b"");
        assert_eq!(fs::read(target.join("readme.txt")).unwrap(), [0u8, 255, 1]);
    }

    #[test]
    fn zip_rejects_traversal_absolute_and_drive_entries() {
        let dir = TempDir::new("zip-paths");
        for bad in ["../evil.txt", "a/../../evil.txt", "/etc/passwd", "C:/evil.txt", "\\abs\\x.txt", "a\\..\\..\\y.txt"] {
            let err = zip_err(&dir, &[(bad, b"x")], &Limits::default());
            assert!(err.contains("unsafe") || err.contains("drive separator"), "{bad}: {err}");
            assert_eq!(count_files(&dir.path().join("out")), 0, "{bad}: nothing is written");
            fs::remove_dir_all(dir.path().join("out")).unwrap();
        }
    }

    #[test]
    fn zip_tolerates_dot_slash_prefixes_and_backslash_separators_but_stays_inside_the_target() {
        let dir = TempDir::new("zip-dotslash");
        let archive = dir.path().join("m.zip");
        write_zip(&archive, &[("./Data/a.txt", b"a"), ("Data\\b.txt", b"b")]);
        let target = dir.path().join("out");
        fs::create_dir_all(&target).unwrap();
        extract_zip(&archive, &target, &Limits::default()).unwrap();
        assert_eq!(fs::read(target.join("Data/a.txt")).unwrap(), b"a");
        assert_eq!(fs::read(target.join("Data/b.txt")).unwrap(), b"b");
    }

    #[cfg(unix)]
    #[test]
    fn zip_rejects_symbolic_link_entries() {
        let dir = TempDir::new("zip-symlink");
        let archive = dir.path().join("link.zip");
        let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.add_symlink("evil", "/etc/passwd", SimpleFileOptions::default()).unwrap();
        zip.finish().unwrap();
        let target = dir.path().join("out");
        fs::create_dir_all(&target).unwrap();
        assert!(extract_zip(&archive, &target, &Limits::default()).unwrap_err().to_string().contains("symbolic link"));
        assert_eq!(count_files(&target), 0);
    }

    #[test]
    fn zip_rejects_case_only_duplicates_empty_and_non_zip_input() {
        let dir = TempDir::new("zip-misc");
        assert!(zip_err(&dir, &[("A.txt", b"1"), ("a.TXT", b"2")], &Limits::default()).contains("differing only by case"));
        fs::remove_dir_all(dir.path().join("out")).unwrap();
        assert!(zip_err(&dir, &[], &Limits::default()).contains("empty"));
        let junk = dir.write("junk.zip", b"definitely not a zip");
        assert!(extract_zip(&junk, dir.path(), &Limits::default()).unwrap_err().to_string().contains("invalid ZIP"));
    }

    #[test]
    fn zip_enforces_entry_count_and_declared_size_limits() {
        let dir = TempDir::new("zip-limits");
        let files: Vec<(&str, &[u8])> = vec![("a", &[1u8; 60]), ("b", &[2u8; 60]), ("c", &[3u8; 60])];
        assert!(zip_err(&dir, &files, &Limits { max_file: 100, max_total: 1000, max_entries: 2 }).contains("too many entries"));
        fs::remove_dir_all(dir.path().join("out")).unwrap();
        assert!(zip_err(&dir, &[("big", &[0u8; 1000])], &Limits { max_file: 100, max_total: 10_000, max_entries: 10 }).contains("safety limit"));
        fs::remove_dir_all(dir.path().join("out")).unwrap();
        let err = zip_err(&dir, &files, &Limits { max_file: 100, max_total: 150, max_entries: 10 });
        assert!(err.contains("safety limit"), "three 60-byte files exceed a 150-byte total: {err}");
        assert_eq!(count_files(&dir.path().join("out")), 2, "the entry that would exceed the total is refused before it is written");
    }

    #[test]
    fn zip_with_an_understated_header_size_cannot_exceed_the_limits() {
        let dir = TempDir::new("zip-lying");
        let archive = dir.path().join("lying.zip");
        write_zip(&archive, &[("bomb.bin", &[0u8; 100_000])]); // deflates to a few hundred bytes
        let mut bytes = fs::read(&archive).unwrap();
        // Claim 10 bytes in both the local header and the central directory while the stream still inflates to 100 000.
        assert_eq!(patch_u32(&mut bytes, b"PK\x03\x04", 22, 10), 1);
        assert_eq!(patch_u32(&mut bytes, b"PK\x01\x02", 24, 10), 1);
        fs::write(&archive, &bytes).unwrap();

        let target = dir.path().join("out");
        fs::create_dir_all(&target).unwrap();
        let err = extract_zip(&archive, &target, &Limits { max_file: 1000, max_total: 1000, max_entries: 10 }).unwrap_err().to_string();
        eprintln!("lying-header error: {err}");
        let written = count_files(&target);
        let size = walkdir::WalkDir::new(&target).into_iter().flatten().filter(|e| e.file_type().is_file()).map(|e| e.metadata().unwrap().len()).sum::<u64>();
        assert!(size <= 1001, "at most limit+1 bytes may ever reach the disk, got {size} bytes in {written} file(s)");

        // even with generous limits, an entry whose real size differs from its header is refused
        fs::remove_dir_all(&target).unwrap();
        fs::create_dir_all(&target).unwrap();
        assert!(extract_zip(&archive, &target, &Limits::default()).is_err());
    }

    #[test]
    fn zip_never_overwrites_existing_files_in_the_target() {
        let dir = TempDir::new("zip-clobber");
        let archive = dir.path().join("m.zip");
        write_zip(&archive, &[("a.txt", b"new")]);
        let target = dir.path().join("out");
        dir.write("out/a.txt", b"precious");
        assert!(extract_zip(&archive, &target, &Limits::default()).is_err());
        assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"precious");
    }

    // ---- import_archive

    fn staging_leftovers(mods: &Path) -> usize { fs::read_dir(mods).map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".importing-")).count()).unwrap_or(0) }

    #[test]
    fn import_flattens_a_single_top_level_folder_and_leaves_no_staging_behind() {
        let dir = TempDir::new("import-flatten");
        let archive = dir.path().join("Cool Mod.zip");
        write_zip(&archive, &[("Wrapper/Data/x.ba2", b"x"), ("Wrapper/readme.txt", b"r")]);
        let mods = dir.path().join("mods");
        let imported = import_archive(&archive, &mods).unwrap();
        assert_eq!(imported.name, "Cool Mod");
        assert_eq!(imported.target, mods.join("Cool Mod"));
        assert_eq!(fs::read(imported.target.join("Data/x.ba2")).unwrap(), b"x");
        assert!(!imported.target.join("Wrapper").exists());
        assert_eq!(staging_leftovers(&mods), 0);
        assert_eq!(fs::read_dir(&mods).unwrap().count(), 1);
    }

    #[test]
    fn import_keeps_the_layout_when_there_are_several_top_level_entries() {
        let dir = TempDir::new("import-multi");
        let archive = dir.path().join("pack.zip");
        write_zip(&archive, &[("Data/x.ba2", b"x"), ("readme.txt", b"r")]);
        let imported = import_archive(&archive, &dir.path().join("mods")).unwrap();
        assert!(imported.target.join("Data/x.ba2").is_file() && imported.target.join("readme.txt").is_file());
    }

    #[test]
    fn import_refuses_existing_names_unsupported_types_and_missing_files() {
        let dir = TempDir::new("import-refuse");
        let mods = dir.path().join("mods");
        let archive = dir.path().join("dup.zip");
        write_zip(&archive, &[("a.txt", b"a")]);
        import_archive(&archive, &mods).unwrap();
        assert!(import_archive(&archive, &mods).unwrap_err().to_string().contains("already exists"));
        let txt = dir.write("notes.txt", b"hi");
        assert!(import_archive(&txt, &mods).unwrap_err().to_string().contains("supported archive types"));
        assert!(import_archive(&dir.path().join("nope.zip"), &mods).unwrap_err().to_string().contains("not found"));
        assert_eq!(staging_leftovers(&mods), 0);
    }

    #[test]
    fn failed_imports_leave_neither_a_target_nor_a_staging_directory() {
        let dir = TempDir::new("import-fail");
        let mods = dir.path().join("mods");
        let bad = dir.write("broken.zip", b"not a zip");
        assert!(import_archive(&bad, &mods).is_err());
        let evil = dir.path().join("evil.zip");
        write_zip(&evil, &[("ok.txt", b"fine"), ("../escape.txt", b"x")]);
        assert!(import_archive(&evil, &mods).is_err());
        let bomb = dir.path().join("big.zip");
        write_zip(&bomb, &[("big.bin", &[0u8; 5000])]);
        assert!(import_archive_with(&bomb, &mods, &Limits { max_file: 100, max_total: 100, max_entries: 10 }, None).is_err());
        assert_eq!(staging_leftovers(&mods), 0);
        assert!(!mods.join("broken").exists() && !mods.join("evil").exists() && !mods.join("big").exists());
        assert!(!dir.path().join("escape.txt").exists() && !mods.join("escape.txt").exists());
    }


    // ---- 7-Zip (skipped when no 7z/7zz/7za is installed)

    fn seven_zip() -> Option<PathBuf> {
        let tool = find_archive_tool();
        if tool.is_none() { eprintln!("skipping: 7-Zip is not installed"); }
        tool
    }
    fn make_7z(tool: &Path, dir: &TempDir, cwd: &str, archive: &str, args: &[&str], inputs: &[&str]) -> PathBuf {
        let output = Command::new(tool).current_dir(dir.path().join(cwd)).arg("a").arg("-bd").args(args).arg(dir.path().join(archive)).args(inputs).output().unwrap();
        assert!(output.status.success(), "7z a failed: {}", String::from_utf8_lossy(&output.stderr));
        dir.path().join(archive)
    }

    #[test]
    fn seven_zip_import_round_trips_and_flattens() {
        let Some(tool) = seven_zip() else { return };
        let dir = TempDir::new("7z-ok");
        dir.write("src/Wrapper/Data/x.ba2", b"payload");
        dir.write("src/Wrapper/readme.txt", b"hi");
        let archive = make_7z(&tool, &dir, "src", "My Mod.7z", &[], &["Wrapper"]);
        let mods = dir.path().join("mods");
        let imported = import_archive(&archive, &mods).unwrap();
        assert_eq!(imported.name, "My Mod");
        assert_eq!(fs::read(imported.target.join("Data/x.ba2")).unwrap(), b"payload");
        assert_eq!(staging_leftovers(&mods), 0);
    }

    #[cfg(unix)]
    #[test]
    fn seven_zip_import_rejects_archives_containing_symlinks() {
        let Some(tool) = seven_zip() else { return };
        let dir = TempDir::new("7z-symlink");
        dir.write("src/real.txt", b"x");
        std::os::unix::fs::symlink("/etc/passwd", dir.path().join("src/link")).unwrap();
        let archive = make_7z(&tool, &dir, ".", "linked.7z", &["-snl"], &["src"]);
        let mods = dir.path().join("mods");
        let err = import_archive(&archive, &mods).unwrap_err().to_string();
        assert!(err.contains("link"), "{err}");
        assert_eq!(staging_leftovers(&mods), 0);
        assert!(!mods.join("linked").exists());
    }

    #[test]
    fn seven_zip_import_enforces_limits_before_extracting() {
        let Some(tool) = seven_zip() else { return };
        let dir = TempDir::new("7z-limits");
        dir.write("src/big.bin", &[0u8; 5000]);
        let archive = make_7z(&tool, &dir, ".", "big.7z", &[], &["src"]);
        let mods = dir.path().join("mods");
        let err = import_archive_with(&archive, &mods, &Limits { max_file: 100, max_total: 100, max_entries: 10 }, None).unwrap_err().to_string();
        assert!(err.contains("safety limit"), "{err}");
        assert_eq!(staging_leftovers(&mods), 0);
        assert!(import_archive_with(&archive, &mods, &Limits { max_file: 100_000, max_total: 100_000, max_entries: 1 }, None).unwrap_err().to_string().contains("too many entries"));
    }
}
