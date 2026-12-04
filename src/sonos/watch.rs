//! What changed between two searches, for `--watch`: speakers that went or came, moved to another
//! address, stopped or started answering, changed how they connect, or changed group. Speakers are
//! matched by their Sonos id, so a new address is a move, not one gone and one new.

use super::Speaker;

/// A line a change, each naming the room.
pub fn changes(before: &[Speaker], after: &[Speaker]) -> Vec<String> {
    // An address heard but in no group list has no id; its address stands in.
    let same = |a: &Speaker, b: &Speaker| match (a.uuid.is_empty(), b.uuid.is_empty()) {
        (false, false) => a.uuid == b.uuid,
        (true, true) => a.address == b.address,
        _ => false,
    };
    let mut changes = Vec::new();
    for old in before {
        if !after.iter().any(|new| same(new, old)) {
            changes.push(format!("{} · gone · was {}", old.room, old.address));
        }
    }
    for new in after {
        let Some(old) = before.iter().find(|old| same(old, new)) else {
            changes.push(format!("{} · new · {}", new.room, new.address));
            continue;
        };
        let room = &new.room;
        if old.address != new.address {
            changes.push(format!(
                "{room} · moved · {} → {}",
                old.address, new.address
            ));
        }
        match (old.answers, new.answers) {
            (true, false) => changes.push(format!("{room} · stopped answering · {}", new.address)),
            (false, true) => changes.push(format!("{room} · answering again · {}", new.address)),
            _ => {}
        }
        if old.connection != new.connection {
            changes.push(format!("{room} · {} → {}", old.connection, new.connection));
        }
        if old.group != new.group {
            let group = match new.group.is_empty() {
                true => format!("{room} · ungrouped"),
                false => format!("{room} · now in {}", new.group),
            };
            changes.push(group);
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::super::tests::speaker;
    use super::*;

    #[test]
    fn nothing_changed_says_nothing() {
        let speakers = vec![speaker("Kitchen", 25)];
        assert!(changes(&speakers, &[speaker("Kitchen", 25)]).is_empty());
    }

    #[test]
    fn names_each_change() {
        let before = vec![
            speaker("Kitchen", 25),
            speaker("Den", 26),
            speaker("Patio", 30),
        ];
        let mut moved = speaker("Kitchen", 40);
        moved.answers = false;
        moved.connection = "wifi · 2.4 GHz · ch 6".into();
        let mut regrouped = speaker("Den", 26);
        regrouped.group = "Kitchen + 1".into();
        let after = vec![moved, regrouped, speaker("Bedroom", 28)];
        assert_eq!(
            changes(&before, &after),
            [
                "Patio · gone · was 192.168.1.30",
                "Kitchen · moved · 192.168.1.25 → 192.168.1.40",
                "Kitchen · stopped answering · 192.168.1.40",
                "Kitchen · wifi · 5 GHz · ch 36 → wifi · 2.4 GHz · ch 6",
                "Den · now in Kitchen + 1",
                "Bedroom · new · 192.168.1.28",
            ]
        );
    }
}
