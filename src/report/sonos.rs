//! The Sonos speakers found as a report: how many in how many groups up top, what looks wrong,
//! then a table a group headed by what it is playing and an inventory of models and serials, or
//! the multicast hint when nothing answered.

use super::sheet::{self, COOL, Cell, Column, FG, MUTED, Sheet};
use crate::sonos::{Survey, health};
use crate::ui::sonos;
use std::path::Path;

/// A group's speakers: how each is placed and connected.
const MEMBERS: [Column; 5] = [
    Column::text("Room", 0.2),
    Column::mono("Address", 0.17),
    Column::text("Role", 0.2),
    Column::text("Connection", 0.3),
    Column::mono("Version", 0.13),
];

/// Every speaker's model and serial, as an inventory to keep.
const INVENTORY: [Column; 5] = [
    Column::text("Room", 0.22),
    Column::mono("Address", 0.18),
    Column::text("Model", 0.22),
    Column::mono("Version", 0.12),
    Column::mono("Serial", 0.26),
];

pub fn write(path: &Path, survey: &Survey) -> anyhow::Result<()> {
    std::fs::write(path, document(survey))?;
    println!("wrote {}", path.display());
    Ok(())
}

pub fn document(survey: &Survey) -> Vec<u8> {
    let (date, time) = sheet::now();
    let mut sheet = Sheet::new(&date, &time);
    let verdict = sonos::verdict(survey);
    let problems = health::problems(survey);
    let facts = [
        ("date", date),
        ("time", time),
        ("listened", format!("{} s", survey.listened.as_secs())),
        ("speakers", survey.speakers.len().to_string()),
        ("groups", survey.groups().to_string()),
        ("problems", problems.len().to_string()),
    ];
    let subtitle = "an SSDP and mDNS search, then the household's groups";
    sheet.masthead("Sonos speakers", &verdict, subtitle, &facts);
    if survey.speakers.is_empty() {
        sheet.note(&format!(
            "Nothing answered. {}",
            sentence(&sonos::HINT.join(" "))
        ));
    } else if !survey.grouped {
        sheet.note("No speaker told its groups, so each stands alone.");
    }
    if !problems.is_empty() {
        sheet.heading("What looks wrong", 36.0);
        for problem in &problems {
            sheet.note(&sentence(problem));
        }
    }
    let mut groups: Vec<&str> = survey.speakers.iter().map(|s| s.group.as_str()).collect();
    groups.dedup();
    for group in groups {
        let rows: Vec<Vec<Cell>> = survey
            .speakers
            .iter()
            .filter(|speaker| speaker.group == group)
            .map(|speaker| {
                let [room, address, _, role, connection, version, _] = sonos::cells(speaker);
                vec![
                    (room, FG),
                    (address, COOL),
                    (role, MUTED),
                    (connection, MUTED),
                    (version, FG),
                ]
            })
            .collect();
        if !group.is_empty() {
            sheet.heading(&format!("Group {}", sonos::heading(survey, group)), 36.0);
        }
        sheet.table(&MEMBERS, &rows);
    }
    if !survey.speakers.is_empty() {
        sheet.heading("Inventory", 36.0);
        let rows: Vec<Vec<Cell>> = survey
            .speakers
            .iter()
            .map(|speaker| {
                let [room, address, model, _, _, version, serial] = sonos::cells(speaker);
                vec![
                    (room, FG),
                    (address, COOL),
                    (model, FG),
                    (version, FG),
                    (serial, MUTED),
                ]
            })
            .collect();
        sheet.table(&INVENTORY, &rows);
    }
    sheet.finish()
}

/// `a problem` as a sentence: a capital first letter and a full stop.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}
