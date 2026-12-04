//! What to ping: the names or addresses typed, or this machine's gateway, Cloudflare and Google
//! when nothing was.

use anyhow::{Context, bail};
use std::net::{IpAddr, Ipv4Addr, ToSocketAddrs};

#[derive(Clone)]
pub struct Target {
    pub ip: Ipv4Addr,
    /// `gateway`, or the name typed when it wasn't an address.
    pub name: Option<String>,
}

impl Target {
    /// `gateway (192.168.1.1)`, `example.com (192.0.2.7)`, or the address alone.
    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} ({})", self.ip),
            None => self.ip.to_string(),
        }
    }
}

/// Pinged after the gateway when no host is typed: Cloudflare's and Google's public resolvers.
const PUBLIC: [(&str, Ipv4Addr); 2] = [
    ("cloudflare", Ipv4Addr::new(1, 1, 1, 1)),
    ("google", Ipv4Addr::new(8, 8, 8, 8)),
];

/// Said when the gateway couldn't be found and is left out of the defaults.
pub const NO_GATEWAY: &str = "no gateway was found, so it is left out";

/// The gateway, Cloudflare and Google, for a ping with no host typed. The gateway is left out
/// when the route table names none, and `false` says so.
pub fn defaults() -> (Vec<Target>, bool) {
    let gateway = gateway().map(|ip| Target {
        ip,
        name: Some("gateway".to_string()),
    });
    let found = gateway.is_some();
    let public = PUBLIC.iter().map(|(name, ip)| Target {
        ip: *ip,
        name: Some(name.to_string()),
    });
    (gateway.into_iter().chain(public).collect(), found)
}

pub fn choose(text: &str) -> anyhow::Result<Target> {
    if let Ok(ip) = text.parse() {
        return Ok(Target { ip, name: None });
    }
    let found = (text, 0)
        .to_socket_addrs()
        .with_context(|| format!("{text} is not an address, and no name server knows it"))?;
    for address in found {
        if let IpAddr::V4(ip) = address.ip() {
            return Ok(Target {
                ip,
                name: Some(text.to_string()),
            });
        }
    }
    bail!("{text} has only IPv6 addresses, and pings go over IPv4 for now")
}

/// The router this machine sends the internet's traffic through, from the OS's route table.
#[cfg(windows)]
pub fn gateway() -> Option<Ipv4Addr> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    // SAFETY: a zeroed route is a valid one to fill in: numbers only.
    let mut route: MIB_IPFORWARDROW = unsafe { std::mem::zeroed() };
    // The route Windows would take to an address out on the internet; its next hop is the
    // gateway. SAFETY: the route is a live local of the size the call expects.
    let found = unsafe { GetBestRoute(u32::from_ne_bytes([1, 1, 1, 1]), 0, &mut route) };
    let ip = Ipv4Addr::from(route.dwForwardNextHop.to_ne_bytes());
    (found == 0 && !ip.is_unspecified()).then_some(ip)
}

/// Linux reads its route table from /proc; macOS asks `route`.
#[cfg(not(windows))]
pub fn gateway() -> Option<Ipv4Addr> {
    if cfg!(target_os = "macos") {
        let output = std::process::Command::new("route")
            .args(["-n", "get", "default"])
            .output()
            .ok()?;
        macos_gateway(&String::from_utf8_lossy(&output.stdout))
    } else {
        linux_gateway(&std::fs::read_to_string("/proc/net/route").ok()?)
    }
}

/// The default route's gateway in /proc/net/route: destination and mask `00000000`, up and
/// gateway flags (`0x3`) set, lowest metric first, the address in host-order hex.
#[cfg_attr(windows, allow(dead_code))]
fn linux_gateway(table: &str) -> Option<Ipv4Addr> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let flags = u16::from_str_radix(fields.get(3)?, 16).ok()?;
            if *fields.get(1)? != "00000000" || *fields.get(7)? != "00000000" || flags & 0x3 != 0x3
            {
                return None;
            }
            let metric: u32 = fields.get(6)?.parse().ok()?;
            let hex = u32::from_str_radix(fields.get(2)?, 16).ok()?;
            Some((metric, Ipv4Addr::from(hex.to_ne_bytes())))
        })
        .min_by_key(|(metric, _)| *metric)
        .map(|(_, ip)| ip)
}

/// The `gateway: 192.168.1.1` line of `route -n get default`.
#[cfg_attr(windows, allow(dead_code))]
fn macos_gateway(output: &str) -> Option<Ipv4Addr> {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("gateway:"))?
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_gateway_from_linux_routes() {
        let table = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                     wlan0\t0001A8C0\t00000000\t0001\t0\t0\t600\t00FFFFFF\t0\t0\t0\n\
                     tun0\t00000000\t01000A0A\t0003\t0\t0\t50\t00000080\t0\t0\t0\n\
                     wlan0\t00000000\t0201A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
                     eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n";
        assert_eq!(linux_gateway(table), Some(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(
            linux_gateway(
                table
                    .lines()
                    .take(3)
                    .collect::<Vec<_>>()
                    .join("\n")
                    .as_str()
            ),
            None
        );
    }

    #[test]
    fn reads_the_gateway_from_macos_route() {
        let output = "   route to: default\ndestination: default\n       mask: default\n    \
                      gateway: 192.168.1.1\n  interface: en0\n";
        assert_eq!(macos_gateway(output), Some(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(
            macos_gateway("route: writing to routing socket: not in table\n"),
            None
        );
    }

    #[test]
    fn takes_an_address_as_it_is() {
        let target = choose("192.168.1.20").unwrap();
        assert_eq!(target.ip, Ipv4Addr::new(192, 168, 1, 20));
        assert_eq!(target.label(), "192.168.1.20");
    }

    #[test]
    fn defaults_end_with_cloudflare_and_google() {
        let (targets, found) = defaults();
        let labels: Vec<String> = targets.iter().map(Target::label).collect();
        let public = &labels[labels.len() - 2..];
        assert_eq!(public, ["cloudflare (1.1.1.1)", "google (8.8.8.8)"]);
        assert_eq!(labels.len(), if found { 3 } else { 2 });
    }
}
