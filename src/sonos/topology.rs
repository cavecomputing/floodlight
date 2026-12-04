//! The household's groups as any one speaker tells them (ZoneGroupTopology's GetZoneGroupState):
//! every speaker, its room, group and part, how it reaches the network, its software generation;
//! and the few XML readers the rest of the mode shares. No crate: the XML is flat enough to read
//! by hand.

use crate::wifi::channels::{self, Band};
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

/// A speaker as the groups list it.
#[derive(Debug, PartialEq)]
pub struct Member {
    /// `RINCON_...`, Sonos' own id for it. Empty for an address heard but in no group list.
    pub uuid: String,
    pub address: Ipv4Addr,
    pub room: String,
    pub group: String,
    pub role: String,
    /// `wired`, `wifi · 5 GHz · ch 36`, `sonosnet · ch 6`, or `—` when it doesn't say.
    pub connection: String,
    /// 1 for S1, 2 for S2 (`SWGen`); None on firmware that doesn't say.
    pub generation: Option<u8>,
    /// It says it is behind a WiFi extender, which Sonos doesn't support well.
    pub behind_extender: bool,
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
                connection: connection(tag),
                generation: attribute(tag, "SWGen").and_then(|swgen| swgen.parse().ok()),
                behind_extender: attribute(tag, "BehindWifiExtender")
                    .is_some_and(|value| value != "0"),
                uuid,
            });
        }
    }
    members
}

/// How a member reaches the network, from its radio attributes. Sonos documents none of them;
/// what they mean comes from what speakers have been seen to send: `EthLink="1"` is a cable,
/// `WirelessMode="1"` is the home WiFi on `ChannelFreq` (MHz), and `WirelessMode="0"` without a
/// cable is SonosNet, Sonos' own mesh, on that channel.
pub fn connection(tag: &str) -> String {
    let field = |name| attribute(tag, name);
    let channel = |freq: u32| format!("{} · ch {}", Band::of(freq).name(), channels::channel(freq));
    let freq = field("ChannelFreq")
        .and_then(|freq| freq.parse::<u32>().ok())
        .filter(|&freq| freq >= 2412);
    match (
        field("EthLink").as_deref(),
        field("WirelessMode").as_deref(),
        freq,
    ) {
        (Some("1"), _, _) => "wired".to_string(),
        (_, Some("1"), Some(freq)) => format!("wifi · {}", channel(freq)),
        (_, Some("1"), None) => "wifi".to_string(),
        (Some("0"), Some("0"), Some(freq)) => format!("sonosnet · {}", channel(freq)),
        (Some("0"), Some("0"), None) => "sonosnet".to_string(),
        // Older firmware sends no EthLink, so a cable and SonosNet look alike.
        (None, Some("0"), _) => "wired or sonosnet".to_string(),
        _ => "—".to_string(),
    }
}

/// The text of the first `<name>...</name>` (with or without attributes on the opening tag) in
/// `xml`, unescaped.
pub fn element(xml: &str, name: &str) -> Option<String> {
    let needle = format!("<{name}");
    let mut search = xml;
    while let Some(at) = search.find(&needle) {
        let after = &search[at + needle.len()..];
        let next = after.as_bytes().first()?;
        if !matches!(next, b'>' | b' ' | b'\t' | b'\r' | b'\n') {
            search = after;
            continue;
        }
        let close_open = after.find('>')?;
        if after[..close_open].ends_with('/') {
            search = &after[close_open + 1..];
            continue;
        }
        let body = &after[close_open + 1..];
        let length = body.find(&format!("</{name}>"))?;
        return Some(unescape(body[..length].trim()));
    }
    None
}

/// The value of `name="..."` in a tag, unescaped.
pub fn attribute(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let length = tag[start..].find('"')?;
    Some(unescape(&tag[start..start + length]))
}

/// XML's named escapes and common apostrophe numeric entities, `&amp;` last so `&amp;lt;` stays `&lt;`.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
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
    /// stereo pair in the den, and a bedroom on its own; the radio attributes as speakers send
    /// them.
    const STATE: &str = r#"<ZoneGroupState><ZoneGroups>
<ZoneGroup Coordinator="RINCON_A01400" ID="RINCON_A01400:1">
<ZoneGroupMember UUID="RINCON_A01400" Location="http://192.168.1.21:1400/xml/device_description.xml" ZoneName="Living Room" SWGen="2" WirelessMode="0" ChannelFreq="2437" EthLink="1" HTSatChanMapSet="RINCON_A01400:LF,RF;RINCON_B01400:SW;RINCON_C01400:LR;RINCON_D01400:RR">
<Satellite UUID="RINCON_B01400" Location="http://192.168.1.22:1400/xml/device_description.xml" ZoneName="Living Room" SWGen="2" WirelessMode="0" ChannelFreq="2437" EthLink="0" HTSatChanMapSet="RINCON_A01400:LF,RF;RINCON_B01400:SW" Invisible="1"/>
<Satellite UUID="RINCON_C01400" Location="http://192.168.1.23:1400/xml/device_description.xml" ZoneName="Living Room" Invisible="1"/>
<Satellite UUID="RINCON_D01400" Location="http://192.168.1.24:1400/xml/device_description.xml" ZoneName="Living Room" Invisible="1"/>
</ZoneGroupMember></ZoneGroup>
<ZoneGroup Coordinator="RINCON_E01400" ID="RINCON_E01400:7">
<ZoneGroupMember UUID="RINCON_E01400" Location="http://192.168.1.25:1400/xml/device_description.xml" ZoneName="Kitchen" SWGen="2" WirelessMode="1" ChannelFreq="5180" EthLink="0" BehindWifiExtender="1"/>
<ZoneGroupMember UUID="RINCON_F01400" Location="http://192.168.1.26:1400/xml/device_description.xml" ZoneName="Den &amp; Office" SWGen="1" WirelessMode="0" ChannelFreq="2437" ChannelMapSet="RINCON_F01400:LF,LF;RINCON_G01400:RF,RF"/>
<ZoneGroupMember UUID="RINCON_G01400" Location="http://192.168.1.27:1400/xml/device_description.xml" ZoneName="Den &amp; Office" ChannelMapSet="RINCON_F01400:LF,LF;RINCON_G01400:RF,RF" Invisible="1"/>
</ZoneGroup>
<ZoneGroup Coordinator="RINCON_H01400" ID="RINCON_H01400:3">
<ZoneGroupMember UUID="RINCON_H01400" Location="http://192.168.1.28:1400/xml/device_description.xml" ZoneName="Bedroom"/>
</ZoneGroup>
</ZoneGroups><VanishedDevices/></ZoneGroupState>"#;

    #[test]
    fn reads_groups_bonds_and_satellites() {
        let members = read_groups(STATE);
        let row = |m: &Member| {
            format!(
                "{} {} [{}] {} · {}",
                m.address, m.room, m.group, m.role, m.connection
            )
        };
        let rows: Vec<String> = members.iter().map(row).collect();
        assert_eq!(
            rows,
            [
                "192.168.1.21 Living Room [Living Room] coordinator · wired",
                "192.168.1.22 Living Room [Living Room] sub · sonosnet · 2.4 GHz · ch 6",
                "192.168.1.23 Living Room [Living Room] left surround · —",
                "192.168.1.24 Living Room [Living Room] right surround · —",
                "192.168.1.25 Kitchen [Kitchen + 1] coordinator · wifi · 5 GHz · ch 36",
                "192.168.1.26 Den & Office [Kitchen + 1] left · wired or sonosnet",
                "192.168.1.27 Den & Office [Kitchen + 1] right · —",
                "192.168.1.28 Bedroom [Bedroom] coordinator · —",
            ]
        );
        assert_eq!(members[0].uuid, "RINCON_A01400");
        let generations: Vec<Option<u8>> = members.iter().map(|m| m.generation).collect();
        assert_eq!(
            generations[..6],
            [Some(2), Some(2), None, None, Some(2), Some(1)]
        );
        let behind: Vec<bool> = members.iter().map(|m| m.behind_extender).collect();
        assert_eq!(behind.iter().filter(|b| **b).count(), 1);
        assert!(members[4].behind_extender);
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
        // Opening tags with attributes and numeric apostrophes are read too.
        assert_eq!(
            element(r#"<Title lang="en">Don&#39;t Stop</Title>"#, "Title").as_deref(),
            Some("Don't Stop")
        );
        // Zero ChannelFreq never prints "ch 0", and WirelessMode=0 with EthLink=0 says sonosnet.
        assert_eq!(
            connection(r#" WirelessMode="1" ChannelFreq="0" EthLink="0""#),
            "wifi"
        );
        assert_eq!(
            connection(r#" WirelessMode="0" ChannelFreq="0" EthLink="0""#),
            "sonosnet"
        );
    }

    #[test]
    fn reads_the_host_of_a_location() {
        let url = "http://192.168.1.21:1400/xml/device_description.xml";
        assert_eq!(host(url), Some(Ipv4Addr::new(192, 168, 1, 21)));
        assert_eq!(host("https://example.com/"), None);
    }
}
