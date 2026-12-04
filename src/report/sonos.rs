//! The Sonos speakers found as a report: how many in how many groups up top, then a table a
//! group with the rows the terminal prints, or the multicast hint when nothing answered.

use super::sheet::{self, COOL, Cell, Column, FG, MUTED, Sheet};
use crate::sonos::Survey;
use crate::ui::sonos;
use std::path::Path;

const SPEAKERS: [Column; 6] = [
    Column::text("Room", 0.2),
    Column::mono("Address", 0.16),
    Column::text("Model", 0.15),
    Column::text("Role", 0.15),
    Column::mono("Version", 0.1),
    Column::mono("Serial", 0.24),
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
    let facts = [
        ("date", date),
        ("time", time),
        ("listened", format!("{} s", survey.listened.as_secs())),
        ("speakers", survey.speakers.len().to_string()),
        ("groups", survey.groups().to_string()),
    ];
    let subtitle = "an SSDP and mDNS search, then the household's groups";
    sheet.masthead("Sonos speakers", &verdict, subtitle, &facts);
    if survey.speakers.is_empty() {
        sheet.note(&format!(
            "Nothing answered. M{}.",
            &sonos::HINT.join(" ")[1..]
        ));
    } else if !survey.grouped {
        sheet.note("No speaker told its groups, so each stands alone.");
    }
    let mut groups: Vec<&str> = survey.speakers.iter().map(|s| s.group.as_str()).collect();
    groups.dedup();
    for group in groups {
        let rows: Vec<Vec<Cell>> = survey
            .speakers
            .iter()
            .filter(|speaker| speaker.group == group)
            .map(|speaker| {
                let inks = [FG, COOL, FG, MUTED, FG, MUTED];
                sonos::cells(speaker).into_iter().zip(inks).collect()
            })
            .collect();
        if !group.is_empty() {
            sheet.heading(&format!("Group {group}"), 36.0);
        }
        sheet.table(&SPEAKERS, &rows);
    }
    sheet.finish()
}
