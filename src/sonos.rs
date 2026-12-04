//! Finding the Sonos speakers on the network and how they are grouped. One socket asks twice at
//! once: an SSDP M-SEARCH for UPnP's `ZonePlayer:1` (what every Sonos since S1 answers, S2 too as
//! of late 2026) and an mDNS question for `_sonos._tcp.local` (what newer firmware announces, and
//! what Sonos' own app has moved to), so a network that drops one still shows them. Any one
//! speaker then tells the whole household's groups (ZoneGroupTopology's GetZoneGroupState on port
//! 1400), and each speaker's description XML on the same port gives its model, serial and
//! version. Plain UDP and HTTP, nothing to pair or sign in to. Both questions are multicast, so
//! neither crosses a VLAN or a guest network. No UI.

use crate::brand;
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};
use ureq::Agent;

const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
/// The port every speaker serves its descriptions and UPnP services on.
const PORT: u16 = 1400;
const SEARCH: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
                      MAN: \"ssdp:discover\"\r\nMX: 1\r\n\
                      ST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n\r\n";
const TOPOLOGY_ACTION: &str =
    "\"urn:schemas-upnp-org:service:ZoneGroupTopology:1#GetZoneGroupState\"";
const TOPOLOGY_BODY: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
    <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
    s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>\
    <u:GetZoneGroupState xmlns:u=\"urn:schemas-upnp-org:service:ZoneGroupTopology:1\"/>\
    </s:Body></s:Envelope>";

/// One speaker (a zone, on an Amp Multi: each has its own id on the same address).
pub struct Speaker {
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
}

/// What a search found.
pub struct Survey {
    pub speakers: Vec<Speaker>,
    pub listened: Duration,
    /// How many answered SSDP and how many mDNS, by address.
    pub ssdp: usize,
    pub mdns: usize,
    /// Whether a speaker told the groups; without them each speaker stands alone.
    pub grouped: bool,
}

impl Survey {
    pub fn groups(&self) -> usize {
        let names: BTreeSet<&str> = self.speakers.iter().map(|s| s.group.as_str()).collect();
        names.len()
    }
}

/// Asks, again halfway through in case a packet was lost, listens for `listen`, then reads the
/// groups and each speaker's description.
pub fn survey(listen: Duration) -> anyhow::Result<Survey> {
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
            // Windows reports an ICMP error from an earlier send on the next read.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset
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
    let heard: BTreeSet<Ipv4Addr> = ssdp.union(&mdns).copied().collect();
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        // The speakers are on the LAN: a proxy from the environment would only be in the way.
        .proxy(None)
        .user_agent(format!("{}/{}", brand::BIN, env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    // Any speaker knows the household's groups; the first to answer tells them.
    let groups = heard
        .iter()
        .find_map(|address| topology(&agent, *address))
        .map(|state| read_groups(&state))
        .filter(|groups| !groups.is_empty());
    let grouped = groups.is_some();
    // Without the groups, a row an address heard, standing alone.
    let members = groups.unwrap_or_else(|| {
        heard
            .iter()
            .map(|address| Member {
                address: *address,
                room: String::new(),
                group: String::new(),
                role: String::new(),
            })
            .collect()
    });
    let addresses: BTreeSet<Ipv4Addr> = members.iter().map(|member| member.address).collect();
    let descriptions: Vec<(Ipv4Addr, Option<Description>)> = std::thread::scope(|threads| {
        let asked: Vec<_> = addresses
            .iter()
            .map(|address| {
                let agent = &agent;
                (
                    *address,
                    threads.spawn(move || description(agent, *address)),
                )
            })
            .collect();
        asked
            .into_iter()
            .map(|(address, thread)| (address, thread.join().ok().flatten()))
            .collect()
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
                address: member.address,
                model: found.map_or_else(dash, |found| found.model.clone()),
                serial: found.map_or_else(dash, |found| found.serial.clone()),
                version: found.map_or_else(dash, |found| found.version.clone()),
                group: member.group,
                role: member.role,
            }
        })
        .collect();
    // Without the groups, an address that answered but isn't a speaker (its description didn't
    // load) is left out; an address the groups name stays, so an unreachable speaker shows.
    if !grouped {
        speakers.retain(|speaker| speaker.model != "—");
    }
    speakers.sort_by(|a, b| {
        let rank = |role: &str| !role.starts_with("coordinator");
        (&a.group, rank(&a.role), &a.room, a.address).cmp(&(
            &b.group,
            rank(&b.role),
            &b.room,
            b.address,
        ))
    });
    Ok(Survey {
        ssdp: ssdp.len(),
        mdns: mdns.len(),
        speakers,
        listened: listen,
        grouped,
    })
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

/// The household's groups, as escaped XML inside the SOAP answer.
fn topology(agent: &Agent, address: Ipv4Addr) -> Option<String> {
    let url = format!("http://{address}:{PORT}/ZoneGroupTopology/Control");
    agent
        .post(&url)
        .header("soapaction", TOPOLOGY_ACTION)
        .header("content-type", "text/xml; charset=\"utf-8\"")
        .send(TOPOLOGY_BODY)
        .and_then(|mut answer| answer.body_mut().read_to_string())
        .ok()
        .and_then(|body| element(&body, "ZoneGroupState"))
}

/// A speaker as the groups list it.
#[derive(Debug, PartialEq)]
pub struct Member {
    pub address: Ipv4Addr,
    pub room: String,
    pub group: String,
    pub role: String,
}

/// Every speaker in `state` (GetZoneGroupState's answer, unescaped once): each `ZoneGroup`'s
/// members and the satellites bonded to them (a sub, surrounds), with their group and part.
pub fn read_groups(state: &str) -> Vec<Member> {
    let mut members = Vec::new();
    // A group's text runs to the next group; `<ZoneGroupMember` starts with `<ZoneGroup` too,
    // hence the space.
    for group in state.split("<ZoneGroup ").skip(1) {
        // The split took the space `attribute` looks for before a name.
        let opening = format!(" {}", &group[..group.find('>').unwrap_or(group.len())]);
        let coordinator = attribute(&opening, "Coordinator").unwrap_or_default();
        let tags: Vec<&str> = group
            .split('<')
            .filter(|tag| tag.starts_with("ZoneGroupMember ") || tag.starts_with("Satellite "))
            .collect();
        // Each speaker's part in a stereo pair or a home theatre, from the channel maps:
        // `RINCON_A:LF,LF;RINCON_B:RF,RF`.
        let mut parts: Vec<(String, &'static str)> = Vec::new();
        for tag in &tags {
            for map in ["ChannelMapSet", "HTSatChanMapSet"] {
                for entry in attribute(tag, map).unwrap_or_default().split(';') {
                    if let Some((uuid, channels)) = entry.split_once(':') {
                        let part = match channels {
                            "LF,LF" => "left",
                            "RF,RF" => "right",
                            "SW" | "SW,SW" => "sub",
                            "LR" => "left surround",
                            "RR" => "right surround",
                            _ => continue,
                        };
                        parts.push((uuid.to_string(), part));
                    }
                }
            }
        }
        let rooms: BTreeSet<String> = tags
            .iter()
            .filter_map(|tag| attribute(tag, "ZoneName"))
            .collect();
        let lead = tags
            .iter()
            .find(|tag| attribute(tag, "UUID").as_deref() == Some(coordinator.as_str()))
            .and_then(|tag| attribute(tag, "ZoneName"))
            .unwrap_or_default();
        let name = match rooms.len() {
            0 | 1 => lead,
            rooms => format!("{lead} + {}", rooms - 1),
        };
        let mut seen = BTreeSet::new();
        for tag in tags {
            let (Some(uuid), Some(address)) = (
                attribute(tag, "UUID"),
                attribute(tag, "Location").and_then(|url| host(&url)),
            ) else {
                continue;
            };
            // A satellite appears under its main speaker and, on some firmware, on its own.
            if !seen.insert(uuid.clone()) {
                continue;
            }
            // A bonded speaker is named for its part; a pair's first speaker leads the group.
            let part = parts
                .iter()
                .find(|(id, _)| *id == uuid)
                .map(|(_, part)| *part);
            let role = match (uuid == coordinator, part) {
                (true, Some(part)) => format!("coordinator · {part}"),
                (true, None) => "coordinator".to_string(),
                (false, Some(part)) => part.to_string(),
                (false, None) => "member".to_string(),
            };
            members.push(Member {
                address,
                room: attribute(tag, "ZoneName").unwrap_or_default(),
                group: name.clone(),
                role,
            });
        }
    }
    members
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

/// The text of the first `<name>...</name>` in `xml`, unescaped.
fn element(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let length = xml[start..].find(&format!("</{name}>"))?;
    Some(unescape(xml[start..start + length].trim()))
}

/// The value of `name="..."` in a tag, unescaped.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let length = tag[start..].find('"')?;
    Some(unescape(&tag[start..start + length]))
}

/// XML's five escapes, `&amp;` last so `&amp;lt;` stays `&lt;`.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The address in `http://192.168.1.21:1400/xml/device_description.xml`.
fn host(url: &str) -> Option<Ipv4Addr> {
    let rest = url.strip_prefix("http://")?;
    let end = rest.find([':', '/']).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A living room home theatre (soundbar, sub, two surrounds), a kitchen grouped with a
    /// stereo pair in the den, and a bedroom on its own.
    const STATE: &str = r#"<ZoneGroupState><ZoneGroups>
<ZoneGroup Coordinator="RINCON_A01400" ID="RINCON_A01400:1">
<ZoneGroupMember UUID="RINCON_A01400" Location="http://192.168.1.21:1400/xml/device_description.xml" ZoneName="Living Room" HTSatChanMapSet="RINCON_A01400:LF,RF;RINCON_B01400:SW;RINCON_C01400:LR;RINCON_D01400:RR">
<Satellite UUID="RINCON_B01400" Location="http://192.168.1.22:1400/xml/device_description.xml" ZoneName="Living Room" HTSatChanMapSet="RINCON_A01400:LF,RF;RINCON_B01400:SW" Invisible="1"/>
<Satellite UUID="RINCON_C01400" Location="http://192.168.1.23:1400/xml/device_description.xml" ZoneName="Living Room" Invisible="1"/>
<Satellite UUID="RINCON_D01400" Location="http://192.168.1.24:1400/xml/device_description.xml" ZoneName="Living Room" Invisible="1"/>
</ZoneGroupMember></ZoneGroup>
<ZoneGroup Coordinator="RINCON_E01400" ID="RINCON_E01400:7">
<ZoneGroupMember UUID="RINCON_E01400" Location="http://192.168.1.25:1400/xml/device_description.xml" ZoneName="Kitchen"/>
<ZoneGroupMember UUID="RINCON_F01400" Location="http://192.168.1.26:1400/xml/device_description.xml" ZoneName="Den &amp; Office" ChannelMapSet="RINCON_F01400:LF,LF;RINCON_G01400:RF,RF"/>
<ZoneGroupMember UUID="RINCON_G01400" Location="http://192.168.1.27:1400/xml/device_description.xml" ZoneName="Den &amp; Office" ChannelMapSet="RINCON_F01400:LF,LF;RINCON_G01400:RF,RF" Invisible="1"/>
</ZoneGroup>
<ZoneGroup Coordinator="RINCON_H01400" ID="RINCON_H01400:3">
<ZoneGroupMember UUID="RINCON_H01400" Location="http://192.168.1.28:1400/xml/device_description.xml" ZoneName="Bedroom"/>
</ZoneGroup>
</ZoneGroups><VanishedDevices/></ZoneGroupState>"#;

    #[test]
    fn reads_groups_bonds_and_satellites() {
        let members = read_groups(STATE);
        let row = |m: &Member| format!("{} {} [{}] {}", m.address, m.room, m.group, m.role);
        let rows: Vec<String> = members.iter().map(row).collect();
        assert_eq!(
            rows,
            [
                "192.168.1.21 Living Room [Living Room] coordinator",
                "192.168.1.22 Living Room [Living Room] sub",
                "192.168.1.23 Living Room [Living Room] left surround",
                "192.168.1.24 Living Room [Living Room] right surround",
                "192.168.1.25 Kitchen [Kitchen + 1] coordinator",
                "192.168.1.26 Den & Office [Kitchen + 1] left",
                "192.168.1.27 Den & Office [Kitchen + 1] right",
                "192.168.1.28 Bedroom [Bedroom] coordinator",
            ]
        );
    }

    #[test]
    fn reads_the_state_out_of_the_soap_answer() {
        let body = "<s:Envelope><s:Body><u:GetZoneGroupStateResponse><ZoneGroupState>\
                    &lt;ZoneGroupState&gt;&lt;ZoneGroups&gt;&lt;ZoneGroup Coordinator=&quot;RINCON_H01400&quot;&gt;\
                    &lt;ZoneGroupMember UUID=&quot;RINCON_H01400&quot; \
                    Location=&quot;http://192.168.1.28:1400/xml/device_description.xml&quot; \
                    ZoneName=&quot;Kids &amp;amp; Play&quot;/&gt;&lt;/ZoneGroup&gt;\
                    &lt;/ZoneGroups&gt;&lt;/ZoneGroupState&gt;\
                    </ZoneGroupState></u:GetZoneGroupStateResponse></s:Body></s:Envelope>";
        let state = element(body, "ZoneGroupState").expect("the state");
        let members = read_groups(&state);
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].room, "Kids & Play");
        assert_eq!(members[0].role, "coordinator");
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

    #[test]
    fn reads_the_host_of_a_location() {
        let url = "http://192.168.1.21:1400/xml/device_description.xml";
        assert_eq!(host(url), Some(Ipv4Addr::new(192, 168, 1, 21)));
        assert_eq!(host("https://example.com/"), None);
    }
}
