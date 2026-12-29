//! What a developer needs to know about the PC and the game to make sense of a log: which game, which
//! mod, and how it was loaded. Nothing about the player but the paths of the files involved.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows_sys::Win32::System::Time::FileTimeToSystemTime;

use crate::game::symbols;
use crate::{Result, module};

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// Writes the version of Windows. `GetVersionEx` gives programs that don't declare support for
    /// newer versions an older one.
    fn RtlGetVersion(version: *mut OSVERSIONINFOW) -> i32;
}

/// What loaded the mod.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Loader {
    /// The game, through its `--customdll` launch option.
    LaunchOption,
    /// The Nucleus mod loader.
    Nucleus,
    /// The hot reload host.
    HotReload,
    /// Something else, e.g. an injector.
    Unknown,
}

impl Loader {
    fn describe(self) -> &'static str {
        match self {
            Loader::LaunchOption => "the game's --customdll launch option",
            Loader::Nucleus => "the Nucleus mod loader",
            Loader::HotReload => "the hot reload host",
            Loader::Unknown => "something else than the game's --customdll launch option",
        }
    }

    /// How to start the game without the mod: completes "start it without the mod: ".
    pub fn without_mod(self) -> &'static str {
        match self {
            Loader::LaunchOption => {
                "remove `--customdll` and the file\nname after it from the game's launch options in Steam"
            }
            Loader::Nucleus => {
                "turn the mod off in your mod\nmanager, or move its folder out of Nucleus's `mods` folder"
            }
            Loader::HotReload | Loader::Unknown => "don't load it the way you did\nthis time",
        }
    }
}

/// The DLLs the command line's `--customdll` options name.
pub(crate) fn custom_dlls(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut args = args.into_iter();
    let mut dlls = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--customdll" {
            dlls.extend(args.next());
        }
    }
    dlls
}

/// Describes the mod, the game and the PC, one line each. `dll` and `game_exe` are the paths of the
/// mod's DLL and the game's executable.
pub(crate) fn describe(
    dll: &Result<PathBuf>,
    game_exe: &Result<PathBuf>,
    loader: Loader,
) -> Vec<String> {
    let path = |path: &Result<PathBuf>| match path {
        Ok(path) => format!("{}, {}", path.display(), file_facts(path)),
        Err(error) => format!("unknown ({error})"),
    };
    let dlls = custom_dlls(env::args_os());
    let options: Vec<String> = dlls
        .iter()
        .map(|dll| format!("--customdll \"{}\"", dll.display()))
        .collect();
    let mut lines = vec![
        format!("mod: {}", path(dll)),
        format!("loaded by {}", loader.describe()),
        format!(
            "launch options: {}",
            if options.is_empty() {
                "no --customdll".to_owned()
            } else {
                options.join(" ")
            }
        ),
        format!(
            "Nucleus: {}",
            if module::loaded("Nucleus.dll").is_some() {
                "loaded"
            } else {
                "not loaded"
            }
        ),
        format!("game: {}", path(game_exe)),
        format!(
            "game's symbols: {}",
            symbols::expected_pdb().unwrap_or_else(|error| format!("unknown ({error})"))
        ),
    ];
    if let Some(zip) = game_exe
        .as_ref()
        .ok()
        .map(|exe| exe.with_file_name("pdbs.zip"))
    {
        lines.push(format!("pdbs.zip: {}", file_facts(&zip)));
    }
    lines.push(windows_version());
    lines
}

/// The size of a file and when it was last changed, which tell apart game updates.
fn file_facts(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(metadata) => format!(
            "{} bytes, changed {}",
            metadata.len(),
            utc_time(metadata.last_write_time())
        ),
        Err(error) => error.to_string(),
    }
}

/// A `FILETIME`, in UTC.
fn utc_time(time: u64) -> String {
    let time = FILETIME {
        dwLowDateTime: time as u32,
        dwHighDateTime: (time >> 32) as u32,
    };
    // SAFETY: Only reads and writes the structs it's given, which are plain data.
    let t = unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToSystemTime(&time, &mut t) == 0 {
            return "at an unknown time".into();
        }
        t
    };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// The version of Windows, and whether it's really Wine (or Proton).
fn windows_version() -> String {
    // SAFETY: Writes the struct it's given, which is plain data and says its size.
    let version = unsafe {
        let mut version: OSVERSIONINFOW = std::mem::zeroed();
        version.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
        RtlGetVersion(&mut version);
        version
    };
    let wine = module::loaded("ntdll.dll")
        .is_some_and(|ntdll| module::exports(ntdll, c"wine_get_version"));
    format!(
        "Windows {}.{}.{}{}",
        version.dwMajorVersion,
        version.dwMinorVersion,
        version.dwBuildNumber,
        if wine { " (Wine or Proton)" } else { "" }
    )
}

/// The file name of the DLL a `--customdll` option names. The game loads it with `LoadLibrary`, which
/// adds `.dll` to a name without an extension.
pub(crate) fn dll_name(dll: &OsStr) -> String {
    let dll = Path::new(dll);
    let mut name = dll
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if dll.extension().is_none() {
        name.push_str(".dll");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_in_utc() {
        // 2026-10-30 12:34:56 UTC, in 100 ns units since 1601.
        let seconds = 11_644_473_600 + 1_793_363_696;
        assert_eq!(utc_time(seconds * 10_000_000), "2026-10-30 12:34:56 UTC");
        assert_eq!(utc_time(u64::MAX), "at an unknown time");
    }

    #[test]
    fn only_the_custom_dll_options_are_listed() {
        let args = [
            "game.exe",
            "--steamless",
            "--customdll",
            "a.dll",
            "other",
            "--customdll",
            "b",
            "--customdll",
        ];
        assert_eq!(custom_dlls(args.map(OsString::from)), ["a.dll", "b"]);
    }

    /// Here, the "game" is the test executable.
    #[test]
    fn describes_the_game_the_mod_and_windows() {
        let exe = module::path(std::ptr::null_mut());
        let missing = Ok(PathBuf::from(r"C:\no such folder\my_mod.dll"));
        let lines = describe(&missing, &exe, Loader::Nucleus);
        let line = |start: &str| {
            let found = lines.iter().find(|line| line.starts_with(start));
            found.unwrap_or_else(|| panic!("no {start} in {lines:?}"))
        };
        assert!(line("mod: ").contains(r"C:\no such folder\my_mod.dll"));
        assert!(line("mod: ").contains("os error"), "{lines:?}");
        assert!(line("game: ").contains(" bytes, changed 20"), "{lines:?}");
        assert!(line("game's symbols: ").contains(".pdb "), "{lines:?}");
        assert!(line("pdbs.zip: ").contains("os error"), "{lines:?}");
        assert!(line("loaded by ").contains("Nucleus"));
        assert_eq!(line("launch options: "), "launch options: no --customdll");
        assert_eq!(line("Nucleus: "), "Nucleus: not loaded");
        assert!(line("Windows 10.0.").len() > "Windows 10.0.".len());
    }
}
