//! Finding the DHCP servers on the network: a DHCPDISCOVER broadcast as a client would send it,
//! then every DHCPOFFER heard for a few seconds, a server each. A second server handing out
//! addresses (a forgotten router, a rogue one) breaks the network in odd ways, so more than one
//! is the thing to see. Nothing is ever requested, so no address is taken. No UI.

use crate::scan::arp;
use crate::scan::hosts::{Vendor, printable};
use crate::scan::vendor::Vendors;
use anyhow::bail;
use socket2::{Domain, Protocol, Socket, Type};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;

/// Where clients listen and servers listen.
const CLIENT_PORT: u16 = 68;
const SERVER_PORT: u16 = 67;
/// The four bytes that open a DHCP message's options, after BOOTP's fixed part.
const COOKIE: [u8; 4] = [99, 130, 83, 99];
/// Option 53's values.
const DISCOVER: u8 = 1;
const OFFER: u8 = 2;

/// What a server offered.
#[derive(Debug, PartialEq)]
pub struct Offer {
    /// The address it would lease.
    pub address: Ipv4Addr,
    /// Its own address, as it gives it (option 54).
    pub server: Option<Ipv4Addr>,
    pub mask: Option<Ipv4Addr>,
    pub routers: Vec<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub domain: Option<String>,
    /// Seconds.
    pub lease: Option<u32>,
}

/// One server that answered.
pub struct Server {
    /// The address it gives for itself, or else the one its offer came from.
    pub address: Ipv4Addr,
    /// Where the offer came from, when that isn't the server: a relay on another subnet's router.
    pub relay: Option<Ipv4Addr>,
    /// The MAC the offer's sender has in the ARP table. None past a router.
    pub mac: Option<String>,
    pub vendor: Vendor,
    /// From the broadcast to its offer.
    pub took: Duration,
    pub offer: Offer,
}

/// What a listen heard.
pub struct Survey {
    pub servers: Vec<Server>,
    pub listened: Duration,
    /// The made-up MAC the discover asked as.
    pub mac: String,
}

/// Broadcasts a discover, again halfway through in case one was lost, and keeps the first offer
/// from each server heard in `listen`.
pub fn survey(runtime: &Runtime, listen: Duration) -> anyhow::Result<Survey> {
    let socket = client_socket()?;
    let mac = made_up_mac();
    let xid = RandomState::new().build_hasher().finish() as u32;
    let discover = discover(xid, mac);
    let started = Instant::now();
    let mut resent = false;
    socket.send_to(&discover, (Ipv4Addr::BROADCAST, SERVER_PORT))?;
    let mut heard: Vec<(Ipv4Addr, Duration, Offer)> = Vec::new();
    let mut buffer = [0; 1500];
    loop {
        let elapsed = started.elapsed();
        let Some(left) = listen.checked_sub(elapsed) else {
            break;
        };
        if !resent && elapsed >= listen / 2 {
            socket.send_to(&discover, (Ipv4Addr::BROADCAST, SERVER_PORT))?;
            resent = true;
        }
        let until_resend = (listen / 2).saturating_sub(elapsed);
        let wait = if resent { left } else { left.min(until_resend) };
        socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            // Windows reports an ICMP error from an earlier send on the next read.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock
                        | ErrorKind::TimedOut
                        | ErrorKind::ConnectionReset
                        | ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let SocketAddr::V4(from) = from else { continue };
        let Some(offer) = read_offer(&buffer[..length], xid) else {
            continue;
        };
        let server = offer.server.unwrap_or(*from.ip());
        if !heard
            .iter()
            .any(|(sender, _, known)| known.server.unwrap_or(*sender) == server)
        {
            heard.push((*from.ip(), started.elapsed(), offer));
        }
    }
    let servers = if heard.is_empty() {
        Vec::new()
    } else {
        let neighbours = runtime.block_on(async {
            // A broadcast offer leaves no ARP entry behind, so ask for each sender's MAC.
            for (from, _, _) in &heard {
                crate::scan::ping::poke(*from).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            arp::read().await
        });
        let vendors = Vendors::load();
        heard
            .into_iter()
            .map(|(from, took, offer)| {
                let address = offer.server.unwrap_or(from);
                let mac = neighbours.get(&from).map(|neighbour| neighbour.mac.clone());
                Server {
                    address,
                    relay: (from != address).then_some(from),
                    vendor: match &mac {
                        Some(mac) => vendors.lookup(mac),
                        None => Vendor::Unknown,
                    },
                    mac,
                    took,
                    offer,
                }
            })
            .collect()
    };
    let [a, b, c, d, e, f] = mac;
    Ok(Survey {
        servers,
        listened: listen,
        mac: format!("{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}"),
    })
}

/// A socket on the client port that hears broadcasts. Other programs may hold the port too (the
/// OS's own DHCP client), so it is shared; offers are broadcast, so every holder hears them.
fn client_socket() -> anyhow::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    // macOS requires SO_REUSEPORT alongside SO_REUSEADDR to share port 68 with configd;
    // Linux and Windows only need SO_REUSEADDR.
    #[cfg(target_os = "macos")]
    socket.set_reuse_port(true)?;
    socket.set_broadcast(true)?;
    let address = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, CLIENT_PORT);
    match socket.bind(&address.into()) {
        Ok(()) => Ok(socket.into()),
        // Linux and older macOS keep ports under 1024 for root. Windows doesn't.
        Err(error) if error.kind() == ErrorKind::PermissionDenied => bail!(
            "listening for offers needs port {CLIENT_PORT}, which this OS keeps for root: run it \
             with sudo, or once: sudo setcap cap_net_bind_service=+ep \"$(command -v {})\"",
            crate::brand::BIN
        ),
        Err(error) if error.kind() == ErrorKind::AddrInUse => bail!(
            "another program holds port {CLIENT_PORT} for itself, so the offers can't be heard"
        ),
        Err(error) => Err(error.into()),
    }
}

/// A random, locally administered MAC to ask as, like nmap's discover: the server never leases
/// anything to this machine's own card, and the offer shows what a new device would get.
fn made_up_mac() -> [u8; 6] {
    let random = RandomState::new().build_hasher().finish().to_be_bytes();
    let mut mac = [0; 6];
    mac.copy_from_slice(&random[..6]);
    // Locally administered, and not a multicast address.
    mac[0] = (mac[0] & 0xfc) | 0x02;
    mac
}

/// The DHCPDISCOVER: BOOTP's fixed 236 bytes, the cookie, the options, padded to BOOTP's 300.
/// The broadcast flag asks the server to broadcast its offer, since the made-up MAC is no card's.
pub fn discover(xid: u32, mac: [u8; 6]) -> Vec<u8> {
    let mut packet = vec![0; 236];
    packet[0] = 1; // a request
    packet[1] = 1; // Ethernet
    packet[2] = 6; // a MAC's length
    packet[4..8].copy_from_slice(&xid.to_be_bytes());
    packet[10] = 0x80; // broadcast
    packet[28..34].copy_from_slice(&mac);
    packet.extend_from_slice(&COOKIE);
    // The message type, then the options wanted: mask, router, DNS, domain, lease, server.
    packet.extend_from_slice(&[53, 1, DISCOVER, 55, 6, 1, 3, 6, 15, 51, 54, 255]);
    packet.resize(300, 0);
    packet
}

/// A DHCPOFFER answering our discover (same `xid`), or None for anything else.
pub fn read_offer(packet: &[u8], xid: u32) -> Option<Offer> {
    if packet.len() < 240 || packet[0] != 2 || packet[4..8] != xid.to_be_bytes() {
        return None;
    }
    if packet[236..240] != COOKIE {
        return None;
    }
    let address = |bytes: &[u8]| Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
    let addresses = |bytes: &[u8]| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&chunk| Ipv4Addr::from(chunk))
            .collect::<Vec<_>>()
    };
    let mut offer = Offer {
        address: address(&packet[16..20]),
        server: None,
        mask: None,
        routers: Vec::new(),
        dns: Vec::new(),
        domain: None,
        lease: None,
    };
    let mut kind = None;
    let mut options = &packet[240..];
    while let [code, rest @ ..] = options {
        match code {
            0 => {
                options = rest;
                continue;
            }
            255 => break,
            _ => {}
        }
        let [length, rest @ ..] = rest else { break };
        let value = rest.get(..*length as usize)?;
        match (code, value.len()) {
            (53, 1) => kind = Some(value[0]),
            (54, 4) => offer.server = Some(address(value)),
            (1, 4) => offer.mask = Some(address(value)),
            (3, _) => offer.routers = addresses(value),
            (6, _) => offer.dns = addresses(value),
            (15, _) => {
                let text = String::from_utf8_lossy(value);
                let clean = printable(text.trim_end_matches('\0'));
                offer.domain = (!clean.is_empty()).then_some(clean);
            }
            (51, 4) => offer.lease = Some(u32::from_be_bytes(value.try_into().ok()?)),
            _ => {}
        }
        options = &rest[*length as usize..];
    }
    (kind == Some(OFFER)).then_some(offer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];

    /// An offer as a server would send it: our discover turned round, with `options` after it.
    fn offer_packet(xid: u32, options: &[u8]) -> Vec<u8> {
        let mut packet = discover(xid, MAC);
        packet.truncate(240);
        packet[0] = 2;
        packet[16..20].copy_from_slice(&[192, 168, 1, 57]);
        packet.extend_from_slice(options);
        packet
    }

    #[test]
    fn discover_is_a_broadcast_request_from_the_mac() {
        let packet = discover(0x1234_5678, MAC);
        assert_eq!(packet.len(), 300);
        assert_eq!(packet[..4], [1, 1, 6, 0]);
        assert_eq!(packet[4..8], [0x12, 0x34, 0x56, 0x78]);
        assert_eq!(packet[10], 0x80);
        assert_eq!(packet[28..34], MAC);
        assert_eq!(packet[236..243], [99, 130, 83, 99, 53, 1, 1]);
    }

    #[test]
    fn reads_an_offer() {
        let options = [
            53, 1, 2, // offer
            0, // a pad
            54, 4, 192, 168, 1, 1, // server
            1, 4, 255, 255, 255, 0, // mask
            3, 4, 192, 168, 1, 1, // router
            6, 8, 192, 168, 1, 1, 1, 1, 1, 1, // two name servers
            15, 4, b'l', b'a', b'n', 0, // a domain with a trailing NUL
            51, 4, 0, 1, 81, 128, // a day
            255,
        ];
        let offer = read_offer(&offer_packet(7, &options), 7).expect("an offer");
        let ip = |text: &str| text.parse::<Ipv4Addr>().unwrap();
        assert_eq!(offer.address, ip("192.168.1.57"));
        assert_eq!(offer.server, Some(ip("192.168.1.1")));
        assert_eq!(offer.mask, Some(ip("255.255.255.0")));
        assert_eq!(offer.routers, [ip("192.168.1.1")]);
        assert_eq!(offer.dns, [ip("192.168.1.1"), ip("1.1.1.1")]);
        assert_eq!(offer.domain.as_deref(), Some("lan"));
        assert_eq!(offer.lease, Some(86400));

        // Control characters in a rogue server's domain are stripped, and an empty one is None.
        let escape = [
            53, 1, 2, 15, 7, b'\x1b', b'[', b'3', b'1', b'm', b'o', b'k', 255,
        ];
        let offer = read_offer(&offer_packet(7, &escape), 7).expect("an offer");
        assert_eq!(offer.domain.as_deref(), Some("[31mok"));
        let empty = [53, 1, 2, 15, 1, 0, 255];
        let offer = read_offer(&offer_packet(7, &empty), 7).expect("an offer");
        assert_eq!(offer.domain, None);
    }

    #[test]
    fn ignores_what_isnt_an_offer_to_us() {
        let offer = [53, 1, 2, 255];
        assert!(
            read_offer(&offer_packet(7, &offer), 8).is_none(),
            "another xid"
        );
        assert!(
            read_offer(&offer_packet(7, &[53, 1, 5, 255]), 7).is_none(),
            "an ack"
        );
        assert!(read_offer(&discover(7, MAC), 7).is_none(), "a request");
        assert!(
            read_offer(&offer_packet(7, &[53, 1, 2, 54, 9, 1]), 7).is_none(),
            "cut short"
        );
        assert!(read_offer(&offer_packet(7, &offer)[..100], 7).is_none());
    }
}
