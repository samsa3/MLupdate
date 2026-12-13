//! Reader TUI over the stored briefing markdown: sections, selectable
//! entries, filtering, day history, and browser opening. Pure state and
//! render are unit-testable; [`run`] drives them with crossterm events.

use std::io;

use anyhow::{Context, Result};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::briefing::{self, Briefing};
use crate::compile;
use crate::config::Config;

/// What the reader hands back to the caller when it stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderExit {
    Quit,
    OpenSources,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    List,
    FilterPrompt { input: String },
}

/// Pure reader state. `briefing` is `None` when the day's file is missing.
#[derive(Debug)]
pub struct ReaderState {
    pub date: String,
    /// Available briefing dates, newest first.
    pub dates: Vec<String>,
    pub briefing: Option<Briefing>,
    pub filter: String,
    pub mode: Mode,
    /// Index into [`ReaderState::filtered`].
    pub selected: usize,
    pub message: String,
}

impl ReaderState {
    /// Build state from the day's markdown (`None` = file missing).
    pub fn new(date: &str, dates: Vec<String>, md: Option<String>) -> Self {
        let briefing = md.map(|m| briefing::parse(date, &m));
        Self {
            date: date.to_string(),
            dates,
            briefing,
            filter: String::new(),
            mode: Mode::List,
            selected: 0,
            message: String::new(),
        }
    }

    /// Entries visible under the current filter, as (section, entry) pairs.
    pub fn filtered(&self) -> Vec<(String, &briefing::Entry)> {
        let needle = self.filter.to_lowercase();
        let mut out = Vec::new();
        if let Some(b) = &self.briefing {
            for section in &b.sections {
                for entry in &section.entries {
                    if needle.is_empty()
                        || entry.title.to_lowercase().contains(&needle)
                        || entry.explanation.to_lowercase().contains(&needle)
                    {
                        out.push((section.name.clone(), entry));
                    }
                }
            }
        }
        out
    }

    pub fn move_selection(&mut self, delta: i32) {
        let len = self.filtered().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as i32 + delta).clamp(0, len as i32 - 1) as usize;
    }

    pub fn apply_filter(&mut self, input: String) {
        let count = {
            let saved = std::mem::replace(&mut self.filter, input.clone());
            let _ = saved;
            self.filtered().len()
        };
        self.selected = 0;
        self.message = if input.is_empty() {
            "filter cleared — showing all".to_string()
        } else {
            format!("filter \"{input}\" — {count} matches")
        };
    }

    /// Shift the viewed day: `older` = back in time (`d`), else newer (`f`).
    /// Returns the new date, or `None` (with a status hint) when clamped.
    pub fn shift_day(&mut self, older: bool) -> Option<String> {
        let Some(idx) = self.dates.iter().position(|d| *d == self.date) else {
            // viewed date has no briefing history (e.g. --date with no file)
            self.message = "unknown date — no day history".to_string();
            return None;
        };
        // dates are newest-first: older days have a higher index
        if !older && idx == 0 {
            self.message = "no newer briefing".to_string();
            return None;
        }
        let next = if older { idx + 1 } else { idx - 1 };
        let Some(new_date) = self.dates.get(next).cloned() else {
            self.message = if older {
                "no older briefing".to_string()
            } else {
                "no newer briefing".to_string()
            };
            return None;
        };
        self.date = new_date.clone();
        self.selected = 0;
        self.filter.clear();
        self.message = format!("viewing {new_date}");
        Some(new_date)
    }

    /// The selected (section, entry) under the current filter.
    pub fn selected_entry(&self) -> Option<(String, &briefing::Entry)> {
        let entries = self.filtered();
        entries.get(self.selected).map(|(s, e)| (s.clone(), *e))
    }
}

/// Load state for a date from disk (missing file → `briefing: None`).
pub fn load_state(cfg: &Config, date: &str) -> ReaderState {
    let dates = briefing::list_dates(&cfg.pipeline.data_dir);
    let path = compile::briefing_path(&cfg.pipeline.data_dir, date);
    let md = std::fs::read_to_string(&path).ok();
    ReaderState::new(date, dates, md)
}

/// One list row: a section header or a (filtered) entry.
enum Row {
    Section(String),
    Entry(usize),
}

/// Render the whole reader into `buf`. Pure — no terminal involved.
pub fn render(state: &ReaderState, buf: &mut Buffer) {
    let area = *buf.area();
    let [header, body, detail, status_bar] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(4),
        Constraint::Length(1),
    ])
    .areas(area);

    // header: date + top story
    let mut header_lines = vec![Line::from(vec![Span::styled(
        format!("AI Briefing — {}", state.date),
        Style::new().add_modifier(Modifier::BOLD),
    )])];
    if let Some(b) = &state.briefing
        && let Some(top) = &b.top_story
    {
        header_lines.push(Line::from(format!("Top story: {top}")));
    }
    Paragraph::new(header_lines).render(header, buf);

    match &state.mode {
        Mode::FilterPrompt { input } => {
            Paragraph::new(vec![
                Line::from(format!("Filter: {input}")),
                Line::from("Enter: apply · Esc: clear"),
            ])
            .render(body, buf);
        }
        Mode::List => render_body(state, body, buf),
    }

    render_detail(state, detail, buf);

    let hint = match state.mode {
        Mode::List => "j/k move · Enter open · / filter · d/f day · s sources · q quit",
        Mode::FilterPrompt { .. } => "typing filter",
    };
    let message = if state.message.is_empty() {
        hint.to_string()
    } else {
        format!("{} · {hint}", state.message)
    };
    Paragraph::new(Line::from(message)).render(status_bar, buf);
}

fn render_body(state: &ReaderState, area: Rect, buf: &mut Buffer) {
    // missing briefing file
    if state.briefing.is_none() {
        Paragraph::new(Line::from(format!(
            "no briefing for {} — run `ai-briefing build`",
            state.date
        )))
        .render(area, buf);
        return;
    }
    let b = state.briefing.as_ref().unwrap();
    if b.sections.is_empty() {
        // empty day: show the note
        let note = b
            .empty_note
            .clone()
            .unwrap_or_else(|| "_Nothing fresh today._".to_string());
        Paragraph::new(Line::from(note)).render(area, buf);
        return;
    }

    // rows: section headers + filtered entries
    let filtered = state.filtered();
    let mut rows: Vec<Row> = Vec::new();
    let mut last_section = String::new();
    for (i, (section, _)) in filtered.iter().enumerate() {
        if section != &last_section {
            rows.push(Row::Section(section.clone()));
            last_section = section.clone();
        }
        rows.push(Row::Entry(i));
    }

    if filtered.is_empty() {
        Paragraph::new(Line::from(format!("no entries match \"{}\"", state.filter)))
            .render(area, buf);
        return;
    }

    // scroll so the selected row stays visible
    let height = area.height as usize;
    let sel_row = rows
        .iter()
        .position(|r| matches!(r, Row::Entry(i) if *i == state.selected));
    let offset = match sel_row {
        Some(sr) if sr >= height => sr - height + 1,
        _ => 0,
    };

    let mut lines = Vec::new();
    for row in rows.iter().skip(offset).take(height) {
        match row {
            Row::Section(name) => lines.push(Line::from(Span::styled(
                format!("── {name} ──"),
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ))),
            Row::Entry(i) => {
                let (section, entry) = &filtered[*i];
                let _ = section;
                let selected = *i == state.selected;
                let marker = if selected { "▸ " } else { "  " };
                let style = if selected {
                    Style::new().add_modifier(Modifier::REVERSED)
                } else {
                    Style::new()
                };
                lines.push(Line::from(Span::styled(
                    format!("{marker}{}", entry.title),
                    style,
                )));
            }
        }
    }
    Paragraph::new(lines).render(area, buf);
}

fn render_detail(state: &ReaderState, area: Rect, buf: &mut Buffer) {
    let Some((_, entry)) = state.selected_entry() else {
        Paragraph::new(Line::from("")).render(area, buf);
        return;
    };
    let mut lines = vec![
        Line::from(Span::styled(
            entry.title.clone(),
            Style::new().add_modifier(Modifier::BOLD),
        )),
        Line::from(entry.explanation.clone()),
    ];
    if !entry.source.is_empty() || !entry.url.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("*{} · {}*", entry.source, entry.url),
            Style::new().fg(Color::DarkGray),
        )));
    }
    Paragraph::new(lines).render(area, buf);
}

/// Open a url in the system browser (spawn, don't wait).
fn open_url(url: &str) -> Result<()> {
    if url.is_empty() {
        anyhow::bail!("no url for this entry");
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(url)
        .spawn()
        .context("opening browser")?;
    Ok(())
}

/// Run the reader for `date` until the user quits or asks for the sources
/// menu. The terminal guard restores raw mode and the viewport on every
/// exit path.
pub async fn run(cfg: &Config, date: &str) -> Result<ReaderExit> {
    let _guard = crate::tui::TerminalGuard::setup()?;
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(io::stdout()))?;
    let mut state = load_state(cfg, date);

    let result: Result<ReaderExit> = loop {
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
            (Mode::List, KeyCode::Char('q') | KeyCode::Esc) => break Ok(ReaderExit::Quit),
            (Mode::List, KeyCode::Char('s')) => break Ok(ReaderExit::OpenSources),
            (Mode::List, KeyCode::Char('/')) => {
                state.mode = Mode::FilterPrompt {
                    input: String::new(),
                };
            }
            (Mode::List, KeyCode::Enter) => match state.selected_entry() {
                Some((_, entry)) => match open_url(&entry.url) {
                    Ok(()) => state.message = "opening…".to_string(),
                    Err(e) => state.message = e.to_string(),
                },
                None => state.message = "nothing selected".to_string(),
            },
            (Mode::List, KeyCode::Char('d')) => {
                if let Some(new_date) = state.shift_day(true) {
                    state.briefing = std::fs::read_to_string(compile::briefing_path(
                        &cfg.pipeline.data_dir,
                        &new_date,
                    ))
                    .ok()
                    .map(|m| briefing::parse(&new_date, &m));
                }
            }
            (Mode::List, KeyCode::Char('f')) => {
                if let Some(new_date) = state.shift_day(false) {
                    state.briefing = std::fs::read_to_string(compile::briefing_path(
                        &cfg.pipeline.data_dir,
                        &new_date,
                    ))
                    .ok()
                    .map(|m| briefing::parse(&new_date, &m));
                }
            }
            (Mode::FilterPrompt { .. }, KeyCode::Esc) => {
                state.mode = Mode::List;
                state.apply_filter(String::new());
            }
            (Mode::FilterPrompt { .. }, KeyCode::Backspace) => {
                if let Mode::FilterPrompt { input } = &mut state.mode {
                    input.pop();
                }
            }
            (Mode::FilterPrompt { .. }, KeyCode::Char(c)) => {
                if let Mode::FilterPrompt { input } = &mut state.mode {
                    input.push(c);
                }
            }
            (Mode::FilterPrompt { .. }, KeyCode::Enter) => {
                let input = match std::mem::replace(&mut state.mode, Mode::List) {
                    Mode::FilterPrompt { input } => input,
                    Mode::List => String::new(),
                };
                state.apply_filter(input);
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

    const SAMPLE: &str = r#"# AI Briefing — 2026-12-12

> **Top story:** Top thing happens

## Papers
### Paper one

Explanation about language models.

*arxiv-cs.ai · https://x/1*

### Paper two

Another explanation here.

*arxiv-cs.LG · https://x/2*

## News
### News item

Fresh news explanation.

*theverge-ai · https://x/3*
"#;

    fn state() -> ReaderState {
        ReaderState::new(
            "2026-12-12",
            vec!["2026-12-13".into(), "2026-12-12".into()],
            Some(SAMPLE.to_string()),
        )
    }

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

    fn render_to_string(state: &ReaderState) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("test backend");
        terminal
            .draw(|frame| render(state, frame.buffer_mut()))
            .expect("draw");
        buffer_text(terminal.backend().buffer())
    }

    #[test]
    fn test_reader_filter_substring() {
        let mut state = state();
        assert_eq!(state.filtered().len(), 3, "empty filter shows all");
        state.apply_filter("paper".to_string());
        assert_eq!(state.filtered().len(), 2, "title match");
        state.apply_filter("LANGUAGE MODELS".to_string());
        assert_eq!(
            state.filtered().len(),
            1,
            "case-insensitive explanation match"
        );
        state.apply_filter("zzz-nothing".to_string());
        assert_eq!(state.filtered().len(), 0);
        state.apply_filter(String::new());
        assert_eq!(state.filtered().len(), 3, "empty filter restores all");
        assert!(state.message.contains("cleared"));
    }

    #[test]
    fn test_reader_shift_day_unknown_date_sets_hint() {
        // a date with no briefing history: d/f set a hint, date unchanged
        let mut state = ReaderState::new("2026-12-11", vec![], None);
        assert!(state.shift_day(true).is_none());
        assert!(state.message.contains("unknown date"), "{}", state.message);
        assert_eq!(state.date, "2026-12-11");
    }

    #[test]
    fn test_reader_day_navigation_clamps() {
        let mut state = state(); // at oldest (2026-12-12)
        assert!(state.shift_day(true).is_none());
        assert!(state.message.contains("no older briefing"));
        assert_eq!(state.date, "2026-12-12");
        assert_eq!(state.shift_day(false), Some("2026-12-13".to_string()));
        assert_eq!(state.date, "2026-12-13");
        assert!(state.shift_day(false).is_none());
        assert!(state.message.contains("no newer briefing"));
    }

    #[test]
    fn test_reader_selection_clamps() {
        let mut state = state();
        state.move_selection(-3);
        assert_eq!(state.selected, 0);
        state.move_selection(99);
        assert_eq!(state.selected, 2, "clamps at the last entry");
    }

    #[test]
    fn test_reader_renders_sections_and_top_story() {
        let state = state();
        let text = render_to_string(&state);
        assert!(text.contains("AI Briefing — 2026-12-12"), "{text}");
        assert!(text.contains("Top story: Top thing happens"), "{text}");
        assert!(text.contains("Paper one"), "{text}");
        assert!(text.contains("News item"), "{text}");
    }

    #[test]
    fn test_reader_renders_empty_briefing_message() {
        let empty_md = "# AI Briefing — 2026-12-13\n\n_Nothing fresh today._\n";
        let state = ReaderState::new(
            "2026-12-13",
            vec!["2026-12-13".into()],
            Some(empty_md.to_string()),
        );
        let text = render_to_string(&state);
        assert!(text.contains("Nothing fresh today"), "{text}");
    }

    #[test]
    fn test_reader_missing_file_message() {
        let state = ReaderState::new("2026-12-11", vec![], None);
        let text = render_to_string(&state);
        assert!(text.contains("no briefing for 2026-12-11"), "{text}");
        assert!(text.contains("ai-briefing build"), "{text}");
    }

    #[test]
    fn test_reader_shows_selected_entry() {
        let mut state = state();
        let text = render_to_string(&state);
        // detail pane shows the selected (first) entry's explanation
        assert!(
            text.contains("Explanation about language models."),
            "{text}"
        );
        state.move_selection(1);
        let text = render_to_string(&state);
        assert!(text.contains("Another explanation here."), "{text}");
    }
}
