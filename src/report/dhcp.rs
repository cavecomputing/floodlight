//! The DHCP servers heard as a report: how many answered up top, then each server's rows, the
//! same ones the terminal prints, under its address.

use super::sheet::{self, COOL, Cell, Column, FG, MUTED, Sheet, TABLE_MIN};
use crate::dhcp::Survey;
use crate::ui::dhcp;
use std::path::Path;

const FIELDS: [Column; 2] = [Column::text("Field", 0.2), Column::mono("Value", 0.8)];

pub fn write(path: &Path, survey: &Survey) -> anyhow::Result<()> {
    sheet::save(path, document(survey))
}

pub fn document(survey: &Survey) -> Vec<u8> {
    let mut sheet = Sheet::new();
    let (verdict, _) = dhcp::verdict(survey);
    let facts = [
        ("listened", format!("{} s", survey.listened.as_secs())),
        ("servers", survey.servers.len().to_string()),
    ];
    let subtitle = format!("a discover broadcast as {}", survey.mac);
    sheet.masthead("DHCP servers", &verdict, &subtitle, &facts);
    if survey.servers.is_empty() {
        sheet.note(&verdict);
    }
    for server in &survey.servers {
        sheet.heading(&format!("Server {}", server.address), TABLE_MIN);
        let rows: Vec<Vec<Cell>> = dhcp::rows(server)
            .into_iter()
            .map(|(label, value)| {
                let ink = match label {
                    "server" | "offered" | "router" | "dns" | "via" => COOL,
                    _ => FG,
                };
                vec![(label.to_string(), MUTED), (value, ink)]
            })
            .collect();
        sheet.table(&FIELDS, &rows);
    }
    sheet.finish()
}
