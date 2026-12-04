//! Finding the Sonos speakers on the network, how they are grouped, and what may be wrong with
//! them. One socket asks twice at once: an SSDP M-SEARCH for UPnP's `ZonePlayer:1` (what every
//! Sonos since S1 answers, S2 too as of late 2026) and an mDNS question for `_sonos._tcp.local`
//! (what newer firmware announces, and what Sonos' own app has moved to), so a network that drops
//! one still shows them. A speaker of each household then tells its groups (`topology.rs`), each
//! speaker's description XML gives its model, serial and version, and each group's coordinator
//! what it is playing (`playing.rs`). All on port 1400, plain UDP and HTTP, nothing to pair or
//! sign in to. Both questions are multicast, so neither crosses a VLAN or a guest network; a sweep
//! of the subnet can find the speakers that didn't hear them. No UI.
//!
//! Signal strength isn't here: Sonos never documented it, and the speakers' own diagnostic pages
//! that showed it were cut back from firmware 8.0 on.

pub mod health;
pub mod playing;
pub mod topology;
pub mod watch;

use crate::brand;
use crate::scan::hosts::Vendor;
use ipnet::Ipv4Net;
use playing::Playing;
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use topology::{Member, element, read_groups};
use ureq::Agent;

const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
/// The port every speaker serves its descriptions and UPnP services on.
const PORT: u16 = 1400;
const SEARCH: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
                      MAN: \"ssdp:discover\"\r\nMX: 1\r\n\
                      ST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n\r\n";

/// One speaker (a zone, on an Amp Multi: each has its own id on the same address).
pub struct Speaker {
    /// `RINCON_...`; empty for an address heard but in no group list.
    pub uuid: String,
    pub room: String,
    pub address: Ipv4Addr,
    /// `Sonos One`, or `—` when its description didn't load.
    pub model: String,
    pub serial: String,
    /// The version the app shows (`16.4`), else the firmware's build number.
    pub version: String,
    /// The group's name as the app writes it: `Kitchen + 1`. Empty without the topology.
    pub group: String,
    /// `coordinator`, `member`, or a bonded speaker's part: `left`, `sub`, `left surround`...
    pub role: String,
    /// `wired`, `wifi · 5 GHz · ch 36`, `sonosnet · ch 6`, or `—`.
    pub connection: String,
    /// 1 for S1, 2 for S2; None when the groups don't say.
    pub generation: Option<u8>,
    pub behind_extender: bool,
    /// Its description loaded: it answers on port 1400.
    pub answers: bool,
}

/// An address the sweep found with a Sonos MAC that never answered discovery.
pub struct Missed {
    pub address: Ipv4Addr,
    pub mac: String,
}

/// What a search found.
pub struct Survey {
    pub speakers: Vec<Speaker>,
    /// Each group's playback, by group name.
    pub playing: Vec<(String, Playing)>,
    pub listened: Duration,
    /// How many answered SSDP and how many mDNS, by address.
    pub ssdp: usize,
    pub mdns: usize,
    /// How many households told their groups: more than one is a problem.
    pub households: usize,
    /// Whether a speaker told the groups; without them each speaker stands alone.
    pub grouped: bool,
    /// What the sweep found that discovery didn't, when there was a sweep.
    pub missed: Vec<Missed>,
    pub swept: bool,
}

impl Survey {
    pub fn groups(&self) -> usize {
        let names: BTreeSet<&str> = self.speakers.iter().map(|s| s.group.as_str()).collect();
        names.len()
    }
}

/// Asks, again halfway through in case a packet was lost, listens for `listen`, then reads the
/// groups, each speaker's description and each group's playback. With `sweep`, also sweeps that
/// subnet meanwhile for Sonos MACs that never answered.
pub fn survey(listen: Duration, sweep: Option<(&Runtime, Ipv4Net)>) -> anyhow::Result<Survey> {
    std::thread::scope(|threads| {
        let swept = sweep.map(|(runtime, net)| {
            threads.spawn(move || crate::scan::sweep::finished(runtime, net))
        });
        let (ssdp, mdns) = discover(listen)?;
        let heard: BTreeSet<Ipv4Addr> = ssdp.union(&mdns).copied().collect();
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3)))
            // The speakers are on the LAN: a proxy from the environment would only be in the way.
            .proxy(None)
            .user_agent(format!("{}/{}", brand::BIN, env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        // A speaker of each household tells its groups: ask one, then any heard that it didn't
        // list, which belongs to another household (or is an S1 speaker beside S2 ones).
        let mut members: Vec<Member> = Vec::new();
        let mut households = 0;
        for address in &heard {
            if members.iter().any(|member| member.address == *address) {
                continue;
            }
            let Some(state) = topology(&agent, *address) else {
                continue;
            };
            let mut added = false;
            for member in read_groups(&state) {
                if !members.iter().any(|known| known.uuid == member.uuid) {
                    members.push(member);
                    added = true;
                }
            }
            households += usize::from(added);
        }
        // An address heard that no group lists stands alone.
        for address in &heard {
            if !members.iter().any(|member| member.address == *address) {
                members.push(Member {
                    uuid: String::new(),
                    address: *address,
                    room: String::new(),
                    group: String::new(),
                    role: String::new(),
                    connection: "—".to_string(),
                    generation: None,
                    behind_extender: false,
                });
            }
        }
        let addresses: BTreeSet<Ipv4Addr> = members.iter().map(|member| member.address).collect();
        let coordinators: Vec<(String, Ipv4Addr)> = members
            .iter()
            .filter(|member| member.role.starts_with("coordinator"))
            .map(|member| (member.group.clone(), member.address))
            .collect();
        // Every speaker's description and every group's playback at once.
        let (descriptions, playing) = std::thread::scope(|asks| {
            let agent = &agent;
            let descriptions: Vec<_> = addresses
                .iter()
                .map(|address| (*address, asks.spawn(move || description(agent, *address))))
                .collect();
            let playing: Vec<_> = coordinators
                .into_iter()
                .map(|(group, address)| (group, asks.spawn(move || playing::read(agent, address))))
                .collect();
            let descriptions: Vec<(Ipv4Addr, Option<Description>)> = descriptions
                .into_iter()
                .map(|(address, thread)| (address, thread.join().ok().flatten()))
                .collect();
            let playing: Vec<(String, Playing)> = playing
                .into_iter()
                .filter_map(|(group, thread)| Some((group, thread.join().ok().flatten()?)))
                .collect();
            (descriptions, playing)
        });
        let mut speakers: Vec<Speaker> = members
            .into_iter()
            .map(|member| {
                let found = descriptions
                    .iter()
                    .find(|(address, _)| *address == member.address)
                    .and_then(|(_, description)| description.as_ref());
                let dash = || "—".to_string();
                Speaker {
                    room: match (member.room.is_empty(), found) {
                        (true, Some(found)) => found.room.clone(),
                        (true, None) => dash(),
                        (false, _) => member.room,
                    },
                    uuid: member.uuid,
                    address: member.address,
                    model: found.map_or_else(dash, |found| found.model.clone()),
                    serial: found.map_or_else(dash, |found| found.serial.clone()),
                    version: found.map_or_else(dash, |found| found.version.clone()),
                    group: member.group,
                    role: member.role,
                    connection: member.connection,
                    generation: member.generation,
                    behind_extender: member.behind_extender,
                    answers: found.is_some(),
                }
            })
            .collect();
        // An address heard that no group lists and that isn't a speaker (no description) is left
        // out; one the groups list stays, so a speaker that stopped answering shows.
        speakers.retain(|speaker| !speaker.uuid.is_empty() || speaker.answers);
        speakers.sort_by(|a, b| {
            let rank = |role: &str| !role.starts_with("coordinator");
            (&a.group, rank(&a.role), &a.room, a.address).cmp(&(
                &b.group,
                rank(&b.role),
                &b.room,
                b.address,
            ))
        });
        let missed = match swept {
            Some(thread) => {
                let hosts = thread.join().expect("the sweep doesn't panic");
                hosts
                    .rows
                    .values()
                    .filter(|host| {
                        matches!(&host.vendor, Vendor::Known(maker) if maker.to_lowercase().contains("sonos"))
                            && !speakers.iter().any(|speaker| speaker.address == host.ip)
                    })
                    .filter_map(|host| {
                        Some(Missed {
                            address: host.ip,
                            mac: host.mac.clone()?,
                        })
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        Ok(Survey {
            ssdp: ssdp.len(),
            mdns: mdns.len(),
            playing,
            households,
            grouped: households > 0,
            swept: sweep.is_some(),
            missed,
            speakers,
            listened: listen,
        })
    })
}

/// The addresses that answered SSDP and those that answered mDNS in `listen`.
fn discover(listen: Duration) -> anyhow::Result<(BTreeSet<Ipv4Addr>, BTreeSet<Ipv4Addr>)> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let ask = || -> std::io::Result<()> {
        socket.send_to(SEARCH.as_bytes(), SSDP)?;
        socket.send_to(&question(&["_sonos", "_tcp", "local"]), MDNS)?;
        Ok(())
    };
    ask()?;
    let started = Instant::now();
    let mut resent = false;
    let mut ssdp = BTreeSet::new();
    let mut mdns = BTreeSet::new();
    let mut buffer = [0; 9000];
    while let Some(left) = listen.checked_sub(started.elapsed()) {
        if !resent && started.elapsed() >= listen / 2 {
            ask()?;
            resent = true;
        }
        let until_resend = (listen / 2).saturating_sub(started.elapsed());
        let wait = if resent { left } else { left.min(until_resend) };
        socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        let (length, from) = match socket.recv_from(&mut buffer) {
            Ok(received) => received,
            // Windows reports an ICMP error from an earlier send on the next read; a sweep beside
            // this one ends child processes, whose signal can interrupt the wait.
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
        let packet = &buffer[..length];
        if from.port() == MDNS.port() {
            if mentions_sonos(packet) {
                mdns.insert(*from.ip());
            }
        } else if is_zone_player(&String::from_utf8_lossy(packet)) {
            ssdp.insert(*from.ip());
        }
    }
    Ok((ssdp, mdns))
}

/// A PTR question for `labels`, asking for the answer back to this socket (the class's top bit).
fn question(labels: &[&str]) -> Vec<u8> {
    let mut packet = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in labels {
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.extend_from_slice(&[0, 0, 12, 0x80, 1]);
    packet
}

/// Whether an mDNS packet names the Sonos service anywhere: its description is fetched next, which
/// is the real test, so the records needn't be read.
fn mentions_sonos(packet: &[u8]) -> bool {
    packet.windows(7).any(|bytes| bytes == b"\x06_sonos")
}

/// Whether an SSDP answer is a Sonos speaker's: a `ZonePlayer` and a `RINCON_` id (Sonos' own),
/// so another UPnP device's answer doesn't count.
pub fn is_zone_player(answer: &str) -> bool {
    answer.starts_with("HTTP/1.1 200")
        && answer.contains("ZonePlayer:1")
        && answer.contains("RINCON_")
}

/// One UPnP action on a speaker, `args` its arguments as XML; the answer's body when it answers.
fn soap(
    agent: &Agent,
    address: Ipv4Addr,
    path: &str,
    service: &str,
    action: &str,
    args: &str,
) -> Option<String> {
    let urn = format!("urn:schemas-upnp-org:service:{service}:1");
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
         <u:{action} xmlns:u=\"{urn}\">{args}</u:{action}></s:Body></s:Envelope>"
    );
    agent
        .post(&format!("http://{address}:{PORT}{path}"))
        .header("soapaction", &format!("\"{urn}#{action}\""))
        .header("content-type", "text/xml; charset=\"utf-8\"")
        .send(&body)
        .and_then(|mut answer| answer.body_mut().read_to_string())
        .ok()
}

/// The household's groups, as escaped XML inside the SOAP answer.
fn topology(agent: &Agent, address: Ipv4Addr) -> Option<String> {
    let path = "/ZoneGroupTopology/Control";
    let body = soap(
        agent,
        address,
        path,
        "ZoneGroupTopology",
        "GetZoneGroupState",
        "",
    )?;
    element(&body, "ZoneGroupState")
}

/// What a speaker's description says about it.
#[derive(Debug, PartialEq)]
pub struct Description {
    pub room: String,
    pub model: String,
    pub serial: String,
    pub version: String,
}

fn description(agent: &Agent, address: Ipv4Addr) -> Option<Description> {
    let url = format!("http://{address}:{PORT}/xml/device_description.xml");
    let mut answer = agent.get(&url).call().ok()?;
    read_description(&answer.body_mut().read_to_string().ok()?)
}

/// The speaker's own fields: the first of each is the speaker's, before the services it nests.
pub fn read_description(xml: &str) -> Option<Description> {
    let field = |name| element(xml, name).filter(|value| !value.is_empty());
    Some(Description {
        model: field("modelName")?,
        room: field("roomName").unwrap_or_else(|| "—".to_string()),
        serial: field("serialNum").unwrap_or_else(|| "—".to_string()),
        version: field("displayVersion")
            .or_else(|| field("softwareVersion"))
            .unwrap_or_else(|| "—".to_string()),
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A speaker that answers, alone in its group, on S2 17.1 over 5 GHz WiFi, at
    /// 192.168.1.`last`.
    pub fn speaker(room: &str, last: u8) -> Speaker {
        Speaker {
            uuid: format!("RINCON_{room}"),
            room: room.to_string(),
            address: Ipv4Addr::new(192, 168, 1, last),
            model: "Sonos Era 100".to_string(),
            serial: "—".to_string(),
            version: "17.1".to_string(),
            group: room.to_string(),
            role: "coordinator".to_string(),
            connection: "wifi · 5 GHz · ch 36".to_string(),
            generation: Some(2),
            behind_extender: false,
            answers: true,
        }
    }

    #[test]
    fn reads_the_speakers_description_not_its_services() {
        let xml = "<root><device><deviceType>urn:schemas-upnp-org:device:ZonePlayer:1</deviceType>\
                   <roomName>Kitchen</roomName><modelName>Sonos Era 100</modelName>\
                   <serialNum>00-00-5E-00-53-01:A</serialNum><softwareVersion>85.0-64200</softwareVersion>\
                   <displayVersion>17.1</displayVersion><deviceList><device>\
                   <modelName>Sonos Era 100 Media Server</modelName></device></deviceList></device></root>";
        assert_eq!(
            read_description(xml),
            Some(Description {
                room: "Kitchen".into(),
                model: "Sonos Era 100".into(),
                serial: "00-00-5E-00-53-01:A".into(),
                version: "17.1".into(),
            })
        );
        assert_eq!(read_description("<html>not a speaker</html>"), None);
    }

    #[test]
    fn knows_a_sonos_answer_from_other_upnp() {
        let sonos = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.25:1400/xml/device_description.xml\r\n\
                     ST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n\
                     USN: uuid:RINCON_E01400::urn:schemas-upnp-org:device:ZonePlayer:1\r\n\r\n";
        assert!(is_zone_player(sonos));
        let router =
            "HTTP/1.1 200 OK\r\nST: upnp:rootdevice\r\nUSN: uuid:1234::upnp:rootdevice\r\n\r\n";
        assert!(!is_zone_player(router));
        assert!(!is_zone_player(SEARCH));
    }

    #[test]
    fn asks_mdns_for_the_service() {
        let packet = question(&["_sonos", "_tcp", "local"]);
        assert!(packet.ends_with(b"\x06_sonos\x04_tcp\x05local\x00\x00\x0c\x80\x01"));
        assert!(mentions_sonos(&packet));
        assert!(!mentions_sonos(&question(&["_airplay", "_tcp", "local"])));
    }
}
