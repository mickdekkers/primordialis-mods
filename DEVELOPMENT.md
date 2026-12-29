# Development

How Map Cell Tracker works, and how to build, test and release it. For what the mod does and how to
install it, see the [README](README.md).

## How it works

- **Loading.** The game's `--customdll` launch option loads the DLL with `LoadLibraryW` early in
  startup, before the game renders anything. The mod hooks the game right away, from `DllMain`.
  The [Nucleus](https://github.com/u0068/PrimordialisSDK) mod loader takes that launch option for
  itself, and loads the DLLs in its `mods` folder later, the first time the game runs `fiber_main`,
  then calls their `Initialise` export. So `DllMain` only starts the mod when `--customdll` names it
  (or when there's no `--customdll`); otherwise it waits for `Initialise`. The mod doesn't use
  Nucleus's API (see "Other mods' hooks").
- **Finding things in the game.** Nothing is hardcoded to a game build. The mod reads the game
  executable's CodeView record to learn which PDB it was built with, extracts that PDB from the game's
  `pdbs.zip` into `primordialis_qol_cache` (once per game version, removing older ones), and uses
  Windows' DbgHelp to look up the functions, globals and struct layouts it needs by name. Each field is
  checked at the size the mod uses it at, so if a game update changes something the mod relies on, the
  mod turns itself off and says why in the log instead of reading the wrong memory. The extracted PDB is
  compared with the one in `pdbs.zip` (by size and CRC) at each start, and extracted again if it was
  damaged.
- **Hooks.** It hooks game functions with [`detour`](https://crates.io/crates/detour):
  `render_game`, for the camera, the UI and the mouse of the frame being rendered,
  `begin_trace_stage`, which marks the start of each rendering stage, and `do_text_button`, which
  draws the menus' buttons. When the `menus` stage begins, the game has just drawn its map markers and
  is about to draw menus on top: that's where the icons are drawn, with the game's own
  `draw_cell_icons`.
- **Other mods' hooks.** Nucleus mods hook through MinHook, and the ImGuiAPI mod hooks `render_game`
  too. Either can go first: a function that already starts with another library's jump is hooked on
  top of it (the jump is followed to the module it leads to, for the log), and the trampoline starts
  with that jump, so both detours run. MinHook does the same with ours. Only a function hooked by a
  modkit mod (one exporting `modkit_api_version`, such as another copy of this one) is refused, so the
  mod never runs twice. Going through Nucleus's `CreateHook` instead would make MinHook refuse any
  Nucleus mod that hooks the same function later.
- **Which pickups are shown.** A pickup is shown once the player has found it, by coming close enough
  to see it: within the fog of war's radius (`w.vision_radius`, the player's body's, 1000 by default)
  where the map's light (the game's `light_value`) is normal (0.5) or brighter, closing in to 400 units
  in the dark (light 0). That's checked every frame, also with the map open, since the player can move
  then too, and a newly found pickup's icon fades in over half a second. Only the light while the
  player is near counts, so lighting up a spot later (a boss's death makes walls glow) reveals nothing
  by itself. The map's own `explored` data isn't used: the game explores around its camera whether
  it's lit or not, and a sandbox counts its whole map as explored.
- **Remembering found pickups.** Pickups have no ids, so found ones are kept as their material's id
  and their position, followed as they move, and matched up again when the pickups change: one that
  disappears was picked up, unless many disappear at once (the game clearing the world). They're saved
  every few seconds while they change, with postcard, to `primordialis_qol_detected.bin`. Like the
  game's saves, the file keeps one normal run and one sandbox, told apart by the save the game uses
  (`saver.save_dir`). A run is identified by its save, seed and start time (`w.run.start_time`, which
  the game saves with it), so a new run replaces the old one of its kind, even on the same seed.
- **The version in the menus.** The main and pause menus show the game's version as a button, with
  its text centered. Just before `do_text_button` draws it, the mod measures the text with the game's
  `get_text_size` and moves the button up by a line, then draws its own version where it was with
  `draw_text`, in the button's font and color, starting where the game's text starts.
- **Where they're shown.** The game only simulates pickups near the camera, so far-away pickups can
  still sit where they spawned, inside rock, until its physics pushes them out as you approach. The mod
  applies the same push-out, with the game's own wall distance field, so icons show where pickups will
  end up. With `fix_echolocation_positions`, pickups are moved there while Echolocation draws its
  markers, and moved back right after.
- **Spreading out piles.** Overlapping icons are laid out on a hexagonal grid built around the icon
  under the mouse, which stays open while the mouse is over it. Their pickups are made transparent while
  the game draws pickups in the world, and moved out of range while Echolocation draws its markers, then
  restored.
- **Tooltips.** The tooltip is drawn with the game's own `do_tooltip`, given the same arguments the game
  gives it for the pickup under the mouse in the world.
- **Isolation.** If a feature panics, it's turned off and its changes are undone, while the rest of the
  mod and the game keep running. The mod allocates from its own heap, and never goes online (DbgHelp only
  searches the cache folder).

[`CLAUDE.md`](CLAUDE.md) has the rules the code follows to hook and unhook safely while the game runs.

## Project layout

The mod is built on `modkit`, a small framework that handles everything except the features
themselves.

| Crate | What it is |
|---|---|
| `primordialis_qol` (`src/`) | The mod: just its features. `map_icons.rs` draws the icons of the cells `found_cells/` says the player has found (with `spread/` laying out the grid, `fades.rs`, `leaders.rs` and `combo.rs`), `hide_duplicates.rs` hides what the map already shows, `echolocation.rs` fixes the Echolocation markers, and `menu_version.rs` shows the mod's version in the menus. Shared between them: `settle.rs` caches where pickups end up, `grid_pickups.rs` holds the pickups on the grid, `pickup_edits.rs` undoes changes to pickups, and `math.rs` has easing and timing. |
| `modkit` (`modkit/`) | The framework. `game/` holds safe bindings to the game (pickups, materials, map, camera, drawing, menus and tooltips), resolved from the game's symbols, and the values copied from the game's code. Beneath that sit loading, hooking and unhooking the running game, the mod's private heap, settings, logging, and the mod's files in the game folder. |
| `modkit_protocol` (`protocol/`) | The entry points the mod exports for the hot reload host, shared by both. |
| `primordialis_qol_hot_reload` (`hot_reload/`) | The hot reload host and injector (development only, never released). |

What the mod's package on Hexium holds besides the DLL is in `hexium/` (see [Hexium](#hexium)). The
mod's icon, for mod sites, is drawn in `assets/icon.svg`. `assets/icon.png` is rendered from it at
256×256 with a browser, for example headless Edge, given full paths (it reads a relative one as a web
address) and a throwaway profile:

```powershell
$repo = (Get-Location).Path -replace '\\', '/'
& "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe" --headless --hide-scrollbars `
  --force-device-scale-factor=1 --window-size=256,256 --user-data-dir="$env:TEMP\icon-render" `
  --screenshot="$repo/assets/icon.png" "file:///$repo/assets/icon.svg"
```

### Adding a feature

A feature is a type implementing `modkit::Feature`, added to the list in `src/lib.rs`. It is called
on the render thread as each rendering stage begins and ends. Each call gets a `Frame` with safe
access to the game and the game's own renderers, e.g.:

```rust
static SHOW_THING: Toggle = Toggle::new("show_thing", true, "Shows the thing on the map.");

#[derive(Default)]
pub struct Thing;

impl Feature for Thing {
    fn name(&self) -> &'static str { "thing" }
    fn settings(&self) -> Vec<&'static dyn Setting> { vec![&SHOW_THING] }
    fn stage_begin(&mut self, frame: &Frame, stage: Stage) {
        if stage == Stage::MENUS && SHOW_THING.get() && frame.game().map_open() {
            // Read frame.game().pickups(), frame.camera(), ...; draw with frame.draw_circles(...).
        }
    }
}
```

Settings a feature declares show up in `primordialis_qol.toml` with their description. Also add them to
the settings table in the README. A feature that changes game state temporarily undoes it in `revert`,
which is called before the mod unloads or if the feature panics. When a feature needs something the game
bindings don't have yet, add it to `modkit/src/game/`: resolve it by name in `bindings.rs`, then expose
it through a safe accessor.

### The log and its reports

The log starts with the mod's version, what loaded it, the game's executable and symbols (which tell
which game version it is) and the version of Windows. An entry can have several lines: a line starting
with `[` starts a new one.

When the mod can't start, it logs one report (`modkit/src/problem.rs`): what happened and what to do, for
the player, then the findings and the environment, for a developer. It's complete by itself, so a player
can paste only that. Its first line ends with a code, which says what kind of problem it is:

| Code | What happened |
|---|---|
| `game-changed` | The game's functions or data aren't what the bindings expect. The details list every mismatch. |
| `symbols-missing` | There's no `pdbs.zip` in the game folder. |
| `symbols-unreadable` | `pdbs.zip`, or the PDB in it, is damaged or can't be opened. |
| `symbols-mismatched` | `pdbs.zip` doesn't have the PDB of the running executable. |
| `cannot-write` | The PDB can't be written to `primordialis_qol_cache`. |
| `hooking-failed` | The game's functions can't be hooked. |
| `already-running` | Another copy of the mod, or another modkit mod, already hooked them. |
| `unexpected` | Anything else, including panics. |
| `parts-off` | The mod runs, but some `Optional` bindings didn't resolve. |
| `feature-off` | A feature panicked, and is off. |

Startup code returns a `Problem` where the kind matters; a plain `String` error becomes `unexpected`. A
new kind needs a code, a headline, an explanation and its fixes, which the tests check: advice has to be
safe to follow blindly, so it never touches saves, found cells or settings, or the PC's protection.

## Building

Requires Rust (stable, MSVC toolchain) on Windows, with the Windows SDK that Visual Studio's C++ build
tools install: `build.rs` compiles the DLL's version information (name, version, description and
copyright, shown in the file's Properties) with the SDK's `rc.exe`.

```
cargo build --release
```

The DLL is `target/release/primordialis_qol.dll`. Don't hand out local builds: Rust embeds source paths
in the DLL for panic messages, and those include your user folder (where Cargo keeps downloaded crates).
Release builds are made by CI, which strips them (see [Releasing](#releasing)).

Tests: `cargo test --release`. Two more tests are ignored by default:

```
# Symbol resolution against an installed game
PRIMORDIALIS_DIR="<game folder>" cargo test --release -p modkit -- --ignored --nocapture resolves_against_installed_game
# Hooking and unhooking code other threads are running (pauses the test's other threads: run alone)
cargo test --release -p modkit -- --ignored --test-threads=1 patches_code_other_threads_are_running
```

Before committing: `cargo fmt --all`, and `cargo clippy --workspace --all-targets --release` should be
clean. CI (`.github/workflows/ci.yml`) checks formatting, clippy and the tests on every push to `main`
and every pull request. Changes reach `main` through pull requests, squash-merged once "Format, lint and
test" passes.

Dependencies are pinned to exact, reviewed versions, in the workspace's `Cargo.toml` (and `Cargo.lock`).

### The workflows

CI also checks the workflows themselves, with two tools it downloads as release binaries pinned by
version and SHA-256 (in `ci.yml`):

- [pinact](https://github.com/suzuki-shunsuke/pinact) checks that every action is pinned to a full commit
  SHA, and that the version comment next to it names that commit. Its settings are in `.pinact.yaml`.
- [zizmor](https://docs.zizmor.sh) looks for security problems: injectable expressions, credentials left
  in checkouts, overly broad permissions, secrets outside an environment, actions with known
  vulnerabilities, and more.

After changing a workflow, run both locally (`pinact run --check --verify-comment` and
`zizmor --persona=pedantic .`). To update the actions, run `pinact run --update`: it only moves to
releases at least 30 days old. To update pinact or zizmor themselves, change the URL and the SHA-256 in
`ci.yml` together, taking the SHA-256 from the release's assets on GitHub.

## Hot reload

The hot reload host swaps in each new build of the mod while the game keeps running:

1. Build everything once, with the game closed: `cargo build --release --workspace`.
2. Point the launch option at the host instead of the mod:
   `--customdll "<path to repo>\target\release\primordialis_qol_hot_reload.dll"`. For a game that is
   already running (started without it), run `target\release\primordialis_qol_inject.exe` instead.
3. Edit, then `cargo build --release` while the game runs. About a second after the build finishes,
   the running build removes its hooks, restores what it changed and unloads, and the new build takes
   its place.

The host isn't a Nucleus mod. To develop with Nucleus's mods running too, launch with Nucleus, inject
the host with `primordialis_qol_inject.exe`, and keep the mod out of Nucleus's `mods` folder: Nucleus
would start that copy as well.

The host loads copies of the mod from `target\release\hot_reload\`, so builds can overwrite the
original. It logs to `primordialis_qol_hot_reload.log`, next to itself; the mod keeps logging to
`primordialis_qol.log` in the game folder, and uses the same settings and found cells as every other
copy of the mod. The mod's log says why a build didn't start; the host's log has its full path.

- Hooks are only patched while the game's other threads are paused, and none of them is executing the
  code being patched. Before a build is unloaded, the host also waits until no thread is inside it.
- If a build can't be stopped safely within 10 seconds, it keeps running and the new one is discarded;
  rebuild to try again. If a new build fails to start, the previous one is started again.
- The mod allocates from its own heap, which is destroyed when a build is unloaded, so nothing stays
  behind in the game.
- A plain `cargo build --release` only builds the mod: the host is locked while the game runs. Rebuild
  the host (`-p primordialis_qol_hot_reload`) with the game closed. The host and the mod must agree on
  `modkit_protocol::API_VERSION`; a host refuses builds that don't, and keeps the running one.

## Releasing

### Recording changes

Every change players would notice gets a change file, committed with the change itself, made with
[changie](https://changie.dev):

```
changie new
```

It asks for the kind (Added, Changed, Removed or Fixed) and a one-line description, written for players:
it goes into the changelog and the release notes as it is. Changes players won't notice (refactoring,
docs, CI) don't need one. The files wait in `.changes/unreleased/` until the next release; CI checks
that they're valid, and that `CHANGELOG.md` is what changie makes of the released ones (don't edit it
by hand).

### Making a release

Run the Release workflow on `main`, from the Actions tab or with:

```
gh workflow run release.yml
```

It picks the version from the kinds of the waiting changes: a new minor version for anything Added,
Changed or Removed, a patch version if there are only fixes. To choose it yourself, pass `major`, `minor`,
`patch` or a version (`gh workflow run release.yml -f version=1.0.0`). The workflow then:

1. Batches the waiting changes into the new version with changie: its section in `CHANGELOG.md`, and its
   number in `Cargo.toml` and `Cargo.lock`. It commits that as "Release v<version>", without pushing it
   yet. It fails if there's nothing to release. Versions batched after the latest published release,
   whose releases are still drafts, are folded into the new one (`.github/scripts/batch-changes.ps1`):
   the change files their release commits batched are put back and their sections removed, so the
   changelog and the release notes cover every change since the release players have, and only list
   versions that were published. Their numbers are skipped, not reused.
2. Runs the tests, and builds `primordialis_qol.dll`, both with `--remap-path-prefix` (the same flags, so
   the build reuses the dependencies the tests compiled). The paths Rust embeds then point to `/cargo`,
   `/rustup` and `/build` instead of folders on the build machine. Nothing comes from a cache: every
   release is built from scratch. Then
   `.github/scripts/check-paths.ps1` checks that every path in the DLL has an expected form: no absolute
   paths at all, and every source path under one of those neutral roots (or the ones the Rust project's
   own builds use). Anything else fails the release. Run it on a local build to see what it catches.
3. Uploads the DLL to VirusTotal and waits for the scan (usually a few minutes, at most an hour). If
   no engine flagged it, the release commit then gets the result: the VirusTotal badge in the README
   links to this version's report, so the README at each tag matches that release. The README isn't
   part of the build, so the DLL is still what that commit builds. Step 1 checks the README has that
   badge, so a missing one fails before the upload.
4. Makes the package for Hexium (see [Hexium](#hexium)) from the release commit, then attests the build
   provenance of the release's files (the DLL, its PDB zip and that package) with `actions/attest`: a
   record, signed with a Sigstore certificate issued to this workflow run, of the workflow, commit and
   run that built them, which GitHub keeps with the repository. It's made in the publishing job rather
   than the build, since the build runs the dependencies' build scripts and shouldn't be able to sign
   anything. Anyone can check a download
   against it with `gh attestation verify primordialis_qol.dll --repo mickdekkers/primordialis-mods`;
   adding `--signer-workflow mickdekkers/primordialis-mods/.github/workflows/release.yml` also requires
   it to come from the Release workflow.
5. Pushes the release commit to `main`. It only fast-forwards: if `main` moved while the release was
   being built, nothing is pushed or released, and running the workflow again starts over from the new
   `main`. `main`'s ruleset only takes changes through pull requests, which `GITHUB_TOKEN` can't
   bypass, so this uses a token from a GitHub App the ruleset lets bypass it. The token is made at the
   start of the job, so a problem with the App fails the release before the upload. The commit isn't
   pushed: `.github/scripts/push-signed-commit.sh` has GitHub make it with its `createCommitOnBranch`
   API, from the same changed files and message, because GitHub signs the commits it makes itself. The
   API only moves `main` if it's still where the release started, and the script then checks the new
   commit has the same tree as the one that was built, and a valid signature.
6. Creates the tag and the GitHub release: the version's changelog section, a VirusTotal badge linking to
   the full report, the DLL's SHA-256, a link to its attestation and how to verify it, the DLL, a zip
   with its PDB for investigating crashes, and the package for Hexium.

If no engine flagged the DLL, the release is published. Otherwise, or if the scan didn't finish, it's
left as a draft, and the README keeps showing the last published release. Heuristic engines sometimes
flag DLLs that patch another program's code, which is exactly what a mod does, and usually fix such
mistakes in their signatures within days. VirusTotal's report keeps the old verdict until the file is
scanned again, though, so the VirusTotal recheck workflow (`virustotal-recheck.yml`) runs every day:

- It asks VirusTotal to rescan the newest draft's DLL (the same file, by its SHA-256), and puts the
  result in the draft's notes, in place of the last one. The VirusTotal section of the notes is
  marked with HTML comments for this.
- If no engine flags it any more, it publishes the draft, which creates its tag, and links the README's
  badge to the report. Like the release commit, that commit is made by the release App and signed by
  GitHub. Then it starts the upload to [Hexium](#hexium).
- If the DLL is still flagged two weeks after the release was made, one run fails, so GitHub sends a
  notification. That's the time to look at the report: for a false positive, the engine's vendor
  usually takes reports (Microsoft's is the [WDSI submission
  portal](https://www.microsoft.com/en-us/wdsi/filesubmission), as a software developer). The daily
  rescans go on after that, and still publish the draft once one is clean.
- It also links the README's badge to the latest published release's report whenever they differ.

Nothing needs to be done by hand otherwise. A new release replaces a draft rather than waiting for it:
it folds the draft's changes into its own (step 1) and deletes the draft once its release commit is on
`main`. The two workflows never run at the same time. Each release's VirusTotal result is the one from
the day it was published; it isn't checked again after that.

Run the recheck by hand with `gh workflow run virustotal-recheck.yml`, e.g. after the vendor has fixed
a false positive. GitHub stops running scheduled workflows in a repository with no activity for 60
days, but the release commit counts as activity, so a draft is rechecked for at least that long.

### Hexium

Each published release also goes to [Hexium](https://primordialis.hexium.gg), the mod site the
[Gale](https://github.com/Kesomannen/gale) mod manager installs Primordialis mods from, as the package
`mickdekkers-MapCellTracker`. Gale installs it in its profile's `mods\mickdekkers-MapCellTracker\`
folder, together with the Nucleus mod loader (the package's dependency), and starts the game with
Nucleus.

The Release workflow makes the package (`.github/scripts/hexium-package.sh`) and releases it with the
DLL, as `primordialis_qol-<version>-hexium.zip`, attested like the DLL. It's the Thunderstore package
format: a zip with `manifest.json` (`hexium/manifest.json` with the version added), the 256×256
`assets/icon.png`, the changelog, the DLL and its PDB, and a README. Hexium holds native DLLs that come
without a PDB for moderator review. The README is this repository's down to its install steps, with
its images linked on GitHub at the release's tag, followed by `hexium/mod-manager.md` for players with
a mod manager.

The Hexium workflow (`hexium.yml`) does the upload. The Release workflow starts it once it has published
the release, and the VirusTotal recheck once it has published a draft. It runs on its own rather than
being called from them: called from the Release workflow, its job didn't get the `hexium` environment's
API token. It takes the latest published release and, if Hexium doesn't have that version yet:

1. Downloads the release's package from GitHub, and checks with `gh attestation verify` that the
   Release workflow made it: Hexium gets exactly the file released on GitHub.
2. Uploads it with the team's API token (`.github/scripts/hexium-upload.sh`), the same way Gale uploads
   modpacks: Hexium's Thunderstore-compatible upload API, asking for the "Client-only" and "Open Source"
   categories. It goes through the community's own host, `primordialis.hexium.gg`: submitted through
   `hexium.gg`, Hexium doesn't find the Nucleus dependency. Hexium scans each version on VirusTotal
   before it shows.

A version can only be uploaded once, and nothing retries a failed upload: run
`gh workflow run hexium.yml` to try again. Versions before 0.4.0 are never uploaded: they kept their settings and
found cells next to the DLL, and mod managers delete a mod's folder with every update. 0.4.0 was
uploaded by hand, before releases came with the package.

Only the mod is released. The hot reload host and injector are development tools, and an injector is
the kind of program antivirus rightly distrusts.
