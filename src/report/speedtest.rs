//! The speed test as a report: download and upload up top, a chart of each result across the runs
//! when there are several, and a table of every run.

use super::chart::chart;
use super::sheet::{self, ACCENT, AQUA, COOL, Cell, Column, FG, MUTED, SUBTLE, Sheet, TABLE_MIN};
use crate::speedtest::runs::{self, Run, Runs};
use crate::ui::plain;
use std::path::Path;
use std::time::Duration;

const COLUMNS: [Column; 6] = [
    Column::mono("Time", 0.12),
    Column::number("Latency", 0.12),
    Column::number("Jitter", 0.11),
    Column::number("Download", 0.15),
    Column::number("Upload", 0.15),
    Column::text("Server", 0.35),
];

/// Runs the test `count` times, `wait` apart, saying how each went, then writes the report.
pub fn write(path: &Path, count: u32, wait: Duration) -> anyhow::Result<()> {
    let mut ended = 0;
    let runs = runs::finished(count, wait, |run| {
        ended += 1;
        let [_, latency, _, download, upload, server] = plain::run_words(run);
        match &run.failed {
            Some(_) => println!("run {ended} of {count} · {server}"),
            None => println!("run {ended} of {count} · {download} down · {upload} up · {latency}"),
        }
    });
    if runs.median(Run::download).is_none() {
        anyhow::bail!("no run measured anything, so there is nothing to report");
    }
    sheet::save(path, document(&runs, wait))
}

/// The report's PDF file.
pub fn document(runs: &Runs, wait: Duration) -> Vec<u8> {
    let mut sheet = Sheet::new();

    let title = format!(
        "{} down · {} up",
        plain::mbps(runs.median(Run::download)),
        plain::mbps(runs.median(Run::upload))
    );
    let subtitle = match runs.server() {
        Some(server) => {
            let mut words = format!("against Cloudflare {}", server.place());
            if let Some(isp) = &server.isp {
                words.push_str(&format!(" · through {isp}"));
            }
            words
        }
        None => "against Cloudflare".to_string(),
    };
    let mut facts = vec![
        ("latency", plain::ms(runs.median(Run::latency))),
        ("jitter", plain::ms(runs.median(Run::jitter))),
    ];
    if runs.runs.len() > 1 {
        let apart = format!("{}, {} s apart", runs.runs.len(), wait.as_secs());
        facts.push(("runs", apart));
    }
    sheet.masthead("Speed test", &title, &subtitle, &facts);

    let rows: Vec<Vec<Cell>> = runs
        .runs
        .iter()
        .map(|run| {
            let [time, latency, jitter, download, upload, server] = plain::run_words(run);
            // Anything the run didn't measure is in the comment colour, like on screen.
            let ink = |words: &str, ink| if words == "—" { SUBTLE } else { ink };
            vec![
                (time, MUTED),
                (latency.clone(), ink(&latency, MUTED)),
                (jitter.clone(), ink(&jitter, MUTED)),
                (download.clone(), ink(&download, AQUA)),
                (upload.clone(), ink(&upload, AQUA)),
                (server, if run.failed.is_some() { FG } else { COOL }),
            ]
        })
        .collect();
    if runs.runs.len() > 1 {
        let times: Vec<&str> = runs.runs.iter().map(|run| run.time.as_str()).collect();
        let each = |result: fn(&Run) -> Option<f32>| runs.runs.iter().map(result).collect();
        chart(
            &mut sheet,
            "Download across runs",
            &times,
            each(Run::download),
            "Mbps",
            AQUA,
        );
        chart(
            &mut sheet,
            "Upload across runs",
            &times,
            each(Run::upload),
            "Mbps",
            COOL,
        );
        chart(
            &mut sheet,
            "Latency across runs",
            &times,
            each(Run::latency),
            "ms",
            ACCENT,
        );
    }
    sheet.heading("Runs", TABLE_MIN);
    sheet.table(&COLUMNS, &rows);
    sheet.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speedtest::cloudflare::Server;
    use crate::speedtest::runs::Event;

    fn measured(downloads: &[f32]) -> Runs {
        let mut runs = Runs::default();
        for (i, download) in downloads.iter().enumerate() {
            runs.apply(Event::Started);
            runs.apply(Event::Server(Server {
                colo: "LAX".to_string(),
                city: Some("Los Angeles".to_string()),
                isp: Some("Example Fiber".to_string()),
            }));
            for ping in [10.0, 12.0, 11.0] {
                runs.apply(Event::Ping(ping));
            }
            runs.apply(Event::Download(*download));
            runs.apply(Event::Upload(download / 10.0));
            runs.runs[i].time = format!("14:0{i}:00");
            runs.apply(Event::Finished);
        }
        runs
    }

    #[test]
    fn writes_a_report_of_every_run() {
        let file = String::from_utf8_lossy(&document(&measured(&[200.0, 250.0]), Duration::ZERO))
            .to_string();
        assert!(file.starts_with("%PDF"));
        assert!(file.contains("(250.0 Mbps)"));
        assert!(file.contains("(Page 1 of 1)"));
    }
}
