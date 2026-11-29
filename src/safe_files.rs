//! File access for configs, backups and the activity log. Every path component is opened relative to a
//! held directory descriptor, so redirecting a path through a symlink cannot affect a save.

use anyhow::{Context, Result};
use rustix::{
    fs::{self, AtFlags, Dir, FileType, Mode, OFlags},
    io::Errno,
};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, Metadata},
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path},
    time::{SystemTime, UNIX_EPOCH},
};

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

pub(crate) struct Folder(File);

impl Folder {
    pub fn open(path: &Path, create: bool) -> Result<Self> {
        let absolute = std::path::absolute(path)?;
        let mut current = fs::open("/", DIRECTORY, Mode::empty())?;
        for component in absolute.components() {
            let name = match component {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(name) => name,
                _ => anyhow::bail!("Parent traversal is not supported for config paths"),
            };
            current = match fs::openat(&current, name, DIRECTORY, Mode::empty()) {
                Err(Errno::NOENT) if create => {
                    match fs::mkdirat(&current, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(error) => return Err(error.into()),
                    }
                    fs::openat(&current, name, DIRECTORY, Mode::empty())?
                }
                result => result.with_context(|| {
                    format!(
                        "Could not open directory without following links: {}",
                        absolute.display()
                    )
                })?,
            };
        }
        Ok(Self(current.into()))
    }

    pub fn names(&self) -> Result<Vec<OsString>> {
        Dir::read_from(&self.0)?
            .filter_map(|item| match item {
                Ok(entry) if matches!(entry.file_name().to_bytes(), b"." | b"..") => None,
                Ok(entry) => Some(Ok(
                    OsStr::from_bytes(entry.file_name().to_bytes()).to_owned()
                )),
                Err(error) => Some(Err(error.into())),
            })
            .collect()
    }

    pub fn regular(&self, name: &OsStr) -> Result<bool> {
        let status = fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(
            FileType::from_raw_mode(status.st_mode) == FileType::RegularFile
                && status.st_nlink == 1,
        )
    }

    fn read_file(&self, name: &OsStr) -> Result<(File, Metadata, Vec<u8>)> {
        anyhow::ensure!(
            self.regular(name)?,
            "Only regular config files with no additional links can be edited"
        );
        let mut file = File::from(fs::openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )?);
        let metadata = file.metadata()?;
        anyhow::ensure!(
            metadata.is_file() && metadata.nlink() == 1,
            "The config file was replaced or linked"
        );
        anyhow::ensure!(
            metadata.len() <= MAX_CONFIG_BYTES,
            "The config is larger than 4 MiB"
        );
        let mut contents = Vec::new();
        (&mut file)
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut contents)?;
        anyhow::ensure!(
            contents.len() as u64 <= MAX_CONFIG_BYTES,
            "The config is larger than 4 MiB"
        );
        anyhow::ensure!(
            unchanged(&metadata, &file.metadata()?),
            "The config changed while being read"
        );
        Ok((file, metadata, contents))
    }

    pub fn read(&self, name: &OsStr) -> Result<Vec<u8>> {
        Ok(self.read_file(name)?.2)
    }

    /// Publish a backup without following or replacing an existing file of the same name.
    pub fn create(&self, name: &OsStr, contents: &[u8]) -> Result<()> {
        self.write(name, contents, None)
    }

    /// Publish a replacement only if it is still the regular file we just read.
    pub fn replace(&self, name: &OsStr, expected: &[u8], contents: &[u8]) -> Result<()> {
        let (file, metadata, current) = self.read_file(name)?;
        anyhow::ensure!(
            current == expected,
            "The config changed outside the editor. Reopen it before saving."
        );
        self.write(name, contents, Some((&file, &metadata)))
    }

    fn write(
        &self,
        name: &OsStr,
        contents: &[u8],
        original: Option<(&File, &Metadata)>,
    ) -> Result<()> {
        anyhow::ensure!(
            contents.len() as u64 <= MAX_CONFIG_BYTES,
            "The config is larger than 4 MiB"
        );
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let temporary = format!(".b-for-brahmin-config-{}-{stamp}", std::process::id());
        let mut output = File::from(fs::openat(
            &self.0,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?);
        let result = (|| -> Result<()> {
            output.write_all(contents)?;
            if let Some((_, metadata)) = original {
                // Preserve normal permissions without carrying any special mode bits forward.
                fs::fchmod(&output, Mode::from_bits_truncate(metadata.mode() & 0o777))?;
            }
            output.sync_all()?;
            let temp_meta = output.metadata()?;
            let temp_entry = fs::statat(&self.0, temporary.as_str(), AtFlags::SYMLINK_NOFOLLOW)?;
            anyhow::ensure!(
                temp_entry.st_dev as u64 == temp_meta.dev()
                    && temp_entry.st_ino as u64 == temp_meta.ino()
                    && temp_entry.st_nlink == 1
                    && FileType::from_raw_mode(temp_entry.st_mode) == FileType::RegularFile,
                "The temporary file was replaced or linked"
            );
            if let Some((file, previous)) = original {
                anyhow::ensure!(
                    unchanged(previous, &file.metadata()?),
                    "The config changed while saving"
                );
                let current = fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
                anyhow::ensure!(
                    current.st_dev as u64 == previous.dev()
                        && current.st_ino as u64 == previous.ino()
                        && current.st_nlink == 1
                        && FileType::from_raw_mode(current.st_mode) == FileType::RegularFile,
                    "The config file was replaced or linked"
                );
                fs::renameat(&self.0, temporary.as_str(), &self.0, name)?;
            } else {
                fs::linkat(&self.0, temporary.as_str(), &self.0, name, AtFlags::empty())?;
            }
            Ok(())
        })();
        let _ = fs::unlinkat(&self.0, temporary.as_str(), AtFlags::empty());
        if result.is_ok() {
            let _ = self.0.sync_all();
        }
        result
    }
}

fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    before.nlink() == after.nlink()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
        && before.ctime() == after.ctime()
        && before.ctime_nsec() == after.ctime_nsec()
}
