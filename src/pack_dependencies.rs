//! Shared dependency files included in publisher pack drafts.
//! The draft selects applicable bundles and this module validates their sources and destinations.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

/// A named group of files that one or more mods in a pack draft depend on.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Bundle {
    /// Display name, unique after trimming and case normalization.
    pub name: String,
    /// Source files and their destinations in the pack.
    pub files: Vec<BundleFile>,
    /// Mod names that trigger inclusion when enabled in the selected profile.
    pub consumers: BTreeSet<String>,
    /// Include this bundle regardless of the enabled mods.
    #[serde(default)]
    pub always_include: bool,
}

/// A local file mapped to a game-relative location in a published pack.
#[derive(Clone, Serialize, Deserialize)]
pub struct BundleFile {
    /// Existing local file to export.
    pub source: PathBuf,
    /// Game-relative path using forward slashes, such as `Data/Textures.ba2`.
    pub destination: String,
}

/// Check that names are unique, source files exist, and destinations are safe relative paths.
/// Destination names must be unique within each bundle using case-insensitive comparison.
pub fn validate(bundles: &[Bundle]) -> Result<()> {
    let mut names = BTreeSet::new();
    for bundle in bundles {
        let name = bundle.name.trim();
        ensure!(
            !name.is_empty() && names.insert(name.to_lowercase()),
            "Bundle names must be nonempty and unique."
        );
        ensure!(!bundle.files.is_empty(), "Add at least one file to {name}.");
        let mut destinations = BTreeSet::new();
        for file in &bundle.files {
            ensure!(
                file.source.is_file(),
                "Missing source for {name}: {}",
                file.source.display()
            );
            ensure!(
                !file.destination.contains(['\\', ':']),
                "Use game-relative paths with forward slashes."
            );
            crate::validate_relative(Path::new(&file.destination))?;
            ensure!(
                file.destination.split('/').all(|part| !part.is_empty()
                    && part.trim() == part
                    && part != "."
                    && part != ".."),
                "Invalid destination in {name}: {}",
                file.destination,
            );
            ensure!(
                destinations.insert(file.destination.to_uppercase()),
                "Duplicate destination in {name}: {}",
                file.destination
            );
        }
    }
    Ok(())
}
