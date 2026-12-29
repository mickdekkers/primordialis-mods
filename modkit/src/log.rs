//! Minimal file logger, in the game folder. Each run of the game gets a new log, and the previous
//! one is kept as `.log.bak`: after a crash, the log that saw it is still there once the game is
//! started again. Builds the hot reload host swaps in append to the log of the game they're loaded
//! into. When the game folder can't be written to, the log goes to the folder for temporary files
//! instead: that's exactly when it's needed to find out why the mod doesn't work.
//!
//! Every entry starts with `[time] level: `. The further lines of an entry that has several are
//! indented, so that a line starting with `[` always starts a new entry.
//!
//! Messages aren't sent to `OutputDebugString`: without a debugger it raises an exception, which the
//! game's crash handler could take for a crash.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::System::SystemInformation::GetLocalTime;

/// What the further lines of an entry start with.
const CONTINUATION: &str = "    ";

struct Log {
    file: File,
    path: PathBuf,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// Opens the first log that can be opened at one of `paths`: the one this process started, or a new
/// one, keeping the previous one as `<path>.bak`. A log's first line names the process it belongs to,
/// since each build the hot reload host loads starts afresh and can't tell otherwise whether it's the
/// first in this game.
pub(crate) fn init(paths: &[PathBuf]) {
    let header = format!("log of process {}", std::process::id());
    let (opened, failures) = open_first(paths, &header);
    let started = opened.as_ref().is_some_and(|(_, started)| *started);
    *LOG.lock().unwrap_or_else(PoisonError::into_inner) = opened.map(|(log, _)| log);
    if started {
        info(&header);
    }
    if !failures.is_empty() {
        warn(&format!(
            "the log is here because it can't be written where it belongs: {}",
            failures.join("; ")
        ));
    }
}

/// The path of the log being written, if there is one.
pub(crate) fn path() -> Option<PathBuf> {
    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    log.as_ref().map(|log| log.path.clone())
}

/// The first log that can be opened at one of `paths`, whether it's a new one, and why the ones
/// before it couldn't be opened.
fn open_first(paths: &[PathBuf], header: &str) -> (Option<(Log, bool)>, Vec<String>) {
    let mut failures = Vec::new();
    for path in paths {
        match open(path, header) {
            Ok(opened) => return (Some(opened), failures),
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
    }
    (None, failures)
}

/// Opens the log at `path`, and returns whether it's a new one.
fn open(path: &Path, header: &str) -> io::Result<(Log, bool)> {
    let ours = first_line(path).is_some_and(|line| line.ends_with(header));
    if !ours {
        // Fails if there's no log yet, which is fine.
        let _ = fs::rename(path, path.with_extension("log.bak"));
        File::create(path)?;
    }
    // Only ever appended to: while the hot reload host swaps builds, both write to the log, each
    // through its own handle, and would otherwise write over each other's lines.
    let file = OpenOptions::new().append(true).open(path)?;
    let path = path.to_owned();
    Ok((Log { file, path }, !ours))
}

/// The first line of the file at `path`, if it can be read. Only reads the start of it: a log from
/// before its first line named the process can have a long one.
fn first_line(path: &Path) -> Option<String> {
    let mut line = String::new();
    let start = File::open(path).ok()?.take(256);
    BufReader::new(start).read_line(&mut line).ok()?;
    Some(line.trim_end().to_owned())
}

/// Closes the log file; later messages are dropped.
pub(crate) fn close() {
    *LOG.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

pub fn info(message: &str) {
    write("info", message);
}

pub fn warn(message: &str) {
    write("warn", message);
}

pub fn error(message: &str) {
    write("error", message);
}

fn write(level: &str, message: &str) {
    let mut log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(log) = log.as_mut() else { return };
    // In one write: appended as a whole, even between lines another build writes to the log.
    let entry = entry(&local_time(), level, message);
    let _ = log.file.write_all(entry.as_bytes());
    let _ = log.file.flush();
}

/// A log entry: `message`, with its further lines indented.
fn entry(time: &str, level: &str, message: &str) -> String {
    let message = message.trim_end().replace("\r\n", "\n");
    let message = message.replace('\n', &format!("\n{CONTINUATION}"));
    format!("[{time}] {level}: {message}\n")
}

/// The time on the player's clock, so a log attached to a bug report lines up with what they saw.
fn local_time() -> String {
    // SAFETY: `GetLocalTime` only writes the struct it's given, which is plain data.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_run_of_the_game_gets_a_new_log_and_keeps_the_last_one() {
        let dir = std::env::temp_dir().join(format!("modkit_log_test_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (path, backup) = (dir.join("test.log"), dir.join("test.log.bak"));
        // Process 0 is the system's idle process, which no game runs in.
        fs::write(&path, "[time] info: log of process 0\nthe last run\n").unwrap();
        init(std::slice::from_ref(&path));
        assert_eq!(super::path().as_ref(), Some(&path));
        info("this run");
        // The next build opens the log while this one still writes to it.
        let mut next_build = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(next_build, "the next build").unwrap();
        info("stopping");
        // The next build swapped in.
        init(std::slice::from_ref(&path));
        info("after a hot reload");
        warn("a warning");
        error("an error");
        close();
        assert_eq!(super::path(), None);
        info("after closing");
        let log = fs::read_to_string(&path).unwrap();
        let header = format!("log of process {}", std::process::id());
        assert!(log.lines().next().unwrap().ends_with(&header), "{log}");
        assert_eq!(log.matches("log of process").count(), 1, "{log}");
        for line in [
            "this run",
            "the next build",
            "stopping",
            "after a hot reload",
        ] {
            assert!(log.contains(line), "{line}: {log}");
        }
        assert!(!log.contains("the last run"));
        assert!(!log.contains("after closing"), "{log}");
        assert!(
            log.contains(
                "] warn: a warning
"
            ) && log.contains(
                "] error: an error
"
            )
        );
        for line in log.lines().filter(|line| line.contains("] info: ")) {
            // [2026-09-30 12:34:56.789]
            let time = &line[1..24];
            let digits = time.bytes().filter(u8::is_ascii_digit).count();
            assert!(line.starts_with('[') && &line[24..26] == "] ", "{line}");
            assert_eq!(digits, 17, "{line}");
            assert_eq!(&time[4..5], "-", "{line}");
        }
        assert!(
            fs::read_to_string(&backup)
                .unwrap()
                .contains("the last run")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn further_lines_of_an_entry_are_indented() {
        assert_eq!(
            entry("time", "error", "first\n  second\r\n[third]\n"),
            "[time] error: first\n      second\n    [third]\n"
        );
        assert_eq!(entry("time", "info", "one line"), "[time] info: one line\n");
    }

    #[test]
    fn the_log_goes_elsewhere_when_it_cant_be_written_where_it_belongs() {
        let dir = std::env::temp_dir().join(format!("modkit_log_else_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (missing, fallback) = (dir.join("missing").join("test.log"), dir.join("test.log"));

        let (opened, failures) = open_first(&[missing.clone(), fallback.clone()], "ours");
        let (mut log, new) = opened.unwrap();
        assert!(new);
        assert_eq!(log.path, fallback);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].starts_with(&missing.display().to_string()));
        // The next build finds the same log.
        log.file.write_all(b"[time] info: ours\n").unwrap();
        let (opened, _) = open_first(&[missing.clone(), fallback], "ours");
        assert!(!opened.unwrap().1);

        let (opened, failures) = open_first(&[missing], "ours");
        assert!(opened.is_none());
        assert_eq!(failures.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }
}
