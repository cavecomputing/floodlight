//! What looks wrong with the speakers found, in words, most likely to explain a complaint first:
//! a speaker that is listed but doesn't answer, two households or S1 beside S2, software that
//! differs between speakers, a Sonos the sweep saw that never answered discovery, and a speaker
//! behind a WiFi extender.

use super::Survey;
use std::collections::BTreeSet;

pub fn problems(survey: &Survey) -> Vec<String> {
    let mut problems = Vec::new();
    for speaker in survey.speakers.iter().filter(|speaker| !speaker.answers) {
        problems.push(format!(
            "{} at {} doesn't answer on port 1400: it's off, or a firewall or client isolation \
             is between here and it",
            speaker.room, speaker.address
        ));
    }
    for missed in &survey.missed {
        problems.push(format!(
            "{} ({}) has a Sonos MAC but never answered discovery: multicast isn't reaching \
             it (client isolation, IGMP snooping, or another VLAN)",
            missed.address, missed.mac
        ));
    }
    if survey.households > 1 {
        problems.push(format!(
            "{} Sonos households on this network: speakers in one can't group with another's",
            survey.households
        ));
    }
    let rooms_on = |generation: u8| -> Vec<&str> {
        let rooms: BTreeSet<&str> = survey
            .speakers
            .iter()
            .filter(|speaker| speaker.generation == Some(generation))
            .map(|speaker| speaker.room.as_str())
            .collect();
        rooms.into_iter().collect()
    };
    let (s1, s2) = (rooms_on(1), rooms_on(2));
    if !s1.is_empty() && !s2.is_empty() {
        problems.push(format!(
            "S1 and S2 speakers mixed: {} on S1, which can't group with S2 and needs the S1 app",
            s1.join(", ")
        ));
    }
    // Software is compared within a generation: S1's last version is meant to differ from S2's.
    // Speakers that omitted SWGen (commonly bonded satellites) join the lone known generation
    // when only one generation is present, so a stale satellite still shows up.
    let solo = match (!s1.is_empty(), !s2.is_empty()) {
        (true, false) => Some(1),
        (false, true) => Some(2),
        _ => None,
    };
    for generation in [Some(1), Some(2), None] {
        let mut versions: Vec<(&str, BTreeSet<&str>)> = Vec::new();
        for speaker in &survey.speakers {
            let bucket = speaker.generation.or(solo);
            if bucket != generation || !speaker.answers || speaker.version == "—" {
                continue;
            }
            match versions.iter_mut().find(|(v, _)| *v == speaker.version) {
                Some((_, rooms)) => {
                    rooms.insert(&speaker.room);
                }
                None => versions.push((&speaker.version, BTreeSet::from([speaker.room.as_str()]))),
            }
        }
        if versions.len() > 1 {
            let words: Vec<String> = versions
                .iter()
                .map(|(version, rooms)| {
                    let rooms: Vec<&str> = rooms.iter().copied().collect();
                    format!("{version} on {}", rooms.join(", "))
                })
                .collect();
            problems.push(format!(
                "software differs: {} · an update didn't reach every speaker",
                words.join(" · ")
            ));
        }
    }
    for speaker in survey
        .speakers
        .iter()
        .filter(|speaker| speaker.behind_extender)
    {
        problems.push(format!(
            "{} is behind a WiFi extender, which Sonos doesn't support: expect dropouts",
            speaker.room
        ));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::super::tests::speaker;
    use super::super::{Missed, Survey};
    use super::*;
    use std::time::Duration;

    fn survey(speakers: Vec<super::super::Speaker>) -> Survey {
        Survey {
            speakers,
            playing: Vec::new(),
            listened: Duration::from_secs(3),
            ssdp: 0,
            mdns: 0,
            households: 1,
            grouped: true,
            missed: Vec::new(),
            swept: false,
        }
    }

    #[test]
    fn a_healthy_household_has_no_problems() {
        let speakers = vec![speaker("Kitchen", 25), speaker("Den", 26)];
        assert!(problems(&survey(speakers)).is_empty());
    }

    #[test]
    fn finds_what_is_wrong() {
        let mut quiet = speaker("Bedroom", 28);
        quiet.answers = false;
        let mut old = speaker("Den", 26);
        old.version = "16.4".into();
        let mut s1 = speaker("Garage", 29);
        s1.generation = Some(1);
        s1.version = "11.15".into();
        let mut extended = speaker("Patio", 30);
        extended.behind_extender = true;
        let mut survey = survey(vec![speaker("Kitchen", 25), old, quiet, s1, extended]);
        survey.households = 2;
        survey.missed.push(Missed {
            address: "192.168.1.40".parse().unwrap(),
            mac: "00:0e:58:00:00:01".into(),
        });
        assert_eq!(
            problems(&survey),
            [
                "Bedroom at 192.168.1.28 doesn't answer on port 1400: it's off, or a firewall \
                 or client isolation is between here and it",
                "192.168.1.40 (00:0e:58:00:00:01) has a Sonos MAC but never answered discovery: \
                 multicast isn't reaching it (client isolation, IGMP snooping, or another VLAN)",
                "2 Sonos households on this network: speakers in one can't group with another's",
                "S1 and S2 speakers mixed: Garage on S1, which can't group with S2 and needs the \
                 S1 app",
                "software differs: 17.1 on Kitchen, Patio · 16.4 on Den · an update didn't reach \
                 every speaker",
                "Patio is behind a WiFi extender, which Sonos doesn't support: expect dropouts",
            ]
        );
    }
}
