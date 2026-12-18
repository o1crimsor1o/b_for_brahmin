<p align="center"><img src="docs/banner.png" alt="B for Brahmin with a pink two-headed brahmin badge" width="100%"></p>

# B for Brahmin

B for Brahmin brings together tools for Fallout 76 on Linux and Steam Proton. It grew out of a Rust port of [ModdedWolf/F76Manager](https://github.com/ModdedWolf/F76Manager) and includes mod management, game configuration and archive tools. The terminal app (`b-for-brahmin-tui`) and desktop app (`b-for-brahmin-gui`) share one mod library and the same saved settings. Only one can run at a time.

## Start here

1. Open the desktop Manager from your app menu, or run `b-for-brahmin-gui`. Use `b-for-brahmin-tui` if you prefer a terminal.
2. Open **Dashboard**. If it says the game is missing, open **Settings** and choose your Fallout 76 game folder.
3. Go to **Mods**. Drop a mod folder or archive on the desktop window to add it. Turn the mods you want on.
4. Choose **Deploy** to apply them, or **Launch game** to apply them and start Fallout 76.
5. If a mod causes trouble, turn it off and deploy again. Use **Backups** to find a saved copy of your settings.

For help, press **?** in the terminal or read `man b-for-brahmin-gui` or `man b-for-brahmin-tui`.

## Share a mod pack with friends

Open **Mods** and turn on the mods you want to share. Mark any adult-content mods **NSFW**. In **Pack files and dependencies**, create a bundle and use **Add files** to select the files you want to share, such as xScal’s loader, configs, plugins, address libraries, and load order. Check each **Install as** path relative to the game folder. Select **Always include in pack** for pack-wide files, or select the mods that need the bundle. Save the bundle before exporting.

On **Mods**, choose **Currently enabled mods** or a saved profile, then select **Save Mod Pack JSON…**. Check the mods in load order and the install paths for bundles such as xScal, then choose **Save JSON…** to save `mod-pack-draft.json`. Manager does not upload anything. In Publisher, open **Mod packs → Open mod-pack JSON…**, choose that file, then preview and publish the pack. Publisher also makes the Windows EXE your friends can reopen for updates. [Publisher and Pack Installer](https://github.com/o1crimsor1o/b_for_brahmin_downloader)

In the terminal Manager, press **P** on **Mods** or on a selected profile to save a pack draft. On **Mods**, press **N** to mark the selected mod as NSFW or **D** to link or add a dependency. Enter `name|source|destination|all` to add a file to every export. Use `name|all` to toggle that setting for a saved bundle.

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

To install it as a system package instead, build one from the committed checkout. Each target needs that distro's packaging tools (`devscripts` and `debhelper`, `rpm-build`, or `base-devel`), and the package lands in `dist/`:

```sh
make deb && sudo apt install ./dist/b-for-brahmin_*.deb      # Debian and Ubuntu
make rpm && sudo dnf install ./dist/b-for-brahmin-*.rpm      # Fedora
make aur && sudo pacman -U dist/b-for-brahmin-*.pkg.tar.zst  # Arch
```

`packaging/aur/PKGBUILD` alone (`makepkg -si`) builds the latest release tag from GitHub. ZIP import is built in; 7z and RAR import need `7zz`, `7z` or `7za` on `PATH`.

The desktop app uses your XDG Desktop Portal for file pickers. Install Zenity for message dialogs and as a fallback when the portal is unavailable.

If you installed F76 Manager with `make install`, run `make uninstall` from the old checkout with the same install prefix to remove its launchers and man pages. Use the new command names below in scripts and shortcuts. Existing settings, mods, backups and exported mod lists work with B for Brahmin.

## Run

```sh
b-for-brahmin-tui            # or b-for-brahmin-gui
b-for-brahmin-tui --check    # health check only; exit status 1 on errors
```

The game folder and Proton prefix are found through Steam (any library), Lutris, Heroic, Bottles and Wine. To override, pass `--game-dir` and `--prefix`, or set `FALLOUT76_GAME_DIR` (or `F76_GAME_DIR`) and `WINEPREFIX`, `PROTON_PREFIX` or `FALLOUT76_PREFIX`.

In the TUI, `?` shows the keys of the open page. Every key is listed in `man b-for-brahmin-tui`.

## What it does

- **Mods:** import folders, ZIP/7z/RAR archives and BA2s, or drop them on the GUI window. Mods can be enabled, grouped, saved in profiles and exported as a mod list. Find a mod by typing part of its name (the GUI's find box, or `/` in the TUI); the list jumps to it. In the TUI, F3 and Shift+F3 then go to the next or previous match.
- **Deploy:** mods go into the game's `Data` folder as symlinks (or copies). Enabled BA2s get short aliases (`f76i1.ba2`, `f76a1.ba2`, …), and the manager keeps both archive lists in `Fallout76Custom.ini` in step with them.
- **Launch:** `G` / **Launch game** deploys anything queued and starts the game through Steam. It can load a profile first.
- **Live and PTS:** each has its own game folder, prefix and deployed files. Mods, load order and profiles are shared.
- **Conflicts:** finds files that several mods provide and compares their contents. You can make any mod the winner.
- **BA2 tools:** list, extract, build and edit archives. Preview textures, meshes, animations and sounds. To pack several loose-file mods into one shared BA2, use the separate [B for Bundle](https://github.com/o1crimsor1o/b_for_bundle) app and import the archives it builds.
- **Config files:** attach loose INI, JSON, or XML files to a mod, merge config files that mods share, and apply game INI snippets that are undone when the mod goes.
- **Tweaks and Pip-Boy colors:** the original app's 47 tweaks with presets, and exact RGB for the Pip-Boy, Quick-Boy and Power Armor screens.
- **Health check:** checks paths, mods, deployed files, INI archive lists and game updates. The Dashboard links each problem to the page that fixes it.
- **Sharing:** writes a `Fallout76Custom.ini` with the real archive names plus an install guide, for someone installing your mods by hand.
- **Themes, activity log and 12 interface languages.**

## Navigation

**Mods** contains the mod library, Groups, Profiles, Archives, and Conflicts. **Game config (system)** contains Tweaks, Pip-Boy colors, and the INI editor. **Settings** contains Themes and Backups. **About** shows recent activity and links to the full log.

## In-game config

The **In-game config** tab scans `MOD_CONFIGS` in the mod library and the library's attachment folder. Choose another scan folder under **Settings → Mod configs folder**. New libraries use `MOD_CONFIGS` for attachments. Libraries with an existing `Data` attachment folder continue to use it. The editor prefers regular library source files over the copies or links under the active installation's `Data` folder.

The editor lists only the six supported JSON configs below. These files use mod-specific validation and controls. Missing configs stay visible with editing disabled. Discovery skips `UniMapBackupFiles`, `UniMap_Custom`, and `UniMap_MapBooks`.

| Config file | Source |
| --- | --- |
| `BetterInventoryConfig.json` | [Better Inventory defaults](https://github.com/MsZelia/BetterInventory/blob/main/Config/BetterInventoryConfig.json) |
| `ImprovedPipboyStatsConfig.json` | [Improved Pipboy Stats defaults](https://github.com/MsZelia/Improved-Pipboy-Stats/blob/main/Config/ImprovedPipboyStatsConfig.json) |
| `ImprovedWorkbenchConfig.json` | [Improved Workbench defaults](https://github.com/MsZelia/Improved-Workbench/blob/main/Config/ImprovedWorkbenchConfig.json) |
| `inventOmaticPipboyConfig.json` | [Invent-O-Matic Pipboy defaults](https://github.com/MsZelia/Invent-O-Matic-Pipboy/blob/main/Config/inventOmaticPipboyConfig.json) |
| `inventOmaticStashConfig.json` | [Invent-O-Matic Stash defaults](https://github.com/MsZelia/Invent-O-Matic-Stash/blob/main/Config/inventOmaticStashConfig.json) |
| `VATSPriorityConfig.json` | [VATS Priority 1.3.1 configuration reference](https://www.nexusmods.com/fallout76/mods/3297?tab=description), [body part reference](https://docs.google.com/spreadsheets/d/1nhyLhFYhvvrJJPaA43EuP9Rh2PksuIP_N6rOo4NZU7I/edit?gid=1464792946) |

In the desktop app, choose a mod tab to see its file path. **Settings** offers toggles, numeric controls, dropdowns, and add/remove actions for lists and rules. **Full file** offers syntax highlighting and validation. VATS limb choices can be filtered by creature, FormID, or limb. Enter limb names in the language used by your game. The English reference provides suggestions. The editor accepts names used by the game, including aliases and translated names.

![Desktop In-game config tab showing Better Inventory settings and its JSONC file in the sample mod library](docs/screenshots/in-game-config.png)

In the terminal app, press `C` to open In-game config and `Enter` to edit the selected file in `$VISUAL` or `$EDITOR`. Press `r` to open its latest backup. Both editors check the syntax and known options before saving. The desktop Backups menu can load any saved revision into the editor.

Saves back up the original and replace the config atomically. The editor opens regular library sources directly. It never follows a game symlink. Changes to a source take effect through existing links, while copy deployments are queued for redeploy. Configs generated by merging several files are edited at their sources. A config changed elsewhere must be reopened before saving. Structured edits preserve comments and the order of rules.

Editor metadata for four mods comes from `b_for_item_search`. Its MIT license is in `LICENSE.item-search`. The backup and restore workflow also draws on [MsZelia’s JSONConfigManager](https://github.com/MsZelia/JSONConfigManager).

The Mods attachment editor highlights and validates JSON, JSONC, and XML before saving. Both `.json` and `.jsonc` files can include comments and trailing commas. Full-file edits preserve them. Deployment merges read JSONC and emit standard JSON. The six supported mod configs can also use the `.jsonc` extension in the library.

## Groups and profiles

Open **Mods → Profiles** and choose **Create group from profile** to put the profile's enabled mods into a standalone group. Use **Profile groups** to link groups to a profile. Loading a profile enables the mods saved individually and the current members of every linked group.

To send a profile to the downloader's publisher, choose **Advanced → Export profile for legacy catalogue…** on the profile row, or highlight it and press **X** in the TUI.
Import the resulting `b_for_brahmin_export.json` in the publisher. The
export carries the mod list, enabled flags, NSFW marks, and saved order. The publisher
reads mod files from the same library or a copy with the same layout.

![Desktop Profiles page showing Create group from profile and Profile groups on the Daily play profile](docs/screenshots/profiles.png)

Open **Mods → Groups** and choose **Edit members** to review the full mod list with current members already checked. Check or uncheck mods, then choose **Save**. Adding a mod to this group moves it out of its previous group. To change the group for a single mod, use its **Group** dropdown on the **Mods** page. In the TUI, use `c` and `g` on Profiles and `e` on Groups.

![Desktop Groups page editing the Interface group with Better Inventory and Improved Pipboy Stats checked](docs/screenshots/group-members.png)

## Load order

The list order is the load order. The **bottom** of the list loads last and wins conflicts. Reordering only queues a deploy; press `d` (or **Deploy**) once when you are done.

## Safety

- A deploy never overwrites a file that was changed outside the manager or that it did not put there. The exceptions are config files, which are merged, and game files you let a mod replace. Both are backed up first and put back when the mod goes.
- INI files are backed up before every write, and only keys that changed are written. A file that is not UTF-8 is never overwritten.
- Removed mods go to a Trash folder; Settings has a button to empty it.

## Files

Mods live in `~/fo76mods` (changeable in Settings). State, backups, themes and the activity log live in the XDG data folder; the Settings and About pages show the exact paths.

## Security check

Manager checks archive files before placing them in your mod library. See the [family security check](https://github.com/o1crimsor1o/b_for_brahmin_downloader/blob/development/docs/security-audit.md) for what was tested and what is still open.

## More

- See [the contributor guide](AGENTS.md) for the documentation standard and how to run `make check`.
- `man b-for-brahmin-tui` and `man b-for-brahmin-gui`: every key and option.
- [`docs/UPSTREAM.md`](docs/UPSTREAM.md): what the original app does that this port doesn't yet. The Nexus integration, the GPU frame limiter and Xbox/Game Pass support are not ported.
- [`CHANGELOG.md`](CHANGELOG.md): changes per version.

The original app's MIT license is in `LICENSE.upstream`.

## Mod pack JSON

**Save Mod Pack JSON…** in the GUI exports enabled files, saved NSFW settings, and both archive lists using real filenames. The JSON lists files by their path on this computer, so open it in Publisher on the same machine and keep the mod library in place until the pack is published. Proton Drive and signing are set up in Publisher only. Linux publishing and Windows installation status are tracked in the [mod pack implementation plan](docs/mod-pack-plan.md).

Choose **Mods → Dependency bundles** to add a reusable set of files. Enter each game-relative destination, such as `dxgi.dll` or `Data/XSCAL/Plugins/example.dll`, and link the bundle to the mods that need it. Shared files are published once. The GUI window icon, About page, and terminal logo use the shared pink mascot. The shared artwork are generated in the sibling B for Brahmin branding repo. The manager terminal renders the shared badge in half blocks and fits it into available space.
