//! Shared child-process spawn configuration.
//!
//! Every process the device spawns on Windows (the exec shell,
//! tracked long-lived procs, MCP servers) must be created with
//! CREATE_NO_WINDOW. The device host is a GUI app with no console
//! of its own, so a console-subsystem child (cmd.exe, npx, python)
//! would otherwise allocate a brand-new visible console window on
//! the user's desktop at every spawn — the System32 cmd flashes
//! reported on 2026-12-01, worst while a chat iterated exec calls.
//! CREATE_NO_WINDOW creates the child with no console at all;
//! stdin/stdout/stderr are pipes (or null) at every spawn site, so
//! output capture, stdin writes and exit codes are unaffected.
//!
//! All spawn sites route through `no_window` so any future spawn
//! inherits the flag. No STARTUPINFO is built by hand anywhere in
//! the codebase (tokio builds it internally), so the creation flag
//! is the whole mechanism; there is no separate SW_HIDE to set.

use tokio::process::Command;

/// Win32 CREATE_NO_WINDOW process creation flag (0x08000000).
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The creation flags every device spawn uses, exposed as a value
/// so tests can pin the contract: CREATE_NO_WINDOW on Windows,
/// 0 elsewhere (the helper is a no-op off Windows).
#[cfg(windows)]
pub const SPAWN_CREATION_FLAGS: u32 = CREATE_NO_WINDOW;
#[cfg(not(windows))]
pub const SPAWN_CREATION_FLAGS: u32 = 0;

/// Apply the shared spawn configuration to a command that is about
/// to be spawned. Returns the command for chaining.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression pin for the 2026-12-01 cmd-flash fix: the flags
    /// every spawn uses must include CREATE_NO_WINDOW on Windows,
    /// with the exact Win32 value.
    #[cfg(windows)]
    #[test]
    fn spawn_flags_are_create_no_window_on_windows() {
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
        assert_eq!(SPAWN_CREATION_FLAGS & CREATE_NO_WINDOW, CREATE_NO_WINDOW);
    }

    /// Off Windows the helper must stay a no-op so Linux builds
    /// (agent, relay, CLI, test suites) behave exactly as before.
    #[cfg(not(windows))]
    #[test]
    fn spawn_flags_are_zero_off_windows() {
        assert_eq!(SPAWN_CREATION_FLAGS, 0);
    }

    #[test]
    fn no_window_applies_without_panicking() {
        let mut c = Command::new("cmd");
        let _ = no_window(&mut c);
    }
}
