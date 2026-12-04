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

/// Find the installed loader and its standard runtime files for review in the pack editor.
pub fn installed_xscal(game: &Path) -> Result<Bundle> {
    use anyhow::Context;
    use std::fs;

    let loader = game.join("dxgi.dll");
    let bytes = fs::read(&loader).context("Could not read dxgi.dll in the configured game folder.")?;
    let marker = b"XScalPlugin_Query";
    ensure!(
        bytes.windows(marker.len()).any(|window| window == marker),
        "Could not identify dxgi.dll as the xScal loader. Add your loader manually."
    );

    let mut files = vec![BundleFile { source: loader, destination: "dxgi.dll".into() }];
    let config = game.join("xscal.ini");
    if config.is_file() {
        files.push(BundleFile { source: config, destination: "xscal.ini".into() });
    }

    for (folder, extensions, load_order) in [
        ("Data/XSCAL/AddressLibrary", &["bin"][..], false),
        ("Data/XSCAL/Plugins", &["dll", "sig"][..], true),
    ] {
        let directory = game.join(folder);
        if !directory.is_dir() {
            continue;
        }
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let extension = Path::new(name).extension().and_then(|ext| ext.to_str());
            if extension.is_some_and(|ext| extensions.iter().any(|kind| ext.eq_ignore_ascii_case(kind)))
                || (load_order && name.eq_ignore_ascii_case("loadorder.txt"))
            {
                files.push(BundleFile { source: entry.path(), destination: format!("{folder}/{name}") });
            }
        }
    }

    files.sort_by(|left, right| left.destination.cmp(&right.destination));
    let bundle = Bundle { name: "xScal".into(), files, always_include: true, ..Bundle::default() };
    validate(std::slice::from_ref(&bundle))?;
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    #[test]
    fn discovers_runtime_files_and_keeps_their_install_paths() -> Result<()> {
        let game = TempDir::new("pack-xscal");
        game.write("dxgi.dll", b"unrelated loader");
        assert!(installed_xscal(game.path()).is_err());
        game.write("dxgi.dll", b"fixture XScalPlugin_Query");
        for path in [
            "xscal.ini",
            "Data/XSCAL/Plugins/Example.dll",
            "Data/XSCAL/Plugins/Example.dll.sig",
            "Data/XSCAL/Plugins/loadorder.txt",
            "Data/XSCAL/AddressLibrary/version-steam.bin",
            "Data/XSCAL/AddressLibrary/version-steam.checked",
            "Data/XSCAL/Plugins/BrowserHistory.json",
            "Data/XSCAL/Plugins/Cache/runtime.bin",
        ] {
            game.write(path, b"fixture");
        }
        let bundle = installed_xscal(game.path())?;
        assert!(bundle.always_include);
        assert!(bundle.consumers.is_empty());
        assert_eq!(
            bundle.files.iter().map(|file| file.destination.as_str()).collect::<Vec<_>>(),
            [
                "Data/XSCAL/AddressLibrary/version-steam.bin",
                "Data/XSCAL/Plugins/Example.dll",
                "Data/XSCAL/Plugins/Example.dll.sig",
                "Data/XSCAL/Plugins/loadorder.txt",
                "dxgi.dll",
                "xscal.ini",
            ]
        );
        let output = game.path().join("pack.json");
        let state = crate::State { pack_dependencies: vec![bundle], ..crate::State::default() };
        crate::publisher_export::export_pack_draft(&state, &output)?;
        let draft: serde_json::Value = serde_json::from_slice(&std::fs::read(&output)?)?;
        let files = draft["files"].as_array().expect("pack source list");
        assert_eq!(files.len(), 6);
        let load_order = files.iter().find(|file| file["destination"] == "Data/XSCAL/Plugins/loadorder.txt")
            .expect("xScal load order in the pack");
        assert_eq!(load_order["root"], "game");
        Ok(())
    }
}
