# Map Cell Tracker

[![Game: Primordialis v0.2 beta](https://img.shields.io/badge/game-Primordialis_v0.2_beta-blue)](#compatibility)
[![Latest release](https://img.shields.io/github/v/release/mickdekkers/primordialis-mods?label=mod)](../../releases/latest)
[![VirusTotal: 0/70 detections](https://img.shields.io/badge/VirusTotal-0%2F70%20detections-brightgreen)](https://www.virustotal.com/gui/file/8761ebb492f37bd9766f443e323ea04ad33ce804b37a898577ddf337236d65fe)
[![Platform: Windows](https://img.shields.io/badge/platform-Windows-0078D6)](#compatibility)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)

A small quality-of-life mod for Primordialis: keep track of cells you've come across on the map.

![A screen recording displaying the map and cell icons being interacted with](docs/screenshots/demo-recording.webp)

## What it does

**See every cell you've discovered on the map.** Each cell pickup you've seen shows up on the map with its own icon,
drawn just like the pickup looks in the world. Combo cells get their shifting colors and a ring of
rainbow dots, like the sparkle around them in the world.

![The map, with an icon for every cell pickup you've seen](docs/screenshots/map-icons.jpg)

**Only what you've seen.** A cell shows up once you've been close enough to see it: as far as the fog
clears around you, and closer the darker it is, so dark areas, meant to be searched with a light cell,
keep their secrets. Cells you've seen stay on the map, also after restarting the game.

**Tell piles apart.** Where icons overlap, point at them and they spread out, with a line back to where
each one really is.

![A pile of icons, spread out under the mouse](docs/screenshots/spread.jpg)

**Read about a cell without swimming to it.** Point at an icon to get the same tooltip the game shows for
a pickup right next to you: the cell's name, description, cost and genome size, and what picking it up
would change.

**Icons where the cells really are.** The game leaves far-away pickups where they spawned, sometimes
inside rock, and only pushes them out once you get close. The mod shows them where they'll end up, so
you don't plan a trip to a cell buried in a wall. If you have the Echolocation mutation, its markers
get the same fix.

## Why

Building a creature is all about finding the right cells, but the map only shows where you've been, not
what you left behind. Going back for a cell meant remembering where you saw it, and Echolocation's dots
don't say which cell they are. This mod puts that on the map, using the game's own icons and tooltips so
it feels like part of the game.

## Install

**With a mod manager:** the mod is on [Hexium](https://primordialis.hexium.gg/mods/mickdekkers/MapCellTracker).
Install it with a mod manager for Hexium, such as [Gale](https://github.com/Kesomannen/gale), which also
installs the Nucleus mod loader it needs, and start the game from there. Then skip to step 4.

**By hand:**

1. Download `primordialis_qol.dll` from the [latest release](../../releases/latest).
2. Put it in the game folder, next to `primordialis.exe`. To open the game folder: in Steam, right-click
   Primordialis, then **Manage** → **Browse local files**.
3. In Steam, right-click Primordialis, then **Properties** → **General**. Under **Launch Options**,
   enter:

   ```
   --customdll "primordialis_qol.dll"
   ```
4. Start the game. The main menu shows the mod's version under the game's, in the bottom-left
   corner, so you can tell it's loaded. Explore a bit, and open the map.

<img src="docs/screenshots/mod-version-display.png" alt="The mod's version is displayed below the game version in the pause menu">

To update, close the game and replace `primordialis_qol.dll` with the new one.

**With the Nucleus mod loader:** if your launch option already loads Nucleus, keep it as it is and skip
step 3. Instead of the game folder, put `primordialis_qol.dll` in a new folder named `primordialis_qol`
inside Nucleus's `mods` folder (so `mods\primordialis_qol\primordialis_qol.dll`). If your mod manager
lists which mods are enabled, enable it there. The mod works alongside the other Nucleus mods.

The mod keeps a few files of its own in the game folder, next to `primordialis.exe`: its settings
(`primordialis_qol.toml`), a log (`primordialis_qol.log`, and the one from the time before in
`primordialis_qol.log.bak`), the cells you've found in your current run and sandbox
(`primordialis_qol_detected.bin`), and a `primordialis_qol_cache` folder (about 10 MB) with the debug
information it reads from the game. They're there however the mod is loaded, also with Nucleus or a mod
manager, so your settings and found cells stay when you update the mod or load it another way. Versions
before 0.4.0 loaded with Nucleus kept them next to `primordialis_qol.dll`: the first time a newer version
starts, it moves your settings and found cells into the game folder.

## Is it safe?

- **Your game files and saves are left alone.** The mod loads through `--customdll`, the game's own
  option for loading mods (or through Nucleus), and doesn't change any game files. It only writes its
  own files: settings, log, the cells you've found, and cache. Remove the mod and the game is exactly
  as it was.
- **It only changes what you see.** It draws on the map and in the menus, and doesn't change how the
  game plays.
- **It never goes online.**
- **It steps aside when something is wrong.** If a game update changes something the mod relies on, the
  mod turns itself off and the game runs normally. If one of its features runs into a problem, that
  feature turns off and the rest keep working.
- **You can check what you download.** The mod is open source. Each release is built by GitHub from the
  code in this repository, not on anyone's PC, and scanned by the antivirus engines on VirusTotal. The
  badge at the top of this page and the release notes show the result and link to the full report, and
  the release notes list the file's SHA-256 checksum. GitHub also keeps a signed record (an
  [attestation](../../attestations)) that the DLL was built by this repository's release workflow. With
  GitHub's [`gh`](https://cli.github.com) tool, `gh attestation verify primordialis_qol.dll --repo
  mickdekkers/primordialis-mods` checks the file you downloaded against it.

The mod works by hooking into the game's code while it runs, which some antivirus programs are wary of,
so one may occasionally flag a new version by mistake. A version is only released once none of the
engines on VirusTotal flag it, which can take a few days while an engine fixes its mistake. The badge
and the release notes show the result on the day it was released, and the report they link to has the
latest results.

## Settings

To change a setting, open `primordialis_qol.toml` (in the game folder) with Notepad,
change `true` to `false` (or back), and save. Changes apply right away, even while the game is running.
Everything is on by default.

| Setting | What it does |
|---|---|
| `fix_icon_positions` | Shows map icons where pickups will end up, not inside rock where they spawned. |
| `spread_clusters` | Spreads out icons that overlap when you point at them. |
| `show_tooltips` | Shows the tooltip for the icon you point at. |
| `fix_echolocation_positions` | Moves the Echolocation mutation's markers out of rock too. |

## Troubleshooting

**Nothing changed on the map.** Icons only show for the cells you've been close enough to see, so
move around a little first.

If there are still none, look at the bottom-left corner of the main menu: with the mod loaded, it shows
"Map Cell Tracker" and its version under the game's version. If it doesn't, look for `primordialis_qol.log`
in the game folder:

- **There's no log:** the game didn't load the mod. Check that `primordialis_qol.dll` is right next to
  `primordialis.exe`, and that the launch option is exactly as above, quotes included. With Nucleus,
  check that the DLL is in `mods\primordialis_qol`, and that the mod is enabled.
- **There's a log:** open it with Notepad and look for `error`. If the mod is off, the log says why, and
  what you can do about it step by step. After a game update, the mod often needs an update too: check for
  a [new release](../../releases).

If the mod can't write in the game folder, the log is in your folder for temporary files instead: press
Windows+R, enter `%TEMP%`, and look for `primordialis_qol.log` there.

**Part of the mod doesn't work.** Look in the log for `warn` and `error` too: after a game update, the mod
can turn off only the parts that don't work anymore, and the log says which.

**Reporting a problem.** Please [open an issue](../../issues), say what happened, and attach
`primordialis_qol.log`. If you've started the game again since (after a crash, say), attach
`primordialis_qol.log.bak` instead: each start moves the last log there. The log shows which versions of
the game, the mod and Windows you have, and where the game and the mod are installed (which can include
your Windows user name), but nothing else about you or your PC.

## Uninstall

Remove the launch option and delete `primordialis_qol.dll` from the game folder. With Nucleus, keep the
launch option and delete the `mods\primordialis_qol` folder instead.

You can then delete the mod's files from the game folder: `primordialis_qol.toml`, `primordialis_qol.log`,
`primordialis_qol.log.bak`, `primordialis_qol_detected.bin` and the `primordialis_qol_cache` folder.

## Compatibility

Made for Primordialis v0.2 beta on Windows (64-bit), and works with both versions the game comes in
(AVX and SSE3). It hasn't been tried on Linux or the Steam Deck through Proton. It can be loaded by
the [Nucleus](https://github.com/u0068/PrimordialisSDK) mod loader, together with the mods that use it.
The mod finds what it needs in the game by name rather than relying on one exact version, so it often
keeps working after a game update. When it can't, it turns itself off (see above).

## For developers

How the mod works, how to build and test it, and how releases are made: [DEVELOPMENT.md](DEVELOPMENT.md).

## License

MIT, see [LICENSE](LICENSE). This is a fan-made mod, not affiliated with the developers of Primordialis.
