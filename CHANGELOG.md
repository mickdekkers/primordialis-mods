# Changelog

## 0.6.0 (2026-12-29)

### Changed

- Game updates are less likely to stop the mod: it adapts to more changes by itself, and when only a part of it can't work, such as the tooltips, just that part is left out.
- When something is wrong, the log (primordialis_qol.log in the game folder) now explains it in plain English and says what you can do about it, with the details needed to fix it for a bug report.

### Fixed

- The mod works with the latest game update again. Since that update, it stayed off.
- The cells you've found are no longer lost when their file can't be read for a moment, or was saved by another version of the mod: the mod leaves the file alone or keeps a copy.
## 0.5.0 (2026-10-30)

### Added

- The mod is on Hexium, so mod managers like Gale can install and update it, together with the Nucleus mod loader it needs. Each release on GitHub also comes with the package mod managers install.
## 0.4.0 (2026-10-29)

### Changed

- The mod is now called Map Cell Tracker, also in the menus. Nothing changes when you update: the DLL keeps its name, and your settings and found cells carry over.
- The mod now keeps its settings and found cells in the game folder however it's loaded, also with Nucleus or a mod manager, so they stay when you update the mod or load it another way. With Nucleus, the first time it starts, it moves them there from next to primordialis_qol.dll.
## 0.3.1 (2026-10-26)

### Added

- The mod can be loaded by the Nucleus mod loader, alongside Nucleus mods: put it in a primordialis_qol folder inside Nucleus's mods folder (see the README).

### Fixed

- Changes to primordialis_qol.toml saved while the game is starting up are no longer ignored until the file is changed again.
## 0.2.5 (2026-09-29)

### Added

- The first published release with the changes from 0.2.3 and 0.2.4, which weren't released on their own: the DLL has a build attestation on GitHub to check your download against (see "Is it safe?" in the README), and comes from a release commit GitHub signed.
## 0.2.4 (2026-09-29)

### Added

- Each release's DLL has a build attestation on GitHub, a signed record that this repository's release workflow built it, which you can check your download against (see "Is it safe?" in the README).
## 0.2.3 (2026-09-29)

### Changed

- Each release now comes from a commit GitHub has signed and shows as Verified, so you can check it was made by this repository's release process.
## 0.2.2 (2026-09-29)

### Added

- The README shows the latest release's VirusTotal result, linking to its full report.
## 0.2.1 (2026-09-29)

### Added

- Screenshots in the README, and badges showing the game version, the latest release and that the mod is for Windows.
## 0.2.0 (2026-09-27)

### Added

- The main menu and pause menu show the mod's version under the game's, so you can tell it's loaded.
- The log from the last time you played is kept as primordialis_qol.log.bak, so it's still there to report a crash after starting the game again.

### Changed

- The map only shows the cells you've been close enough to see: as far as the fog clears around you, and closer the darker it is. Dark areas keep their secrets, and a sandbox is no longer covered in icons. Cells you've seen stay on the map, also after restarting the game.

### Fixed

- Map icons no longer grow or show tooltips under the mouse while the pause menu is open over the map.
## 0.1.0 (2026-09-26)

### Added

- Every cell pickup in an area you've explored shows up on the map with its icon. Combo cells get their shifting colors and a ring of rainbow dots.
- Icons that overlap spread out when you point at them, with lines back to where the pickups are.
- Pointing at an icon shows the game's tooltip for that cell.
- Icons, and the Echolocation mutation's markers, show where pickups will end up instead of inside rock.
