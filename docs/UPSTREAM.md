# Comparison with the original F76Manager

Use this page if you previously used F76Manager and want to find the same feature in B for Brahmin. New users can start with the [README](../README.md#start-here).

This is what the original app (ModdedWolf/F76Manager, v1.1.2) does compared with this port, so it is clear what is left. It was
made by reading the original's source, not just its README. Effort is a rough guide: S is a day or less, M is a few days, L is a
week or more. Nexus Mods integration is deliberately left out and is not listed.

## Done, and the same in the TUI and the GUI

| Original feature | Here |
| --- | --- |
| Game tweaks (47 options, 4 presets) | Tweaks page, same INI keys as the original |
| Pip-Boy colors for three screens | Pip-Boy page, exact RGB |
| Bundled themes and `.f76theme` import | Themes page, plus your own themes |
| INI editor | INI editor page |
| Install from archive, folder or `.ba2` | Mods and Archives pages (zip, 7z, rar) |
| Enable, disable, load order, deploy | Mods page |
| Drag and drop load order | GUI drag handle on each row; the TUI uses keys to move, jump to the top or bottom, and group enabled mods |
| Virtual mod mode | Symlinks into `Data` (the original stages files instead) |
| Conflict detection and classification | Conflicts page: compares size and SHA-256, keeps identical copies on their own view, and has Make winner |
| Profiles with mods, order and tweaks | Profiles page |
| Mod groups | Groups page |
| Backups and restore | Backups page |
| Pack and extract BA2 files | Archives page |
| Previews | Archives page: textures (DDS, BC1-BC7 and common uncompressed formats) are drawn in the GUI and as half-block characters in the TUI, with a color/alpha switch; sounds (WAV, xWMA, FUZ voice files) play through mpv or ffplay; NIF meshes are drawn shaded with their textures (skeletons as bones) and can be turned and zoomed; HKX animations (spline-compressed tagfiles) play on the actor's textured body, or on their skeleton, with the actor's head added. Power armor frames are not added to posed bodies |
| BA2 text editor | Archives page: `e` on a text entry opens it in `$VISUAL`/`$EDITOR` (TUI), Edit opens a text box (GUI); saving repacks the archive after a backup |
| Config health at a glance | Dashboard health check, including deployment sync, INI archive lists and INI structure |
| Launch the game (Live or PTS) | `G` in the TUI, Launch game in the GUI: deploys if needed, then starts the branch the game folder belongs to through Steam |
| Add files to a mod, with rollback | `f` in the TUI, Files… and Folder… on each mod row in the GUI; replaced files are put back if anything fails |
| INI watcher | Tweaks and Pip-Boy pages re-read the INI files about once a second when another program changed them, keeping unsaved choices; saving never overwrites an outside edit |
| Quick stats and dashboard links | Dashboard quick stats from one shared list, each opening its page |
| Drag and drop import | GUI: drop folders, BA2s and archives onto the window; each is imported on its own |
| Export and import of the mod list | Mods page (`X`/`O` in the TUI, buttons in the GUI): a JSON list of names, order, enabled state, groups and INI lists, applied by name |
| Live and PTS branches | Dashboard branch switch (`b` in the TUI, a button in the GUI); each install keeps its own game folder, prefix and deployment |
| Activity log | Activity page (`A` in the TUI): deploys, imports, saves, profile loads, launches and branch switches, with failures, from one shared log |
| Settings page | Settings page (`o` in the TUI): game folder, prefix, 7-Zip program, deployment mode, file locations, emptying the Trash, pruning deployment backups, clearing the log, reset |
| Bundles | Bundles page (`B` in the TUI, `n` on Mods adds a mod): members merged in load order into one shared BA2 plus a textures BA2, rebuildable, extra files, dissolve back to loose |
| Config file merging | INI, JSON and TXT files are merged onto the game's own copy and onto each other in load order; `Fallout76Custom.ini`/`Fallout76Prefs.ini` snippets set keys in the prefix and are undone; files beside `Data` and in `Root/` go to the install folder |
| Languages | Language setting with the original's 11 translations for the text both apps share (page titles, tweaks, options, presets, Pip-Boy screens), from `locales/` (`tools/import-locales.py`); the rest of the interface is English |
| Vanilla file backup | Opt-in per mod (`w` in the TUI, a checkbox in the GUI): the game's file is backed up with the Steam build id and put back, except after a game update |

## Differences on purpose

- Virtual mode uses symlinks into `Data` (the original moves files in and out). A file the manager did not put there is only
  replaced when it is a config file (merged, with a backup) or the mod was allowed to replace game files (backed up with the build id).
- Live and PTS: the original swaps INI snapshots because on Windows both branches read one `Documents` folder. Under Proton each
  Steam app has its own prefix and INI files, so instead the manager keeps a separate install, prefix and deployment record per
  branch and swaps those.
- The GPU frame limiter (NVIDIA registry, Windows only), Xbox and Game Pass paths, and the self-updater do not apply on Linux.

## Not ported yet

Ordered by how much they would help.

| # | Feature | What the original does | Effort |
| --- | --- | --- | --- |
| 1 | Old HKX packfiles | Reads hk_2014 packfile HKX (from older modding tools). Fallout 76's first-person clips use `hkaLosslessCompressedAnimation`, which the original does not read either | S |
| 2 | Translation review | Everything but low-level file-format errors is translated into all eleven languages; the port's own translations (all but the tweak texts) want a review by native speakers | S |

## Suggested order

1. Packfile HKX (item 1) if mods turn out to ship them; a native-speaker review of the translations (item 2) whenever someone offers.
