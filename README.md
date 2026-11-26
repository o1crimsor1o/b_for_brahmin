# F76 Manager (Linux)

A Rust terminal application being built as a Linux port of [ModdedWolf/F76Manager](https://github.com/ModdedWolf/F76Manager). It targets Fallout 76 under Steam Proton and keeps manager data under the platform's user data directory.

## Build and install

Install Rust and Cargo, then run:

```sh
make
make install # both programs; default prefix is /usr/local; use sudo when needed
make tui     # build and install only the terminal program
make gui     # build and install only the desktop program
```

`make` builds both `f76manager-tui` and the native desktop app `f76manager-gui`. Both interfaces use the same state file and mod library, and an advisory lock prevents them from running at the same time. Mods live under the XDG application data directory in `f76manager-mods`; removed mods go to the sibling `f76-manager-trash` folder. Deployment defaults to managed symlinks. On first startup, the manager reads both BA2 lists in `Fallout76Custom.ini` and matches their filenames against `f76manager-mods`, preserving list membership and order. New BA2s default to `sResourceIndexFileList`; each mod can be switched to `sResourceArchive2List`. Enabled archives get short sequential links (`f76i1.ba2`, … for the index list; `f76a1.ba2`, … for Archive2), and deployment updates both INI lists while preserving source filenames in the library and UI.

For a per-user install, use `make install PREFIX="$HOME/.local"`. `DESTDIR` is supported for staged/package installs, `make install` also installs the GUI's desktop entry and its icon (into `share/icons/hicolor`), and `make uninstall` removes both executables, their man pages, the desktop entry and the icon. `make tui`/`make gui` install one program (with its man page; the GUI also with its desktop entry and icon), `make build-tui`/`make build-gui` only build one, and `make uninstall-tui`/`make uninstall-gui` remove one. ZIP import is built in. 7z and RAR import require a 7-Zip CLI (`7zz`, `7z`, or `7za`) on `PATH`; RAR support depends on that build.

To run from source with explicit Steam paths:

```sh
cargo run --release --bin f76manager-tui -- --game-dir "$HOME/.steam/steam/steamapps/common/Fallout 76" \
  --prefix "$HOME/.steam/steam/steamapps/compatdata/1151340/pfx"
```

Both paths are optional. Discovery reads Steam's app manifests to find the install folder Steam actually used (`Fallout76` for Live), then checks Steam `libraryfolders.vdf` entries and common Lutris, Heroic, Bottles, and Wine locations. Set `FALLOUT76_GAME_DIR` or `F76_GAME_DIR` to override game discovery; `WINEPREFIX`, `PROTON_PREFIX`, or `FALLOUT76_PREFIX` can identify a non-Steam prefix. Pass `--help` for options. The installed manual is `man f76manager-tui` (also in [`man/f76manager-tui.1`](man/f76manager-tui.1)).

## TUI keys

- `G` (on any page) deploys whatever is queued and then starts Fallout 76 through Steam. See [Launching the game](#launching-the-game).
- `Tab` / `Shift-Tab` step through every page. `1`–`9`, `0`, `t`, `A`, `o` and `B` jump straight to one: Dashboard, Mods, Profiles, Configuration, BA2, Conflicts, Backups, Tweaks, Mod Groups, Pip-Boy colors (`0`), Themes (`t`), Activity (`A`), Settings (`o`) and Bundles (`B`).
- `j`/`k`: move selection. Load order: `[` and `]` move the selected mod one step, `{` and `}` jump it to the very top or bottom of the whole list, and `e` moves every enabled mod to the top, keeping their order, so the enabled mods form one continuous run again after you uncheck some. The selection follows the mod. After any of these, press `d` once to apply.
- Mods: `w` lets the selected mod replace files the game shipped (after a backup; see [Load order](#load-order)). `n` puts the selected loose-file mod in a bundle (see [Bundles](#bundles)). `X` exports the mod list (names, load order, enabled state, groups and INI lists) to a JSON file and `O` applies one: the listed mods that are in your library get the list's order and settings, mods it does not list are disabled, and missing ones are named. `Space` toggles, `i` imports a folder, `f` adds a file or a folder's files to the selected loose-file mod (type `path|Meshes/Rocks` to put them in a folder inside the mod; an existing file is replaced and a failure puts everything back), `a` imports ZIP/7z/RAR, `b` imports a BA2, `v` inspects a BA2, `p` builds BA2 bundle(s) from the selected loose mod, `r` then `y` moves a disabled mod into recoverable Trash, `d` deploys enabled mods, and `u` undeploys manager-owned files.
- Virtual deployment: `m` switches between copying files and creating managed symlinks in the game `Data` directory. The next `d` deploy converts tracked files to the selected mode. BA2 output aliases are numbered automatically in enabled load order. Press `L` on a selected BA2 to switch its INI list between `sResourceIndexFileList` and `sResourceArchive2List`. Loose-file paths keep their game-required names.
- Mod groups: `g` on Mods assigns the selected mod to a named group (blank clears it). On Groups, `c` creates a group, `e` renames it, `Space` enables all members or disables all when already enabled, and `r` removes the group and leaves its mods ungrouped.
- Pip-Boy colors: `0` opens true 24-bit RGB editing for the Pip-Boy, Quick-Boy and Power Armor screens. `j`/`k` pick Red, Green or Blue, `h`/`l` change it by 1 and `H`/`L` by 10, `[`/`]` switch screen, `p` cycles the presets, `x` types a hex code, `y` syncs all three screens, `s` saves (with a backup) and `d` discards. The preview uses exact color in a truecolor terminal and the closest of 256 colors otherwise.
- BA2 page: `x` extracts the open BA2 into a loose-file mod; `5` opens the BA2 browser page. `j`/`k` move through the entries and `PgUp`/`PgDn`/`Home`/`End` jump; opening an archive reads only its index, so even the game's largest (`Voices.ba2`, over 200,000 entries) lists in a fraction of a second. `e` opens the selected text entry (`.ini`, `.json`, `.xml`, `.txt` and similar, up to 4 MiB of UTF-8) in `$VISUAL` or `$EDITOR` (`vi` when neither is set). `p` previews the selected entry: a `.dds` texture is drawn beside the list with half-block characters (two pixels per cell; best in a terminal with 24-bit color) and `a` switches between its colors and its alpha channel; a `.nif` mesh is drawn shaded beside the list with its own textures (each shape's material or texture set is followed to its diffuse texture, found in the same archive, its `- Textures.ba2` sibling, the rest of the library or the game's `Data` and archives; a skeleton is drawn as its bones), and `H`/`L` turn it, `J`/`K` tilt it, `+`/`-` zoom and `z` resets the view; a `.hkx` animation plays on its skeleton (the actor's `characterassets/skeleton.hkx`, found in the same archive or the game's `Data` and animation archives, when the clip has none of its own), `Space` pauses it and the same keys turn the view and, when the actor's body mesh is found under `meshes/actors/<name>/`, on that body (textured, with its skin following the bones; otherwise as bones); a `.wav`, `.xwm` or `.fuz` sound plays through `mpv` or `ffplay` (WAV also through `pw-play`, `paplay` or `aplay`) and `s` stops it. Textures larger than 2048 pixels are shown at a smaller mip level. Saving a change repacks the archive in the library: the old archive is kept under `Backups/ba2-edit-*`, the entry keeps its line endings, and a deploy is queued when the mod is enabled. An archive that holds both general files and textures cannot be repacked this way; extract it instead. Editing a bundle's archive works, but rebuilding the bundle replaces it.
- Conflicts: `6` scans enabled mods; `j`/`k` navigates findings. Each overlap is compared by size and then SHA-256 and marked Differs, Identical or Unknown. Identical copies are harmless and sit on their own view (`v` switches). Data-directory collisions show the later load-order winner; `h`/`l` pick another mod and `w` makes it the winner by moving it below the others. BA2 asset overlaps are marked as game-dependent and have no winner to pick.
- Configuration: `c`/`p` opens Custom.ini or Prefs.ini, `e` edits a `Section|Key|Value`, `f` opens the complete file in `$VISUAL`/`$EDITOR`, and `b` opens backup management.
- Backups: `7` lists INI and deployment/undeployment snapshots; `j`/`k` selects and `r` then `y` restores. Restored game files are tracked as manager-owned and current files are saved to a rollback snapshot.
- Tweaks: `8` opens the performance, graphics, network and mod options from the original app. `j`/`k` select, `h`/`l` or `Space` change a value (`H`/`L` for big steps), `c` switches category, `F1` to `F4` stage a preset (`p` cycles them), `s` saves with a backup and `d` discards. Nothing is written until you save. In the Mods and archives category, `i` and `a` register the enabled BA2 aliases in either archive list.
- Profiles: `s` saves the current setup under a name you type (blank picks the next free number), `u` updates the selected profile from the current setup, `r` renames it, `l` loads it (mods, load order and settings), `m` loads only the mods and load order, and `D` deletes it after a confirmation. A profile also stores the tweak and Pip-Boy values that are set in your INI files, and loading it writes them back with a backup.
- `q` quits; `?` shows key help.
- Themes: `t` opens the theme list (the six original themes, the four from the original app, and your own). `Enter` uses a theme, `i` imports a `.f76theme` or `.json` file, `c` copies the selected theme, `e` changes a color of your own theme by typing `role=#hex` (for example `primary=#ff8800`) and `D` deletes it.
- Settings: `o` opens Settings. `j`/`k` select and `Enter` changes the game folder, the prefix or the 7-Zip program (type a path; blank 7-Zip goes back to `PATH`), detects the paths again, switches the deployment mode, cycles the language (automatic, then each language in turn), or (after `y`) empties the Trash, removes all but the 10 newest deployment backups, clears the activity log, or resets the settings (paths detected again, symlinks, default theme, 7-Zip from `PATH`; mods, groups and profiles are kept). Paths cannot change while files are deployed. The page also lists where the manager keeps its files.
- Language: The Language setting picks the interface language: automatic (from `LC_ALL`, `LC_MESSAGES` or `LANG`), English, Deutsch, Español, Français, Italiano, 日本語, 한국어, Polski, Português (Brasil), Русский, 简体中文 or 繁體中文. Everything the manager says is translated: pages, buttons, hints, prompts, the key help, health check findings, Settings, and the results of deploys, imports, bundles, profiles and reordering. Tweak names and descriptions come from the original F76Manager's translations; the rest was translated for this port and has not yet been reviewed by native speakers. Only low-level file-format errors (inside BA2, NIF or HKX files) stay English. The GUI loads a system font for Japanese, Korean and Chinese through `fc-match` (install Noto Sans CJK or WenQuanYi if the text shows as boxes).
- Activity: `A` opens the activity log, newest first: every deploy, undeploy, import, Trash move, BA2 build, file add, backup restore, tweak, Pip-Boy and INI save, profile action, mod list import, launch and branch switch, with the message the status bar showed and failures marked. `r` refreshes it. It is kept in `activity.jsonl` next to the state file and trimmed to the newest 1000 entries.
- Dashboard: `b` switches between the Live game and the Public Test Server (see [Live and PTS](#live-and-pts)). Quick stats at the top (mods enabled, BA2s per INI list, deployed files and whether a deploy is queued, groups, profiles, health) with the key that opens each one's page in brackets, then the health check. `r` runs a full check, `j`/`k` selects a finding and `Enter` opens the page where it is fixed. In the TUI, the app's logo sits in the health check box's bottom-right corner when the findings leave room for it.

## Port status

The Rust port currently provides deploy-and-launch through Steam (Live or PTS), Steam library discovery (including nonstandard libraries), Lutris/Heroic game-entry discovery, common Bottles/Wine prefix discovery, a refreshable dashboard health check, mod inventory and named groups, folder and ZIP/7z/RAR import, BA2 GNRL/DX10 listing, extraction and creation, editable load order, profile snapshots, copy or symlink deployment of loose mods and ordinal BA2 symlinks, conflict analysis, key-level and full-file INI editing, the original app's performance, graphics and network tweaks with four presets, true RGB Pip-Boy, Quick-Boy and Power Armor colors, INI/deployment backup browsing and restore, and shared themes (built-in, imported and your own). The health check validates paths, sources, BA2s, deployment hashes and symlink targets, profiles, and detectable conflicts. BA2 archives are listed with `v`, extracted from the BA2 page with `x`, have their text files edited with `e` there, and are built from a selected loose mod with `p` on the Mods page. The conflict browser reports duplicate Data paths and overlapping loose-file/BA2 asset paths among enabled mods, compares their contents so identical copies are kept apart from real conflicts, identifies the later load-order winner for deployment conflicts, and can make a chosen mod the winner; BA2 runtime precedence is game-dependent. ZIP and 7z imports validate paths and links and apply extraction limits. BA2 processing is capped at 4 GiB input, 512 MiB per extracted entry, and 1 GiB source data when building archives. 7z/RAR import needs an external 7-Zip CLI.

When enabled mods provide the same file, the later mod in load order wins. Deployment refuses to overwrite files changed outside the manager, and files it did not put there, with two exceptions: config files are merged (see below), and a mod you allow to replace game files (`w` on the TUI Mods page, the **may replace** checkbox in the GUI) replaces them after a backup tagged with the Steam build id. The backup is put back when you undeploy or disable the mod, but not after a game update, since it would be an older version; then verify the game files in Steam. If an update puts the game's own file back over the mod's, the next deploy takes the new file as the original and deploys the mod's again. Removed mods go to `f76-manager-trash/`; removed/replaced game files and INIs are backed up under `Backups/`. The Mods page shows the current character count of the `sResourceIndexFileList=` line.

Pip-Boy colors are stored as 0 to 1 floats in the `[Pipboy]` section (`fPipboyEffectColor`, `fQuickBoyEffectColor` and `fPAEffectColor`, each with R, G and B) of both `Fallout76Custom.ini` and `Fallout76Prefs.ini`, because Custom.ini overrides Prefs.ini in game. The Nexus integration, GPU frame limiter (Windows only) and Xbox/Game Pass paths of the original app are not ported. The upstream MIT license is included as `LICENSE.upstream`.

## Tweaks, Pip-Boy colors and themes

These come from the original F76Manager and work the same way in the TUI and the GUI, because both use one shared implementation.

- **Tweaks** are 47 options in three groups (Performance, Graphics, Network) plus a Mods and archives group with loose-file support. Each one writes exactly the INI keys the original app writes, and is detected the same way when you open the page. Choose a value, or stage a whole preset (Vanilla+, Performance, Ultra, Potato PC), then save. Only the options you changed are written, existing INI files are backed up first, and options you did not touch are never rewritten.
- **Differences from the original app**: FOV options write their keys even when `Fallout76Custom.ini` does not have them yet; Water Medium is told apart from Low when read back; turning Depth of Field back on clears the zeroed values from both INI files; `fovpipboy` and the Windows-only GPU limiter are left out.
- **Pip-Boy colors** cover three screens with exact 0 to 255 channels, presets (Classic green, Amber, Blue, White), hex entry and an optional sync of all three screens.
- **Outside edits**: while the Tweaks or Pip-Boy page is open, the manager checks the INI files about once a second. When they were changed by another program (a text editor, the game's launcher), the page reads them again and your unsaved choices still apply on top. Saving never overwrites an outside edit: if there are unsaved direct INI edits (the archive registration on the Mods and archives tweaks) that cannot be carried over, saving is refused until you discard them.
- **Themes** have twelve color roles. Built-in themes cannot be overwritten, so changes are saved as your own theme. Your themes are JSON files in the `themes` folder next to the state file, and `.f76theme` packages from the original app can be imported. Themes are checked for readable contrast and warn without blocking.

## Launching the game

`G` in the TUI and the **Launch game** button at the top of the GUI do what the original app's launch does: deploy, then start the game through Steam. The deploy only runs when something is queued or the game folder is out of step with the enabled mods, and if it fails the game is not started.

Whether the configured game folder is the Live game (Steam app 1151340) or the Public Test Server (1836200) is read from the `appmanifest_*.acf` files in its Steam library, so the game that starts is always the one that was just deployed into. To mod the PTS, point the manager at its install folder (Steam names it `Fallout 76 Playtest`). The URL is handed to `steam` when it is on `PATH`, otherwise to `xdg-open`, which reaches Flatpak Steam through its `steam://` handler. Installs outside a Steam library (Lutris, Heroic, plain Wine) are refused with a message; start those from their own launcher after deploying.

## Live and PTS

Steam installs the PTS as its own app (1836200) with its own folder (`Fallout 76 Playtest`) and its own Proton prefix, so its INI files are already separate from Live's. The manager keeps a separate record for each: the game folder, the prefix, the files deployed into it and the BA2 aliases in its INI lists. Switching on the Dashboard (`b` in the TUI, **Switch to PTS / Live** in the GUI) sets the active branch's record aside and brings back the other one's, found through Steam the first time. Your mod library, load order, groups and profiles are shared by both. Deploying, undeploying and launching always act on the active branch only, and a deploy is queued when the enabled mods no longer match what is in that install.

## Config files, INI snippets and the install folder

- **Config files are merged, not replaced.** When a mod ships an `.ini`, `.json` or `.txt` file that is already in the game folder (and the manager did not put it there), or that another enabled mod ships too, the deployed file is a merge: the game's own file, or the first mod's, with each mod layered on in load order. INI keys are set, JSON objects are merged key by key (other values are replaced), and text files gain the lines they do not have. The game's own file is backed up under `Backups/originals-<stamp>` and put back when you undeploy or disable the mod. The Conflicts page shows these as merged, with no winner to pick.
- **Game INI snippets.** A `Fallout76Custom.ini` or `Fallout76Prefs.ini` at the top of a mod (or of its `Data` folder) is not copied into `Data`; deploying sets its keys in your prefix's real INI files, with a backup, and remembers what each key was. Disabling the mod or undeploying puts the old values back, except for a key you changed by hand since, which is left alone. The archive lists stay under the manager's control. This needs the prefix to be set.
- **Files outside Data.** When a mod has a `Data` folder, the other files next to it (a `dxgi.dll`, a `reshade-shaders` folder) go to the game's install folder, next to `Fallout76.exe`; readme-type files (`.txt`, `.md`, `.pdf`, images, links) are left out. A `Root` folder does the same for mods without a `Data` folder. These follow the same rules as everything else: a file the manager did not put there is never replaced.

## Bundles

A bundle packs several loose-file mods into one shared BA2, which keeps the INI archive lists short and loads faster than many loose files. Put a loose-file mod into a bundle with `n` on the TUI Mods page (type a new name to create one; clear the name to take the mod out), or on the GUI Bundles page. On the Bundles page (`B` in the TUI):

- **Build** (`p`) merges the members in load order, so a later member wins a file two of them have, and packs the result into `<name> - Bundle.ba2` plus `<name> - Bundle - Textures.ba2` when there are textures. The archives join the mod list and the members are disabled, so the next deploy puts only the archive in the game folder. Rebuilding replaces the archives in place and keeps their load order; if a build fails, the previous one is left as it was.
- **Add files** (`f`) copies files or a folder into the bundle's own `<name> - Extra files` member.
- **Dissolve** (`D`, then `y`) moves the archives to the Trash and turns the members back on, so they deploy loose again.

The members stay in the library, so a bundle can always be rebuilt. Changing a member (adding files to it, adding or removing members) marks the bundle as needing a rebuild, and the health check warns about that and about members that are enabled next to their built bundle.

## Load order

The list order is the load order. Mods are deployed first to last and a later mod wins a conflict, so the **top** of the list has the lowest priority and the **bottom** the highest. Both interfaces offer the same ways to reorder:

- move a mod up or down one step;
- jump a mod to the top or the bottom of the whole list;
- move all enabled mods to the top, keeping their order, with the disabled mods following in theirs. This does not change which mod wins any conflict, because the enabled mods keep their order relative to each other.

In the GUI you can also drop mod folders, `.ba2` files and ZIP/7z/RAR archives from a file manager anywhere onto the window to import them; each one is imported on its own, so one bad file does not stop the rest. You can also drag a mod by its handle (the three bars at the start of its row) and drop it anywhere in the list. A line shows where it will land and a label shows the load order it will get. The list scrolls when you drag near its top or bottom edge, and Escape cancels the drag. Dropping a mod where it already is changes nothing.

Reordering only queues a deployment. Apply it once, from the Deploy button or the `d` key, after you have made all your changes.

## Health check

Both Dashboards show the same list of findings, each marked OK, INFO, WARN or ERROR, and most name the page where the problem is fixed. It checks:

- the game folder, `Fallout76.exe`, the prefix and the INI files;
- every mod source, the validity of each BA2, empty mods, symlinks inside mods and duplicate load orders;
- that the files the manager deployed are still present and unchanged;
- **deployment sync**: a dry run of what a deploy would add, remove or update, so you can see that a deploy is needed before running one;
- **INI archive lists**: whether `sResourceIndexFileList` and `sResourceArchive2List` name exactly the aliases the enabled archives need, with a warning for aliases that are missing or left over from mods you disabled;
- **INI structure**: problems that make this manager's edits silently not apply, namely a section or key that appears twice (only the first is edited), a section header without a closing bracket, lines outside any section, and a file that is not valid UTF-8 text (such a file is never overwritten);
- profiles that mention removed mods, conflicts between enabled mods, and how many backups are stored.

The full check runs at startup and when you refresh it. After a deploy, undeploy, backup restore or profile load a quick check runs by itself, which skips re-reading every BA2 and the conflict scan.

## Profiles

A profile is a named snapshot of which mods are enabled, their load order, and the game settings: the tweak values and Pip-Boy colors that were set in your INI files when you saved it. Loading a profile applies all of it, and only values that differ are written, with a backup first. Options a profile does not list are left exactly as they are, so a profile never writes a value you did not choose (for example it will not invent an FOV). Profiles saved by older versions hold only mods and still load. The TUI and the GUI offer the same actions: save as new, update from current, rename, delete, load, and load mods only.

See `docs/UPSTREAM.md` for what the original app does that this port does not yet, ordered by value.

## Keeping the TUI and GUI in step

The pages are defined once, in `src/features.rs`. Both interfaces match on that list with no fallback arm, so adding a feature does not compile until the TUI and the GUI both handle it. All option, color and theme logic lives in the library (`tweaks`, `pipboy`, `theme`), and both interfaces only draw it. A feature that is missing from one interface on purpose has to be listed with a reason in `EXCEPTIONS`, and `MEDIUM_SPECIFIC` records the few things that only make sense in one medium (for example the GUI color picker and the TUI `role=#hex` editor).

## Desktop GUI

Run `f76manager-gui` after building, or `cargo run --release --bin f76manager-gui`. The GUI has the same pages as the TUI, and its Dashboard shows the same health check (with a Refresh button and an Open button on each finding): mods (with drag and drop load order), groups, profiles, tweaks, Pip-Boy colors (with RGB sliders, a color picker and hex entry), themes (with a color picker for every role and live preview), the INI editor, archives and BA2 tools (an Edit button beside each text file in an inspected archive opens it in a text box, and Save repacks the archive; Preview shows a texture above the list with a Color/Alpha switch, or a mesh that turns when you drag it and zooms with the scroll wheel; Play beside an `.hkx` plays the animation the same way, with a Pause button; and Play plays a sound, with a Stop button while it plays), conflicts and backups. Health-check details remain easiest to see in the TUI.
