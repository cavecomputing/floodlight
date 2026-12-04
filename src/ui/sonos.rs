//! The Sonos speakers found, printed to the terminal and left there like `dhcp`'s servers: a `#`
//! line saying what was asked, how many speakers in how many groups, what looks wrong (in the
//! warning colour), then a block a group headed by what it is playing, a row a speaker. When
//! nothing answered, a hint about multicast. `--watch` prints that, then a line a change. Plain
//! under `--plain`, a pipe or `NO_COLOR`.

use crate::sonos::{self, Speaker, Survey, health, watch};
use crate::ui::theme::TERMINAL;
use ratatui::text::{Line, Span};
use std::time::Duration;

/// What each row shows, in order.
pub const COLUMNS: [&str; 7] = [
    "room",
    "address",
    "model",
    "role",
    "connection",
    "version",
    "serial",
];

/// Why nothing answered, most often: said under an empty search, here and in the report.
pub const HINT: [&str; 2] = [
    "multicast doesn't cross VLANs, guest WiFi or client isolation:",
    "run it on the speakers' own network, or have the router forward SSDP and mDNS",
];

/// How long `--watch` rests between searches.
const REST: Duration = Duration::from_secs(2);

pub fn print(survey: &Survey, plain: bool) {
    crate::ui::print_lines(lines(survey), plain);
}

/// Prints a search, then searches again and again, a line a change with the time, until quit.
pub fn watch(
    listen: Duration,
    sweep: Option<(&tokio::runtime::Runtime, ipnet::Ipv4Net)>,
    plain: bool,
) -> anyhow::Result<()> {
    let theme = &TERMINAL;
    let mut before = sonos::survey(listen, sweep)?;
    let mut lines = lines(&before);
    lines.push(Line::default());
    lines.push(Line::styled(
        "# watching for changes · ^c to stop",
        theme.comment(),
    ));
    crate::ui::print_lines(lines, plain);
    loop {
        std::thread::sleep(REST);
        let after = sonos::survey(listen, sweep)?;
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        let lines = watch::changes(&before.speakers, &after.speakers)
            .into_iter()
            .map(|change| {
                Line::from(vec![
                    Span::styled(format!("{time}  "), theme.muted()),
                    Span::styled(change, theme.warning()),
                ])
            })
            .collect();
        crate::ui::print_lines(lines, plain);
        before = after;
    }
}

fn lines(survey: &Survey) -> Vec<Line<'static>> {
    let theme = &TERMINAL;
    let mut asked = format!(
        "# sonos · ssdp and mdns · {} s · {} answered ssdp · {} mdns",
        survey.listened.as_secs(),
        survey.ssdp,
        survey.mdns
    );
    if survey.swept {
        asked.push_str(" · swept for the rest");
    }
    let mut lines = vec![
        Line::styled(asked, theme.comment()),
        Line::styled(
            verdict(survey),
            match survey.speakers.len() {
                0 => theme.muted(),
                _ => theme.good(),
            },
        ),
    ];
    let problems = health::problems(survey);
    for problem in &problems {
        lines.push(Line::styled(problem.clone(), theme.warning()));
    }
    if survey.speakers.is_empty() {
        lines.extend(HINT.map(|hint| Line::styled(format!("# {hint}"), theme.comment())));
    } else if problems.is_empty() {
        lines.push(Line::styled("nothing looks wrong", theme.good()));
    }
    if !survey.speakers.is_empty() && !survey.grouped {
        let note = "# no speaker told its groups, so each stands alone";
        lines.push(Line::styled(note, theme.comment()));
    }
    let rows: Vec<[String; 7]> = survey.speakers.iter().map(cells).collect();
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
                    format!("# {}", heading(survey, &speaker.group)),
                    theme.comment(),
                ));
            }
        }
        let last = COLUMNS.len() - 1;
        let spans = row
            .into_iter()
            .zip(widths)
            .enumerate()
            .map(|(column, (cell, width))| {
                let style = match column {
                    1 => theme.address(),
                    3 | 4 | 6 => theme.muted(),
                    _ => theme.text(),
                };
                match column == last {
                    true => Span::styled(cell, style),
                    false => Span::styled(format!("{cell:<width$}  "), style),
                }
            });
        lines.push(Line::from(spans.collect::<Vec<_>>()));
    }
    lines
}

/// A group's name and what it is playing: `Kitchen + 1 · playing · Song — Artist · volume 25`.
pub fn heading(survey: &Survey, group: &str) -> String {
    match survey.playing.iter().find(|(name, _)| name == group) {
        Some((_, playing)) => format!("{group} · {}", playing.words()),
        None => group.to_string(),
    }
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
pub fn cells(speaker: &Speaker) -> [String; 7] {
    [
        speaker.room.clone(),
        speaker.address.to_string(),
        speaker.model.clone(),
        speaker.role.clone(),
        speaker.connection.clone(),
        speaker.version.clone(),
        speaker.serial.clone(),
    ]
}
