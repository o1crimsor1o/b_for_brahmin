use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Bundle {
    pub name: String,
    pub files: Vec<BundleFile>,
    pub consumers: BTreeSet<String>,
    #[serde(default)]
    pub always_include: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BundleFile {
    pub source: PathBuf,
    pub destination: String,
}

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
