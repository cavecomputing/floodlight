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

mod discover;
pub mod health;
pub mod playing;
pub mod topology;
pub mod watch;

use crate::brand;
use crate::scan::hosts::Vendor;
use discover::{Description, description, topology};
use ipnet::Ipv4Net;
use playing::Playing;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::runtime::Runtime;
use topology::{Member, read_groups};
use ureq::Agent;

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
        let names: BTreeSet<&str> = self
            .speakers
            .iter()
            .map(|s| s.group.as_str())
            .filter(|group| !group.is_empty())
            .collect();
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
        let (ssdp, mdns) = discover::discover(listen)?;
        let heard: BTreeSet<Ipv4Addr> = ssdp.union(&mdns).copied().collect();
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(3)))
            // The speakers are on the LAN: a proxy from the environment would only be in the way.
            .proxy(None)
            .user_agent(brand::user_agent())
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
}
