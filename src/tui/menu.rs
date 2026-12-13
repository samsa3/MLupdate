//! Interactive sources menu: every provider with its status; selecting an
//! optional provider without a key opens a masked prompt, validates the key
//! live, and stores it in data/keys.toml on success.
//!
//! The state machine ([`MenuState`]) and the renderer ([`render`]) are pure
//! and unit-testable; [`run`] drives them with crossterm events.

use std::io;

use anyhow::{Context, Result};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::config::Config;
use crate::sources::{self, ProviderStatus};

/// What the menu is currently doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    List,
    Prompt { provider: String, input: String },
}

/// Pure menu state: rows, selection, mode, and the status-bar message.
#[derive(Debug)]
pub struct MenuState {
    pub rows: Vec<(String, String, ProviderStatus)>,
    pub selected: usize,
    pub mode: Mode,
    pub message: String,
}

impl MenuState {
    pub fn new(rows: Vec<(String, String, ProviderStatus)>) -> Self {
        Self {
            rows,
            selected: 0,
            mode: Mode::List,
            message: String::new(),
        }
    }

    /// Move the selection, clamped at both ends.
    pub fn move_selection(&mut self, delta: i32) {
        if self.rows.is_empty() {
            return;
        }
        let len = self.rows.len() as i32;
        self.selected = (self.selected as i32 + delta).clamp(0, len - 1) as usize;
    }

    /// Enter on a row: optional providers without a key open the key prompt;
    /// anything else just reports its status.
    pub fn activate(&mut self) {
        let (name, _, status) = &self.rows[self.selected];
        match status {
            ProviderStatus::NeedsKey => {
                self.mode = Mode::Prompt {
                    provider: name.clone(),
                    input: String::new(),
                };
                self.message = format!("enter the {name} API key");
            }
            _ => self.message = format!("{name}: {}", status.label()),
        }
    }

    pub fn prompt_push(&mut self, ch: char) {
        if let Mode::Prompt { input, .. } = &mut self.mode {
            input.push(ch);
        }
    }

    pub fn prompt_backspace(&mut self) {
        if let Mode::Prompt { input, .. } = &mut self.mode {
            input.pop();
        }
    }

    /// Submit the prompt: hands back (provider, key) for live validation and
    /// returns to the list. Empty input is rejected with a hint.
    pub fn prompt_submit(&mut self) -> Option<(String, String)> {
        let mode = std::mem::replace(&mut self.mode, Mode::List);
        match mode {
            Mode::Prompt { provider, input } if !input.is_empty() => Some((provider, input)),
            Mode::Prompt { .. } => {
                self.message = "empty key — nothing stored".to_string();
                None
            }
            Mode::List => None,
        }
    }

    pub fn prompt_cancel(&mut self) {
        self.mode = Mode::List;
        self.message = "cancelled".to_string();
    }

    /// Apply the live-validation outcome: success flips the row to enabled,
    /// failure shows the (sanitized) error and leaves the row untouched.
    pub fn apply_validation(&mut self, provider: &str, result: Result<(), String>) {
        match result {
            Ok(()) => {
                if let Some((_, _, status)) = self.rows.iter_mut().find(|(n, _, _)| n == provider) {
                    *status = ProviderStatus::Enabled;
                }
                self.message = format!("{provider} enabled — next build includes it");
            }
            Err(e) => self.message = e,
        }
    }
}

/// Render the whole menu into `buf`. Pure — no terminal involved.
pub fn render(state: &MenuState, buf: &mut Buffer) {
    let area = buf.area();
    let [header, body, status_bar] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(*area);

    Paragraph::new(vec![
        Line::from(vec![Span::styled(
            "AI Briefing — Sources",
            Style::new().add_modifier(Modifier::BOLD),
        )]),
        Line::from("keys live in data/keys.toml — enter one for an optional provider"),
    ])
    .render(header, buf);

    match &state.mode {
        Mode::List => render_list(state, body, buf),
        Mode::Prompt { provider, input } => {
            let masked: String = "●".repeat(input.chars().count());
            Paragraph::new(vec![
                Line::from(format!("Enter key for {provider}: {masked}")),
                Line::from("Enter: validate and save · Esc: cancel"),
            ])
            .render(body, buf);
        }
    }

    let hint = match state.mode {
        Mode::List => "j/k move · Enter select · q quit",
        Mode::Prompt { .. } => "typing is masked",
    };
    let message = if state.message.is_empty() {
        hint.to_string()
    } else {
        format!("{} · {hint}", state.message)
    };
    Paragraph::new(Line::from(message)).render(status_bar, buf);
}

fn render_list(state: &MenuState, area: Rect, buf: &mut Buffer) {
    let mut lines = Vec::with_capacity(state.rows.len());
    for (i, (name, kind, status)) in state.rows.iter().enumerate() {
        let marker = if i == state.selected { "▸ " } else { "  " };
        let color = match status {
            ProviderStatus::Keyless | ProviderStatus::Enabled => Color::Green,
            ProviderStatus::NeedsKey => Color::Yellow,
            ProviderStatus::Disabled => Color::DarkGray,
        };
        let style = if i == state.selected {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new().fg(color)
        };
        lines.push(Line::from(Span::styled(
            format!("{marker}{name:<24} {kind:<6} {}", status.label()),
            style,
        )));
    }
    Paragraph::new(lines).render(area, buf);
}

/// Run the menu until the user quits. The terminal guard restores raw mode
/// and the viewport on every exit path.
pub async fn run(cfg: &Config) -> Result<()> {
    let _guard = crate::tui::TerminalGuard::setup()?;
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(io::stdout()))?;
    let keys_path = sources::keys_path(&cfg.pipeline.data_dir);
    let keys = sources::load_keys(&keys_path);
    let mut state = MenuState::new(sources::provider_statuses(cfg, &keys));

    let result: Result<()> = loop {
        if let Err(e) = terminal.draw(|frame| render(&state, frame.buffer_mut())) {
            break Err(e.into());
        }
        let Event::Key(key) = ratatui::crossterm::event::read().context("reading key event")?
        else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match (&mut state.mode, key.code) {
            (Mode::List, KeyCode::Char('j') | KeyCode::Down) => state.move_selection(1),
            (Mode::List, KeyCode::Char('k') | KeyCode::Up) => state.move_selection(-1),
            (Mode::List, KeyCode::Char('q') | KeyCode::Esc) => break Ok(()),
            (Mode::List, KeyCode::Enter) => state.activate(),
            (Mode::Prompt { .. }, KeyCode::Esc) => state.prompt_cancel(),
            (Mode::Prompt { .. }, KeyCode::Backspace) => state.prompt_backspace(),
            (Mode::Prompt { .. }, KeyCode::Char(c)) => state.prompt_push(c),
            (Mode::Prompt { .. }, KeyCode::Enter) => {
                if let Some((provider, key_text)) = state.prompt_submit() {
                    state.message = "validating…".to_string();
                    let _ = terminal.draw(|frame| render(&state, frame.buffer_mut()));
                    let outcome = sources::validate_key(&provider, &key_text).await;
                    if outcome.is_ok()
                        && let Err(e) = sources::store_key(&keys_path, &provider, &key_text)
                    {
                        state.message = format!("could not store key: {e}");
                        continue;
                    }
                    state.apply_validation(&provider, outcome);
                }
            }
            _ => {}
        }
    };

    drop(terminal);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn default_rows() -> Vec<(String, String, ProviderStatus)> {
        sources::provider_statuses(&Config::default(), &std::collections::HashMap::new())
    }

    /// Flatten the buffer to plain text lines for assertions.
    fn buffer_text(buf: &Buffer) -> String {
        let area = buf.area();
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn render_to_string(state: &MenuState) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("test backend");
        terminal
            .draw(|frame| render(state, frame.buffer_mut()))
            .expect("draw");
        buffer_text(terminal.backend().buffer())
    }

    #[test]
    fn test_menu_renders_all_providers_with_status() {
        let state = MenuState::new(default_rows());
        let text = render_to_string(&state);
        for name in [
            "arxiv-cs.ai",
            "github-trending",
            "tensorfeed",
            "newsapi",
            "gnews",
            "guardian",
        ] {
            assert!(text.contains(name), "missing {name} in:\n{text}");
        }
        assert!(text.contains("needs key"), "missing status in:\n{text}");
        assert!(
            text.contains("enabled (keyless)"),
            "missing keyless status in:\n{text}"
        );
    }

    #[test]
    fn test_menu_selection_moves_and_clamps() {
        let mut state = MenuState::new(default_rows());
        assert_eq!(state.selected, 0);
        state.move_selection(1);
        assert_eq!(state.selected, 1);
        state.move_selection(-5);
        assert_eq!(state.selected, 0, "clamps at the top");
        state.move_selection(999);
        assert_eq!(state.selected, state.rows.len() - 1, "clamps at the bottom");
        let text = render_to_string(&state);
        assert!(text.contains('▸'), "selected row marker missing:\n{text}");
    }

    #[test]
    fn test_menu_activate_opens_prompt_only_for_needs_key() {
        let mut state = MenuState::new(default_rows());
        // first row is an RSS feed (keyless): status message only
        state.activate();
        assert_eq!(state.mode, Mode::List);
        assert!(state.message.contains("enabled (keyless)"));
        // move to newsapi (NeedsKey) and activate → prompt
        let idx = state
            .rows
            .iter()
            .position(|(n, _, _)| n == "newsapi")
            .unwrap();
        state.selected = idx;
        state.activate();
        assert!(matches!(state.mode, Mode::Prompt { .. }));
    }

    #[test]
    fn test_masked_prompt_never_echoes_key() {
        let mut state = MenuState::new(default_rows());
        state.mode = Mode::Prompt {
            provider: "newsapi".to_string(),
            input: String::new(),
        };
        for ch in "secret123".chars() {
            state.prompt_push(ch);
        }
        let text = render_to_string(&state);
        assert!(!text.contains("secret123"), "key echoed:\n{text}");
        assert!(text.contains("●●●●●●●●●"), "no masked bullets:\n{text}");
    }

    #[test]
    fn test_menu_validation_success_flips_status() {
        let mut state = MenuState::new(default_rows());
        let idx = state
            .rows
            .iter()
            .position(|(n, _, _)| n == "newsapi")
            .unwrap();
        state.selected = idx;
        state.apply_validation("newsapi", Ok(()));
        let (_, _, status) = &state.rows[idx];
        assert_eq!(*status, ProviderStatus::Enabled);
        assert!(state.message.contains("enabled"));
    }

    #[test]
    fn test_menu_validation_failure_keeps_disabled() {
        let mut state = MenuState::new(default_rows());
        let idx = state
            .rows
            .iter()
            .position(|(n, _, _)| n == "newsapi")
            .unwrap();
        state.selected = idx;
        state.apply_validation("newsapi", Err("newsapi: key rejected (HTTP 401)".into()));
        let (_, _, status) = &state.rows[idx];
        assert_eq!(*status, ProviderStatus::NeedsKey);
        assert!(state.message.contains("401"));
    }

    #[test]
    fn test_prompt_submit_rejects_empty_key() {
        let mut state = MenuState::new(default_rows());
        state.mode = Mode::Prompt {
            provider: "gnews".to_string(),
            input: String::new(),
        };
        assert!(state.prompt_submit().is_none());
        assert_eq!(state.mode, Mode::List);
        assert!(state.message.contains("empty key"));
    }
}
