use anyhow::{Context, Result};
use btdx::{Archive, Entries, Dx10Writer, GnrlWriter};
use std::{collections::HashSet, fs, io::Write, path::{Component, Path, PathBuf}};

const MAX_ARCHIVE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_PACK_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
/// DDS magic + header + DX10 extension that `extract_texture` prepends to the chunk data.
const DDS_HEADER_BYTES: u64 = 148;

fn read_archive(path: &Path) -> Result<Vec<u8>> {
    // BA2 parsing is zero-copy over the source buffer. Bound input before allocation.
    let size = fs::metadata(path)?.len();
    anyhow::ensure!(size <= MAX_ARCHIVE_BYTES, "BA2 is larger than the 4 GiB in-memory safety limit");
    Ok(fs::read(path)?)
}

pub fn list(path: &Path) -> Result<(String, Vec<String>)> {
    let bytes = read_archive(path)?;
    let archive = Archive::read(&bytes).context("invalid or unsupported BA2 archive")?;
    let (kind, paths) = match archive.entries() {
        Entries::General(entries) => ("GNRL", entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>()),
        Entries::Texture(entries) => ("DX10", entries.iter().map(|entry| entry.path.clone()).collect::<Vec<_>>()),
    };
    anyhow::ensure!(paths.len() <= MAX_ENTRIES, "BA2 has too many entries");
    anyhow::ensure!(paths.iter().all(Option::is_some), "BA2 name table has entries without recoverable paths");
    Ok((kind.into(), paths.into_iter().map(Option::unwrap).collect()))
}

/// Read one entry of an archive. `name` is matched without letter case and with either slash. A texture (DX10) entry comes back as a
/// complete DDS file.
pub fn read_entry(path: &Path, name: &str) -> Result<Vec<u8>> {
    let bytes = read_archive(path)?;
    let archive = Archive::read(&bytes).context("invalid or unsupported BA2 archive")?;
    let wanted = name.replace('\\', "/").to_lowercase();
    let matches = |stored: &Option<String>| stored.as_deref().is_some_and(|stored| stored.replace('\\', "/").to_lowercase() == wanted);
    let missing = || format!("{name} is not in {}", path.display());
    match archive.entries() {
        Entries::General(entries) => {
            let entry = entries.iter().find(|entry| matches(&entry.path)).with_context(missing)?;
            anyhow::ensure!(u64::from(entry.unpacked_size) <= MAX_ENTRY_BYTES, "{name} is too big to read");
            archive.extract(entry).with_context(|| format!("extracting {name}"))
        }
        Entries::Texture(entries) => {
            let entry = entries.iter().find(|entry| matches(&entry.path)).with_context(missing)?;
            let size = entry.chunks.iter().map(|chunk| u64::from(chunk.unpacked_size)).sum::<u64>() + DDS_HEADER_BYTES;
            anyhow::ensure!(size <= MAX_ENTRY_BYTES, "{name} is too big to read");
            archive.extract_texture(entry).with_context(|| format!("extracting {name}"))
        }
    }
}

/// What the conflict check needs to know about one entry of an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryInfo {
    /// Unpacked size in bytes. For a texture this includes the DDS header that extraction adds.
    pub size: u64,
    pub texture: bool,
    /// Hex SHA-256 of the unpacked bytes, only when asked for and the entry is small enough to read safely.
    pub sha256: Option<String>,
}

/// Size (and optionally a SHA-256) of the entries named in `wanted`. Names in `wanted` and in the result are lowercase with
/// forward slashes. Only the wanted entries are decompressed, and only when `hash` is set.
pub fn entry_info(path: &Path, wanted: &HashSet<String>, hash: bool) -> Result<Vec<(String, EntryInfo)>> {
    use sha2::{Digest, Sha256};
    let bytes = read_archive(path)?;
    let archive = Archive::read(&bytes).context("invalid or unsupported BA2 archive")?;
    let mut found = Vec::new();
    match archive.entries() {
        Entries::General(entries) => for entry in entries {
            let Some(name) = entry.path.as_deref() else { continue };
            let key = name.replace('\\', "/").to_lowercase();
            if !wanted.contains(&key) { continue; }
            let size = u64::from(entry.unpacked_size);
            let sha256 = if hash && size <= MAX_ENTRY_BYTES { archive.extract(entry).ok().map(|payload| format!("{:x}", Sha256::digest(&payload))) } else { None };
            found.push((key, EntryInfo { size, texture: false, sha256 }));
        },
        Entries::Texture(entries) => for entry in entries {
            let Some(name) = entry.path.as_deref() else { continue };
            let key = name.replace('\\', "/").to_lowercase();
            if !wanted.contains(&key) { continue; }
            let size = entry.chunks.iter().map(|chunk| u64::from(chunk.unpacked_size)).sum::<u64>() + DDS_HEADER_BYTES;
            let sha256 = if hash && size <= MAX_ENTRY_BYTES { archive.extract_texture(entry).ok().map(|payload| format!("{:x}", Sha256::digest(&payload))) } else { None };
            found.push((key, EntryInfo { size, texture: true, sha256 }));
        },
    }
    Ok(found)
}

pub fn extract(path: &Path, target: &Path) -> Result<(String, usize)> { extract_with_limits(path, target, &ExtractLimits::default()) }

pub fn extract_with_limits(path: &Path, target: &Path, limits: &ExtractLimits) -> Result<(String, usize)> {
    let bytes = read_archive(path)?;
    let archive = Archive::read(&bytes).context("invalid or unsupported BA2 archive")?;
    // `declared_total` is charged from the entry headers *before* a payload is decompressed (decompression allocates the whole
    // payload up front); `total` re-checks the real payload afterwards as defense in depth.
    let mut declared_total = 0_u64;
    let mut total = 0_u64;
    let mut count = 0_usize;
    let mut seen = HashSet::new();
    match archive.entries() {
        Entries::General(entries) => {
            anyhow::ensure!(entries.len() <= MAX_ENTRIES, "BA2 has too many entries");
            for entry in entries {
                let name = entry.path.as_deref().context("BA2 entry has no path")?;
                let relative = safe_path(name)?;
                anyhow::ensure!(seen.insert(relative.to_string_lossy().to_lowercase()), "BA2 has duplicate paths differing only by case: {name}");
                check_size(u64::from(entry.unpacked_size), &mut declared_total, limits)?;
                let payload = archive.extract(entry).with_context(|| format!("extracting {name}"))?;
                check_size(payload.len() as u64, &mut total, limits)?;
                write_entry(target, &relative, &payload)?;
                count += 1;
            }
            Ok(("GNRL".into(), count))
        }
        Entries::Texture(entries) => {
            anyhow::ensure!(entries.len() <= MAX_ENTRIES, "BA2 has too many entries");
            for entry in entries {
                let name = entry.path.as_deref().context("BA2 texture entry has no path")?;
                let relative = safe_path(name)?;
                anyhow::ensure!(seen.insert(relative.to_string_lossy().to_lowercase()), "BA2 has duplicate paths differing only by case: {name}");
                let declared = entry.chunks.iter().map(|chunk| u64::from(chunk.unpacked_size)).sum::<u64>() + DDS_HEADER_BYTES;
                check_size(declared, &mut declared_total, limits)?;
                let payload = archive.extract_texture(entry).with_context(|| format!("extracting texture {name}"))?;
                check_size(payload.len() as u64, &mut total, limits)?;
                write_entry(target, &relative, &payload)?;
                count += 1;
            }
            Ok(("DX10".into(), count))
        }
    }
}

pub fn pack(source: &Path, general_output: Option<&Path>, texture_output: Option<&Path>) -> Result<(usize, usize)> {
    let mut general = GnrlWriter::new();
    let mut textures = Dx10Writer::new();
    let mut general_count = 0;
    let mut texture_count = 0;
    let mut total_size = 0_u64;
    let mut seen = HashSet::new();
    let mut count = 0_usize;
    for result in walkdir::WalkDir::new(source).follow_links(false) {
        let entry = result?;
        if entry.file_type().is_symlink() { anyhow::bail!("source contains a symbolic link: {}", entry.path().display()); }
        if !entry.file_type().is_file() { continue; }
        let relative = entry.path().strip_prefix(source)?;
        let archive_name = relative.to_string_lossy().replace('\\', "/");
        validate(&PathBuf::from(&archive_name))?;
        anyhow::ensure!(seen.insert(archive_name.to_lowercase()), "source contains paths that collide on a case-insensitive filesystem: {archive_name}");
        count += 1;
        anyhow::ensure!(count <= MAX_ENTRIES, "BA2 build source contains too many files");
        let source_size = entry.metadata()?.len();
        anyhow::ensure!(source_size <= MAX_ENTRY_BYTES, "BA2 source file is larger than 512 MiB: {}", relative.display());
        total_size = total_size.checked_add(source_size).context("BA2 source size overflow")?;
        anyhow::ensure!(total_size <= MAX_PACK_BYTES, "BA2 build input exceeds the 1 GiB in-memory safety limit");
        let bytes = fs::read(entry.path()).with_context(|| format!("reading {}", entry.path().display()))?;
        anyhow::ensure!(bytes.len() as u64 == source_size, "source file changed while packing: {}", relative.display());
        if entry.path().extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("dds")) {
            textures.add_texture(&archive_name, bytes).with_context(|| format!("adding DDS texture {}", relative.display()))?;
            texture_count += 1;
        } else {
            general.add_file(&archive_name, bytes).with_context(|| format!("adding {}", relative.display()))?;
            general_count += 1;
        }
    }
    anyhow::ensure!(general_count + texture_count > 0, "source folder contains no files");
    if let Some(output) = general_output {
        anyhow::ensure!(general_count > 0, "no general files to pack");
        fs::write(output, general.to_vec().context("building GNRL BA2")?)?;
    }
    if let Some(output) = texture_output {
        anyhow::ensure!(texture_count > 0, "no DDS textures to pack");
        fs::write(output, textures.to_vec().context("building DX10 BA2")?)?;
    }
    Ok((general_count, texture_count))
}

pub fn source_kinds(source: &Path) -> Result<(bool, bool)> {
    let mut has_general = false;
    let mut has_textures = false;
    for result in walkdir::WalkDir::new(source).follow_links(false) {
        let entry = result?;
        if entry.file_type().is_symlink() { anyhow::bail!("source contains a symbolic link: {}", entry.path().display()); }
        if !entry.file_type().is_file() { continue; }
        if entry.path().extension().is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("dds")) { has_textures = true; }
        else { has_general = true; }
    }
    anyhow::ensure!(has_general || has_textures, "source folder contains no files");
    Ok((has_general, has_textures))
}

fn write_entry(target: &Path, relative: &Path, bytes: &[u8]) -> Result<()> {
    let output = target.join(relative);
    if let Some(parent) = output.parent() { fs::create_dir_all(parent)?; }
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(output)?;
    file.write_all(bytes)?;
    Ok(())
}

fn safe_path(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    let path = Path::new(&normalized);
    validate(path)?;
    Ok(path.to_path_buf())
}

fn validate(path: &Path) -> Result<()> {
    anyhow::ensure!(!path.as_os_str().is_empty(), "empty BA2 entry path");
    anyhow::ensure!(path.components().all(|c| matches!(c, Component::Normal(_))), "unsafe BA2 path: {}", path.display());
    anyhow::ensure!(!path.components().any(|c| c.as_os_str().to_string_lossy().contains(':')), "BA2 path contains a drive separator");
    Ok(())
}

/// Extraction limits; the defaults are what the frontends use, tests inject small values.
#[derive(Clone, Copy, Debug)]
pub struct ExtractLimits { pub max_entry: u64, pub max_total: u64 }
impl Default for ExtractLimits { fn default() -> Self { Self { max_entry: MAX_ENTRY_BYTES, max_total: MAX_TOTAL_BYTES } } }

fn check_size(size: u64, total: &mut u64, limits: &ExtractLimits) -> Result<()> {
    anyhow::ensure!(size <= limits.max_entry, "BA2 entry exceeds the {} MiB extraction limit", limits.max_entry / (1024 * 1024));
    *total = total.checked_add(size).context("BA2 expanded size overflow")?;
    anyhow::ensure!(*total <= limits.max_total, "BA2 expanded content exceeds the {} MiB extraction limit", limits.max_total / (1024 * 1024));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    /// Smallest DDS btdx should accept: 4x4 BC1 (DXT1), one mip, 8 bytes of block data.
    fn tiny_dds() -> Vec<u8> {
        let mut header = [0u32; 31];
        header[0] = 124;                                  // dwSize
        header[1] = 0x1 | 0x2 | 0x4 | 0x1000 | 0x80000;   // CAPS | HEIGHT | WIDTH | PIXELFORMAT | LINEARSIZE
        header[2] = 4; header[3] = 4; header[4] = 8;      // height, width, linear size
        header[6] = 1;                                    // mip count
        header[18] = 32; header[19] = 0x4;                // pixel format: size, FOURCC flag
        header[20] = u32::from_le_bytes(*b"DXT1");
        header[26] = 0x1000;                              // DDSCAPS_TEXTURE
        let mut out = b"DDS ".to_vec();
        out.extend(header.iter().flat_map(|word| word.to_le_bytes()));
        out.extend([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        out
    }
    fn folded(paths: Vec<String>) -> Vec<String> {
        let mut paths = paths.into_iter().map(|p| p.replace('\\', "/").to_lowercase()).collect::<Vec<_>>();
        paths.sort();
        paths
    }

    #[test]
    fn general_archive_round_trips_through_pack_list_and_extract() {
        let dir = TempDir::new("ba2-gnrl");
        dir.write("src/Interface/menu.txt", b"hello");
        dir.write("src/Sound/fx/boom.bin", &[0u8, 1, 2, 3, 255]);
        dir.write("src/Strings/empty.txt", b"");
        let archive = dir.path().join("out.ba2");
        assert_eq!(pack(&dir.path().join("src"), Some(&archive), None).unwrap(), (3, 0));

        let (kind, paths) = list(&archive).unwrap();
        assert_eq!(kind, "GNRL");
        assert_eq!(folded(paths), vec!["interface/menu.txt", "sound/fx/boom.bin", "strings/empty.txt"]);

        let target = dir.path().join("extracted");
        assert_eq!(extract(&archive, &target).unwrap(), ("GNRL".to_string(), 3));
        // BA2 stores lowercase names, so extraction on a case-sensitive FS does not restore the original casing.
        assert_eq!(fs::read(target.join("interface/menu.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(target.join("sound/fx/boom.bin")).unwrap(), [0u8, 1, 2, 3, 255]);
        assert_eq!(fs::read(target.join("strings/empty.txt")).unwrap(), b"");
        assert!(!target.join("Interface").exists());
    }

    #[test]
    fn texture_archive_round_trips_and_source_kinds_reports_both_kinds() {
        let dir = TempDir::new("ba2-dx10");
        dir.write("src/Textures/a.DDS", &tiny_dds());
        assert_eq!(source_kinds(&dir.path().join("src")).unwrap(), (false, true));
        dir.write("src/Interface/x.txt", b"x");
        assert_eq!(source_kinds(&dir.path().join("src")).unwrap(), (true, true));

        let (general, textures) = (dir.path().join("g.ba2"), dir.path().join("t.ba2"));
        assert_eq!(pack(&dir.path().join("src"), Some(&general), Some(&textures)).unwrap(), (1, 1));
        let (kind, paths) = list(&textures).unwrap();
        assert_eq!((kind.as_str(), folded(paths)), ("DX10", vec!["textures/a.dds".to_string()]));
        let target = dir.path().join("out");
        assert_eq!(extract(&textures, &target).unwrap(), ("DX10".to_string(), 1));
        let rebuilt = fs::read(target.join("textures/a.dds")).unwrap();
        assert_eq!(&rebuilt[..4], b"DDS ");
    }

    #[test]
    fn pack_rejects_empty_sources_missing_kinds_and_case_collisions() {
        let dir = TempDir::new("ba2-pack-errors");
        fs::create_dir_all(dir.path().join("empty")).unwrap();
        assert!(pack(&dir.path().join("empty"), Some(&dir.path().join("o.ba2")), None).unwrap_err().to_string().contains("no files"));
        assert!(source_kinds(&dir.path().join("empty")).is_err());

        dir.write("gen/x.txt", b"x");
        let err = pack(&dir.path().join("gen"), None, Some(&dir.path().join("t.ba2"))).unwrap_err();
        assert!(err.to_string().contains("no DDS textures"), "{err}");

        dir.write("collide/Dir/A.txt", b"1");
        dir.write("collide/dir/a.txt", b"2");
        let err = pack(&dir.path().join("collide"), Some(&dir.path().join("c.ba2")), None).unwrap_err();
        assert!(err.to_string().contains("collide"), "{err}");
        assert!(!dir.path().join("c.ba2").exists(), "nothing is written when validation fails");
    }

    #[cfg(unix)]
    #[test]
    fn pack_and_source_kinds_refuse_symlinks() {
        let dir = TempDir::new("ba2-symlink");
        dir.write("src/real.txt", b"x");
        std::os::unix::fs::symlink("/etc/hostname", dir.path().join("src/link.txt")).unwrap();
        assert!(pack(&dir.path().join("src"), Some(&dir.path().join("o.ba2")), None).unwrap_err().to_string().contains("symbolic link"));
        assert!(source_kinds(&dir.path().join("src")).unwrap_err().to_string().contains("symbolic link"));
    }

    #[test]
    fn list_and_extract_reject_non_ba2_input_and_extract_never_overwrites() {
        let dir = TempDir::new("ba2-bad");
        let junk = dir.write("junk.ba2", b"this is not a BA2 archive at all");
        assert!(list(&junk).unwrap_err().to_string().contains("invalid or unsupported"));
        assert!(extract(&junk, &dir.path().join("o")).is_err());
        assert!(list(&dir.path().join("missing.ba2")).is_err());

        dir.write("src/a.txt", b"new");
        let archive = dir.path().join("ok.ba2");
        pack(&dir.path().join("src"), Some(&archive), None).unwrap();
        let target = dir.path().join("target");
        dir.write("target/a.txt", b"precious");
        assert!(extract(&archive, &target).is_err(), "create_new must refuse to clobber existing files");
        assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"precious");
    }

    #[test]
    fn safe_path_normalizes_backslashes_and_rejects_traversal_absolute_and_drive_paths() {
        assert_eq!(safe_path("Meshes\\Armor\\a.nif").unwrap(), PathBuf::from("Meshes/Armor/a.nif"));
        for bad in ["", "../x", "a/../b", "..\\x", "/etc/passwd", "\\abs", "C:\\Windows\\x", "dir/C:/x", "./x"] {
            assert!(safe_path(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn check_size_enforces_per_entry_and_cumulative_limits_without_overflow() {
        let limits = ExtractLimits::default();
        let mut total = 0;
        check_size(MAX_ENTRY_BYTES, &mut total, &limits).unwrap();
        assert!(check_size(MAX_ENTRY_BYTES + 1, &mut total, &limits).is_err());
        let mut near_limit = MAX_TOTAL_BYTES - 10;
        assert!(check_size(11, &mut near_limit, &limits).is_err());
        let mut exact = MAX_TOTAL_BYTES - 10;
        check_size(10, &mut exact, &limits).unwrap();
        let mut overflow = u64::MAX;
        assert!(check_size(1, &mut overflow, &limits).is_err());
    }

    fn two_file_archive(dir: &TempDir) -> PathBuf {
        dir.write("src/a.bin", &[7u8; 600]);
        dir.write("src/b.bin", &[9u8; 600]);
        let archive = dir.path().join("two.ba2");
        pack(&dir.path().join("src"), Some(&archive), None).unwrap();
        archive
    }
    fn files_in(dir: &Path) -> usize { walkdir::WalkDir::new(dir).into_iter().flatten().filter(|e| e.file_type().is_file()).count() }

    #[test]
    fn extract_rejects_an_oversized_entry_before_writing_anything() {
        let dir = TempDir::new("ba2-limit-entry");
        let archive = two_file_archive(&dir);
        let target = dir.path().join("out");
        let err = extract_with_limits(&archive, &target, &ExtractLimits { max_entry: 500, max_total: 10_000 }).unwrap_err();
        assert!(err.to_string().contains("extraction limit"), "{err}");
        assert_eq!(files_in(&target), 0);
        // the same archive is fine under roomier limits
        assert_eq!(extract_with_limits(&archive, &target, &ExtractLimits { max_entry: 600, max_total: 1200 }).unwrap().1, 2);
    }

    #[test]
    fn extract_enforces_the_cumulative_limit_across_entries() {
        let dir = TempDir::new("ba2-limit-total");
        let archive = two_file_archive(&dir);
        let target = dir.path().join("out");
        let err = extract_with_limits(&archive, &target, &ExtractLimits { max_entry: 600, max_total: 1199 }).unwrap_err();
        assert!(err.to_string().contains("expanded content exceeds"), "{err}");
        assert_eq!(files_in(&target), 1, "the second entry is refused before it is decompressed or written");
    }

    #[test]
    fn extract_counts_the_dds_header_when_charging_texture_entries() {
        let dir = TempDir::new("ba2-limit-dds");
        dir.write("src/t.dds", &tiny_dds());
        let archive = dir.path().join("t.ba2");
        pack(&dir.path().join("src"), None, Some(&archive)).unwrap();
        let tight = ExtractLimits { max_entry: DDS_HEADER_BYTES + 7, max_total: 10_000 };
        assert!(extract_with_limits(&archive, &dir.path().join("o1"), &tight).is_err(), "8 data bytes + 148 header bytes must not fit in 155");
        let roomy = ExtractLimits { max_entry: DDS_HEADER_BYTES + 8, max_total: 10_000 };
        assert_eq!(extract_with_limits(&archive, &dir.path().join("o2"), &roomy).unwrap().1, 1);
    }
}
