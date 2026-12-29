//! What the mod's panics say, for the log. Catching a panic gives its message, but only a panic hook
//! learns where it happened, so the mod has one while it runs. The hook belongs to the copy of the
//! standard library linked into the mod's DLL: neither the game nor another mod can reach it, and it's
//! removed before the DLL is unloaded.
//!
//! The hook doesn't log, as a feature can panic while the game's threads are paused.

use std::any::Any;
use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::System::Threading::GetCurrentThreadId;

static INSTALLED: AtomicBool = AtomicBool::new(false);
/// The thread that panicked last, and where in the code.
static LAST: Mutex<Option<(u32, String)>> = Mutex::new(None);

/// Starts noting where panics happen.
pub(crate) fn install() {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if let (Some(location), Ok(mut last)) = (info.location(), LAST.try_lock()) {
            *last = Some((current_thread(), location.to_string()));
        }
        default(info);
    }));
}

/// Goes back to the standard library's own hook.
pub(crate) fn uninstall() {
    if INSTALLED.swap(false, Ordering::SeqCst) {
        drop(panic::take_hook());
    }
}

/// Describes a panic just caught on this thread, given its payload.
pub(crate) fn describe(payload: &(dyn Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("no message");
    let last = LAST.lock().unwrap_or_else(PoisonError::into_inner).take();
    match last {
        Some((thread, location)) if thread == current_thread() => {
            format!("panicked at {location}: {message}")
        }
        _ => format!("panicked: {message}"),
    }
}

fn current_thread() -> u32 {
    // SAFETY: Always safe.
    unsafe { GetCurrentThreadId() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The only test that installs the hook, which is shared by the whole process.
    #[test]
    fn panics_are_described_with_where_they_happened() {
        let caught = |message: &'static str| {
            let payload = panic::catch_unwind(|| panic!("{message}")).unwrap_err();
            describe(&*payload)
        };
        assert_eq!(caught("first"), "panicked: first");
        install();
        install();
        // Tests running in parallel may panic in between, on purpose.
        let described = (0..100).map(|_| caught("second"));
        let expected = format!("panicked at {}:", file!());
        assert!(
            { described }.any(|text| text.starts_with(&expected) && text.ends_with(": second"))
        );
        uninstall();
        assert_eq!(caught("third"), "panicked: third");
        assert_eq!(describe(&0), "panicked: no message");
    }
}
