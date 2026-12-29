//! Starting and stopping a mod: when the game loads it (`--customdll`), when the Nucleus mod loader
//! does (`Initialise`), or when the hot reload host swaps builds (`modkit_protocol`).

use std::cell::Cell;
use std::ffi::{OsStr, OsString, c_void};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::{HMODULE, TRUE};
use windows_sys::Win32::System::LibraryLoader::DisableThreadLibraryCalls;
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::core::BOOL;

use crate::environment::{self, Loader, custom_dlls};
use crate::feature::{Feature, Features};
use crate::game::bindings::Bindings;
use crate::game::symbols;
use crate::problem::{Context, Problem, ProblemKind, Step};
use crate::{Result, alloc, events, home, log, module, panics, problem, settings, storage};

/// A mod: what `entry!` is given.
pub struct Mod {
    /// File name stem, for the log (`<name>.log`), settings (`<name>.toml`), symbol cache
    /// (`<name>_cache`) and storage (`<name>_<suffix>`), in the game folder.
    pub name: &'static str,
    /// The storage files (their suffixes) that older versions of the mod kept next to its DLL, to
    /// move into the game folder.
    pub storage_files: &'static [&'static str],
    /// For people, e.g. in the settings file.
    pub title: &'static str,
    pub version: &'static str,
    /// Where players can read about the mod and find new versions, e.g. its repository.
    pub homepage: &'static str,
    /// Creates the mod's features. Called once per start.
    pub features: fn() -> Vec<Box<dyn Feature>>,
}

/// Whether the mod is hooked into the game.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// Whether the mod started on its own (from `DllMain` or `Initialise`), rather than by the host.
static STARTED: AtomicBool = AtomicBool::new(false);
/// What `prepare` found, for `start`.
static PREPARED: Mutex<Option<Prepared>> = Mutex::new(None);

struct Prepared {
    bindings: Bindings,
    features: Features,
}

/// The mod DLL's `DllMain`.
///
/// # Safety
///
/// Only for `DllMain`, with the arguments Windows passes it.
pub unsafe fn dll_main(
    definition: &'static Mod,
    module: HMODULE,
    reason: u32,
    reserved: *mut c_void,
) -> BOOL {
    match reason {
        DLL_PROCESS_ATTACH => {
            // SAFETY: `module` is our own module handle, provided by the loader.
            unsafe { DisableThreadLibraryCalls(module) };
            if module::loaded(modkit_protocol::HOST_MODULE).is_some() {
                // The host calls `prepare` and `start` once loading is done.
                return TRUE;
            }
            let own_name = module::path(module)
                .ok()
                .and_then(|path| path.file_name().map(OsStr::to_owned));
            if let Some(own_name) = own_name
                && custom_dll_is_another(std::env::args_os(), &own_name)
            {
                // `--customdll` loaded a mod loader, which loaded us and calls `Initialise` once
                // loading is done.
                return TRUE;
            }
            // Loaded by the game through `--customdll`, on its main thread while parsing the command
            // line, before it renders anything. Hooking right away means the hooks are in place before
            // the game first runs the hooked functions. Without `--customdll`, something injected us,
            // and nothing else will start us either.
            let loader = if custom_dlls(std::env::args_os()).is_empty() {
                Loader::Unknown
            } else {
                Loader::LaunchOption
            };
            start_standalone(definition, loader);
        }
        // Unloaded with `FreeLibrary` (not process exit), which only the host does, after stopping us:
        // free everything we allocated. None of our code runs anymore.
        DLL_PROCESS_DETACH if reserved.is_null() && !RUNNING.load(Ordering::SeqCst) => {
            alloc::destroy()
        }
        _ => {}
    }
    // Never fail the load: a broken mod should degrade to an unmodified game, not a crash.
    TRUE
}

/// The mod DLL's `Initialise`, which the Nucleus mod loader calls after loading it. Nucleus loads
/// mods while the game runs, the first time the game's `fiber_main` runs.
pub fn initialise(definition: &'static Mod) {
    // Not ours to start when the host loaded us.
    if module::loaded(modkit_protocol::HOST_MODULE).is_none() {
        start_standalone(definition, Loader::Nucleus);
    }
}

/// Whether the command line's `--customdll` options, which each name a DLL for the game to load, name
/// only DLLs other than `own_name`: then a mod loader loaded us.
fn custom_dll_is_another(args: impl IntoIterator<Item = OsString>, own_name: &OsStr) -> bool {
    let own_name = own_name.to_string_lossy().to_lowercase();
    let dlls = custom_dlls(args);
    !dlls.is_empty()
        && dlls
            .iter()
            .all(|dll| environment::dll_name(dll) != own_name)
}

/// Starts the mod when it wasn't loaded by the host, at most once.
fn start_standalone(definition: &'static Mod, loader: Loader) {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let started = attempt(|step| {
        let dll = module::own().and_then(module::path);
        let dll_dir = dll.as_deref().ok().and_then(Path::parent);
        activate(prepare_in(definition, dll_dir, loader, step)?, step)
    });
    if started.is_none() {
        panics::uninstall();
    }
}

/// Runs part of starting the mod, which keeps `step` up to date with what it's doing. If it fails or
/// panics, logs why and returns `None`.
fn attempt<T>(run: impl FnOnce(&Cell<Step>) -> std::result::Result<T, Problem>) -> Option<T> {
    panics::install();
    let step = Cell::new(Step::Starting);
    let problem = match panic::catch_unwind(AssertUnwindSafe(|| run(&step))) {
        Ok(Ok(done)) => return Some(done),
        Ok(Err(problem)) => problem,
        Err(panic) => Problem::from(panics::describe(&*panic)),
    };
    problem::report(&problem, step.get());
    None
}

/// Everything that doesn't change the game: settings, and finding what to hook. `dll_dir` is the
/// folder of the mod's DLL, where older versions kept their files, and where the log goes if the game
/// folder can't be found.
fn prepare_in(
    definition: &'static Mod,
    dll_dir: Option<&Path>,
    loader: Loader,
    step: &Cell<Step>,
) -> std::result::Result<Prepared, Problem> {
    let game_exe = module::path(ptr::null_mut());
    let game_dir = game_exe.as_deref().ok().and_then(Path::parent);
    let log_name = format!("{}.log", definition.name);
    let log_dirs = game_dir.or(dll_dir).map(Path::to_owned);
    let log_dirs = log_dirs.into_iter().chain([std::env::temp_dir()]);
    log::init(&log_dirs.map(|dir| dir.join(&log_name)).collect::<Vec<_>>());
    let dll = module::own().and_then(module::path);
    let environment = environment::describe(&dll, &game_exe, loader);
    log::info(&format!(
        "{} {} is starting\n{}",
        definition.title,
        definition.version,
        environment.join("\n")
    ));
    problem::set_context(Context {
        title: definition.title,
        version: definition.version,
        homepage: definition.homepage,
        loader,
        environment,
    });

    let home = game_dir.ok_or("cannot find the game folder".to_owned())?;
    if let Some(dll_dir) = dll_dir {
        let moved = home::move_old_files(dll_dir, home, definition.name, definition.storage_files);
        for result in moved {
            match result {
                Ok(done) => log::info(&done),
                Err(error) => log::warn(&error),
            }
        }
    }
    storage::init(home, definition.name);
    step.set(Step::LoadingSettings);
    let features = (definition.features)();
    let declared = features
        .iter()
        .flat_map(|feature| feature.settings())
        .collect();
    settings::init(
        &home.join(format!("{}.toml", definition.name)),
        definition.title,
        definition.homepage,
        declared,
    )?;

    step.set(Step::LoadingSymbols);
    let symbols = symbols::load(home, &home.join(format!("{}_cache", definition.name)))?;
    let game_version = symbols.text("version_string");
    let game_version = format!(
        "game version: {}",
        game_version.as_deref().unwrap_or("unknown")
    );
    log::info(&game_version);
    problem::add_to_environment(game_version);
    step.set(Step::MatchingGame);
    let bindings = Bindings::resolve(&symbols).map_err(|details| Problem {
        kind: ProblemKind::GameChanged,
        details,
    })?;
    Ok(Prepared {
        bindings,
        features: Features::new(features),
    })
}

/// Hooks the game. Makes no assumptions about what the game is doing: it may be starting up, or
/// already running.
fn activate(prepared: Prepared, step: &Cell<Step>) -> std::result::Result<(), Problem> {
    step.set(Step::Hooking);
    let names = prepared.features.names().join(", ");
    let unavailable = prepared.bindings.unavailable();
    events::start(prepared.bindings, prepared.features)?;
    settings::start_watching();
    RUNNING.store(true, Ordering::SeqCst);
    log::info(&format!("ready: {names}"));
    problem::report_unavailable(&unavailable);
    Ok(())
}

/// Undoes `activate`. On failure, everything keeps running as before.
fn deactivate() -> Result<()> {
    settings::stop_watching();
    if let Err(error) = events::stop() {
        settings::start_watching();
        return Err(error);
    }
    RUNNING.store(false, Ordering::SeqCst);
    Ok(())
}

/// `modkit_protocol::EXPORT_PREPARE`.
///
/// # Safety
///
/// `home_dir` must be valid for `home_dir_len` UTF-16 units. Call from one thread at a time, and not
/// from `DllMain`.
pub unsafe fn prepare(definition: &'static Mod, home_dir: *const u16, home_dir_len: usize) -> bool {
    let prepared = attempt(|step| {
        // SAFETY: Guaranteed by the caller.
        let home = unsafe { std::slice::from_raw_parts(home_dir, home_dir_len) };
        let home = PathBuf::from(String::from_utf16_lossy(home));
        if RUNNING.load(Ordering::SeqCst) {
            return Err(Problem::from("already running".to_owned()));
        }
        prepare_in(definition, Some(&home), Loader::HotReload, step)
    });
    let Some(prepared) = prepared else {
        abandon();
        return false;
    };
    *PREPARED.lock().unwrap_or_else(PoisonError::into_inner) = Some(prepared);
    true
}

/// `modkit_protocol::EXPORT_START`.
pub fn start() -> bool {
    let started = attempt(|step| {
        let prepared = PREPARED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        activate(prepared.ok_or("not prepared".to_owned())?, step)
    });
    if started.is_none() {
        // Nothing `activate` did before failing needs undoing: the settings watcher starts last.
        abandon();
    }
    started.is_some()
}

/// Lets go of what this build still has once it doesn't run, since the host unloads it.
fn abandon() {
    panics::uninstall();
    log::close();
}

/// `modkit_protocol::EXPORT_STOP`.
pub fn stop() -> bool {
    match panic::catch_unwind(deactivate) {
        Ok(Ok(())) => {
            log::info("stopped: hooks removed, ready to be unloaded");
            abandon();
            true
        }
        Ok(Err(error)) => {
            log::error(&format!(
                "cannot stop, so this build keeps running: {error}"
            ));
            false
        }
        Err(panic) => {
            log::error(&format!(
                "cannot stop, so this build stays loaded, but it may not work anymore. Restart the game. {}",
                panics::describe(&*panic)
            ));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::custom_dll_is_another;
    use std::ffi::{OsStr, OsString};

    fn is_another(args: &[&str]) -> bool {
        let args = args.iter().map(OsString::from);
        custom_dll_is_another(args, OsStr::new("primordialis_qol.dll"))
    }

    /// Our own file name is compared ignoring case too: Windows keeps it as it was written.
    #[test]
    fn own_name_is_compared_ignoring_case() {
        let args = ["game.exe", "--customdll", "primordialis_qol.dll"].map(OsString::from);
        assert!(!custom_dll_is_another(
            args,
            OsStr::new("Primordialis_QoL.dll")
        ));
    }

    #[test]
    fn custom_dll_naming_us_is_not_another() {
        assert!(!is_another(&[
            "game.exe",
            "--customdll",
            "primordialis_qol.dll"
        ]));
        assert!(!is_another(&[
            "game.exe",
            "--customdll",
            r"C:\Mods\Primordialis_QoL.DLL"
        ]));
        assert!(!is_another(&[
            "game.exe",
            "--customdll",
            "mods/primordialis_qol"
        ]));
        assert!(!is_another(&[
            "game.exe",
            "--customdll",
            "nucleus.dll",
            "--customdll",
            "primordialis_qol.dll"
        ]));
    }

    #[test]
    fn custom_dll_naming_a_loader_is_another() {
        assert!(is_another(&[
            "game.exe",
            "--customdll",
            r"C:\Profile\Nucleus.dll"
        ]));
        // How the Pilus mod manager starts the game.
        assert!(is_another(&[
            "primordialis.exe",
            "--steamless",
            "--autoreload",
            "--customdll",
            "mods/Nucleus.dll"
        ]));
        assert!(is_another(&[
            "game.exe",
            "--customdll",
            "primordialis_qol.dll.bak"
        ]));
    }

    #[test]
    fn no_custom_dll_is_not_another() {
        assert!(!is_another(&["game.exe"]));
        assert!(!is_another(&["game.exe", "--customdll"]));
    }
}
