//! The DHCP servers heard, printed to the terminal and left there like `calc`'s rows: a `#` line
//! saying what was asked, how many answered (in the warning colour when more than one did), then
//! a block of rows a server. Plain under `--plain`, a pipe or `NO_COLOR`.

use crate::dhcp::{Server, Survey};
use crate::scan::hosts::Vendor;
use crate::ui::dns::ttl;
use crate::ui::theme::TERMINAL;
use ratatui::text::{Line, Span};
use std::net::Ipv4Addr;

pub fn print(survey: &Survey, plain: bool) {
    let theme = &TERMINAL;
    let (verdict, count) = verdict(survey);
    let style = match count {
        0 => theme.muted(),
        1 => theme.good(),
        _ => theme.warning(),
    };
    let mut lines = vec![
        Line::styled(
            format!(
                "# dhcp discover · as {} · {} s",
                survey.mac,
                survey.listened.as_secs()
            ),
            theme.comment(),
        ),
        Line::styled(verdict, style),
    ];
    for server in &survey.servers {
        lines.push(Line::default());
        for (label, value) in rows(server) {
            let style = match label {
                "server" | "offered" | "router" | "dns" | "via" => theme.address(),
                _ => theme.text(),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{label:<8}  "), theme.muted()),
                Span::styled(value, style),
            ]));
        }
    }
    crate::ui::print_lines(lines, plain);
}

/// `1 server answered`, `2 servers answered · only one should`, or `no server answered in 5 s`;
/// and how many did.
pub fn verdict(survey: &Survey) -> (String, usize) {
    let count = survey.servers.len();
    let text = match count {
        0 => format!("no server answered in {} s", survey.listened.as_secs()),
        1 => "1 server answered".to_string(),
        _ => format!("{count} servers answered · only one should"),
    };
    (text, count)
}

/// A server's rows, label and value, leaving out what it didn't say.
pub fn rows(server: &Server) -> Vec<(&'static str, String)> {
    let offer = &server.offer;
    let mut rows = vec![("server", server.address.to_string())];
    if let Some(relay) = server.relay {
        rows.push(("via", relay.to_string()));
    }
    if let Some(mac) = &server.mac {
        rows.push(("mac", format!("{mac} · {}", maker(&server.vendor))));
    }
    rows.push((
        "answered",
        format!("{:.1} ms", server.took.as_secs_f32() * 1000.0),
    ));
    rows.push(("offered", offer.address.to_string()));
    if let Some(mask) = offer.mask {
        rows.push(("mask", mask.to_string()));
    }
    if !offer.routers.is_empty() {
        rows.push(("router", joined(&offer.routers)));
    }
    if !offer.dns.is_empty() {
        rows.push(("dns", joined(&offer.dns)));
    }
    if let Some(domain) = &offer.domain {
        rows.push(("domain", domain.clone()));
    }
    if let Some(lease) = offer.lease {
        rows.push(("lease", lease_words(lease)));
    }
    rows
}

/// The maker as the sweep's table writes it.
pub fn maker(vendor: &Vendor) -> &str {
    match vendor {
        Vendor::Known(name) => name,
        Vendor::Randomized => "randomized",
        Vendor::Unknown => "—",
    }
}

/// A lease in its largest unit, `forever` for the infinite one.
pub fn lease_words(seconds: u32) -> String {
    match seconds {
        u32::MAX => "forever".to_string(),
        seconds => ttl(seconds),
    }
}

pub fn joined(addresses: &[Ipv4Addr]) -> String {
    let words: Vec<String> = addresses.iter().map(Ipv4Addr::to_string).collect();
    words.join(" · ")
}
