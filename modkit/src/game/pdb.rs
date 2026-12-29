//! Finding the PDB the running executable was built with: its CodeView record names it, and the
//! game's `pdbs.zip` holds it, extracted into a cache directory once. A cached PDB that
//! was damaged is replaced by extracting it again.

use std::fs::{self, File};
use std::io::{BufReader, ErrorKind, Read};
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::System::Diagnostics::Debug::{
    IMAGE_DEBUG_DIRECTORY, IMAGE_DEBUG_TYPE_CODEVIEW, IMAGE_DIRECTORY_ENTRY_DEBUG,
    IMAGE_NT_HEADERS64,
};
use windows_sys::Win32::System::SystemServices::IMAGE_DOS_HEADER;

use crate::problem::{Problem, ProblemKind};
use crate::{Result, log};

/// The executable's CodeView record, which identifies the exact PDB it was built with.
pub struct CodeView {
    pub guid: [u8; 16],
    pub age: u32,
    pub pdb_name: String,
}

impl CodeView {
    pub fn id(&self) -> String {
        let mut id: String = self.guid.iter().map(|b| format!("{b:02X}")).collect();
        id.push_str(&format!("{:X}", self.age));
        id
    }
}

/// Reads the CodeView (RSDS) debug record and the image size from a mapped PE image.
///
/// # Safety
///
/// `base` must point to a PE image mapped by the Windows loader.
pub unsafe fn read_codeview(base: usize) -> Result<(CodeView, u32)> {
    // SAFETY: `base` is a mapped PE image, as guaranteed by the caller, so its headers, its debug
    // directory and the records that points to are mapped and readable.
    unsafe {
        let dos = &*(base as *const IMAGE_DOS_HEADER);
        if dos.e_magic != 0x5A4D {
            return Err("game executable has no MZ header".into());
        }
        let nt = &*((base + dos.e_lfanew as usize) as *const IMAGE_NT_HEADERS64);
        if nt.Signature != 0x0000_4550 {
            return Err("game executable has no PE header".into());
        }
        let image_size = nt.OptionalHeader.SizeOfImage;
        let directory = nt.OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_DEBUG as usize];
        let count = directory.Size as usize / size_of::<IMAGE_DEBUG_DIRECTORY>();
        let entries = (base + directory.VirtualAddress as usize) as *const IMAGE_DEBUG_DIRECTORY;
        for i in 0..count {
            let entry = &*entries.add(i);
            if entry.Type != IMAGE_DEBUG_TYPE_CODEVIEW || entry.AddressOfRawData == 0 {
                continue;
            }
            let record = (base + entry.AddressOfRawData as usize) as *const u8;
            if std::slice::from_raw_parts(record, 4) != b"RSDS" {
                continue;
            }
            let mut guid = [0u8; 16];
            guid.copy_from_slice(std::slice::from_raw_parts(record.add(4), 16));
            let age = ptr::read_unaligned(record.add(20) as *const u32);
            let path = std::ffi::CStr::from_ptr(record.add(24).cast())
                .to_string_lossy()
                .into_owned();
            // The record holds the build machine's full path; the zip only has the file name.
            let pdb_name = path.rsplit(['\\', '/']).next().unwrap_or(&path).to_owned();
            return Ok((
                CodeView {
                    guid,
                    age,
                    pdb_name,
                },
                image_size,
            ));
        }
        Err("game executable has no CodeView debug record".into())
    }
}

/// Opens the PDB named in the CodeView record with `open`. It's extracted from the game's `pdbs.zip`
/// first, unless a previous run already did. The cache is keyed by the PDB's GUID, so a game update
/// gets a fresh extraction.
///
/// A cached PDB that isn't what `pdbs.zip` has is replaced first. That's checked instead of trying to
/// open it, because DbgHelp keeps a damaged PDB open after failing to load it, and then it can't be
/// replaced for as long as the game runs. If `pdbs.zip` turns out to be from another version of the
/// game, the cached one was fine.
pub fn open_cached<T>(
    game_dir: &Path,
    cache_dir: &Path,
    codeview: &CodeView,
    open: impl FnOnce(&Path) -> std::result::Result<T, Problem>,
) -> std::result::Result<T, Problem> {
    let cached = cache_dir.join(codeview.id()).join(&codeview.pdb_name);
    if cached.is_file() {
        // If the zip can't tell, the cached PDB may well be fine.
        if is_intact(&cached, game_dir, codeview).unwrap_or(true) {
            return open(&cached);
        }
        match extract(game_dir, cache_dir, codeview) {
            Err(problem) if problem.kind == ProblemKind::SymbolsMismatched => {
                log::info(&format!(
                    "using the symbols cached earlier: {}",
                    problem.details.join("; ")
                ));
                return open(&cached);
            }
            Ok(_) => log::warn("replaced the cached copy of the game's symbols, which was damaged"),
            Err(problem) => return Err(problem),
        }
        return open(&cached);
    }
    open(&extract(game_dir, cache_dir, codeview)?)
}

/// Whether the PDB at `cached` is the one in the game's `pdbs.zip`, or `None` if that can't be read.
fn is_intact(cached: &Path, game_dir: &Path, codeview: &CodeView) -> Option<bool> {
    let mut archive = open_zip(game_dir).ok()?;
    let name = entry_name(&archive, codeview)?;
    let entry = archive.by_name(&name).ok()?;
    let Ok(pdb) = fs::read(cached) else {
        return Some(false);
    };
    let mut crc = flate2::Crc::new();
    crc.update(&pdb);
    Some(pdb.len() as u64 == entry.size() && crc.sum() == entry.crc32())
}

type Zip = zip::ZipArchive<BufReader<File>>;

fn zip_path(game_dir: &Path) -> PathBuf {
    game_dir.join("pdbs.zip")
}

fn unreadable(what: &str, error: &dyn std::fmt::Display) -> Problem {
    let detail = format!("cannot read {what}: {error}");
    Problem::new(ProblemKind::SymbolsUnreadable, detail)
}

fn open_zip(game_dir: &Path) -> std::result::Result<Zip, Problem> {
    let path = zip_path(game_dir);
    let name = path.display().to_string();
    let file = File::open(&path).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            let detail = format!("{name} not found: {e}");
            Problem::new(ProblemKind::SymbolsMissing, detail)
        } else {
            unreadable(&name, &e)
        }
    })?;
    zip::ZipArchive::new(BufReader::new(file)).map_err(|e| unreadable(&name, &e))
}

/// The name of the PDB's entry in the zip, whose case can differ.
fn entry_name(archive: &Zip, codeview: &CodeView) -> Option<String> {
    let mut names = archive.file_names();
    let name = names.find(|name| name.eq_ignore_ascii_case(&codeview.pdb_name))?;
    Some(name.to_owned())
}

/// Extracts the PDB named in the CodeView record from the game's `pdbs.zip` into the cache, replacing
/// the one that's there.
fn extract(
    game_dir: &Path,
    cache_dir: &Path,
    codeview: &CodeView,
) -> std::result::Result<PathBuf, Problem> {
    let mut archive = open_zip(game_dir)?;
    let zip_name = zip_path(game_dir).display().to_string();
    let entry_name = entry_name(&archive, codeview).ok_or_else(|| {
        let found: Vec<&str> = archive.file_names().take(20).collect();
        Problem::new(
            ProblemKind::SymbolsMismatched,
            format!(
                "{zip_name} does not contain {}, only {found:?}",
                codeview.pdb_name
            ),
        )
    })?;
    // Read as a whole before writing it, so that it's clear which of the two failed.
    let mut pdb = Vec::new();
    archive
        .by_name(&entry_name)
        .map_err(|e| unreadable(&format!("{entry_name} in {zip_name}"), &e))?
        .read_to_end(&mut pdb)
        .map_err(|e| unreadable(&format!("{entry_name} in {zip_name}"), &e))?;

    // Its header has the GUID, which is unlikely to be anywhere by chance.
    if !pdb.windows(16).any(|bytes| bytes == codeview.guid) {
        return Err(Problem::new(
            ProblemKind::SymbolsMismatched,
            format!(
                "{entry_name} in {zip_name} isn't the one the running game executable was built with ({})",
                codeview.id()
            ),
        ));
    }

    let id = codeview.id();
    let dir = cache_dir.join(&id);
    let pdb_path = dir.join(&codeview.pdb_name);
    let cannot_write = |detail| Problem::new(ProblemKind::CannotWrite, detail);
    fs::create_dir_all(&dir)
        .map_err(|e| cannot_write(format!("cannot create {}: {e}", dir.display())))?;
    // Written under a temporary name so an interrupted extraction is never mistaken for a complete one.
    let partial = dir.join(format!("{}.partial", codeview.pdb_name));
    if let Err(error) = fs::write(&partial, &pdb).and_then(|()| fs::rename(&partial, &pdb_path)) {
        let _ = fs::remove_file(&partial);
        return Err(cannot_write(format!(
            "cannot write {} ({} bytes): {error}",
            pdb_path.display(),
            pdb.len()
        )));
    }
    log::info(&format!("extracted {entry_name} from pdbs.zip"));
    remove_stale_cache_entries(cache_dir, &id);
    Ok(pdb_path)
}

/// Deletes PDBs extracted for previous game versions. Only touches directories whose names look like
/// our cache keys (GUID + age in hex), so nothing else can be deleted by accident.
fn remove_stale_cache_entries(cache_dir: &Path, current_id: &str) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let looks_like_key = name.len() > 32 && name.chars().all(|c| c.is_ascii_hexdigit());
        if looks_like_key && name != current_id && entry.path().is_dir() {
            match fs::remove_dir_all(entry.path()) {
                Ok(()) => log::info(&format!(
                    "removed symbols cached for an older game version ({name})"
                )),
                Err(e) => log::warn(&format!(
                    "cannot remove symbols cached for an older game version, which is harmless but takes \
                     up some space: {}: {e}",
                    entry.path().display()
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn ids_are_the_guid_and_age_in_hex() {
        let codeview = CodeView {
            guid: std::array::from_fn(|i| i as u8 * 0x11),
            age: 0x1A,
            pdb_name: "game.pdb".into(),
        };
        assert_eq!(codeview.id(), "00112233445566778899AABBCCDDEEFF1A");
    }

    #[test]
    fn only_symbols_cached_for_other_game_versions_are_removed() {
        let cache = std::env::temp_dir().join(format!("modkit_pdb_cache_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache);
        let (current, old) = (
            "0123456789ABCDEF0123456789ABCDEF1",
            "FEDCBA9876543210FEDCBA98765432102",
        );
        let kept_dirs = [
            current,
            "0123456789ABCDEF0123456789ABCDEF",
            "not a cache key, but quite long",
        ];
        for dir in kept_dirs.iter().chain([&old]) {
            fs::create_dir_all(cache.join(dir)).unwrap();
            fs::write(cache.join(dir).join("game.pdb"), b"pdb").unwrap();
        }
        let kept_file = "ABCDEF0123456789ABCDEF0123456789A";
        fs::write(cache.join(kept_file), b"not a folder").unwrap();

        remove_stale_cache_entries(&cache, current);
        let mut left: Vec<String> = fs::read_dir(&cache)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        let mut expected: Vec<&str> = kept_dirs.iter().copied().chain([kept_file]).collect();
        expected.sort();
        assert_eq!(left, expected);
        fs::remove_dir_all(&cache).unwrap();
    }

    /// A game folder whose `pdbs.zip` holds `game.pdb` with the given contents, and a cache folder.
    fn game_with_pdb(test: &str, contents: &[u8]) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("modkit_pdb_{test}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut zip = zip::ZipWriter::new(File::create(dir.join("pdbs.zip")).unwrap());
        zip.start_file("Game.PDB", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(contents).unwrap();
        zip.finish().unwrap();
        let cache = dir.join("cache");
        (dir, cache)
    }

    fn codeview() -> CodeView {
        CodeView {
            guid: [0xAB; 16],
            age: 1,
            pdb_name: "game.pdb".into(),
        }
    }

    /// The contents of the PDB `codeview` identifies.
    fn good() -> Vec<u8> {
        [b"PDB ".as_slice(), &codeview().guid, b" symbols"].concat()
    }

    /// Accepts only that PDB.
    fn open(path: &Path) -> std::result::Result<&'static str, Problem> {
        if fs::read(path).unwrap() == good() {
            Ok("good")
        } else {
            Err(Problem::new(ProblemKind::SymbolsUnreadable, "damaged"))
        }
    }

    #[test]
    fn a_cached_pdb_is_used_without_the_zip() {
        let (dir, cache) = game_with_pdb("cached", &good());
        assert_eq!(
            open_cached(&dir, &cache, &codeview(), open).unwrap(),
            "good"
        );
        fs::remove_file(dir.join("pdbs.zip")).unwrap();
        assert_eq!(
            open_cached(&dir, &cache, &codeview(), open).unwrap(),
            "good"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Whatever it looks like: DbgHelp isn't to find out.
    #[test]
    fn a_damaged_cached_pdb_is_replaced_before_it_is_opened() {
        let (dir, cache) = game_with_pdb("damaged", &good());
        let cached = cache.join(codeview().id());
        fs::create_dir_all(&cached).unwrap();
        fs::write(cached.join("other"), "kept").unwrap();
        let changed = good().iter().map(|byte| byte ^ 1).collect();
        for damaged in [changed, good()[..9].to_vec(), Vec::new()] {
            fs::write(cached.join("game.pdb"), &damaged).unwrap();
            let opened = open_cached(&dir, &cache, &codeview(), open);
            assert_eq!(opened.unwrap(), "good", "{damaged:?}");
        }
        let left = fs::read_dir(&cached).unwrap().count();
        assert_eq!(left, 2, "only the PDB was replaced");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Such as after an update that didn't finish.
    #[test]
    fn a_zip_of_another_game_version_replaces_nothing() {
        let (dir, cache) = game_with_pdb("other_version", b"another PDB");
        let opened = open_cached(&dir, &cache, &codeview(), open);
        assert_eq!(opened.unwrap_err().kind, ProblemKind::SymbolsMismatched);
        assert!(!cache.exists());

        let cached = cache.join(codeview().id());
        fs::create_dir_all(&cached).unwrap();
        fs::write(cached.join("game.pdb"), good()).unwrap();
        let opened = open_cached(&dir, &cache, &codeview(), open);
        assert_eq!(opened.unwrap(), "good");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_is_wrong_with_the_games_symbols_is_told_apart() {
        let (dir, cache) = game_with_pdb("kinds", &good());
        let kind = |cache: &Path, codeview: &CodeView| {
            let result = open_cached(&dir, cache, codeview, open);
            result.unwrap_err().kind
        };
        let other = CodeView {
            pdb_name: "other.pdb".into(),
            ..codeview()
        };
        assert_eq!(kind(&cache, &other), ProblemKind::SymbolsMismatched);
        // A file where the cache folder should be.
        let blocked = dir.join("pdbs.zip");
        assert_eq!(kind(&blocked, &codeview()), ProblemKind::CannotWrite);
        fs::write(dir.join("pdbs.zip"), "not a zip").unwrap();
        assert_eq!(kind(&cache, &codeview()), ProblemKind::SymbolsUnreadable);
        fs::remove_file(dir.join("pdbs.zip")).unwrap();
        assert_eq!(kind(&cache, &codeview()), ProblemKind::SymbolsMissing);
        fs::remove_dir_all(&dir).unwrap();
    }
}
