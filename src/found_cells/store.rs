//! The file the found cells are kept in, in the game folder (`primordialis_qol_detected.bin`),
//! written with postcard. Like the game's saves, it holds one run of each kind: the normal run and
//! the sandbox, each replaced when a new one is started.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use modkit::{log, storage};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "detected.bin";
/// Bumped whenever the format changes: a file of another version is started over
/// from, and a copy of it is kept.
const VERSION: u32 = 1;

/// Which of the game's saves a run is kept in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Slot {
    Normal,
    Sandbox,
}

/// Identifies a run in any game session: the save it's kept in, its world's seed, and when it was
/// started (the bits of the timestamp the game saves with it), which tells apart runs started from
/// the same seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub slot: Slot,
    pub seed: u32,
    pub started: u64,
}

/// A found cell: which one (its material's id), and where it lies.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub material: u32,
    pub position: [f32; 2],
}

#[derive(Serialize, Deserialize)]
struct Contents {
    version: u32,
    /// At most one per slot.
    runs: Vec<RunCells>,
}

#[derive(Serialize, Deserialize)]
struct RunCells {
    run: Run,
    cells: Vec<Cell>,
}

/// The found cells of every run in the file, read the first time they're needed.
#[derive(Default)]
pub struct Store {
    runs: Option<Vec<RunCells>>,
    /// Whether the file has cells that couldn't be read or copied: then it's never written to, so
    /// that they aren't lost.
    keep_file: bool,
    /// Whether writing the file failed already, so that it's only logged once.
    warned: bool,
    /// Whether how long saving takes was logged: once, since it's done on the render thread.
    timed: bool,
}

impl Store {
    /// The found cells of `run`: none if the file has no record of it.
    pub fn cells(&mut self, run: Run) -> Vec<Cell> {
        self.runs()
            .iter()
            .find(|recorded| recorded.run == run)
            .map(|recorded| recorded.cells.clone())
            .unwrap_or_default()
    }

    /// Sets the found cells of `run`. They replace those of any other run in its slot: the game
    /// replaced that run's save when this one was started.
    pub fn set(&mut self, run: Run, cells: Vec<Cell>) {
        let runs = self.runs();
        runs.retain(|recorded| recorded.run.slot != run.slot);
        runs.push(RunCells { run, cells });
    }

    /// Writes the file, unless that would lose what's in it. Returns whether that worked: if not, it's
    /// worth trying again.
    pub fn save(&mut self) -> bool {
        storage::path(FILE).is_some_and(|path| self.save_to(&path))
    }

    fn save_to(&mut self, path: &Path) -> bool {
        self.runs();
        if self.keep_file {
            return true;
        }
        let started = Instant::now();
        let contents = Contents {
            version: VERSION,
            runs: std::mem::take(self.runs()),
        };
        let bytes = postcard::to_allocvec(&contents);
        self.runs = Some(contents.runs);
        // Written next to it first, so that a crash halfway never leaves a broken file.
        let partial = path.with_extension("bin.partial");
        let written = match bytes {
            Ok(bytes) => fs::write(&partial, bytes).and_then(|()| fs::rename(&partial, path)),
            Err(error) => Err(std::io::Error::other(error)),
        };
        match written {
            Ok(()) if !self.timed => {
                self.timed = true;
                log::info(&format!(
                    "saved the found cells in {:.1?}",
                    started.elapsed()
                ));
                true
            }
            Ok(()) => true,
            Err(error) => {
                if !self.warned {
                    self.warned = true;
                    log::warn(&format!(
                        "cannot save the found cells, so the ones found from now on may be forgotten when the \
                         game closes: {}: {error}. The mod keeps trying. Check that the drive has free space.",
                        path.display()
                    ));
                }
                false
            }
        }
    }

    fn runs(&mut self) -> &mut Vec<RunCells> {
        self.runs.get_or_insert_with(|| {
            let read = storage::path(FILE).map_or(Some(Vec::new()), |path| read(&path));
            self.keep_file = read.is_none();
            read.unwrap_or_default()
        })
    }
}

/// How often to try to read the file, and how long to wait in between: another program, such as a
/// virus scanner, may have it open for a moment.
const READ_ATTEMPTS: u32 = 5;
const READ_RETRY_DELAY: Duration = Duration::from_millis(20);

/// The runs in the file at `path`. Empty if there's no file yet, or if it can't be used but a copy of
/// it was kept. `None` if it may have runs that writing to it would lose.
fn read(path: &Path) -> Option<Vec<RunCells>> {
    let mut attempt = 1;
    let bytes = loop {
        match fs::read(path) {
            Ok(bytes) => break bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) if attempt < READ_ATTEMPTS => {
                attempt += 1;
                thread::sleep(READ_RETRY_DELAY);
            }
            Err(error) => {
                log::warn(&format!(
                    "cannot read the cells found earlier, so the map doesn't show them now, and cells found \
                     from now on aren't remembered, to not overwrite them. Restart the game to try again; if \
                     that doesn't help, restart your PC, in case another program keeps the file in use. The \
                     file: {}: {error}",
                    path.display()
                ));
                return None;
            }
        }
    };
    match postcard::from_bytes::<Contents>(&bytes) {
        Ok(contents) if contents.version == VERSION => Some(contents.runs),
        Ok(contents) => {
            log::warn(&format!(
                "the cells found earlier were saved by another version of the mod, so they don't show until \
                 you come near them again: {} has format {}, this version uses {VERSION}",
                path.display(),
                contents.version
            ));
            keep_copy(path, &bytes).then(Vec::new)
        }
        Err(error) => {
            log::warn(&format!(
                "the cells found earlier can't be read, so they don't show until you come near them again: {} \
                 ({} bytes) is damaged, or from another version of the mod: {error}",
                path.display(),
                bytes.len()
            ));
            keep_copy(path, &bytes).then(Vec::new)
        }
    }
}

/// Copies the file at `path`, which can't be used and has the contents `bytes`, next to it, since the
/// next save replaces it: the version of the mod that wrote it can still use it. Earlier copies are
/// kept too. Returns whether there is a copy.
fn keep_copy(path: &Path, bytes: &[u8]) -> bool {
    let copies = (1u32..).map(|n| match n {
        1 => path.with_extension("bin.bak"),
        n => path.with_extension(format!("bin.bak{n}")),
    });
    for copy in copies {
        match fs::read(&copy) {
            Ok(copied) if copied == bytes => return true,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return match fs::write(&copy, bytes) {
                    Ok(()) => {
                        log::info(&format!("kept a copy of them: {}", copy.display()));
                        true
                    }
                    Err(error) => {
                        let _ = fs::remove_file(&copy);
                        log::warn(&format!(
                            "cells found from now on aren't remembered, to not overwrite the earlier \
                             ones: cannot copy those to {}: {error}. Check that the drive has free space.",
                            copy.display()
                        ));
                        false
                    }
                };
            }
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(slot: Slot, seed: u32, started: u64) -> Run {
        Run {
            slot,
            seed,
            started,
        }
    }

    fn empty() -> Store {
        Store {
            runs: Some(Vec::new()),
            ..Store::default()
        }
    }

    const CELL: Cell = Cell {
        material: 1,
        position: [0.0, 0.0],
    };

    #[test]
    fn contents_round_trip() {
        let contents = Contents {
            version: VERSION,
            runs: vec![RunCells {
                run: run(Slot::Sandbox, 42, 1234.5f64.to_bits()),
                cells: vec![Cell {
                    material: 0x8000_0012,
                    position: [-120.5, 3000.25],
                }],
            }],
        };
        let bytes = postcard::to_allocvec(&contents).unwrap();
        let back: Contents = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back.version, VERSION);
        assert_eq!(back.runs[0].run, contents.runs[0].run);
        assert_eq!(back.runs[0].cells, contents.runs[0].cells);
    }

    /// A folder of its own for a test, emptied.
    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "primordialis_qol_store_test_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn saved_cells_are_read_back() {
        let dir = test_dir("saved");
        let path = dir.join("detected.bin");
        let mut store = empty();
        store.set(run(Slot::Normal, 7, 1), vec![CELL]);
        store.set(run(Slot::Sandbox, 8, 2), Vec::new());
        assert!(store.save_to(&path));
        assert!(store.save_to(&path), "and again, over the last one");

        let runs = read(&path).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].run, run(Slot::Normal, 7, 1));
        assert_eq!(runs[0].cells, [CELL]);
        assert_eq!(runs[1].run, run(Slot::Sandbox, 8, 2));
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "nothing is left beside it"
        );
        assert_eq!(
            store.cells(run(Slot::Normal, 7, 1)),
            [CELL],
            "saving keeps them"
        );

        assert!(!store.save_to(&dir.join("missing").join("detected.bin")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_that_cant_be_used_start_over() {
        let dir = test_dir("unusable");
        let path = dir.join("detected.bin");
        assert!(read(&path).unwrap().is_empty(), "no file yet");

        fs::write(&path, b"\xFF\xFF\xFF").unwrap();
        assert!(read(&path).unwrap().is_empty(), "not the format");
        assert!(read(&path).unwrap().is_empty(), "copied once");

        let contents = Contents {
            version: VERSION + 1,
            runs: vec![RunCells {
                run: run(Slot::Normal, 7, 1),
                cells: vec![CELL],
            }],
        };
        fs::write(&path, postcard::to_allocvec(&contents).unwrap()).unwrap();
        assert!(read(&path).unwrap().is_empty(), "another version");
        // Both are kept.
        assert_eq!(
            fs::read(dir.join("detected.bin.bak")).unwrap(),
            b"\xFF\xFF\xFF"
        );
        assert_eq!(
            fs::read(dir.join("detected.bin.bak2")).unwrap(),
            fs::read(&path).unwrap()
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cant_be_read_now_is_never_written_to() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = test_dir("in_use");
        let path = dir.join("detected.bin");
        fs::write(&path, "earlier cells").unwrap();
        let in_use = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(read(&path).is_none());
        drop(in_use);

        let mut store = Store {
            keep_file: true,
            ..empty()
        };
        store.set(run(Slot::Normal, 7, 1), vec![CELL]);
        assert_eq!(
            store.cells(run(Slot::Normal, 7, 1)),
            [CELL],
            "until it closes"
        );
        assert!(store.save_to(&path), "nothing to try again");
        assert_eq!(fs::read(&path).unwrap(), b"earlier cells");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_run_on_the_same_seed_starts_with_nothing_found() {
        let mut store = empty();
        store.set(run(Slot::Normal, 7, 1), vec![CELL]);
        assert_eq!(store.cells(run(Slot::Normal, 7, 1)), [CELL]);
        assert!(store.cells(run(Slot::Normal, 7, 2)).is_empty());
    }

    #[test]
    fn normal_runs_and_sandboxes_are_kept_apart() {
        let mut store = empty();
        store.set(run(Slot::Normal, 7, 1), vec![CELL]);
        // A new sandbox, even of the same seed and time, leaves the normal run alone.
        store.set(run(Slot::Sandbox, 7, 1), Vec::new());
        assert_eq!(store.cells(run(Slot::Normal, 7, 1)), [CELL]);
        assert!(store.cells(run(Slot::Sandbox, 7, 1)).is_empty());
        // A new normal run replaces the old one, and leaves the sandbox alone.
        store.set(run(Slot::Sandbox, 8, 2), vec![CELL]);
        store.set(run(Slot::Normal, 9, 3), Vec::new());
        assert!(store.cells(run(Slot::Normal, 7, 1)).is_empty());
        assert_eq!(store.cells(run(Slot::Sandbox, 8, 2)), [CELL]);
        assert_eq!(store.runs().len(), 2);
    }
}
