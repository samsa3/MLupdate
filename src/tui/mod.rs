//! Shared TUI plumbing: terminal setup/teardown guard and TTY detection.
//! The reader and the sources menu both live under this module.

pub mod menu;
pub mod reader;

use std::io::{self, IsTerminal};

use anyhow::{Context, Result};
use ratatui::crossterm::{execute, terminal};

/// True when both stdin and stdout are terminals — the TUI-safe condition.
pub fn is_tty() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// RAII terminal guard: enables raw mode + alternate screen on setup and
/// restores the terminal on every exit path — including `?` errors — via
/// `Drop`.
pub struct TerminalGuard;

impl TerminalGuard {
    pub fn setup() -> Result<TerminalGuard> {
        terminal::enable_raw_mode().context("enabling raw mode")?;
        execute!(io::stdout(), terminal::EnterAlternateScreen)
            .context("entering alternate screen")?;
        Ok(TerminalGuard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), terminal::LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}
