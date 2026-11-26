# Comparison with the original F76Manager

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
| Config health at a glance | Dashboard health check, including deployment sync, INI archive lists and INI structure |
| Launch the game (Live or PTS) | `G` in the TUI, Launch game in the GUI: deploys if needed, then starts the branch the game folder belongs to through Steam |

## Differences on purpose

- Virtual mode uses symlinks and never overwrites a file the manager did not put there. The original moves files in and out and
  can replace vanilla files after backing them up.
- The GPU frame limiter (NVIDIA registry, Windows only), Xbox and Game Pass paths, and the self-updater do not apply on Linux.

## Gaps inside this port

- Several smaller flows are still written twice, once per interface: packing a mod into a BA2, importing a BA2, importing a
  folder, and moving a mod in the load order. They behave the same today but can drift.

## Not ported yet

Ordered by how much they would help.

| # | Feature | What the original does | Effort |
| --- | --- | --- | --- |
| 1 | Bundles | Merges the loose files of several mods into one shared BA2 (or keeps them loose), adds files to a bundle, and moves a mod into a bundle. The largest mod-manager feature we lack | L |
| 2 | Config file merging | When a mod ships INI, TXT or JSON snippets, merges them into the existing file instead of overwriting, and handles loose files that belong outside `Data` | M |
| 3 | Vanilla file backup | Lets a mod replace a vanilla file after backing it up with the Steam build id, and restores it later. We refuse instead | M |
| 4 | Add files to a mod | Adds files to an existing mod, with rollback | S |
| 5 | Export and import of the mod list | Saves the mod list with its metadata so it can be shared or restored | S to M |
| 6 | Live and PTS branches | Keeps separate INI snapshots for the Live and PTS branches and swaps them | S to M |
| 7 | INI watcher | Refreshes the tweak page when the INI files change outside the app. We re-read when a page opens | S |
| 8 | Activity log | A log viewer with the history of what the manager did. We only show the last message | S to M |
| 9 | Settings page | Paths, archive tool location, reset config, clear cache. We use flags, environment variables and the Dashboard | S to M |
| 10 | Quick stats and dashboard links | Counts and shortcuts on the Dashboard | S |
| 11 | Drag and drop import | Drop archives onto the window. Possible in the GUI only | S |
| 12 | BA2 text editor | Edits text files inside a BA2 and repacks it. We can extract and pack but have no edit flow | M |
| 13 | Previews | Shows textures (DDS), audio, meshes (NIF) and animations (HKX) from a BA2. Textures and audio are the realistic first steps | L |
| 14 | Languages | 11 translations besides English. The original's translations of the 47 tweak names and descriptions could be reused first | L |

## Suggested order

1. Move the flows that are still written twice (see Gaps inside this port) into the shared library.
2. Bundles (item 1), once the smaller items are done, since it is the biggest.
