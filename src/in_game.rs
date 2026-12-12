//! Editing the known Fallout 76 mod configs in the active install's Data directory.

pub mod schema;

use crate::safe_files::Folder;
use crate::{activity, configs, fold_path, tr, State};
use anyhow::{Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    ops::Range,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Metadata for a mod configuration supported by the in-game editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// Mod name shown in the interface.
    pub name: &'static str,
    /// Expected configuration filename.
    pub file: &'static str,
    /// Upstream documentation or sample configuration URL.
    pub source: &'static str,
}
impl Config {
    /// Whether this config contains the VATS target priority schema.
    pub fn is_vats(self) -> bool {
        self.file == "VATSPriorityConfig.json"
    }
}

/// Supported mod configuration definitions in catalog order.
pub const CONFIGS: [Config; 6] = [
    Config { name: "Better Inventory", file: "BetterInventoryConfig.json", source: "https://github.com/MsZelia/BetterInventory/blob/main/Config/BetterInventoryConfig.json" },
    Config { name: "Improved Pipboy Stats", file: "ImprovedPipboyStatsConfig.json", source: "https://github.com/MsZelia/Improved-Pipboy-Stats/blob/main/Config/ImprovedPipboyStatsConfig.json" },
    Config { name: "Improved Workbench", file: "ImprovedWorkbenchConfig.json", source: "https://github.com/MsZelia/Improved-Workbench/blob/main/Config/ImprovedWorkbenchConfig.json" },
    Config { name: "Invent-O-Matic Pipboy", file: "inventOmaticPipboyConfig.json", source: "https://github.com/MsZelia/Invent-O-Matic-Pipboy/blob/main/Config/inventOmaticPipboyConfig.json" },
    Config { name: "Invent-O-Matic Stash", file: "inventOmaticStashConfig.json", source: "https://github.com/MsZelia/Invent-O-Matic-Stash/blob/main/Config/inventOmaticStashConfig.json" },
    Config { name: "VATS Target Limb Priorities", file: "VATSPriorityConfig.json", source: "https://www.nexusmods.com/fallout76/mods/3297?tab=description" },
];

/// Upstream reference for VATS limb names.
pub const LIMB_REFERENCE: &str = "https://docs.google.com/spreadsheets/d/1nhyLhFYhvvrJJPaA43EuP9Rh2PksuIP_N6rOo4NZU7I/edit?gid=1464792946";
const LIMB_DATA: &str = include_str!("../share/data/vats-limbs.tsv");

/// Iterate over the bundled VATS limb reference rows.
pub fn limbs() -> impl Iterator<
    Item = (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ),
> {
    LIMB_DATA.lines().filter_map(|line| {
        let mut columns = line.split('\t');
        Some((
            columns.next()?,
            columns.next()?,
            columns.next()?,
            columns.next()?,
            columns.next()?,
        ))
    })
}

/// Whether the configuration is available for editing.
pub enum Availability {
    /// No matching configuration was found.
    Missing,
    /// A matching configuration is available at this path.
    Ready(PathBuf),
    /// A match exists but cannot be opened safely and unambiguously.
    Blocked,
}

impl Availability {
    /// Return the configuration path when the entry is ready.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Ready(path) => Some(path),
            _ => None,
        }
    }

    /// Return the localized availability label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Missing => tr!("File missing"),
            Self::Ready(_) => tr!("Installed"),
            Self::Blocked => tr!("Unsafe or ambiguous file"),
        }
    }
}

fn matching_names(names: &[OsString], config: Config) -> impl Iterator<Item = &OsStr> {
    names
        .iter()
        .map(OsString::as_os_str)
        .filter(move |name| name.eq_ignore_ascii_case(config.file))
}

/// Inspect the game Data directory for supported configuration files.
pub fn installed(state: &State) -> Result<Vec<(Config, Availability)>> {
    let data = state.data_dir()?;
    let folder = Folder::open(&data, false)?;
    let names = folder.names()?;
    Ok(CONFIGS
        .into_iter()
        .map(|config| {
            let mut matches = matching_names(&names, config);
            let availability = match matches.next() {
                None => Availability::Missing,
                Some(name) if matches.next().is_none() && folder.regular(name).unwrap_or(false) => {
                    Availability::Ready(data.join(name))
                }
                Some(_) => Availability::Blocked,
            };
            (config, availability)
        })
        .collect())
}

/// Identity of an installed or library configuration selected in the interface.
#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    /// Metadata for the supported configuration type.
    pub config: Config,
    /// Library path if the selection refers to a library copy.
    pub library: Option<PathBuf>,
}

/// Catalog entry describing one editable configuration or unavailable candidate.
pub struct ListedConfig {
    /// Identity to pass to the editor when opening this row.
    pub selection: Selection,
    /// Result of checking whether this row is editable.
    pub availability: Availability,
    /// Display name for the configuration and its location.
    pub label: String,
}

fn source_roots(state: &State, state_file: &Path) -> [PathBuf; 2] {
    [
        crate::library::mod_configs_dir(state, state_file),
        crate::library::attached_root(state, state_file),
    ]
}

/// Ensure the configured library directory can be prepared for configuration files.
pub fn prepare_library(state: &State, state_file: &Path) -> Result<()> {
    Folder::open(&crate::library::mod_configs_dir(state, state_file), true)?;
    Ok(())
}

fn config_for_path(path: &Path) -> Option<Config> {
    let name = path.file_name()?;
    CONFIGS.into_iter().find(|config| {
        name.eq_ignore_ascii_case(config.file)
            || (path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonc"))
                && path.file_stem().is_some_and(|stem| {
                    stem.eq_ignore_ascii_case(config.file.trim_end_matches(".json"))
                }))
    })
}

fn ignored_directory(name: &OsStr) -> bool {
    ["UniMapBackupFiles", "UniMap_Custom", "UniMap_MapBooks"]
        .into_iter()
        .any(|ignored| name.eq_ignore_ascii_case(ignored))
}

/// List installed and library configurations along with any discovery errors.
pub fn catalog(state: &State, state_file: &Path) -> (Vec<ListedConfig>, Vec<String>) {
    let mut errors = Vec::new();
    let installed = installed(state).unwrap_or_else(|error| {
        if state.game_dir.is_some() {
            errors.push(format!("{error:#}"));
        }
        CONFIGS
            .into_iter()
            .map(|config| (config, Availability::Missing))
            .collect()
    });
    let mut rows: Vec<_> = installed
        .into_iter()
        .map(|(config, availability)| ListedConfig {
            selection: Selection {
                config,
                library: None,
            },
            availability,
            label: config.name.into(),
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    for root in source_roots(state, state_file) {
        let found = scan_library(&root);
        let paths = match found {
            Ok(paths) => paths,
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                continue
            }
            Err(error) => {
                errors.push(format!("{error:#}"));
                continue;
            }
        };
        for (config, path) in paths {
            if !seen.insert(path.clone()) {
                continue;
            }
            let entry = ListedConfig {
                label: config.name.into(),
                selection: Selection {
                    config,
                    library: Some(path.clone()),
                },
                availability: Availability::Ready(path),
            };
            if let Some(row) = rows
                .iter_mut()
                .find(|row| row.selection.config == config && row.selection.library.is_none())
            {
                *row = entry;
            } else {
                rows.push(entry);
            }
        }
    }
    (rows, errors)
}

fn scan_library(root: &Path) -> Result<Vec<(Config, PathBuf)>> {
    let root = std::path::absolute(root)?;
    if root
        .components()
        .any(|part| ignored_directory(part.as_os_str()))
    {
        return Ok(Vec::new());
    }
    Folder::open(&root, false)?;
    let mut files = Vec::new();
    for item in walkdir::WalkDir::new(&root)
        .min_depth(1)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|item| {
            !item.file_name().as_encoded_bytes().starts_with(b".")
                && !ignored_directory(item.file_name())
        })
    {
        let item = item?;
        if !item.file_type().is_file() {
            continue;
        }
        let Some(config) = config_for_path(item.path()) else {
            continue;
        };
        let (folder, name) = split(item.path())?;
        if folder.regular(name)? {
            files.push((config, item.into_path()));
        }
    }
    Ok(files)
}

#[derive(PartialEq, Eq)]
struct Target {
    game: PathBuf,
    source: PathBuf,
    copy_index: Option<usize>,
}

fn target(state: &State, config: Config) -> Result<Target> {
    let data = std::path::absolute(state.data_dir()?)?;
    let folder = Folder::open(&data, false)?;
    let names = folder.names()?;
    let mut matches = matching_names(&names, config);
    let name = matches
        .next()
        .with_context(|| format!("Install {} in {}", config.file, data.display()))?;
    anyhow::ensure!(
        matches.next().is_none(),
        "Found multiple spellings of {} in {}",
        config.file,
        data.display()
    );
    anyhow::ensure!(
        folder.regular(name)?,
        "Only regular config files with no additional links can be edited"
    );
    let game = data.join(name);
    let owned = state
        .deployed_files
        .iter()
        .enumerate()
        .find(|(_, file)| fold_path(&file.path) == config.file.to_ascii_lowercase());
    let (source, copy_index) = if let Some((index, owned)) = owned {
        anyhow::ensure!(
            owned.symlink_target.is_none(),
            "The manager recorded a symlink here. Redeploy this file as a copy before editing."
        );
        let source = owned.source_path.as_ref().context("This deployment combines multiple config files. Edit its sources before deploying again.")?;
        let source = std::path::absolute(source)?;
        anyhow::ensure!(
            source != game,
            "The deployed config has no separate library source"
        );
        (source, Some(index))
    } else {
        (game.clone(), None)
    };
    Ok(Target {
        game,
        source,
        copy_index,
    })
}

fn split(path: &Path) -> Result<(Folder, &OsStr)> {
    let parent = path.parent().context("File has no parent directory")?;
    Ok((
        Folder::open(parent, false)?,
        path.file_name().context("File has no name")?,
    ))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let (folder, name) = split(path)?;
    folder.read(name)
}

fn text(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).context("The config is not UTF-8 text")
}

/// An open configuration document with an original snapshot for change detection.
pub struct Editor {
    /// Configuration schema used for this document.
    pub config: Config,
    target: Target,
    library: bool,
    original: String,
    /// Editable JSON5 text, including comments and whitespace.
    pub text: String,
}
impl Editor {
    /// Open an installed configuration and reject inconsistent managed copies.
    pub fn open(state: &State, config: Config) -> Result<Self> {
        let target = target(state, config)?;
        let original = text(read(&target.source)?)?;
        if let Some(index) = target.copy_index {
            let digest = format!("{:x}", Sha256::digest(original.as_bytes()));
            anyhow::ensure!(fs_matches(&target.game, original.as_bytes())? && state.deployed_files[index].sha256 == digest,
                "The library and recorded deployment differ. Reconcile the deployment before editing.");
        }
        Ok(Self {
            config,
            target,
            library: false,
            text: original.clone(),
            original,
        })
    }
    /// Open a catalog selection after validating its library path, or open the installed configuration.
    pub fn open_selection(state: &State, state_file: &Path, selection: &Selection) -> Result<Self> {
        let Some(source) = &selection.library else {
            return Self::open(state, selection.config);
        };
        validate_library_source(state, state_file, source, selection.config)?;
        let original = text(read(source)?)?;
        let target = Target {
            game: source.clone(),
            source: source.clone(),
            copy_index: None,
        };
        Ok(Self {
            config: selection.config,
            target,
            library: true,
            text: original.clone(),
            original,
        })
    }

    /// Return the identity required to reopen this document.
    pub fn selection(&self) -> Selection {
        Selection {
            config: self.config,
            library: self.library.then(|| self.target.source.clone()),
        }
    }

    /// Validate the buffer using the selected mod's configuration rules.
    pub fn validate(&self) -> Vec<configs::Problem> {
        check(self.config, &self.text)
    }

    /// Return the editor's displayed path, which is the installed destination for deployed files.
    pub fn path(&self) -> &Path {
        &self.target.game
    }
    /// Whether the buffer differs from the text loaded or last saved.
    pub fn dirty(&self) -> bool {
        self.text != self.original
    }

    fn backup_dir(&self, state_file: &Path) -> Result<PathBuf> {
        let key = format!(
            "{:x}",
            Sha256::digest(self.target.game.as_os_str().as_encoded_bytes())
        );
        Ok(state_file
            .parent()
            .context("State folder is missing")?
            .join("Backups")
            .join("in-game-configs")
            .join(key))
    }
    /// List regular backup files for this document, newest first.
    pub fn backups(&self, state_file: &Path) -> Result<Vec<PathBuf>> {
        let path = self.backup_dir(state_file)?;
        let folder = match Folder::open(&path, false) {
            Ok(folder) => folder,
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                return Ok(Vec::new())
            }
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        for name in folder.names()? {
            if name.to_str().is_some_and(|name| name.ends_with(".json")) && folder.regular(&name)? {
                files.push(path.join(name));
            }
        }
        files.sort_unstable_by(|left, right| right.cmp(left));
        Ok(files)
    }

    /// Read a backup only from this configuration's designated backup directory.
    pub fn backup_text(&self, state_file: &Path, path: &Path) -> Result<String> {
        anyhow::ensure!(
            path.parent() == Some(self.backup_dir(state_file)?.as_path()),
            "The backup is outside the current config's backup directory"
        );
        text(read(path)?)
    }

    /// Validate and back up the configuration before saving, rejecting edits based on stale content.
    pub fn save(&mut self, state: &mut State, state_file: &Path) -> Result<String> {
        if !self.dirty() {
            return Ok(tr!("No changes to save").to_string());
        }
        let result = self.save_checked(state, state_file);
        activity::logged(state_file, "Edit config", result, |message| message.clone())
    }

    fn save_checked(&mut self, state: &mut State, state_file: &Path) -> Result<String> {
        let problems = self.validate();
        if let Some(problem) = problems.iter().find(|problem| problem.error) {
            anyhow::bail!("{}", tr!("Not saved, {problem}", problem = problem.text()));
        }
        let library_target;
        let current = if self.library {
            validate_library_source(state, state_file, &self.target.source, self.config)?;
            &self.target
        } else {
            library_target = target(state, self.config)?;
            &library_target
        };
        let original = self.original.as_bytes();
        let updated = self.text.as_bytes();
        anyhow::ensure!(
            current == &self.target && fs_matches(&current.source, original)?,
            "The config changed outside the editor. Reopen it before saving."
        );
        if current.copy_index.is_some() {
            anyhow::ensure!(
                fs_matches(&current.game, original)?,
                "The installed config changed outside the editor"
            );
        }
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let backups = Folder::open(&self.backup_dir(state_file)?, true)?;
        backups.create(OsStr::new(&format!("{stamp:020}.json")), original)?;

        let (source, source_name) = split(&current.source)?;
        if let Some(index) = current.copy_index {
            let (game, game_name) = split(&current.game)?;
            let (state_folder, state_name) = split(state_file)?;
            let old_state = state_folder.read(state_name)?;
            source.replace(source_name, original, updated)?;
            if let Err(error) = game.replace(game_name, original, updated) {
                source
                    .replace(source_name, updated, original)
                    .context("Could not roll back the library config")?;
                return Err(error);
            }
            let previous = state.deployed_files[index].clone();
            state.deployed_files[index].sha256 = format!("{:x}", Sha256::digest(updated));
            state.deployed_files[index].source_size = None;
            state.deployed_files[index].source_mtime_ns = None;
            let save_state = serde_json::to_vec_pretty(state)
                .map_err(anyhow::Error::from)
                .and_then(|contents| state_folder.replace(state_name, &old_state, &contents));
            if let Err(error) = save_state {
                state.deployed_files[index] = previous;
                let result = game.replace(game_name, updated, original);
                source
                    .replace(source_name, updated, original)
                    .context("Could not roll back the library config")?;
                result.context("Could not roll back the installed config")?;
                return Err(error);
            }
        } else {
            source.replace(source_name, original, updated)?;
            if self.library {
                if let Err(error) = queue_config_copies(state, state_file, &current.source) {
                    source
                        .replace(source_name, updated, original)
                        .context("Could not roll back the library config")?;
                    return Err(error);
                }
            }
        }
        self.original.clone_from(&self.text);
        Ok(tr!(
            "Saved {name}",
            name = self
                .path()
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        ))
    }
}

fn queue_config_copies(state: &mut State, state_file: &Path, source: &Path) -> Result<()> {
    let matches_source = |path: &Path| std::path::absolute(path).is_ok_and(|path| path == source);
    let attached_paths: Vec<_> = state
        .attached_files
        .values()
        .flatten()
        .filter(|attached| matches_source(&attached.source))
        .map(|attached| fold_path(&attached.path))
        .collect();
    let needs_deploy = |files: &[crate::DeployedFile]| {
        files.iter().any(|file| {
            file.symlink_target.is_none()
                && (file.source_path.as_deref().is_some_and(matches_source)
                    || (file.source_path.is_none()
                        && attached_paths.contains(&fold_path(&file.path))))
        })
    };
    let active = !state.deployment_pending && needs_deploy(&state.deployed_files);
    let parked: Vec<_> = state
        .parked_branches
        .iter()
        .enumerate()
        .filter(|(_, branch)| !branch.deployment_pending && needs_deploy(&branch.deployed_files))
        .map(|(index, _)| index)
        .collect();
    if !active && parked.is_empty() {
        return Ok(());
    }
    let (folder, name) = split(state_file)?;
    let original = folder.read(name)?;
    if active {
        state.deployment_pending = true;
    }
    for &index in &parked {
        state.parked_branches[index].deployment_pending = true;
    }
    let saved = serde_json::to_vec_pretty(state)
        .map_err(anyhow::Error::from)
        .and_then(|text| folder.replace(name, &original, &text));
    if saved.is_err() {
        if active {
            state.deployment_pending = false;
        }
        for index in parked {
            state.parked_branches[index].deployment_pending = false;
        }
    }
    saved
}

fn validate_library_source(
    state: &State,
    state_file: &Path,
    path: &Path,
    config: Config,
) -> Result<()> {
    anyhow::ensure!(
        config_for_path(path) == Some(config)
            && !path
                .components()
                .any(|part| ignored_directory(part.as_os_str())),
        "Choose a supported config outside the ignored UniMap directories"
    );
    anyhow::ensure!(
        source_roots(state, state_file).into_iter().any(|root| {
            std::path::absolute(root)
                .ok()
                .and_then(|root| path.strip_prefix(root).ok())
                .is_some_and(|relative| {
                    relative
                        .components()
                        .all(|component| matches!(component, std::path::Component::Normal(_)))
                })
        }),
        "The config is outside the current library config folders"
    );
    Ok(())
}

fn fs_matches(path: &Path, expected: &[u8]) -> Result<bool> {
    Ok(read(path)? == expected)
}

fn parse(text: &str) -> json5::Result<Value> {
    if text.len() > 4 * 1024 * 1024 || too_deep(text) {
        return Err(json5::Error::Message {
            msg: "Config exceeds 4 MiB or 64 levels of nesting".into(),
            location: None,
        });
    }
    json5::from_str(text.trim_start_matches('\u{feff}'))
}

fn too_deep(text: &str) -> bool {
    let mut depth = 0_usize;
    let mut tokens = Tokens { rest: text };
    while let Some((token, _)) = tokens.take(text) {
        match token {
            "{" | "[" => {
                depth += 1;
                if depth > 64 {
                    return true;
                }
            }
            "}" | "]" => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    false
}

// The MsZelia GitHub mods use Adobe's permissive decoder. It accepts comments,
// trailing commas and hex numbers, while keys and strings still use double quotes.
fn adobe_syntax(text: &str) -> Option<configs::Problem> {
    let mut tokens = Tokens { rest: text };
    while let Some((token, span)) = tokens.take(text) {
        if matches!(token, "{" | "}" | "[" | "]" | ":" | ",") {
            continue;
        }
        let key = tokens.peek() == Some(':');
        let valid = if key {
            token.starts_with('"') && serde_json::from_str::<String>(token).is_ok()
        } else {
            token == "NaN"
                || token.trim_start_matches('-').starts_with("0x")
                || serde_json::from_str::<Value>(token).is_ok()
        };
        if !valid {
            return Some(configs::Problem {
                line: text.as_bytes()[..span.start].iter().filter(|byte| **byte == b'\n').count() + 1,
                message: "This mod uses JSON with double-quoted keys and strings. Comments and trailing commas are allowed.".into(),
                error: true,
            });
        }
    }
    None
}

/// Check JSON5 syntax and configuration rules and return issues for the editor.
pub fn check(config: Config, text: &str) -> Vec<configs::Problem> {
    let value = match parse(text) {
        Ok(value) => value,
        Err(error) => {
            let json5::Error::Message { msg, location } = error;
            return vec![configs::Problem {
                line: location.map_or(1, |location| location.line),
                message: msg,
                error: true,
            }];
        }
    };
    if !config.is_vats() {
        if let Some(issue) = adobe_syntax(text) {
            return vec![issue];
        }
    }
    if !value.is_object() {
        return vec![problem("The config must be a JSON object", true)];
    }
    let Some(tree) = parse_node(text, &mut Tokens { rest: text }, Vec::new()) else {
        return vec![problem("Could not verify the JSON5 field structure", true)];
    };
    if let Some(duplicate) = tree.duplicate_key() {
        return vec![problem(duplicate, true)];
    }
    let mut issues = Vec::new();
    schema::validate(config, &value, &mut Vec::new(), &mut issues);
    let located = |path: &[String], message: String, error| {
        let offset = tree.at(path).map_or(0, |node| node.span.start);
        let line = text.as_bytes()[..offset]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count()
            + 1;
        configs::Problem {
            line,
            message: format!("{}: {message}", path.join(" / ")),
            error,
        }
    };
    let mut problems: Vec<_> = issues
        .into_iter()
        .map(|(path, issue)| located(&path, issue, true))
        .collect();
    problems.sort_by_key(|problem| (problem.line, !problem.error));
    problems
}

fn problem(message: impl Into<String>, error: bool) -> configs::Problem {
    configs::Problem {
        line: 1,
        message: message.into(),
        error,
    }
}

/// Every node records its byte range so a structured edit preserves comments and rule order.
pub struct Node {
    /// Path segments identifying the node from the root of the document.
    pub path: Vec<String>,
    /// Parsed value or collection metadata.
    pub value: NodeValue,
    /// Byte span in the original JSON5 text.
    pub span: Range<usize>,
}

/// Parsed value of a document node.
pub enum NodeValue {
    /// A leaf holding a JSON scalar.
    Scalar(Value),
    /// An object or array with source locations for edits.
    Collection {
        /// Whether the collection is an array.
        array: bool,
        /// Children in their source order.
        entries: Vec<Entry>,
        /// Byte offset of the closing delimiter.
        closing: usize,
    },
}

/// One object property or array item.
pub struct Entry {
    /// Property name for an object entry, or None for an array item.
    pub key: Option<String>,
    /// Parsed child value and its location in the source.
    pub node: Node,
    start: usize,
    comma: Option<Range<usize>>,
}

impl Node {
    /// Return the last path segment, or an empty label for the root.
    pub fn label(&self) -> &str {
        self.path.last().map_or("", String::as_str)
    }
    /// Whether the node is a top-level VATS default or a named target's priority.
    pub fn is_priority(&self) -> bool {
        matches!(self.path.as_slice(), [key] if key == "defaultPriority")
            || matches!(self.path.as_slice(), [key, _] if key == "priorities")
    }

    /// Whether the node describes a VATS limb or its priority.
    pub fn is_limb(&self) -> bool {
        match self.path.as_slice() {
            [key] => key == "defaultPriority",
            [key, last] => {
                key == "priorities"
                    || (key == "defaultPriority" && (last == "partName" || last.starts_with('[')))
            }
            [key, index, last] if key == "defaultPriority" => {
                index.starts_with('[') && last == "partName"
            }
            [key, _, last] => key == "priorities" && (last == "partName" || last.starts_with('[')),
            [key, _, index, last] => {
                key == "priorities" && index.starts_with('[') && last == "partName"
            }
            _ => false,
        }
    }

    /// Insert a valid JSON5 value using offsets from the text that produced this collection.
    pub fn insert(&self, text: &str, key: &str, value: &str) -> Result<String> {
        let NodeValue::Collection {
            array,
            entries,
            closing,
        } = &self.value
        else {
            anyhow::bail!("Select a list or object first");
        };
        let added = document(value).context("The new value is not valid JSON5")?;
        let value = &value[added.span];
        let mut updated = text.to_owned();
        let value = if *array {
            value.to_owned()
        } else {
            anyhow::ensure!(!key.is_empty(), "Enter a name for the new entry");
            anyhow::ensure!(
                !entries
                    .iter()
                    .any(|entry| entry.key.as_deref() == Some(key)),
                "An entry named {key:?} already exists"
            );
            format!("{}: {value}", serde_json::to_string(key)?)
        };
        let close_line = text[..*closing].rfind('\n').map_or(0, |i| i + 1);
        let close_prefix = &text[close_line..*closing];
        let multiline = close_line > self.span.start && close_prefix.trim().is_empty();
        if multiline {
            let indent = entries
                .first()
                .and_then(|entry| {
                    let start = text[..entry.start].rfind('\n')? + 1;
                    let prefix = &text[start..entry.start];
                    prefix.trim().is_empty().then_some(prefix)
                })
                .map_or_else(|| format!("{close_prefix}  "), str::to_owned);
            let newline = if text[..close_line].ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            updated.insert_str(close_line, &format!("{indent}{value}{newline}"));
        } else {
            updated.insert_str(*closing, &format!(" {value} "));
        }
        if let Some(last) = entries.last().filter(|entry| entry.comma.is_none()) {
            updated.insert(last.node.span.end, ',');
        }
        Ok(updated)
    }

    /// Remove the indexed child from the original text and adjust its separator.
    pub fn remove(&self, text: &str, index: usize) -> Option<String> {
        let NodeValue::Collection { entries, .. } = &self.value else {
            return None;
        };
        let entry = entries.get(index)?;
        let mut updated = text.to_owned();
        if let Some(comma) = &entry.comma {
            updated.replace_range(comma.clone(), "");
        }
        updated.replace_range(entry.start..entry.node.span.end, "");
        if entry.comma.is_none() && index > 0 {
            if let Some(comma) = &entries[index - 1].comma {
                updated.replace_range(comma.clone(), "");
            }
        }
        Some(updated)
    }

    /// Find a descendant by relative path segments, with an empty path selecting this node.
    pub fn at(&self, path: &[String]) -> Option<&Self> {
        if path.is_empty() {
            return Some(self);
        }
        let NodeValue::Collection { entries, .. } = &self.value else {
            return None;
        };
        entries
            .iter()
            .find(|entry| entry.node.label() == path[0])?
            .node
            .at(&path[1..])
    }

    fn duplicate_key(&self) -> Option<String> {
        let NodeValue::Collection { entries, .. } = &self.value else {
            return None;
        };
        let mut keys = std::collections::HashSet::new();
        for entry in entries {
            if let Some(key) = entry.key.as_ref().filter(|key| !keys.insert(key.as_str())) {
                return Some(format!("{}: duplicate key {key:?}", self.path.join(" / ")));
            }
            if let Some(duplicate) = entry.node.duplicate_key() {
                return Some(duplicate);
            }
        }
        None
    }
}

/// Parse valid JSON5 into a source-mapped tree suitable for preserving formatting during edits.
pub fn document(text: &str) -> Option<Node> {
    parse(text).ok()?;
    parse_node(text, &mut Tokens { rest: text }, Vec::new())
}

// JSON5 does the validation. This tokenizer only locates tokens in the validated input so
// changing one value can leave comments, whitespace and object ordering intact.
struct Tokens<'a> {
    rest: &'a str,
}
impl<'a> Tokens<'a> {
    fn peek(&mut self) -> Option<char> {
        loop {
            self.rest = self
                .rest
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            if let Some(comment) = self.rest.strip_prefix("//") {
                let end = comment
                    .find(['\r', '\n', '\u{2028}', '\u{2029}'])
                    .unwrap_or(comment.len());
                self.rest = &comment[end..];
            } else if let Some(comment) = self.rest.strip_prefix("/*") {
                self.rest = comment.find("*/").map_or("", |end| &comment[end + 2..]);
            } else {
                return self.rest.chars().next();
            }
        }
    }
    fn take(&mut self, original: &str) -> Option<(&'a str, Range<usize>)> {
        let first = self.peek()?;
        let start = original.len() - self.rest.len();
        let len = match first {
            '{' | '}' | ':' | ',' | '[' | ']' => 1,
            '"' | '\'' => {
                let mut escaped = false;
                self.rest
                    .char_indices()
                    .skip(1)
                    .find_map(|(pos, ch)| {
                        let end = !escaped && ch == first;
                        escaped = !escaped && ch == '\\';
                        end.then_some(pos + 1)
                    })
                    .unwrap_or(self.rest.len())
            }
            _ => self
                .rest
                .find(|ch: char| ch.is_whitespace() || "{}:,[]/".contains(ch))
                .unwrap_or(self.rest.len()),
        };
        if len == 0 {
            self.rest = "";
            return None;
        }
        let (token, tail) = self.rest.split_at(len);
        self.rest = tail;
        Some((token, start..start + len))
    }
}

fn parse_node(text: &str, tokens: &mut Tokens<'_>, path: Vec<String>) -> Option<Node> {
    let (token, span) = tokens.take(text)?;
    let array = token == "[";
    if !array && token != "{" {
        return Some(Node {
            path,
            value: NodeValue::Scalar(json5::from_str(token).ok()?),
            span,
        });
    }
    let closing_token = if array { ']' } else { '}' };
    let mut entries = Vec::new();
    while tokens.peek()? != closing_token {
        let start = text.len() - tokens.rest.len();
        let key = if array {
            None
        } else {
            let (literal, _) = tokens.take(text)?;
            let key = json5::from_str::<std::collections::HashMap<String, bool>>(&format!(
                "{{{literal}:true}}"
            ))
            .ok()?
            .into_keys()
            .next()?;
            if tokens.take(text)?.0 != ":" {
                return None;
            }
            Some(key)
        };
        let mut child = path.clone();
        child.push(
            key.clone()
                .unwrap_or_else(|| format!("[{}]", entries.len() + 1)),
        );
        let node = parse_node(text, tokens, child)?;
        let comma = if tokens.peek() == Some(',') {
            Some(tokens.take(text)?.1)
        } else {
            None
        };
        entries.push(Entry {
            key,
            node,
            start,
            comma,
        });
    }
    let (_, end) = tokens.take(text)?;
    Some(Node {
        path,
        value: NodeValue::Collection {
            array,
            entries,
            closing: end.start,
        },
        span: span.start..end.end,
    })
}

/// Highlight JSON5 tokens and comments without changing the text or requiring it to parse.
pub fn highlight(text: &str) -> Vec<(Range<usize>, configs::Token)> {
    use configs::Token;
    let mut tokens = Tokens { rest: text };
    let mut out = Vec::new();
    let mut last = 0;
    while let Some((literal, span)) = tokens.take(text) {
        highlight_gap(text, last..span.start, &mut out);
        let first = literal.as_bytes()[0];
        let kind = if matches!(literal, "{" | "}" | "[" | "]" | ":" | ",") {
            Token::Punctuation
        } else if tokens.peek() == Some(':') {
            Token::Key
        } else if matches!(first, b'"' | b'\'') {
            Token::Text
        } else if matches!(literal, "true" | "false" | "null") {
            Token::Literal
        } else if first.is_ascii_digit() || matches!(first, b'-' | b'+' | b'.') {
            Token::Number
        } else {
            Token::Plain
        };
        last = span.end;
        out.push((span, kind));
    }
    highlight_gap(text, last..text.len(), &mut out);
    out
}

fn highlight_gap(text: &str, span: Range<usize>, out: &mut Vec<(Range<usize>, configs::Token)>) {
    use configs::Token;
    let mut start = span.start;
    while start < span.end {
        let remainder = &text[start..span.end];
        let (length, kind) = if let Some(comment) = remainder.strip_prefix("//") {
            (
                2 + comment
                    .find(['\r', '\n', '\u{2028}', '\u{2029}'])
                    .unwrap_or(comment.len()),
                Token::Comment,
            )
        } else if let Some(comment) = remainder.strip_prefix("/*") {
            (
                comment.find("*/").map_or(remainder.len(), |end| end + 4),
                Token::Comment,
            )
        } else {
            let length = remainder
                .char_indices()
                .skip(1)
                .find_map(|(index, ch)| (ch == '/').then_some(index))
                .unwrap_or(remainder.len());
            (length, Token::Plain)
        };
        out.push((start..start + length, kind));
        start += length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploy, test_util::TempDir, ModEntry};
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn edits_one_value_and_adds_and_removes_rules_without_reordering_or_losing_comments() {
        let config = CONFIGS[5];
        let original = "{\n  priorities: {\n    ZOMBIE: 'HEAD', // first rule\n    ALIEN: ['Torso', /* keep */ 'Head']\n  }\n}\n";
        let alien = vec!["priorities".into(), "ALIEN".into()];
        let tree = document(original).unwrap();
        let current = tree.at(&alien).unwrap();
        let added = current
            .insert(original, "", "{partName: 'LeftArm', minHitChance: 10}")
            .unwrap();
        let root = document(&added).unwrap();
        let removed = root.at(&alien).unwrap().remove(&added, 1).unwrap();
        assert!(removed.find("ZOMBIE").unwrap() < removed.find("ALIEN").unwrap());
        assert!(removed.contains("// first rule") && removed.contains("/* keep */"));
        assert!(check(config, &removed).is_empty(), "{removed}");
        let mut strict = document(r#"{"debug": false,"disableScrollWrap": true}"#)
            .unwrap()
            .remove(r#"{"debug": false,"disableScrollWrap": true}"#, 1)
            .unwrap();
        strict = document(&strict)
            .unwrap()
            .insert(&strict, "disableShiftHotkeys", "true")
            .unwrap();
        assert!(check(CONFIGS[0], &strict).is_empty(), "{strict}");
    }

    #[test]
    fn syntax_duplicate_keys_rule_schema_and_localized_limb_names_are_checked() {
        assert!(check(CONFIGS[0], "{\"debug\": 1}")
            .iter()
            .any(|issue| issue.error));
        assert!(check(CONFIGS[0], "{\"debug\": false, \"debug\": true}")
            .iter()
            .any(|issue| issue.error));
        assert!(check(
            CONFIGS[3],
            r#"{"drop":{"configs":[{"enabled":true,"itemNames":[],"subconfigs":[]}]}}"#
        )
        .iter()
        .any(|issue| issue.error));
        assert!(
            check(CONFIGS[4], r#"{"transferConfig":[{"enabled":"yes"}]}"#)
                .iter()
                .any(|issue| issue.error)
        );
        assert!(check(
            CONFIGS[5],
            r#"{priorities:{Alien:[{partName:'Head',minHitChance:'high'}]}}"#
        )
        .iter()
        .any(|issue| issue.error));
        let localized = check(
            CONFIGS[5],
            r#"{defaultPriority:'Cabeza',priorities:{Alien:['Head',{partName:'',hasTormentor:null}]}}"#,
        );
        assert!(localized.is_empty());
        assert!(
            limbs().any(|(_, creature, limb, _, _)| creature.contains("Assaultron")
                && limb == "Combat Inhibitor")
        );
        let deep = format!("{}0{}", "[".repeat(200), "]".repeat(200));
        assert!(check(CONFIGS[5], &deep)[0].message.contains("64 levels"));
    }

    #[test]
    fn vats_accepts_conditional_defaults_and_in_game_limb_names() {
        let config = CONFIGS[5];
        let text = r#"{
          defaultPriority: [{partName: 'HEAD', minHitChance: 1}, 'TORSO', {minHitChance: 80}],
          priorities: {
            'SENTRY BOT': [{partName: 'ARM'}],
            'STORM GOLIATH': ['LEFT', 'RIGHT'],
            CARGOBOT: 'BOOSTER',
            'EN06 GUARDIAN': {partName: 'ULTRAGENETIC SHIELD'},
            'GRAFTON MONSTER': 'BLOWHOLE',
            'SCORCHBEAST QUEEN': 'WING',
            'MIRELURK QUEEN': 'LEG',
          },
        }"#;
        assert!(check(config, text).is_empty());
        let root = document(text).unwrap();
        let default = root.at(&["defaultPriority".into()]).unwrap();
        assert!(default.is_priority());
        assert!(default
            .at(&["[1]".into(), "partName".into()])
            .unwrap()
            .is_limb());
        assert!(default.at(&["[2]".into()]).unwrap().is_limb());
        for text in [
            "{defaultPriority: 7}",
            "{defaultPriority:[false]}",
            "{defaultPriority:[{partName: 7}]}",
            "{priorities:{BOT: 7}}",
        ] {
            assert_eq!(check(config, text).len(), 1, "{text}");
            assert!(check(config, text)[0].error);
        }
    }

    #[test]
    fn the_highlighter_covers_invalid_text_and_marks_json5_comments() {
        let text = "{ foo: 'naïve', /* one\n two */\nbar: +3, // comment\n}";
        let tokens = highlight(text);
        assert_eq!(
            tokens
                .iter()
                .map(|(range, _)| &text[range.clone()])
                .collect::<String>(),
            text
        );
        assert!(tokens
            .iter()
            .any(|(span, kind)| *kind == configs::Token::Comment
                && &text[span.clone()] == "/* one\n two */"));
        assert!(tokens
            .iter()
            .any(|(span, kind)| *kind == configs::Token::Key && &text[span.clone()] == "foo"));
        let invalid = "é: /";
        assert_eq!(
            highlight(invalid)
                .iter()
                .map(|(range, _)| &invalid[range.clone()])
                .collect::<String>(),
            invalid
        );
    }

    #[test]
    fn backups_and_stale_drafts_are_scoped_to_the_active_install() {
        let dir = TempDir::new("in-game-backup");
        let config = CONFIGS[0];
        let name = config.file.to_ascii_lowercase();
        let live = dir.write(&format!("live/Data/{name}"), b"{\"debug\":false}\n");
        let pts = dir.write(&format!("pts/Data/{name}"), b"{\"debug\":false}\n");
        let state_file = dir.path().join("state/state.json");
        let mut state = State {
            game_dir: Some(dir.path().join("live")),
            ..State::default()
        };
        let mut editor = Editor::open(&state, config).unwrap();
        assert!(editor.backups(&state_file).unwrap().is_empty());
        editor.text = "{\"debug\":true}\n".into();
        state.game_dir = Some(dir.path().join("pts"));
        assert!(editor.save(&mut state, &state_file).is_err());
        assert_eq!(fs::read_to_string(&pts).unwrap(), "{\"debug\":false}\n");
        state.game_dir = Some(dir.path().join("live"));
        editor.save(&mut state, &state_file).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), "{\"debug\":true}\n");
        let backups = editor.backups(&state_file).unwrap();
        assert_eq!(backups.len(), 1);
        editor.text = editor.backup_text(&state_file, &backups[0]).unwrap();
        editor.save(&mut state, &state_file).unwrap();
        assert_eq!(fs::read_to_string(&live).unwrap(), "{\"debug\":false}\n");
        assert_eq!(editor.backups(&state_file).unwrap().len(), 2);

        editor.text = "{\"debug\":true}\n".into();
        fs::write(&live, b"{\"disableScrollWrap\":true}\n").unwrap();
        assert!(editor.save(&mut state, &state_file).is_err());
        assert_eq!(
            fs::read_to_string(live).unwrap(),
            "{\"disableScrollWrap\":true}\n"
        );
    }

    #[test]
    fn links_at_the_config_data_directory_or_backup_path_cannot_redirect_edits() {
        let dir = TempDir::new("in-game-link");
        let config = CONFIGS[0];
        let path = dir.write(&format!("game/Data/{}", config.file), b"{}");
        let outside = dir.write("outside.json", b"{\"debug\":false}");
        let state_file = dir.path().join("state/state.json");
        let mut state = State {
            game_dir: Some(dir.path().join("game")),
            ..State::default()
        };
        let mut editor = Editor::open(&state, config).unwrap();
        editor.text = "{\"debug\":true}".into();

        fs::remove_file(&path).unwrap();
        symlink(&outside, &path).unwrap();
        assert!(matches!(
            installed(&state).unwrap()[0].1,
            Availability::Blocked
        ));
        assert!(Editor::open(&state, config).is_err());
        assert!(editor.save(&mut state, &state_file).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"{\"debug\":false}");

        fs::remove_file(&path).unwrap();
        fs::hard_link(&outside, &path).unwrap();
        assert!(Editor::open(&state, config).is_err());
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"{}").unwrap();
        let real_data = dir.path().join("safe-data");
        let data = dir.path().join("game/Data");
        fs::rename(&data, &real_data).unwrap();
        symlink(&real_data, &data).unwrap();
        assert!(Editor::open(&state, config).is_err());
        assert!(editor.save(&mut state, &state_file).is_err());
        fs::remove_file(&data).unwrap();
        fs::rename(real_data, data).unwrap();

        fs::create_dir_all(state_file.parent().unwrap()).unwrap();
        let remote = dir.path().join("outside-backups");
        fs::create_dir(&remote).unwrap();
        let backup_link = state_file.parent().unwrap().join("Backups");
        symlink(&remote, &backup_link).unwrap();
        assert!(editor.save(&mut state, &state_file).is_err());
        assert_eq!(fs::read_dir(&remote).unwrap().count(), 0);
        assert_eq!(fs::read(&path).unwrap(), b"{}");
    }

    #[test]
    fn a_game_link_is_edited_through_the_regular_library_source_only() {
        let dir = TempDir::new("library-config-link");
        let config = CONFIGS[0];
        let source = dir.write(&format!("mods/Data/{}", config.file), b"{}");
        let game = dir.path().join("game");
        fs::create_dir_all(game.join("Data")).unwrap();
        let game_link = game.join("Data").join(config.file);
        symlink(&source, &game_link).unwrap();
        let state_file = dir.path().join("state/state.json");
        let mut state = State {
            game_dir: Some(game),
            library_dir: Some(dir.path().join("mods")),
            ..State::default()
        };
        let (entries, errors) = catalog(&state, &state_file);
        assert!(errors.is_empty());
        assert_eq!(entries[0].availability.path(), Some(source.as_path()));
        let mut editor =
            Editor::open_selection(&state, &state_file, &entries[0].selection).unwrap();
        editor.text = "{\"debug\":true}".into();
        editor.save(&mut state, &state_file).unwrap();
        assert_eq!(fs::read_link(&game_link).unwrap(), source);
        assert_eq!(fs::read_to_string(game_link).unwrap(), editor.text);

        let outside = dir.write("outside.json", b"{}");
        fs::remove_file(&source).unwrap();
        symlink(&outside, &source).unwrap();
        editor.text = "{\"debug\":false}".into();
        assert!(editor.save(&mut state, &state_file).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"{}");
    }

    #[test]
    fn custom_folder_lists_only_supported_configs_outside_unimap_directories() {
        let dir = TempDir::new("library-config-custom");
        let state_file = dir.path().join("state/state.json");
        let source = dir.write("custom/nested/betterinventoryconfig.JSONC", b"{}");
        dir.write("custom/nested/setup.xml", b"<setup/>");
        dir.write("custom/values.json", b"[1, 2]");
        let mut ignored_paths = Vec::new();
        for folder in ["UniMapBackupFiles", "UniMap_Custom", "unimap_mapbooks"] {
            ignored_paths.push(dir.write(
                &format!("custom/{folder}/nested/{}", CONFIGS[1].file),
                b"{}",
            ));
        }
        let mut state = State::default();
        crate::settings::set_path(
            &mut state,
            &state_file,
            crate::settings::Setting::ModConfigs,
            Some(dir.path().join("custom")),
        )
        .unwrap();
        let (entries, errors) = catalog(&state, &state_file);
        assert!(errors.is_empty());
        assert_eq!(entries.len(), CONFIGS.len());
        assert_eq!(
            entries
                .iter()
                .filter_map(|entry| entry.availability.path())
                .collect::<Vec<_>>(),
            [source.as_path()]
        );
        for path in ignored_paths {
            let selection = Selection {
                config: CONFIGS[1],
                library: Some(path),
            };
            assert!(Editor::open_selection(&state, &state_file, &selection).is_err());
        }
        let mut editor =
            Editor::open_selection(&state, &state_file, &entries[0].selection).unwrap();
        editor.text = "{\"debug\":true}".into();
        editor.save(&mut state, &state_file).unwrap();
        assert_eq!(fs::read_to_string(&source).unwrap(), editor.text);
        crate::settings::set_path(
            &mut state,
            &state_file,
            crate::settings::Setting::ModConfigs,
            None,
        )
        .unwrap();
        editor.text = "{}".into();
        assert!(editor.save(&mut state, &state_file).is_err());
    }

    #[test]
    fn saving_a_library_source_queues_existing_copies_for_redeploy() {
        let dir = TempDir::new("library-config-copy");
        let config = CONFIGS[0];
        let source = dir.write(&format!("mods/MOD_CONFIGS/{}", config.file), b"{}");
        let game = dir.path().join("game");
        fs::create_dir_all(game.join("Data")).unwrap();
        fs::create_dir_all(dir.path().join("mods/Example")).unwrap();
        let state_file = dir.path().join("state/state.json");
        let mut state = State {
            game_dir: Some(game.clone()),
            library_dir: Some(dir.path().join("mods")),
            virtual_mode: false,
            mods: vec![ModEntry {
                name: "Example".into(),
                source: dir.path().join("mods/Example"),
                enabled: true,
                load_order: 0,
                group: None,
                deploy_name: None,
                archive_list: Default::default(),
            }],
            ..State::default()
        };
        crate::attached::set(&mut state, &state_file, 0, &[PathBuf::from(config.file)]).unwrap();
        deploy::deploy(&mut state, &state_file).unwrap();
        assert!(!state.deployment_pending);
        let (entries, _) = catalog(&state, &state_file);
        let mut editor =
            Editor::open_selection(&state, &state_file, &entries[0].selection).unwrap();
        editor.text = "{\"debug\":true}".into();
        editor.save(&mut state, &state_file).unwrap();
        assert!(state.deployment_pending);
        assert!(crate::load_state(&state_file).unwrap().0.deployment_pending);
        let deployed = game.join("Data").join(config.file);
        assert_eq!(fs::read(&deployed).unwrap(), b"{}");
        deploy::deploy(&mut state, &state_file).unwrap();
        assert_eq!(fs::read(deployed).unwrap(), fs::read(source).unwrap());
    }

    #[test]
    fn editing_a_regular_deployed_copy_updates_the_library_and_keeps_redeploy_working() {
        let dir = TempDir::new("in-game-copy");
        let config = CONFIGS[0];
        let source = dir.write(&format!("mod/Data/{}", config.file), b"{}");
        let game = dir.path().join("game");
        fs::create_dir_all(game.join("Data")).unwrap();
        let state_file = dir.path().join("state/state.json");
        let mut state = State {
            game_dir: Some(game.clone()),
            virtual_mode: false,
            mods: vec![ModEntry {
                name: "Example".into(),
                source: dir.path().join("mod"),
                enabled: true,
                load_order: 0,
                group: None,
                deploy_name: None,
                archive_list: Default::default(),
            }],
            ..State::default()
        };
        deploy::deploy(&mut state, &state_file).unwrap();
        let mut editor = Editor::open(&state, config).unwrap();
        editor.text = "{\"debug\":true}".into();
        editor.save(&mut state, &state_file).unwrap();
        assert_eq!(fs::read_to_string(source).unwrap(), editor.text);
        deploy::deploy(&mut state, &state_file).unwrap();
        assert_eq!(
            fs::read_to_string(game.join("Data").join(config.file)).unwrap(),
            editor.text
        );
    }
}
