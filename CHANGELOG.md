# Changelog

Newest version first. The version number in Cargo.toml and in the two man pages
is bumped together with every entry here.

## Unreleased

- Building or editing a BA2 stores sound, interface, strings, script and misc files uncompressed, as the game's own archives do. Before, every file was compressed, which can keep sounds from playing.
- GUI: the previous and next buttons beside **Find a mod by name**, and the arrow between a pack file and its destination, show their arrows. Before, they were empty boxes.
- The Bundles page and its keys (`B` in the TUI, `n` on Mods) are gone; packing loose mods into one shared BA2 moves to the standalone [B for Bundle](https://github.com/o1crimsor1o/b_for_bundle) app. Archive browsing, extraction, previews and the conflict browser stay. A bundle archive you already built stays in the library as an ordinary BA2 mod, and its member mods stay disabled until you turn them back on.

## 0.41.2

- TUI: Enter in the Mods page search keeps the typed text, and F3 / Shift+F3 jump to the next or previous matching mod, wrapping round. The notice names the mod and which match it is ("match 2 of 5").

## 0.41.1

- TUI: lists keep the selected row in the middle while scrolling, on every page, so the rows before and after it stay visible. Before, it sat on the bottom row.
- The Arch recipe clones over HTTPS, so building from GitHub no longer needs an SSH key.

## 0.41.0

- **Publish Mod Pack** is now **Save Mod Pack JSON…**. Manager reviews the pack and saves it as a JSON file, and Publisher opens that file to upload it. Manager no longer contacts Proton Drive or reads the `BRAHMIN_PACK_*` settings.

## 0.40.3

- A profile exported for the Publisher carries each mod's NSFW mark. Before, marked mods were published as safe.
- The export says which files are configs, so a mod update in the Downloader also keeps a player's edited `.xml`, `.cfg`, `.toml` and `.yaml` files, not only `.ini` and `.json`.
- Profile and mod pack exports stop at a file name that Windows cannot store and say which one it is. Before, the Publisher rejected the finished file.

## 0.40.2

- `make deb`, `make rpm` and `make aur` build Debian, Fedora and Arch packages of the committed checkout into `dist/`. The Arch recipe now fetches the release tag over SSH, since the repository is private.
- The app-menu and desktop icons and the README banner use the shared Brahmin family badge.
- The app name is spelled "B for Brahmin" everywhere, as in the rest of the family.
- Game settings can be edited on a standard Steam install, where the Steam folder is reached through a link.
- Starting while the mod library's drive is not mounted no longer removes every mod from the list.
- Animation previews refuse files that declare more frames than a preview can hold, instead of using up memory.

## 0.40.1

- Added simple first steps and pack-sharing instructions to the README and both Linux manuals.

## 0.40.0

- Preview what a pack publish will upload, reuse, or remove. The terminal Manager can save a pack draft and set which mods use shared files.

## 0.38.0 (2026-12-01)

- New default theme: Brahmin, the look shared by every B for Brahmin app (the bot,
  the mod downloader and B for Item Search). Aubergine panels, bone text, a pink
  selection bar with dark text, and box outlines that stand out at least 3:1 from
  the panels they sit on. If you never picked a theme you get Brahmin; a theme you
  picked stays. Classic and the other themes are still under Themes.
- The open section tab in the desktop app shows its name in the selection text color,
  so it stays readable on every theme.
- Page and section titles in the desktop app are title strips like the other B for
  Brahmin apps: a raised bar with an edge in the theme's primary color and the title
  in capitals.
- The terminal hints changed in 0.37.0 (Tab / Shift-Tab, full config, browse
  configs) are translated into every language again.

## 0.37.0

- Export a saved profile for the B-for-Brahmin publisher from the Profiles page.
  The export records enabled mods, their saved load order, and library paths.

## 0.36.3

- Renamed the app to B for brahmin. Launch it with `b-for-brahmin-tui` or
  `b-for-brahmin-gui`. Existing app data and exported mod lists still work.

## 0.36.2 (2026-11-27)

The rest of the code review: a module-by-module logic check, a dependency
audit, and a check that the TUI and the GUI behave alike.

### Fixed

- A deploy could replace an unreadable `Fallout76Custom.ini` (one with a
  non-UTF-8 byte, or one it lacked permission to read) with a file holding
  only the archive lists, losing every other setting. It now stops, says
  why, and leaves the file alone.
- The GUI's INI editor showed an unreadable INI as empty and could save over
  it. Both apps now open and save INI files through the same code, which
  refuses such a file.
- Switching between Live and PTS did not keep the game INI keys that mods
  set with each install, so a deploy on one tried to undo the other's and
  the original values could be lost.
- The TUI's INI editor could open a different `Fallout76Custom.ini` from the
  one deploy and the tweaks write, in a prefix with more than one
  `My Games` folder.
- Removing a mod left its permission to replace game files behind for any
  later mod of the same name.
- Moving the library to another drive made every copied mod look changed
  (copies now keep their file times), and the move from the oldest
  versions' `Mods` folder ignored the chosen library folder.
- The two apps started differently (the GUI did not renumber duplicate load
  order positions, and some failures stopped one but not the other); both
  now start through the same code.
- Updated `url` to 2.5.9 (RUSTSEC-2026-0592).

### Changed

- The TUI Backups page shows the total size of the backups, as the GUI does.

## 0.36.1 (2026-11-26)

Fixes from a review of the whole code base.

### Fixed

- A state file that cannot be read (damaged, edited by hand, or from a newer
  version) made both apps start with an empty state and then save it,
  forgetting every mod, profile and deployed file. They now refuse to start,
  say why, and leave the file alone; the GUI shows the reason in a dialog,
  since nobody sees its error output when it is started from a menu.
- Paths typed in the TUI now accept `~` for the home folder and pasted
  quotes: `~/fo76mods` used to be taken literally, so the library and
  downloads folder settings refused it.
- A panic in the TUI left the terminal in raw mode on the alternate screen;
  the terminal is now put back first.
- A DDS texture cut off inside its header could crash the preview instead of
  being reported.

### Removed

- A debugging helper left in the animation code.

## 0.36.0 (2026-11-26)

### Added

- The activity log keeps the specifics of each entry: the files a deploy
  added, updated or removed, what an undeploy removed, the mods a profile
  turned on or off, and the files attached to a mod (up to 40 per entry).
  The TUI shows the first three under each entry; the GUI folds them under
  "details".

### Fixed

- A deploy or undeploy no longer refuses to run when a mod rewrote one of
  its config files in place (Perk Loadout Manager does this with
  `perkloadoutmanager.ini`), which replaces the manager's link with the
  game's file. A file you detached is let go and left to the game; a file
  still attached keeps the settings the game saved (the previous library
  copy is backed up) and is linked again.

## 0.35.0 (2026-11-26)

### Added

- Profiles can be tied to Live or PTS (`b` on the TUI Profiles page, a list
  on each GUI profile row). Loading a profile, or launching with it, switches
  to its install first, so its mods are deployed there and that install
  starts.
- The Settings page is grouped (game install, Live, PTS, mods and deployment,
  interface, upkeep) and has PTS game folder and prefix rows, which can be set
  before the first switch, plus an Active install row that switches.
- The TUI Mods page is a table with the GUI's columns and a panel for the
  selected mod (source, INI list and alias, group, bundle, replace flag,
  attached files, and its folders and overrides after Enter).

### Changed

- The GUI theme list fills the page: it takes the window's height and a
  large share of its width, with bigger color swatches and full-width rows,
  instead of a small box in the top-left corner.

### Fixed

- Renaming a profile in the GUI: Rename only worked after typing the new name
  in the new-profile box, so it looked broken. It now edits the name on the
  profile's row. Renaming or deleting a profile also updates the remembered
  launch setup.
- A BA2 rewritten at the same size within one timestamp tick (as editing a
  text entry can do) could be read with the old archive's cached index. The
  cache is now keyed on the file's inode and change time too.

## 0.34.0 (2026-11-26)

### Added

- The mod library folder is a setting. New installs use `~/fo76mods`;
  existing ones keep their folder until moved, and the health check points
  at the setting. Moving moves every mod and rewrites the game's symlinks in
  place, so nothing needs deploying again.
- Attached config files: files in the library's `Data` folder (laid out like
  the game's) can be attached to a mod (`c` on the TUI Mods page, **Attach…**
  in the GUI). They are linked into the game while the mod is enabled and
  removed when it is disabled, and editing them needs no redeploy.
- Importing a package that contains BA2s splits it: each BA2 becomes an
  archive mod and the other files are attached to the main one. Before, such
  a package became a loose-file mod whose BA2 was never added to the INI
  lists.
- Config editing with checks: `e` in the TUI picker uses `$EDITOR`; the GUI
  has an editor with syntax colors. INI and JSON problems are listed by line,
  files with errors are not saved, and the old file is backed up.
- Launch setups: pick a profile (or the current setup) at launch; its mods,
  order and settings are loaded and deployed before the game starts.
- Backups: the health check shows their size and warns above 60 GB; several
  can be deleted at once (Space/M/D in the TUI, tick boxes in the GUI).
  The originals that undeploy puts back cannot be deleted there.

### Changed

- Removing a mod to the Trash also works when the library is on another
  drive.

### Removed

- The GitHub release workflow (it costs money); build and test locally.

## 0.33.1 (2026-11-26)

### Fixed

- In copy mode, a library file edited to the same size within the same
  timestamp tick as the last deploy (common on filesystems with coarse
  timestamps) was copied into the game with its old hash recorded, so the
  next deploy or restore refused it as "modified outside the manager". A
  file changed in the last few seconds is now always hashed again. This is
  also what made the 0.33.0 release build fail.

## 0.33.0 (2026-11-26)

### Added

- Game updates are noticed. The Steam build id is remembered at each deploy
  (per install, so Live and PTS stay apart); when Steam has updated the game
  since, both apps say so at startup and the health check warns until the
  next deploy. The GUI Dashboard offers **Deploy now**.
- A downloads folder (Settings). New `.zip`, `.7z`, `.rar` and `.ba2` files
  in it are offered for import on the Dashboard and the Mods page (`I`
  imports and `K` skips them in the TUI; buttons in the GUI). Handled files
  are remembered by name, size and date.
- Mod details: `Enter` on the TUI Mods page, or clicking a mod's name in the
  GUI, shows its files by top folder, its size, the game files it would
  replace and which enabled mods it overrides or is overridden by.
- `f76manager-tui --check` runs the full health check, prints it and exits
  with status 1 on errors, for scripts.
- Posed bodies get their head: the matching head mesh of the actor (the
  same kind, gender and age, not a replacement or gib part) is added and
  follows the animation, so Scorched and feral ghouls are no longer
  headless.
- The version and logo on the Settings page of both apps.
- Releases: a GitHub workflow builds both programs on each `vX.Y.Z` tag and
  attaches an install-prefix tarball with its checksum; an AUR `PKGBUILD` is
  in `packaging/aur/`.

### Fixed

- A game file a mod replaces is now always deployed as a copy, even in
  symlink mode. Before, a Steam update or "verify files" rewriting it in
  place could have written through the link into the mod's file in the
  library.
- The health check warns when a library file linked into the game changed
  since it was deployed (something wrote through the link).

## 0.32.0 (2026-11-26)

### Added

- The TUI Dashboard's health check box shows the app's logo (the GUI's
  gear and 76 icon) in its bottom-right corner, drawn in half blocks. It
  shrinks or steps aside when the list would run underneath it.
- `make tui` and `make gui` build and install only one program; `make
  install` still installs both.

## 0.31.0 (2026-11-26)

### Changed

- Opening an archive on the Archives page (and checking or importing a BA2)
  reads only its header, record table and name table instead of the whole
  file. The game's 3 GiB mesh archive lists in milliseconds, and archives
  with more than 100,000 entries, such as `Voices.ba2` (208,843), can now be
  opened at all.
- Both entry lists draw only the rows on screen, so huge archives scroll
  smoothly. The TUI adds `PgUp`/`PgDn` (twenty entries), `Home` and `End`.

## 0.30.0 (2026-11-26)

### Added

- Animations play on the actor's body. The body mesh is found under
  `meshes/actors/<actor>/` (in the archive, the library and the game's mesh
  archives), ranked by name like the original F76Manager does and accepted
  when its skin bones match the skeleton, then drawn textured with each
  vertex following its bones. Helper bones such as `Neck_skin` follow their
  skeleton bone, through the actor's `skeleton.nif` when needed, and each
  shape uses its own skin transforms, so bodies stored in their own space
  (as the human ones are) pose correctly. Against a sample of the game's
  actor animations, 60 of 78 were posed on a body; the rest (mostly power
  armor) still play as bones. Heads are separate meshes in the game and are
  not added.

## 0.29.0 (2026-11-26)

### Added

- Textured mesh previews. Each shape of a `.nif` is drawn with its diffuse
  texture: its material (`.bgsm`/`.bgem`, following template materials) or
  texture set names it, and it is looked up in the mesh's archive, the
  `- Textures.ba2` next to it, the other archives in the mod library, the
  game's loose `Data` and the game's archives. The caption says how many
  shapes were textured. Against a sample of the game's meshes, 263 of 278
  shapes found their texture.

### Changed

- Reading one entry from a BA2 no longer loads the whole archive: only the
  header, records and name table are read (and cached), then the entry
  itself. Previews from the game's 4 GiB archives are now quick, and finding
  a texture across every game archive takes a fraction of a second.

## 0.28.0 (2026-11-26)

### Added

- The rest of the manager speaks the chosen language too: health check
  findings, Dashboard stats, Settings labels, hints and results, page
  descriptions, the mod ordering buttons and their messages, profile
  actions, conflict labels, and the results of deploys, imports, bundles,
  BA2 edits, Trash moves, mod lists, launches and branch switches. Only
  low-level file-format errors (inside BA2, NIF or HKX files) stay English.
  File names the manager creates (`- Bundle.ba2`, `- Extracted`, default
  profile names) stay English on purpose.

### Changed

- Counts in messages read "2 item(s)" instead of choosing between "item" and
  "items", so every language gets one whole sentence to translate.
- After choosing a language, its confirmation is shown in that language.

## 0.27.0 (2026-11-26)

### Added

- The TUI and the GUI are translated into all eleven languages: pages,
  buttons, column headings, hints, prompts, the `?` key help and the status
  messages the interfaces write. These translations were written for this
  port (the tweak texts still come from the original F76Manager) and have
  not been reviewed by native speakers yet. Messages that come from the
  shared library, such as health check findings, Settings hints and the
  results of deploys and imports, are still English.
- `tr!("...")` marks interface text; `locales/ui/<code>.json` holds the
  translations, and a test fails when any text lacks a translation in any
  language or a translation drops a placeholder. `tools/ui-texts.py`,
  `tools/merge-ui-translations.py` and `tools/wrap-ui-strings.py` help
  maintain them. Another test checks that every character of the
  translations exists in the GUI's fonts.

## 0.26.1 (2026-11-26)

### Fixed

- The TUI gets the same protection as the GUI against unreadable theme
  colors: text, muted text, highlights, warnings, errors and selected rows
  that a theme would make hard to read are drawn in black or white instead.
  The check lives in the shared theme code, with a test over every built-in
  theme and a deliberately broken one.

## 0.26.0 (2026-11-26)

### Added

- An app icon: a vault-door cog with "76" (`share/icons`, SVG and PNG
  sizes). The window carries it, the desktop entry names it, and
  `make install` puts it in the hicolor icon theme. The window's app id now
  matches the desktop entry, so Wayland desktops show the icon instead of a
  generic one.

### Changed

- Larger text in the GUI, about a fifth bigger than before.

### Fixed

- Black text on a black background in the GUI. Bold text (Dashboard
  headings and values, among others) used a theme's text-on-primary color,
  which is black in themes with a bright primary color. Pressed buttons and
  bold text now use the theme's text color, and every text color the GUI
  draws (text, bold, faint, warnings, errors, links, health findings,
  selected items) falls back to black or white when a theme, built in or
  your own, would make it hard to read. A test checks every built-in theme.
- The move up and move down buttons on each mod row, the drag handle and
  the Pip-Boy preview bars showed empty boxes: their symbols are not in the
  GUI's fonts. They use symbols the fonts have, and a test checks every
  symbol the GUI shows.

## 0.25.0 (2026-11-26)

### Added

- Animation previews on the Archives page. An `.hkx` animation (a Havok
  tagfile with a spline-compressed clip, as Fallout 76 ships them) plays in
  a loop on its skeleton, drawn as bones. When the clip has no skeleton of
  its own, the actor's `characterassets/skeleton.hkx` is looked up in the
  same archive, the game's `Data` folder and its animation archives;
  first-person clips use the first-person skeleton and human-based actors
  the human one. A skeleton file shows its rest pose. The TUI pauses with
  `Space` and turns the view with the mesh keys; the GUI has Pause and turns
  the view by dragging. Behavior graphs, character and project files, older
  packfiles and Havok's lossless-compressed clips are named instead of
  played. The reader is a port of the original F76Manager's.

## 0.24.0 (2026-11-26)

### Added

- Mesh previews on the Archives page. Previewing a `.nif` reads its shapes
  (`BSTriShape`, `BSSubIndexTriShape`, `BSMeshLODTriShape`,
  `BSDynamicTriShape`, placed by their nodes) and draws them shaded; a NIF
  with no shapes, such as a skeleton, is drawn as its bones. The GUI turns
  the mesh when you drag it and zooms with the scroll wheel; the TUI turns
  it with `H`/`L`, tilts it with `J`/`K`, zooms with `+`/`-` and resets with
  `z`. Textures on the mesh and skinning are not shown. The reader is a port
  of the original F76Manager's.

## 0.23.0 (2026-11-26)

### Added

- Languages. A Language setting (Settings page, both interfaces) picks
  German, Spanish, French, Italian, Japanese, Korean, Polish, Portuguese
  (Brazil), Russian, Simplified or Traditional Chinese, or follows the
  system (`LC_ALL`, `LC_MESSAGES`, `LANG`). The translations are the
  original F76Manager's, for the text both apps share: page titles, the
  tweak names, descriptions, warnings and option values, the tweak
  categories and presets, and the Pip-Boy screens and color presets. The
  rest of the interface stays in English, and so do the two tweak texts
  where the original gives Windows-only advice. The GUI loads a system CJK
  font through `fc-match` for Japanese, Korean and Chinese.

## 0.22.0 (2026-11-26)

### Added

- Texture and sound previews on the Archives page. `p` in the TUI, or the
  Preview and Play buttons in the GUI, show a `.dds` texture (BC1 to BC7 and
  the common uncompressed formats; first face of a cubemap, and a smaller mip
  level for textures over 2048 pixels) or play a `.wav`, `.xwm` or `.fuz`
  sound. The GUI draws the texture at full size; the TUI draws it with
  half-block characters, two pixels per cell. Both switch between the colors
  and the alpha channel (`a` in the TUI). Sounds play through `mpv` or
  `ffplay` (WAV also through `pw-play`, `paplay` or `aplay`); `s` or Stop
  ends them. Meshes and animations are not previewed.

## 0.21.0 (2026-11-26)

### Added

- BA2 text editor. On the Archives page, `e` in the TUI opens the selected
  text entry of an archive (`.ini`, `.json`, `.xml`, `.txt` and similar, up
  to 4 MiB of UTF-8) in `$VISUAL` or `$EDITOR`; in the GUI an Edit button
  beside each text entry opens it in a text box with Save and Cancel. Saving
  a change repacks the archive in the library. The old archive is kept under
  `Backups/ba2-edit-*`, the entry keeps its line endings, and a deploy is
  queued when the mod is enabled. Archives that hold both general files and
  textures are refused, since a repack would split them; extract those
  instead.

## 0.20.0 (2026-11-25)

### Added

- Vanilla file backup. A mod can be allowed to replace files the game
  shipped: `w` on the TUI Mods page, or the may replace checkbox on a GUI mod
  row. Deploying then backs the game's file up first, tagged with the Steam
  build id, and puts it back when the mod is disabled or you undeploy.
  Without the permission, deploy still refuses, and now says how to allow it.
- After a game update the old backup is not put back, because it would
  downgrade the file; the status line says to verify the game files in
  Steam. If the update put the game's own file back over the mod's, the next
  deploy takes the new file as the original instead of refusing.

## 0.19.0 (2026-11-25)

### Added

- Config file merging. An `.ini`, `.json` or `.txt` file a mod ships is
  merged instead of replaced when the game already has a file there that the
  manager did not put there (before, deploy refused), or when several enabled
  mods ship it (before, the last one won). The game's own file, or the first
  mod's, is the base and each mod is layered on in load order: INI keys are
  set, JSON objects merged key by key, and text files gain the lines they
  lack. The game's own file is backed up and put back on undeploy or when the
  mod is disabled. A merged file in step is not reported as needing a deploy,
  and the Conflicts page shows these files as merged with no winner to pick.
- Game INI snippets. `Fallout76Custom.ini` or `Fallout76Prefs.ini` at the top
  of a mod sets its keys in the prefix's real INI files (with a backup)
  instead of being copied into `Data`. Each key's previous value is kept, so
  disabling the mod or undeploying puts it back; a key changed by hand since
  is left alone. The archive-list keys cannot be set this way.
- Files outside `Data`. Files next to a mod's `Data` folder, and a `Root`
  folder in a mod without one, go to the game's install folder (readme-type
  files are left out). They are tracked like every other deployed file and
  never replace a file the manager did not put there.

## 0.18.0 (2026-11-25)

### Added

- Bundles: several loose-file mods packed into one shared BA2, the largest
  feature of the original app that was still missing. A new Bundles page
  (`B` in the TUI) lists them; `n` on the TUI Mods page or the GUI Bundles
  page puts a mod into one.
  - Building merges the members in load order (a later member wins a file
    two of them have, matched without letter case) and packs the result into
    `<name> - Bundle.ba2`, plus `<name> - Bundle - Textures.ba2` when there
    are textures. The archives join the mod list and the members are
    disabled, so a deploy puts only the archive in the game folder.
  - Rebuilding replaces the archives in place and keeps their load order. A
    build that fails leaves the previous archives and the mod list as they
    were, and leaves no staging files behind.
  - Files added to a bundle go into its own `<name> - Extra files` member.
  - Dissolving moves the archives to the Trash and enables the members again.
  - Changing a member marks the bundle as needing a rebuild. Moving a member
    to the Trash takes it out of its bundle. The health check warns about
    stale bundles, members missing from the library, and members enabled next
    to their built bundle (their files would be deployed twice).

## 0.17.0 (2026-11-25)

### Added

- Settings page (`o` in the TUI). It sets the game folder, the Proton/Wine
  prefix and the 7-Zip program used for .7z and .rar imports (blank finds it
  on `PATH` as before), detects the paths again, switches the deployment
  mode, and lists where the manager keeps its files. Upkeep, each asked
  first: empty the Trash, remove all but the 10 newest deployment backups
  (INI backups are already capped and are not touched), clear the activity
  log, and reset the settings (paths detected again, symlinks, the default
  theme, 7-Zip from `PATH`; mods, groups and profiles are kept). Every change
  is logged. Both interfaces show the same list from `settings.rs`.

### Changed

- The game folder and prefix are checked when chosen, and cannot change while
  files are deployed, because the manager would lose track of the files in
  the old game folder and the aliases in the old INI lists. This also applies
  to the folder pickers on the GUI Dashboard, which used to accept any folder.
  Undeploy first, or use the Live/PTS switch.

## 0.16.0 (2026-11-25)

### Added

- Activity log. A new Activity page (`A` in the TUI) lists what the manager
  did, newest first, with the time (UTC), whether it worked and the message
  the status bar showed. It covers deploys, undeploys, imports, Trash moves,
  BA2 extraction and building, adding files, backup restores, tweak, Pip-Boy
  and INI saves, profile actions, mod list imports, launches and branch
  switches, including the ones that failed. The operations in the shared
  library log themselves, so both interfaces record the same things. The log
  is `activity.jsonl` next to the state file, trimmed to the newest 1000
  entries, and a log that cannot be written never stops an operation.

## 0.15.0 (2026-11-25)

### Added

- Live and PTS branches. `b` on the TUI Dashboard and a Switch to PTS / Live
  button on the GUI Dashboard switch between the two installs. Each branch
  keeps its own game folder, Proton prefix, deployed files and INI archive
  aliases, so deploying into one never loses track of the other. The first
  switch finds the other install and its prefix through Steam. The mod
  library, load order, groups and profiles are shared. A deploy is queued when
  the enabled mods no longer match what is in the install you switch to. The
  original app swaps INI snapshots instead; that is not needed under Proton,
  where each branch already has its own prefix and INI files.

### Fixed

- Game discovery missed the Live install when Steam put it in
  `steamapps/common/Fallout76` (the folder name Steam uses), especially when
  an empty `Fallout 76` folder was also there. Discovery now reads the Steam
  app manifest to find the real install folder and its prefix, and also tries
  `Fallout76` without a manifest.

## 0.14.0 (2026-11-25)

### Added

- Export and import of the mod list. `X` and `O` on the TUI Mods page, and
  Export mod list… and Import mod list… in the GUI, save and apply a JSON
  file with every mod's name, kind (loose or BA2), size, enabled state, load
  order, group and INI list, plus the group names. It holds no mod files, so
  it is small enough to share. Importing matches mods by name (ignoring
  case): the ones in your library get the list's order and settings, the
  ones the list does not name are disabled and placed after them, and the
  status bar names the ones you still need to get. Files that are not mod
  lists, or come from a newer version, are refused. A failed save leaves the
  library as it was.

## 0.13.0 (2026-11-25)

### Added

- Drag and drop import in the GUI. Drop mod folders, `.ba2` files and
  ZIP/7z/RAR archives from a file manager onto the window to import them. A
  hint covers the window while files are dragged over it. Each dropped item
  is imported on its own, so one that fails (an unsupported file, a name
  already in the library) does not stop the others, and the status bar says
  which ones were not imported and why. The Mods page opens afterwards.
- The import-by-kind logic is shared (`library::import_any` and
  `library::import_paths`). Drag and drop is recorded as GUI-only in
  `features.rs`, since the TUI imports the same kinds with `i`, `a` and `b`.

## 0.12.0 (2026-11-25)

### Added

- Quick stats on the Dashboard: mods enabled out of the total (with loose
  and BA2 counts), enabled BA2s per INI list, deployed files and whether a
  deploy is queued, groups, profiles and the health check's errors and
  warnings. A queued deploy or a health error is highlighted. Each stat opens
  its page: the GUI has a button on each, and the TUI shows the page's key in
  brackets.
- Both Dashboards get the stats from one shared list (`stats.rs`), so they
  show the same thing. Before, each Dashboard showed its own counts.

### Changed

- The mod size helpers are shared in `library.rs` instead of being copied
  into each interface.

## 0.11.0 (2026-11-25)

### Added

- INI watcher. While the Tweaks or Pip-Boy page is open, both interfaces
  check `Fallout76Custom.ini` and `Fallout76Prefs.ini` about once a second
  (by size and modification time). When another program changed them, the
  page reads them again and says so, and your unsaved choices still apply on
  top; a choice that now matches the file is dropped. Writing the same text
  again is not reported.

### Fixed

- Saving tweaks or Pip-Boy colors could overwrite an edit another program
  made to the INI files after the page was opened. Saving now reads such an
  edit first and keeps it. Unsaved direct INI edits (the archive registration
  in the Mods and archives tweaks) cannot be carried over, so in that case
  saving is refused until they are discarded.

## 0.10.0 (2026-11-25)

### Added

- Add files to a mod. `f` on the TUI Mods page, and Files… and Folder…
  buttons on each loose-file mod row in the GUI, copy a file, several files or
  a folder's files into an existing mod. They can go into a folder inside the
  mod (`path|Meshes/Rocks` in the TUI, the text field above the list in the
  GUI). An existing file is replaced, using its existing spelling when only
  the letter case differs, so the mod never holds two names for one game
  path. Everything is staged first, and if any file fails the mod is put back
  exactly as it was. Adding to an enabled mod queues a deploy.

## 0.9.1 (2026-11-25)

### Fixed

- Extracting a BA2 in the TUI dropped the archive's top folder when every
  file sat under one folder (for example a texture archive whose paths all
  start with `textures/`). The extracted mod then deployed its files to the
  wrong place in `Data`. Extraction now keeps every path exactly as stored,
  as the GUI already did.
- Importing a folder in the TUI copied straight into the library, so a failed
  copy left a half-copied mod behind, and symlinks inside the folder were
  silently skipped. It now copies into a hidden staging folder first and
  refuses symlinks, as the GUI did.
- New mods in the GUI were placed after the number of mods instead of after
  the highest load order, which could give two mods the same position.
- Moving a mod to the Trash in the GUI now makes the same checks as the TUI
  (no deployed files may still belong to it) and re-numbers deployed BA2
  aliases afterwards. The TUI now closes the gap in the load order, as the
  GUI did.
- A mod imported, extracted or packed in either interface now marks the
  deployment as queued, so the Deploy button and the health check show that
  a deploy is needed.

### Changed

- Importing a folder, a ZIP/7z/RAR or a BA2, extracting a BA2, packing a mod
  into BA2s and moving a mod to the Trash now live once, in the shared
  library (`library.rs`). Both interfaces call it, so they can no longer
  drift apart. A failed save takes the new mod back out again.
- Packed BA2s are named after the mod's name in both interfaces and join the
  source mod's group.

## 0.9.0 (2026-11-25)

### Added

- Launch the game. `G` in the TUI and a Launch game button at the top of the
  GUI deploy whatever is queued and then start Fallout 76 through Steam, as the
  original app does. The deploy is skipped when the game folder already matches
  the enabled mods, and the game is not started when the deploy fails.
- Live or PTS is chosen from the Steam app manifest (`appmanifest_1151340.acf`
  or `appmanifest_1836200.acf`) whose install folder is the configured game
  folder, so the branch that starts is the one that was just deployed into.
  Installs outside a Steam library are refused with a message.
- The launch logic lives in the shared library (`launch.rs`), so both
  interfaces behave the same. The program that is run is passed in, so the
  tests never start Steam.

### Fixed

- The TUI worked out the mod library folder from the real user data folder
  instead of the folder holding the state file, as the GUI does. Tests that
  imported a mod through the TUI could write into the real library.
- All Clippy warnings.

### Removed

- `patch/f76manager-0.7.0.patch` and the stale root `UPSTREAM.md`; git history
  and `docs/UPSTREAM.md` replace them.

## 0.8.0 (2026-11-25)

### Added

- Conflict classification. The Conflicts page now compares what each mod really
  ships instead of only the path. Files are compared by size first and by
  SHA-256 only when the sizes match, so a big texture pack with many real
  differences does not get read in full. Each overlap is marked Differs,
  Identical or Unknown. This works for loose files, for files inside BA2
  archives, and for a loose file against the same file inside an archive.
- A second view on the Conflicts page for identical copies. When two mods ship
  the exact same file, load order does not matter, so those no longer count as
  conflicts. The Differs view shows what needs a look, and the Identical view
  shows the harmless ones. The TUI switches with `v`, the GUI has two tabs with
  counts.
- Make winner. When load order decides an overlap, you can pick one of the mods
  that is not winning and move it below the others. In the TUI use `h` and `l`
  to pick the mod and `w` (or Enter) to apply. In the GUI press Make winner next
  to the mod. The change is saved, the page scans again, and a deploy is queued.
  It only moves the one mod, and it does nothing if the mod already loads last.
  Moving a mod can change who wins other overlaps it shares, and the page says so.
- Overlaps that cannot be compared are shown as Unknown and stay on the Differs
  view. The case today is a texture inside a BA2 against a loose `.dds`, which
  the archive stores in chunks.

### Changed

- The Dashboard health check no longer warns when every overlap is identical. It
  says how many are harmless. When there are real conflicts it reports how many
  differ and how many more are identical.
- Overlaps inside BA2 archives and between archives and loose files have no
  winner to pick, because the game decides there. They show no Make winner.
- The TUI and the GUI now share one type for the Conflicts page (tabs, selected
  row, chosen mod, make winner), so they behave the same and cannot drift.

### Fixed

- Two mods shipping the same file were always reported as a conflict, even when
  the files were byte for byte the same.

### Tests

- 19 new tests: size and hash classification, groups where only one copy
  differs, archive contents, loose file against archive, texture archives,
  unknown results, the make winner reorder and its edge cases, the shared
  Conflicts page logic, the health message, and one test each for the TUI and
  the GUI that run the whole flow including saving the state file.

## 0.7.1 (2026-11-25)

### Added

- A `.gitignore`. The project had none, so `git add -A` would have tried to
  commit the whole `target/` build folder, which is several gigabytes. It now
  ignores `target/`, editor and operating system files, and patch leftovers.
  `Cargo.lock` is kept in the repository on purpose, since this is an
  application and not a library.

## 0.7.0 (2026-11-25)

### Added

- A way to move all enabled mods to the top while keeping their order. Uncheck a
  mod, press it, and the enabled mods become one continuous run again with the
  disabled ones following in their own order. It does not change which mod wins
  any conflict, because the enabled mods stay in the same order relative to each
  other. In the TUI it is the `e` key. In the GUI it is the "Enabled mods to
  top" button.
- A way to jump a mod to the very top or very bottom of the whole list in one
  step. In the TUI these are `{` and `}`, next to the existing `[` and `]` that
  move one step. In the GUI each row has Top and End buttons next to the arrows.
- Drag and drop in the GUI. Every mod row has a handle at its start. Drag it and
  drop it anywhere in the list. A line shows where it will land and a label
  shows the load order it will get. The list scrolls when you drag near its top
  or bottom, Escape cancels, and dropping a mod where it already is changes
  nothing.
- The messages say what top and bottom mean: the top loads first and has the
  lowest priority, and the bottom loads last and wins conflicts.

### Changed

- All reordering now lives in one shared module that both interfaces use. The TUI
  and the GUI each had their own code for moving one step. Both call the same
  functions now and queue a deployment only when the order really changed.
- The GUI no longer swaps neighbors while it is still drawing the list. Rows
  record what was asked for and the change is applied once afterwards.
- A reorder that fails no longer ends the TUI session. The error is shown in the
  status line.
- The Mods page title in the TUI was a single very long line that was cut off at
  the edge of the terminal, so several key hints were never visible (the new
  keys, and the older `d deploy` and `u undeploy`). The title is shorter and the
  key hints are on the bottom border, most important first.
- `GuiApp::new` now builds the app through a separate `with_state` function that
  does not touch the user's data folder. This is what makes the GUI testable.

### Tests

- 281 tests, up from 257. The shared ordering code has 12 of its own, including
  one showing that moving the enabled mods to the top never changes which mod
  wins a conflict.
- The drag and drop is tested through the real GUI code. The tests run the Mods
  page without a display and send it synthetic mouse events (press on a handle,
  drag, release), checking a drop in the middle, at the top and bottom ends, back
  on the same spot, and a cancel with Escape. Breaking the drop position math on
  purpose makes them fail.

## 0.6.0 (2026-11-24)

### Added

- The GUI Dashboard now has the health check. Only the TUI had one before. It
  lists the same findings, colored from the active theme, with a Refresh button
  and an Open button on each finding that has a page where it is fixed.
- A deployment sync check. It does a dry run of the next deploy and says how
  many files it would add, remove or update, including files whose library
  source changed, files whose spelling changed, and files deployed in the other
  mode (symlink or copy). You can see that a deploy is needed before running one.
- An INI archive lists check. It compares `sResourceIndexFileList` and
  `sResourceArchive2List` with the aliases the enabled archives need, and warns
  about aliases that are missing and about aliases left over from mods that are
  no longer enabled. Library file names listed directly are mentioned as a note.
- An INI structure check for the mistakes that make this manager's edits not
  apply: a section or key that appears twice (only the first one is edited), a
  section header with no closing bracket, lines before the first section, lines
  that are not key=value, and a file that is not valid UTF-8.
- `deploy::preview`, the dry run behind the sync check.

### Changed

- All health checks moved into the shared library. The TUI had about 110 lines
  of them and the GUI had none. Both interfaces now show the same findings, and
  each finding names the page it belongs to. The TUI used a fixed list of
  finding titles to decide where Enter goes.
- After a deploy, undeploy, backup restore or profile load, a quick check runs
  by itself so the findings do not go stale. It skips re-reading every BA2 and
  the conflict scan. The full check runs at startup and from the refresh key or
  button.
- The TUI health list uses the theme's success, warning and error colors
  instead of fixed green, yellow and red.
- The INI files finding no longer claims it could not locate the Documents
  folder. It says no INI files exist yet and where they will be created.
- Health text uses a plain hyphen where it used a long dash.

### Fixed

- An INI file that was not valid UTF-8 (for example a comment saved as Latin-1)
  loaded as empty. Saving a tweak would then have rewritten the whole file from
  nothing, keeping only the changed keys. Such a file is now never rewritten:
  saving is refused with a message, and the health check reports it.

### Tests

- 257 tests, up from 226. The health check had no tests of its own. There are
  now 20 for it, covering each check's good and bad cases, the quick and full
  scans, and the INI problem detector, plus tests for the dry run, the data-loss
  guard, and the TUI Dashboard, Enter navigation and automatic refresh.

## 0.5.0 (2026-11-21)

### Changed

- Deploying, undeploying, listing and restoring backups, conflict analysis and
  copying folders into the library now live in one shared module. The TUI and
  the GUI each had their own copy of about 800 lines of this code, written
  slightly differently. Both now call the same functions and show the same
  messages. The TUI's `main.rs` went from 1929 to 1704 lines and the GUI from
  1230 to 991.
- Files are installed in a fixed order, so two deploys of the same setup do the
  same thing in the same sequence.
- INI backups now appear on the Backups page of the TUI even when no prefix is
  set. Restoring one then asks you to set the prefix. Before, they were hidden.
- A deployed file that was edited by hand now always produces the same clear
  "modified outside the manager" message. One of the two checks gave a vaguer
  one.

### Fixed

- In the GUI, renaming a mod file so that only its letter case changed left the
  old file behind in the game folder, untracked. The TUI cleaned it up. Both do
  now.
- On a filesystem that ignores letter case, the same cleanup would have deleted
  the file it had just installed, because both spellings are one file. The old
  path is now only removed when it is a different file.
- In the GUI, a failure to write the state file after a deploy, undeploy or
  restore was ignored. It is now reported, as it already was in the TUI.
- The GUI did not report which mods overwrote each other during a deploy. It
  does now.
- Restoring an INI backup in the GUI only looked in three hard-coded Wine user
  folders. It uses the same lookup as everything else now.
- A deploy that fails partway now has a test proving it puts back every file it
  touched, in both symlink and copy mode.

### Added

- `docs/UPSTREAM.md`, a comparison of the original F76Manager with this port. It
  lists what is done, what is different on purpose, what is still missing and a
  rough effort for each. It also records a parity gap found in this port: the
  Dashboard health check exists only in the TUI.

### Tests

- 226 tests, up from 189. The deploy code had no full-flow tests before. There
  are now 38 for it, covering symlink and copy mode, load order conflicts, BA2
  aliases and the INI lists, refusing to touch files the manager does not own,
  hand-edited files, case-only renames, rollback after an injected failure,
  undeploy, listing and restoring backups, and conflict analysis.

## 0.4.0 (2026-11-21)

### Added

- Profiles now save game settings as well as mods, like the original F76Manager.
  A profile stores the enabled mods, their load order, and the tweak and
  Pip-Boy values that are set in your INI files. Loading it writes those values
  back, changing only what differs and backing the INI files up first.
- Only options that were set when the profile was saved are stored. Options a
  profile does not list are left alone when it loads, so a profile never writes
  a value you did not choose.
- Profile actions that were missing from both interfaces: name a profile when
  saving it, update an existing profile from the current setup, rename, delete
  (after a confirmation), and load only the mods and load order without
  touching the INI files.
- After a profile loads, the load report says how many tweaks and colors were
  written, which saved mods no longer exist, and anything it had to skip, such
  as a tweak option that has since been removed.

### Changed

- Profile logic is shared. Both interfaces call one `perform` function and show
  the same messages, and both build their controls from one list of profile
  actions, so a new action does not compile until the TUI and the GUI handle it.
- Loading a profile redeploys when enabled BA2 mods changed. In the TUI, a
  deploy that fails during a profile load is now shown in the status line.
  Before, that error could end the whole session.
- Loading a profile that changes the INI discards any open tweak or Pip-Boy
  editor, so they cannot hold stale values.
- The TUI profile keys are `s` save, `u` update, `r` rename, `l` load, `m` mods
  only and `D` delete. `s` and `l` keep their old meaning.
- Profiles saved by older versions load as before. The new settings field is
  only written for profiles that have settings.

### Fixed

- Loading a profile in the TUI did not restore the saved load order. It sorted
  the mods by the profile's order and then sorted them again by their current
  load order numbers, which undid it. The GUI did this correctly.
- The TUI could only name profiles "Profile N". Profiles can now be named in
  both interfaces.

### Tests

- 189 tests, up from 164. New coverage includes saving and loading settings,
  switching between two profiles, load order restoration, missing mods, skipped
  settings, applying the same profile twice, and the full TUI flow against real
  INI files.

## 0.3.0 (2026-11-21)

### Added

- A Tweaks page in both the TUI and the GUI with the performance, graphics and
  network options from the original F76Manager: 47 options, each writing the
  same INI keys the original writes and detected the same way when the page
  opens. There are four presets (Vanilla+, Performance, Ultra, Potato PC).
  Changes are staged and only written when you save, only the options you
  changed are written, and the INI files are backed up first.
- A Mods and archives group on the Tweaks page with loose-file support as a
  real on/off option, plus buttons to register the enabled BA2 aliases in
  either archive list. This replaces the three-item Presets page the TUI had.
- True RGB Pip-Boy colors for the Pip-Boy, Quick-Boy and Power Armor screens,
  stored in both INI files. The GUI has 0 to 255 sliders with gradient bars, a
  color picker, hex entry, presets and a sync-all option. The TUI has the same
  three channels as keyboard-driven bars with hex entry. It does work in a
  terminal: the preview uses exact 24-bit color when the terminal advertises
  it and falls back to the closest of 256 colors otherwise.
- Themes in the GUI, which had none. There are twelve color roles, a color
  picker for each with a live preview, and your own themes are saved as JSON
  files next to the state file. Themes can be imported from the original app's
  `.f76theme` packages or from `.json` files. A warning appears when a theme's
  text would be hard to read.
- The TUI now uses the same theme list: the six it always had, the four from the
  original app, and your own. Pressing `t` opens a Themes page where you can
  choose, import, copy, edit (as `role=#hex`) and delete themes. `Tab` and
  `Shift-Tab` step through every page.
- Backups of the INI files are now limited to the newest 50 per file.

### Changed

- Both interfaces take their pages from one shared list in `features.rs` and
  match on it with no fallback arm, so adding a page no longer compiles until
  the TUI and the GUI both handle it. Anything one interface deliberately lacks
  has to be listed with a reason. Option, color and theme logic lives in the
  library, and the interfaces only draw it.
- The TUI's `t` key no longer cycles themes. It opens the Themes page.
- The Pip-Boy page no longer uses the 16-color ANSI palette.
- Old state files keep their theme. A new `theme_id` setting is used when
  present, and the old `theme` value is the fallback.
- The GUI now finds `Fallout76Custom.ini` the same way as the TUI. It used to
  check three hard-coded Wine user names.
- The GUI saves its state file atomically, as the TUI already did, and the TUI
  now creates the state folder if it is missing.
- The INI editors in both interfaces and the Pip-Boy and Tweaks pages write
  through the same atomic, fsynced write.
- Prefix and game discovery can be given a home folder and environment, which
  is what made it possible to test it.
- A new `Kind::Range` step lets the TUI move sliders in sensible amounts, for
  example 1000 at a time for tree distance.

### Fixed

- Backups made while syncing the archive lists were named without `.bak`, so
  they never showed up on the Backups pages and could not be restored from
  them. They use the normal name now, and older ones are renamed the first time
  backups are pruned.
- Water quality "Medium" read back as "Low" in the original app, because both
  levels write the same two values it checked. It now looks at the refractions
  key, which differs.
- Turning Depth of Field back on only cleaned the zeroed blur values out of
  Custom.ini in the original app, so Prefs.ini kept them and the effect stayed
  off. They are now removed from both files.
- The FOV options did nothing unless the key already existed in Custom.ini.
  They now write the key.
- Pip-Boy colors used to be written to Prefs.ini only, where Custom.ini could
  silently override them. They go to both files.
- The `sResourceIndexFileList` character count looked at that key in any
  section. It now only counts it inside `[Archive]`.
- A missing key was added after the blank lines at the end of its section
  instead of before them.
- The Tweaks header in the TUI was one line too short and hid the unsaved
  changes line.

### Tests

- 164 tests, up from 67. New coverage includes a round trip of every value of
  every tweak, the INI backup and pruning rules, theme parsing, import and
  contrast, Pip-Boy float precision for all 256 values, discovery with a fake
  home, and TUI flows driven through real INI files, including rendering every
  page at several terminal sizes.

## 0.2.0 (2026-11-18)

### Fixed

- The project did not build. lib.rs declared a `shared_config` module but
  src/shared_config.rs was not in the tree. The module now exists and holds the
  INI and discovery code that used to be copied into both frontends.
- Every deploy rewrote Fallout76Custom.ini and added a new backup, even when
  nothing had changed. The code compared its LF-normalized result against the
  raw file, so any CRLF file (which is what Proton writes) always looked
  modified. It now compares against the normalized original.
- The GUI only looked for prefixes in Steam and ~/.wine. It now uses the same
  discovery as the TUI, which also checks Heroic, Lutris and Bottles.
- The GUI never tried to find the game install folder on its own. It now does
  this at startup, the same way the TUI does.
- A failed final rename during a TUI import left the staging folder behind.
  Imports now always clean up after themselves, in both frontends.
- Link detection for 7z listings in the GUI matched the word "link" anywhere in
  the attributes. It now uses the stricter per-token check from the TUI.

### Security

- ZIP extraction now counts the bytes it actually writes instead of trusting
  the size in the archive header. A header that understates the size can no
  longer push past the size limits, and an entry whose real size differs from
  its header is refused.
- The zip 9 crate turns hostile entry names into harmless-looking ones instead
  of rejecting them ("/etc/passwd" became "etc/passwd", "C:/x" became "x").
  Nothing escaped the target folder, but a broken archive was being quietly
  rewritten. The raw entry name is now checked first and such archives are
  refused, as they were with zip 0.6. A leading "./" is still accepted.
- BA2 extraction now adds up each entry's declared size before decompressing
  it. Before, the size limit was only checked after the whole payload had
  already been allocated.

### Changed

- Updated the zip crate from 0.6 to 9.7.
- Archive import (ZIP, 7z, RAR) lives in a new `archive` module in the library.
  Both frontends call one `import_archive` function instead of keeping their own
  copies of the extraction, validation and staging code.
- `ba2.rs` moved into the library, so it is compiled once instead of once per
  binary.
- `ba2_alias_for` and `ordered_ba2_aliases` now share one helper, so the alias
  shown in the UI always matches the alias written to the INI. Added
  `is_ba2_file`, and `validate_relative` and `fold_path` moved to the library.
- `ArchiveList` now derives `Debug`.
- `make test` runs `cargo test --all-targets`. It used `--bins`, which skipped
  the library tests.
- Added Cargo.lock.

### Tests

- Went from 6 tests to 67. New coverage includes INI reading and writing,
  bootstrap and sync of the archive lists, alias numbering, BA2 pack, list and
  extract (general and texture), ZIP extraction and its limits, the 7z listing
  parser, the import flow, and real 7z imports when 7-Zip is installed (those
  tests skip themselves otherwise).

## 0.1.1

The version this changelog starts from. There was no changelog before this.
