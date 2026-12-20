//! Process-wide cooperative interrupt flag for Ctrl-C cleanup.

use std::sync::atomic::{
    AtomicBool,
    Ordering,
};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Request cooperative cancellation of discovery or a session.
pub fn request_interrupt() {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Clear a previously requested interrupt (for embedded callers reusing the
/// process after a cancelled run).
pub fn clear_interrupt() {
    INTERRUPTED.store(false, Ordering::SeqCst);
}

/// Whether an interrupt was requested.
#[must_use]
pub fn interrupt_requested() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

/// Install a Ctrl-C handler that requests cooperative cancellation.
///
/// The handler only flips the atomic flag; discovery and session loops notice
/// it, unwind through their normal cleanup paths, and remove only the ADB
/// forwards created by this run.
///
/// # Errors
///
/// Returns the handler installation error as text when the platform refuses a
/// second handler or signal registration fails.
pub fn install_ctrl_c_handler() -> Result<(), String> {
    ctrlc::set_handler(request_interrupt).map_err(|err| err.to_string())
}
