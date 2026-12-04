//! Multicast discovery (SSDP M-SEARCH + mDNS PTR) and port-1400 HTTP/SOAP queries for Sonos
//! speakers. No UI.

use super::topology::element;
use crate::scan::mdns::{GROUP as MDNS, ptr_question};
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};
use ureq::Agent;

const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);
/// The port every speaker serves its descriptions and UPnP services on.
const PORT: u16 = 1400;
const SEARCH: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
                      MAN: \"ssdp:discover\"\r\nMX: 1\r\n\
                      ST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n\r\n";

/// What a speaker's description says about it.
#[derive(Debug, PartialEq)]
pub(super) struct Description {
    pub room: String,
    pub model: String,
    pub serial: String,
    pub version: String,
}

/// The addresses that answered SSDP and those that answered mDNS in `listen`.
pub(super) fn discover(
    listen: Duration,
) -> anyhow::Result<(BTreeSet<Ipv4Addr>, BTreeSet<Ipv4Addr>)> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let ask = || -> std::io::Result<()> {
        socket.send_to(SEARCH.as_bytes(), SSDP)?;
        socket.send_to(&ptr_question(&["_sonos", "_tcp", "local"]), MDNS)?;
        Ok(())
    };
    ask()?;
    let started = Instant::now();
    let mut resent = false;
    let mut ssdp = BTreeSet::new();
    let mut mdns = BTreeSet::new();
    let mut buffer = [0; 9000];
    loop {
        let elapsed = started.elapsed();
        let Some(left) = listen.checked_sub(elapsed) else {
            break;
        };
        if !resent && elapsed >= listen / 2 {
            ask()?;
            resent = true;
        }
        let until_resend = (listen / 2).saturating_sub(elapsed);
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

/// Whether an mDNS packet names the Sonos service anywhere: its description is fetched next, which
/// is the real test, so the records needn't be read.
fn mentions_sonos(packet: &[u8]) -> bool {
    packet.windows(7).any(|bytes| bytes == b"\x06_sonos")
}

/// Whether an SSDP answer is a Sonos speaker's: a `ZonePlayer` and a `RINCON_` id (Sonos' own),
/// so another UPnP device's answer doesn't count.
fn is_zone_player(answer: &str) -> bool {
    answer.starts_with("HTTP/1.1 200")
        && answer.contains("ZonePlayer:1")
        && answer.contains("RINCON_")
}

/// One UPnP action on a speaker, `args` its arguments as XML; the answer's body when it answers.
pub(super) fn soap(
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
pub(super) fn topology(agent: &Agent, address: Ipv4Addr) -> Option<String> {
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

pub(super) fn description(agent: &Agent, address: Ipv4Addr) -> Option<Description> {
    let url = format!("http://{address}:{PORT}/xml/device_description.xml");
    let mut answer = agent.get(&url).call().ok()?;
    read_description(&answer.body_mut().read_to_string().ok()?)
}

/// The speaker's own fields: the first of each is the speaker's, before the services it nests.
fn read_description(xml: &str) -> Option<Description> {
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
mod tests {
    use super::*;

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
        let packet = ptr_question(&["_sonos", "_tcp", "local"]);
        assert!(packet.ends_with(b"\x06_sonos\x04_tcp\x05local\x00\x00\x0c\x80\x01"));
        assert!(mentions_sonos(&packet));
        assert!(!mentions_sonos(&ptr_question(&[
            "_airplay", "_tcp", "local"
        ])));
    }
}
