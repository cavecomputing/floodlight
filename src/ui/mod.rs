//! Everything on screen: the sweep's search screen (ratatui), the wireless screen, the speed
//! test's, the ping, trace and LAN speed test's screens, the plain tables, and the lines `dns`,
//! `dhcp`, `sonos`, `calc` and `wanip` print and leave in the terminal.

pub mod app;
pub mod calc;
pub mod dhcp;
pub mod dns;
pub mod graph;
pub mod lanspeed;
pub mod lanspeed_serve;
pub mod ping;
pub mod plain;
pub mod sonos;
pub mod speedtest;
pub mod status_bar;
pub mod theme;
pub mod trace;
pub mod wanip;
pub mod wireless;

use crate::ui::theme::Roles;
use ratatui::backend::IntoCrossterm;
use ratatui::crossterm::event::{
    self as input, Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::style::StyledContent;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Row, Table};
use ratatui::{DefaultTerminal, Frame};
use std::io::IsTerminal;
use std::time::{Duration, Instant};

/// Columns in from the left edge, like the 16px inset of a desktop panel.
pub const INSET: u16 = 2;
/// How often a screen looks for new results and key presses.
const TICK: Duration = Duration::from_millis(50);
/// The working dot's pulse, the screen's only looping motion.
const PULSE: Duration = Duration::from_millis(600);

/// Opens the alternate terminal screen, runs `show`, and always restores the terminal on exit.
pub fn run_terminal(
    show: impl FnOnce(&mut DefaultTerminal) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut terminal = ratatui::init();
    let outcome = show(&mut terminal);
    ratatui::restore();
    outcome
}

/// Whether `key` is the standard screen-quit shortcut (`^c`, `^q` or `esc`).
pub fn is_quit(key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    matches!(
        (key.code, ctrl),
        (KeyCode::Char('c'), true) | (KeyCode::Char('q'), true) | (KeyCode::Esc, _)
    )
}

/// Row movement for a selectable table's navigation keys.
pub fn step_key(key: KeyEvent) -> Option<i32> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match (key.code, ctrl) {
        (KeyCode::Up, _) | (KeyCode::Char('p'), true) => Some(-1),
        (KeyCode::Down, _) | (KeyCode::Char('n'), true) => Some(1),
        (KeyCode::PageUp, _) => Some(-10),
        (KeyCode::PageDown, _) => Some(10),
        (KeyCode::Home, _) => Some(i32::MIN / 2),
        (KeyCode::End, _) => Some(i32::MAX / 2),
        _ => None,
    }
}

/// The area moved in by `INSET`, where every line of text starts.
pub fn inset(area: Rect) -> Rect {
    Rect {
        x: area.x + INSET,
        width: area.width.saturating_sub(INSET),
        ..area
    }
}

/// The key pressed within a tick, if one was: every screen reads its keys this way.
pub fn pressed() -> std::io::Result<Option<KeyEvent>> {
    if input::poll(TICK)?
        && let Input::Key(key) = input::read()?
        && key.kind != KeyEventKind::Release
    {
        return Ok(Some(key));
    }
    Ok(None)
}

/// The status bar's dot while something is under way: lit and dim by turns since `opened`.
pub fn pulse(opened: Instant, roles: &Roles) -> Style {
    let lit = (opened.elapsed().as_millis() / PULSE.as_millis()).is_multiple_of(2);
    if lit { roles.active() } else { roles.comment() }
}

/// A table under a header row commented out with `#`, its rows starting two columns in from
/// the `#`, like every screen's table.
pub fn comment_table(
    frame: &mut Frame,
    area: Rect,
    roles: &Roles,
    titles: &[&'static str],
    widths: Vec<Constraint>,
    rows: Vec<Row<'static>>,
) {
    let header = Row::new(
        titles
            .iter()
            .map(|title| Cell::from(Span::styled(*title, roles.comment()))),
    );
    let table = Table::new(rows, widths).header(header).column_spacing(2);
    let rows = Rect {
        x: area.x + INSET + 2,
        width: area.width.saturating_sub(INSET + 2),
        ..area
    };
    frame.render_widget(table, rows);
    comment_mark(frame, area, roles);
}

/// The `#` that comments out a table's header row.
pub fn comment_mark(frame: &mut Frame, area: Rect, roles: &Roles) {
    if area.height > 0 && area.width > INSET {
        frame.buffer_mut()[(area.x + INSET, area.y)]
            .set_char('#')
            .set_style(roles.comment());
    }
}

/// Prints lines to stdout and leaves them there, like dig: in the terminal's colours unless
/// `plain`, piped, or `NO_COLOR`.
pub fn print_lines(lines: Vec<Line>, plain: bool) {
    let styled =
        !plain && std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    for line in lines {
        match styled {
            true => {
                for span in &line.spans {
                    let style = line.style.patch(span.style).into_crossterm();
                    print!("{}", StyledContent::new(style, &span.content));
                }
                println!();
            }
            false => println!("{line}"),
        }
    }
}
