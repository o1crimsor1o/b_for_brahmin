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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xscal: Option<XscalCompatibility>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BundleFile {
    pub source: PathBuf,
    pub destination: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct XscalCompatibility {
    pub tested_versions: String,
    pub builds: Vec<XscalBuild>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct XscalBuild {
    pub storefront: String,
    pub executable_version: String,
    pub address_library: String,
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
        if let Some(xscal) = &bundle.xscal {
            ensure!(
                !xscal.tested_versions.trim().is_empty() && !xscal.builds.is_empty(),
                "Record the tested versions and at least one game build for {name}."
            );
            let mut builds = BTreeSet::new();
            for build in &xscal.builds {
                ensure!(
                    matches!(build.storefront.as_str(), "steam" | "xbox")
                        && build.executable_version.split('.').count() == 4
                        && build
                            .executable_version
                            .split('.')
                            .all(|part| part.parse::<u16>().is_ok())
                        && builds.insert((&build.storefront, &build.executable_version)),
                    "Enter a unique storefront and four-part executable version for {name}."
                );
                let path = build.address_library.to_uppercase();
                ensure!(
                    path.starts_with("DATA/XSCAL/ADDRESSLIBRARY/") && destinations.contains(&path),
                    "Choose a bundled address library for {name}."
                );
            }
        }
    }
    Ok(())
}
