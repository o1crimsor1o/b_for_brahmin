# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

B for Brahmin provides Fallout 76 tools for Linux and Steam Proton. It grew out of a Rust port of ModdedWolf/F76Manager. One crate (`b-for-brahmin-tui`) builds a library plus two binaries: the ratatui TUI (`src/main.rs`, bin `b-for-brahmin-tui`) and the eframe/egui desktop GUI (`src/bin/b-for-brahmin-gui.rs`). `docs/UPSTREAM.md` lists what the original app does that the port doesn't do yet.

## Commands

```sh
make                     # cargo build --release --bins (both binaries)
make test                # cargo test --all-targets (lib + TUI + GUI tests)
cargo test <name>        # run tests whose name contains <name>
cargo test --lib conflicts::        # tests in one library module
cargo test --bin b-for-brahmin-tui <name>   # TUI-only tests (also --bin b-for-brahmin-gui)
cargo run --release --bin b-for-brahmin-tui -- --game-dir <dir> --prefix <pfx>
cargo run --release --bin b-for-brahmin-gui
cargo run --release --bin b-for-brahmin-tui -- --check   # health check for scripts, exit 1 on errors
make install PREFIX="$HOME/.local"   # both; also installs man pages, the .desktop entry and the icon (share/icons)
python3 tools/brand-art.py   # redraw the icons (share/icons) and docs/banner.png
make tui / make gui      # build and install only one (build-tui/build-gui, uninstall-tui/uninstall-gui also exist)
```

The README covers game/prefix discovery and its env overrides (`FALLOUT76_GAME_DIR`, `F76_GAME_DIR`, `WINEPREFIX`, `PROTON_PREFIX`, `FALLOUT76_PREFIX`).

## Architecture

**The library holds all the logic; the two frontends only draw it.** Every module in `src/` except `main.rs` and `bin/` is shared, and each one has a `//!` header saying what it owns. If behavior would differ between TUI and GUI, it belongs in the library. Key modules:

- `lib.rs`: the `State` model (persisted as `state.json`), `ModEntry`, INI read/write helpers (`ini_value`, `set_ini_value`, …), `atomic_write`, BA2 alias naming, and `test_util::TempDir`.
- `deploy.rs`: deploy/undeploy into the game `Data` dir (copy or managed symlink), backups and restore. It works only on a `State` and a state-file path, so it can be tested against temp dirs.
- `features.rs`: the parity mechanism (see below).
- `health.rs`, `conflicts.rs`, `modorder.rs`, `profiles.rs`, `tweaks.rs`, `pipboy.rs`, `theme.rs`: each page's logic. Frontends drive session objects (`TweakSession`, `PipboySession`, `ConflictBrowser`) instead of keeping their own logic.
- `branches.rs`: Live/PTS switch. The inactive branch's game dir, prefix, deployed files and archive aliases are parked in `State::parked_branches`; mods, order, groups and profiles are shared.
- `activity.rs`: `activity.jsonl` log. Library operations that change files wrap themselves with `activity::logged` (the `*_unlogged` fns are the bodies); frontends log tweak/Pip-Boy/INI/profile saves.
- `bundles.rs`: bundles of loose mods packed into one generated BA2 (`<name> - Bundle.ba2` + textures). Members stay in the library and are disabled after a build; `State::bundles` records members, built archives and a stale flag. `library::remove_mod`/`add_files` keep bundles in step.
- `attached.rs`, `configs.rs`: loose files attached to mods (`State::attached_files`, sources in `<library>/Data/`, deployed with their mod by `deploy::plan`; symlinked attached files may change without a redeploy), and INI/JSON checks, highlighting and save-with-backup for editing them. The library folder is `State::library_dir` (`library::mods_dir(state, state_file)`; `None` is the legacy hidden folder), moved by `library::move_library`.
- `updates.rs`, `downloads.rs`, `details.rs`: game update detection (build id per install, `State::seen_builds`, acknowledged by deploy), the watched downloads folder (`State::downloads_dir`/`handled_downloads`), and a mod's contents and overrides for the Mods page.
- `settings.rs`, `modlist.rs`, `stats.rs`: the Settings page rows and actions (paths cannot change while files are deployed), mod list export/import, Dashboard quick stats (no disk access).
- `merge.rs`: merging of config files (INI keys, JSON objects, TXT lines) and of game INI snippets into the prefix (`State::ini_merges` keeps previous values). Deploy uses it; a merged `DeployedFile` is a real file whose `original` backup is restored when it goes. Deployed paths starting with `@game/` live in the install folder (`deploy::target_of`).
- `ini_docs.rs`: the Custom.ini/Prefs.ini pair held in memory. Custom.ini overrides Prefs.ini in game, so most tweaks and Pip-Boy colors write to both.
- `library.rs`: the mod library: import folder/archive/BA2, extract a BA2, pack a mod into BA2s, move a mod to Trash. All stage in a hidden folder, then save, and roll back on failure. Frontends call these and only set the notice/selection.
- `launch.rs`: deploy-if-needed then start the game through Steam; Live vs PTS comes from the `appmanifest_*.acf` whose `installdir` is the game folder. The program runner is injected so tests never start Steam.
- `shared_config.rs`: Steam/Lutris/Heroic/Bottles/Wine discovery and `Fallout76Custom.ini` archive-list management.
- `anim.rs`: HKX animation reader (TAG0 tagfile, spline-compressed clips; port of the original's), skeleton lookup by actor, posing, and body skinning (body NIF found by name ranking and skin-bone match; per-shape skin matrices pose_s * rest_s^-1 * S with S from the actor's `skeleton.nif`); frames render through `mesh.rs` as the posed body or as bones.
- `mesh.rs`: NIF geometry reader (port of the original's) with UVs and per-shape texture references, texture lookup (material → diffuse, searched in the archive, its `- Textures.ba2`, the library and the game's `Data`), and a software renderer into a `preview::Image`, so frontends draw meshes like textures.
- `ba2edit.rs`, `preview.rs`: editing text entries of a library BA2 (repack after a backup), and archive-entry previews (DDS decoded to RGBA through `texture2ddecoder`; sounds played by an external `mpv`/`ffplay`, `.fuz` stripped to its xWMA).
- `share.rs`, `about.rs`: the sharing export (Custom.ini with real archive names via `shared_config::with_archive_lists`, the same list rule deploy uses, plus an install guide derived from deploy's layout rules; no local paths), and the About page sections (build facts come from `build.rs`).
- `groups.rs`: mod groups (create/rename/delete/toggle/assign with name checks); a group toggle queues a deploy like a mod toggle.
- `search.rs`: typed-text list narrowing (`search::Filter` keeps the shown positions, recomputed only when the query or list changes). Frontends act on the shown row only.
- `i18n.rs`: interface language. **Wrap every new user-facing string in `tr!("...")`** (named placeholders: `tr!("Saved {name}", name)`) and add it to all 11 `locales/ui/*.json` (`tools/ui-texts.py --missing locales/ui/de-DE.json` lists gaps; `tools/merge-ui-translations.py` merges a translated list); `every_tr_text_in_the_source_is_translated...` fails otherwise. Older notes: (per thread; `State::language`, `None` follows `LANG`). Strings come from `locales/*.json`, trimmed copies of the original's translations made by `tools/import-locales.py`. Translated text goes through accessors (`Feature::name`, `Tweak::name`/`about`/`caution`, `Category::name`, `Preset::display_name`, `Target::name`); the English fields stay for logic and tests.
- `archive.rs` / `ba2.rs`: ZIP import through the `zip` crate, 7z/RAR through an external `7zz`/`7z`/`7za`, and BA2 (GNRL/DX10) listing, extraction and building, with path validation and size caps. `ba2::read_entry` streams one entry through a cached `ba2::index` (header, records, names) instead of loading the archive.

**Keeping TUI and GUI in step (`src/features.rs`):** TUI page keys are global and checked before page keys, so a new page needs a letter no page uses. both frontends `match` on `Feature` with no wildcard arm, so adding a variant won't compile until both handle it. A feature left out of one frontend on purpose must go in `EXCEPTIONS` with a reason, and medium-only capabilities (GUI color picker, drag and drop, TUI truecolor preview) go in `MEDIUM_SPECIFIC`. Tests enforce both lists. Never add a `_ =>` arm on `Feature`.

**Load order = list order.** Mods deploy first to last, so the bottom of the list wins conflicts. All reordering goes through `modorder.rs`. Reordering only queues a deploy, which the user applies explicitly.

**BA2 deployment:** enabled archives are symlinked as short sequential aliases (`f76i1.ba2`… for `sResourceIndexFileList`, `f76a1.ba2`… for `sResourceArchive2List`) in enabled load order. Deploy rewrites both INI lists. Source filenames are kept in the library and the UI.

**Safety rules that code must keep:**
- Deploy refuses to overwrite files changed outside the manager (it tracks hashes in `DeployedFile`) and files it did not put there, except config files (merged) and game files of mods in `State::replace_game_files`. Both are backed up into `DeployedFile::original` first (game files tagged with the Steam build id in `original_build`) and put back when the manager's file goes, except a game file after a game update.
- INI files are backed up before every write, and only keys that changed are written.
- Removed mods go to the `f76-manager-trash` folder, not deleted.
- A non-UTF-8 INI is never overwritten.
- TUI and GUI share one state file and take an exclusive `fs2` lock, so only one can run at a time.

## Conventions

- Code style is dense: long lines and many one-line `fn`/`match` bodies. Follow the style of the file you're editing.
- Tests are inline `#[cfg(test)]` modules. Filesystem tests use `test_util::TempDir` (in `lib.rs`; it cleans up on drop) or the similar sandbox helpers in the binaries, never real game paths.
- Work happens on the `development` branch; `main` changes only through pull requests from it. On a release, bump the version in `Cargo.toml` and in both man pages (`man/*.1`) together with a new `CHANGELOG.md` entry (newest first) on `development`; once the pull request is merged, put an annotated `vX.Y.Z` tag on the merge commit on `main`. Also bump `pkgver` in `packaging/aur/PKGBUILD` (and regenerate `.SRCINFO`). There is no CI workflow on purpose (it costs money); run `make test` locally before tagging.
- User-facing behavior changes usually need matching updates to `README.md` and the man pages.
