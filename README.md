<p align="center"><img src="docs/banner.png" alt="B for brahmin with a pink two-headed brahmin badge" width="100%"></p>

# B for brahmin

B for brahmin brings together tools for Fallout 76 on Linux and Steam Proton. It grew out of a Rust port of [ModdedWolf/F76Manager](https://github.com/ModdedWolf/F76Manager) and includes mod management, game configuration and archive tools. The terminal app (`b-for-brahmin-tui`) and desktop app (`b-for-brahmin-gui`) offer the same features and share one state file and mod library. Only one can run at a time.

## Install

Install rustup and make sure its `cargo` and `rustc` proxies are on your `PATH`. The repository selects the stable Rust toolchain through `rust-toolchain.toml`.

```sh
git clone https://github.com/o1crimsor1o/b_for_brahmin.git
cd b_for_brahmin
make                                # build both apps
sudo make install                   # into /usr/local (both apps, man pages, desktop entry, icon)
make install PREFIX="$HOME/.local"  # or just for you
make tui / make gui                 # install only one
make uninstall                      # remove everything again
```

Arch users can use `packaging/aur/PKGBUILD` (`makepkg -si`). ZIP import is built in; 7z and RAR import need `7zz`, `7z` or `7za` on `PATH`.

The desktop app uses your XDG Desktop Portal for file pickers. Install Zenity for message dialogs and as a fallback when the portal is unavailable.

If you installed F76 Manager with `make install`, run `make uninstall` from the old checkout with the same install prefix to remove its launchers and man pages. Use the new command names below in scripts and shortcuts. Existing settings, mods, backups and exported mod lists work with B for brahmin.

## Run

```sh
b-for-brahmin-tui            # or b-for-brahmin-gui
b-for-brahmin-tui --check    # health check only; exit status 1 on errors
```

The game folder and Proton prefix are found through Steam (any library), Lutris, Heroic, Bottles and Wine. To override, pass `--game-dir` and `--prefix`, or set `FALLOUT76_GAME_DIR` (or `F76_GAME_DIR`) and `WINEPREFIX`, `PROTON_PREFIX` or `FALLOUT76_PREFIX`.

In the TUI, `?` shows the keys of the open page. Every key is listed in `man b-for-brahmin-tui`.

## What it does

- **Mods:** import folders, ZIP/7z/RAR archives and BA2s, or drop them on the GUI window. Mods can be enabled, grouped, saved in profiles and exported as a mod list.
- **Deploy:** mods go into the game's `Data` folder as symlinks (or copies). Enabled BA2s get short aliases (`f76i1.ba2`, `f76a1.ba2`, …), and the manager keeps both archive lists in `Fallout76Custom.ini` in step with them.
- **Launch:** `G` / **Launch game** deploys anything queued and starts the game through Steam. It can load a profile first.
- **Live and PTS:** each has its own game folder, prefix and deployed files. Mods, load order and profiles are shared.
- **Conflicts:** finds files that several mods provide and compares their contents. You can make any mod the winner.
- **BA2 tools:** list, extract, build and edit archives. Preview textures, meshes, animations and sounds.
- **Bundles:** pack several loose-file mods into one BA2.
- **Config files:** attach loose INI/JSON files to a mod, merge config files that mods share, and apply game INI snippets that are undone when the mod goes.
- **Tweaks and Pip-Boy colors:** the original app's 47 tweaks with presets, and exact RGB for the Pip-Boy, Quick-Boy and Power Armor screens.
- **Health check:** checks paths, mods, deployed files, INI archive lists and game updates. The Dashboard links each problem to the page that fixes it.
- **Sharing:** writes a `Fallout76Custom.ini` with the real archive names plus an install guide, for someone installing your mods by hand.
- **Themes, activity log and 12 interface languages.**

## Navigation

**Mods** contains the mod library, Groups, Profiles, Archives, Bundles, and Conflicts. **Game config (system)** contains Tweaks, Pip-Boy colors, and the INI editor. **Settings** contains Themes and Backups. Open **About** to view Activity.

## In-game config

The **In-game config** tab checks the active Live or PTS installation for the following files under `Data`. Missing files stay on the list with editing disabled.

| Config file | Source |
| --- | --- |
| `BetterInventoryConfig.json` | [Better Inventory defaults](https://github.com/MsZelia/BetterInventory/blob/main/Config/BetterInventoryConfig.json) |
| `ImprovedPipboyStatsConfig.json` | [Improved Pipboy Stats defaults](https://github.com/MsZelia/Improved-Pipboy-Stats/blob/main/Config/ImprovedPipboyStatsConfig.json) |
| `ImprovedWorkbenchConfig.json` | [Improved Workbench defaults](https://github.com/MsZelia/Improved-Workbench/blob/main/Config/ImprovedWorkbenchConfig.json) |
| `inventOmaticPipboyConfig.json` | [Invent-O-Matic Pipboy defaults](https://github.com/MsZelia/Invent-O-Matic-Pipboy/blob/main/Config/inventOmaticPipboyConfig.json) |
| `inventOmaticStashConfig.json` | [Invent-O-Matic Stash defaults](https://github.com/MsZelia/Invent-O-Matic-Stash/blob/main/Config/inventOmaticStashConfig.json) |
| `VATSPriorityConfig.json` | [VATS Priority 1.3.1 configuration reference](https://www.nexusmods.com/fallout76/mods/3297?tab=description), [body part reference](https://docs.google.com/spreadsheets/d/1nhyLhFYhvvrJJPaA43EuP9Rh2PksuIP_N6rOo4NZU7I/edit?gid=1464792946) |

In the desktop app, **Fields** offers toggles, numeric controls, dropdowns, and add/remove actions for lists and rules. **Full file** offers syntax highlighting and validation. VATS limb choices can be filtered by creature, FormID, or limb. Enter limb names in the language used by your game. The editor flags names absent from the English reference for review.

In the terminal app, press `C` to open In-game config and `Enter` to edit the selected file in `$VISUAL` or `$EDITOR`. Press `r` to open its latest backup. Both editors check the syntax and known options before saving. The desktop Backups menu can load any saved revision into the editor.

Saves back up the original and replace the config atomically. Files and paths reached through symbolic links are refused, including symlink deployments. Configs generated by merging several files are edited at their sources. A config changed elsewhere must be reopened before saving. Structured edits preserve comments and the order of rules.

Editor metadata for four mods comes from `b_for_item_search`. Its MIT license is in `LICENSE.item-search`. The backup and restore workflow also draws on [MsZelia’s JSONConfigManager](https://github.com/MsZelia/JSONConfigManager).

## Load order

The list order is the load order. The **bottom** of the list loads last and wins conflicts. Reordering only queues a deploy; press `d` (or **Deploy**) once when you are done.

## Safety

- A deploy never overwrites a file that was changed outside the manager or that it did not put there. The exceptions are config files, which are merged, and game files you let a mod replace. Both are backed up first and put back when the mod goes.
- INI files are backed up before every write, and only keys that changed are written. A file that is not UTF-8 is never overwritten.
- Removed mods go to a Trash folder; Settings has a button to empty it.

## Files

Mods live in `~/fo76mods` (changeable in Settings). State, backups, themes and the activity log live in the XDG data folder; the Settings and About pages show the exact paths.

## More

- `man b-for-brahmin-tui` and `man b-for-brahmin-gui`: every key and option.
- [`docs/UPSTREAM.md`](docs/UPSTREAM.md): what the original app does that this port doesn't yet. The Nexus integration, the GPU frame limiter and Xbox/Game Pass support are not ported.
- [`CHANGELOG.md`](CHANGELOG.md): changes per version.

The original app's MIT license is in `LICENSE.upstream`.
