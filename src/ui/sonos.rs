//! The Sonos speakers found, printed to the terminal and left there like `dhcp`'s servers: a `#`
//! line saying what was asked, how many speakers in how many groups, then a block a group, a row a
//! speaker. When nothing answered, a hint about multicast. Plain under `--plain`, a pipe or
//! `NO_COLOR`.

use crate::sonos::{Speaker, Survey};
use crate::ui::theme::TERMINAL;
use ratatui::text::{Line, Span};

/// What each row shows, in order.
pub const COLUMNS: [&str; 6] = ["room", "address", "model", "role", "version", "serial"];

/// Why nothing answered, most often: said under an empty search, here and in the report.
pub const HINT: [&str; 2] = [
    "multicast doesn't cross VLANs, guest WiFi or client isolation:",
    "run it on the speakers' own network, or have the router forward SSDP and mDNS",
];

pub fn print(survey: &Survey, plain: bool) {
    let theme = &TERMINAL;
    let mut lines = vec![
        Line::styled(
            format!(
                "# sonos · ssdp and mdns · {} s · {} answered ssdp · {} mdns",
                survey.listened.as_secs(),
                survey.ssdp,
                survey.mdns
            ),
            theme.comment(),
        ),
        Line::styled(
            verdict(survey),
            match survey.speakers.len() {
                0 => theme.muted(),
                _ => theme.good(),
            },
        ),
    ];
    if survey.speakers.is_empty() {
        lines.extend(HINT.map(|hint| Line::styled(format!("# {hint}"), theme.comment())));
    }
    if !survey.speakers.is_empty() && !survey.grouped {
        let note = "# no speaker told its groups, so each stands alone";
        lines.push(Line::styled(note, theme.comment()));
    }
    let rows: Vec<[String; 6]> = survey.speakers.iter().map(cells).collect();
    let mut widths = COLUMNS.map(str::len);
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut group = None;
    for (speaker, row) in survey.speakers.iter().zip(rows) {
        if group != Some(&speaker.group) {
            group = Some(&speaker.group);
            lines.push(Line::default());
            if !speaker.group.is_empty() {
                lines.push(Line::styled(
                    format!("# {}", speaker.group),
                    theme.comment(),
                ));
            }
        }
        let spans = row
            .into_iter()
            .zip(widths)
            .enumerate()
            .map(|(column, (cell, width))| {
                let style = match column {
                    1 => theme.address(),
                    3 | 5 => theme.muted(),
                    _ => theme.text(),
                };
                match column {
                    5 => Span::styled(cell, style),
                    _ => Span::styled(format!("{cell:<width$}  "), style),
                }
            });
        lines.push(Line::from(spans.collect::<Vec<_>>()));
    }
    crate::ui::print_lines(lines, plain);
}

/// `8 speakers in 3 groups`, `1 speaker`, or `no speaker answered in 3 s`.
pub fn verdict(survey: &Survey) -> String {
    let speakers = survey.speakers.len();
    let groups = survey.groups();
    match (speakers, survey.grouped) {
        (0, _) => format!("no speaker answered in {} s", survey.listened.as_secs()),
        (1, _) => "1 speaker".to_string(),
        (_, false) => format!("{speakers} speakers"),
        (_, true) if groups == 1 => format!("{speakers} speakers in 1 group"),
        (_, true) => format!("{speakers} speakers in {groups} groups"),
    }
}

/// A speaker's cells, in `COLUMNS`' order.
pub fn cells(speaker: &Speaker) -> [String; 6] {
    [
        speaker.room.clone(),
        speaker.address.to_string(),
        speaker.model.clone(),
        speaker.role.clone(),
        speaker.version.clone(),
        speaker.serial.clone(),
    ]
}
