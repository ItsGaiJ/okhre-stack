// SPDX-License-Identifier: GPL-3.0-or-later

//! All OS-specific code: job object, process spawn, graceful stop, pipe ACL.
//!
//! Exposed through a trait so macOS/Linux can be added later; only the
//! Windows implementation exists, behind `#[cfg(windows)]`.

#[cfg(windows)]
pub mod autostart;
#[cfg(windows)]
pub mod certstore;
pub mod console;
#[cfg(windows)]
pub mod crypto;
#[cfg(windows)]
pub mod dialog;
#[cfg(windows)]
pub mod env;
// It names the user by the SID the pipe code reads.
#[cfg(all(windows, feature = "pipe"))]
pub mod folder;
pub mod gui_settings;
#[cfg(windows)]
pub mod launch;
#[cfg(all(windows, feature = "pipe"))]
pub mod pipe;
#[cfg(windows)]
pub mod ports;
#[cfg(windows)]
pub mod programs;
#[cfg(windows)]
pub mod system;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use crate::win::WindowsPlatform as Native;

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("{call} failed: {source}")]
    Os {
        call: &'static str,
        #[source]
        source: std::io::Error,
    },
    #[error("a job object named {0} already exists; is another agent running?")]
    JobExists(String),
    /// The user said no to a Windows prompt (UAC, certificate store).
    #[error("cancelled by the user")]
    Cancelled,
}

pub trait Platform: Send + Sync + 'static {
    /// Puts the current process in the kill-on-close container, so that every
    /// child (and grandchild) spawned afterwards dies with it.
    fn contain_current_process(&self) -> Result<(), PlatformError>;

    /// Fallback when [`Platform::contain_current_process`] fails: adds one
    /// already-running child to the container. Processes the child spawned
    /// before this call are not covered.
    fn contain_child(&self, pid: u32) -> Result<(), PlatformError>;

    /// Configures a command for a background child: no console window.
    fn prepare_background(&self, cmd: &mut std::process::Command);

    /// True when an exit code means the program could not load a DLL it
    /// needs, typically a missing Visual C++ runtime.
    fn is_missing_dll_exit(&self, code: i32) -> bool;

    /// The ids of the processes in the container, the agent included; empty
    /// when they cannot be read.
    fn contained_processes(&self) -> Vec<u32>;

    /// The command interpreter project processes run in: `cmd.exe`.
    fn shell(&self) -> std::path::PathBuf;

    /// Configures `cmd`, made for [`Platform::shell`], to run `line` as
    /// typed, with no window, created suspended for [`Platform::own_job`].
    fn prepare_shell(&self, cmd: &mut std::process::Command, line: &str);

    /// Puts a child that [`Platform::prepare_shell`] created suspended in the
    /// container and in a job of its own nested in it, then lets it run. On
    /// an error the child is still suspended: the caller kills it.
    fn own_job(&self, pid: u32) -> Result<Box<dyn ChildJob>, PlatformError>;
}

/// A child's own job: everything it started, and their children, are in it.
/// Dropping it ends them all.
pub trait ChildJob: Send + Sync {
    fn terminate(&self);

    /// Empty when they cannot be read.
    fn process_ids(&self) -> Vec<u32>;
}
