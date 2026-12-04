//! Parsers for Linux's `nmcli` and `iw` scan output, plus beacon information-element (IE)
//! decoding for channel width and bonded centre frequency. Kept compiled and tested on every OS
//! so a change on one platform can't break the others' parsers quietly.

use super::channels::{self, Band};
use super::survey::Network;
use crate::scan::hosts::{normalize_mac, printable};

/// The name to show, None for a hidden network (no name, or only zero bytes, which
/// `printable` drops).
pub(super) fn ssid(raw: &str) -> Option<String> {
    let raw = printable(raw.trim());
    (!raw.is_empty()).then_some(raw)
}

/// A channel number the OS gave without its band: 1 to 14 are 2.4 GHz, the rest 5 GHz.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn on_channel(channel: u32, band: Option<Band>) -> u32 {
    let band = band.unwrap_or(if channel <= 14 {
        Band::Ghz2
    } else {
        Band::Ghz5
    });
    channels::frequency(band, channel)
}

/// A beacon's channel width and the centre of its bonded channel, from its information
/// elements (id, length, body), given the primary channel's frequency: 20 MHz on the primary
/// unless the HT operation element (61) names a secondary channel (40 MHz, above or below), the
/// VHT operation element (192) says 80 or 160, the HE operation element (255, extension 36) says
/// so for 6 GHz, or the EHT operation element (255, extension 106) says up to 320. Each names the
/// centre as a channel number; a 160 or 320 MHz one in its second segment field. Only windows.rs
/// reads beacons; it's tested here on every OS.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn bond_from_ies(mut ies: &[u8], freq_mhz: u32) -> (u32, u32) {
    let band = Band::of(freq_mhz);
    let mut bond = (20, freq_mhz);
    while let [id, length, rest @ ..] = ies {
        let Some(body) = rest.get(..*length as usize) else {
            break;
        };
        match (id, body) {
            (61, [_, info, ..]) => match info & 0b11 {
                1 => bond = (40, freq_mhz + 10),
                3 => bond = (40, freq_mhz.saturating_sub(10)),
                _ => {}
            },
            // Width 1 is 80 MHz, or 160 when the second segment is the 160's centre (80+80, two
            // separate 80s, is drawn as the first); 2 is 160 around the first segment; 3 is 80+80.
            (192, [1, seg0, seg1, ..]) if *seg1 != 0 && seg1.abs_diff(*seg0) == 8 => {
                bond = (160, channels::frequency(band, *seg1 as u32));
            }
            (192, [1 | 3, seg0, ..]) if *seg0 != 0 => {
                bond = (80, channels::frequency(band, *seg0 as u32));
            }
            (192, [2, seg0, ..]) if *seg0 != 0 => {
                bond = (160, channels::frequency(band, *seg0 as u32));
            }
            // Parameters (3), colour, MCS set (2), optional parts, then the 6 GHz information
            // (primary, control, two segments, rate) when the parameters' bit 17 says so.
            (255, [36, params @ .., _, control, seg0, seg1, _])
                if params.len() >= 6 && params[2] & 0b10 != 0 =>
            {
                bond = bonded(control & 0b11, *seg0, *seg1, band, freq_mhz);
            }
            (255, [106, params, _, _, _, _, control, seg0, seg1, ..]) if params & 1 != 0 => {
                bond = bonded(control & 0b111, *seg0, *seg1, band, freq_mhz);
            }
            _ => {}
        }
        ies = &rest[*length as usize..];
    }
    bond
}

/// A width code (0 for 20 MHz, 1 for 40, up to 4 for 320) and the two centre segments the HE and
/// EHT operation elements carry, as a width and its centre.
#[cfg_attr(not(windows), allow(dead_code))]
fn bonded(code: u8, seg0: u8, seg1: u8, band: Band, fallback_mhz: u32) -> (u32, u32) {
    let width = 20 << code.min(4);
    let segment = if width >= 160 && seg1 != 0 {
        seg1
    } else {
        seg0
    };
    let centre = match segment {
        0 => fallback_mhz,
        segment => channels::frequency(band, segment as u32),
    };
    (width, centre)
}

/// iw's name with its escapes undone: it writes every byte that isn't plain ASCII, and a
/// backslash, as `\xNN`, so `Café` arrives as `Caf\xc3\xa9` and a hidden name as `\x00\x00`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn unescape_iw(escaped: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = escaped.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let code = match (byte, after) {
            (b'\\', [b'x', high, low, ..]) => {
                u8::from_str_radix(&format!("{}{}", *high as char, *low as char), 16).ok()
            }
            _ => None,
        };
        match code {
            Some(code) => {
                bytes.push(code);
                rest = &after[3..];
            }
            None => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn percent_to_dbm(percent: i32) -> i32 {
    percent.clamp(0, 100) / 2 - 100
}

/// `nmcli -t`: one network a line, fields split by `:`, a `:` inside a field written `\:`.
/// `*:AA\:BB\:CC\:DD\:EE\:01:Home:2437 MHz:70`
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn parse_nmcli(text: &str) -> Vec<Network> {
    let mut networks = Vec::new();
    for line in text.lines() {
        let mut fields = vec![String::new()];
        let mut escaped = false;
        for c in line.chars() {
            match c {
                '\\' if !escaped => {
                    escaped = true;
                    continue;
                }
                ':' if !escaped => fields.push(String::new()),
                _ => fields.last_mut().expect("starts with one").push(c),
            }
            escaped = false;
        }
        let [in_use, bssid, name, freq, signal] = fields.as_slice() else {
            continue;
        };
        let (Some(freq), Ok(signal)) = (
            freq.split_whitespace()
                .next()
                .and_then(|mhz| mhz.parse::<u32>().ok())
                .filter(|&mhz| mhz > 0),
            signal.parse(),
        ) else {
            continue;
        };
        networks.push(Network {
            ssid: ssid(name),
            bssid: normalize_mac(bssid),
            freq_mhz: freq,
            width_mhz: None,
            centre_mhz: None,
            signal_dbm: percent_to_dbm(signal),
            connected: in_use.trim() == "*",
        });
    }
    networks
}

/// `iw dev wlan0 scan dump`: a `BSS` line per access point, then indented details. The width and
/// the bonded channel's centre come from the HT, VHT, HE (6 GHz) and EHT operation elements iw
/// prints, the way `bond_from_ies` reads them from the bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn parse_iw(text: &str) -> Vec<Network> {
    let mut networks: Vec<Network> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("BSS ") {
            networks.push(Network {
                ssid: None,
                bssid: normalize_mac(rest.split('(').next().unwrap_or(rest)),
                freq_mhz: 0,
                width_mhz: Some(20),
                centre_mhz: None,
                signal_dbm: -100,
                connected: rest.contains("associated"),
            });
            continue;
        }
        let Some(network) = networks.last_mut() else {
            continue;
        };
        let line = line.trim();
        let number = |value: &str| -> Option<f32> { value.split_whitespace().next()?.parse().ok() };
        let band = Band::of(network.freq_mhz);
        // A centre as a channel number; 0 means none.
        let segment = |value: &str| {
            number(value)
                .filter(|index| *index > 0.0)
                .map(|index| channels::frequency(band, index as u32))
        };
        if let Some(value) = line.strip_prefix("freq:") {
            network.freq_mhz = number(value).unwrap_or(0.0) as u32;
            network.centre_mhz = Some(network.freq_mhz);
        } else if let Some(value) = line.strip_prefix("signal:") {
            network.signal_dbm = number(value).unwrap_or(-100.0).round() as i32;
        } else if let Some(value) = line.strip_prefix("SSID:") {
            network.ssid = ssid(&unescape_iw(value));
        } else if let Some(value) = line.strip_prefix("* secondary channel offset:") {
            if value.contains("above") {
                network.width_mhz = Some(40);
                network.centre_mhz = Some(network.freq_mhz + 10);
            } else if value.contains("below") {
                network.width_mhz = Some(40);
                network.centre_mhz = Some(network.freq_mhz.saturating_sub(10));
            }
        } else if let Some(value) = line.strip_prefix("* channel width:") {
            // VHT: 1 is 80 (or 160, which its second segment then says), 2 is 160, 3 is 80+80.
            match number(value) {
                Some(1.0) | Some(3.0) => network.width_mhz = Some(80),
                Some(2.0) => network.width_mhz = Some(160),
                _ => {}
            }
        } else if let Some(value) = line.strip_prefix("Channel Width:") {
            // HE (6 GHz) and EHT: `80 MHz`, `80+80 or 160 MHz`, `320 MHz`.
            let last = value
                .split_whitespace()
                .rev()
                .nth(1)
                .and_then(|mhz| mhz.parse().ok());
            if let Some(mhz) = last {
                network.width_mhz = Some(mhz);
            }
        } else if let Some(value) = line
            .strip_prefix("* center freq segment 1:")
            .or_else(|| line.strip_prefix("Center Frequency Segment 0:"))
        {
            network.centre_mhz = segment(value).or(network.centre_mhz);
        } else if let Some(value) = line
            .strip_prefix("* center freq segment 2:")
            .or_else(|| line.strip_prefix("Center Frequency Segment 1:"))
        {
            // The second segment is the centre of a 160 or 320 MHz channel. VHT's `1 (80 MHz)`
            // with a second segment 8 channels off is really 160 MHz.
            if let (Some(mhz), Some(centre)) = (segment(value), network.centre_mhz)
                && (network.width_mhz >= Some(160) || mhz.abs_diff(centre) == 40)
            {
                network.width_mhz = network.width_mhz.max(Some(160));
                network.centre_mhz = Some(mhz);
            }
        }
    }
    networks.retain(|network| network.freq_mhz > 0);
    networks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_bonded_channel_from_beacon_elements() {
        let ht_40_below = [61, 3, 11, 0b0111, 0];
        let ht_40 = [61, 3, 36, 0b0101, 0];
        let ht_20 = [61, 3, 36, 0b0100, 0];
        let vht_80 = [192, 5, 1, 42, 0, 0, 0];
        let vht_160 = [192, 5, 1, 42, 50, 0, 0];
        let vht_80_80 = [192, 5, 1, 42, 155, 0, 0];
        let vht_160_old = [192, 5, 2, 50, 0, 0, 0];
        // Extension 36, parameters with bit 17 set, colour, MCS set, then the 6 GHz information:
        // primary 37, width code 3 (160), segments 39 (the 80) and 47 (the 160).
        let he_6ghz_160 = [255, 12, 36, 0, 0, 0b10, 0, 0xff, 0xff, 37, 3, 39, 47, 6];
        let he_5ghz = [255, 7, 36, 0, 0, 0, 0, 0xff, 0xff];
        // Extension 106, parameters with the information present, MCS set, then width code 4
        // (320) with segments 47 (the 160) and 63 (the 320).
        let eht_320 = [255, 9, 106, 1, 0x11, 0, 0, 0, 4, 47, 63];
        let other = [0, 4, b'H', b'o', b'm', b'e'];
        assert_eq!(bond_from_ies(&other, 2437), (20, 2437));
        assert_eq!(bond_from_ies(&ht_20, 5180), (20, 5180));
        assert_eq!(
            bond_from_ies(&[other.as_slice(), &ht_40].concat(), 5180),
            (40, 5190)
        );
        assert_eq!(bond_from_ies(&ht_40_below, 2462), (40, 2452));
        assert_eq!(
            bond_from_ies(&[ht_40.as_slice(), &vht_80].concat(), 5180),
            (80, 5210)
        );
        assert_eq!(
            bond_from_ies(&[ht_40.as_slice(), &vht_160].concat(), 5180),
            (160, 5250)
        );
        assert_eq!(bond_from_ies(&vht_80_80, 5180), (80, 5210));
        assert_eq!(bond_from_ies(&vht_160_old, 5180), (160, 5250));
        assert_eq!(bond_from_ies(&he_6ghz_160, 6135), (160, 6185));
        assert_eq!(
            bond_from_ies(&[he_5ghz.as_slice(), &vht_80].concat(), 5180),
            (80, 5210)
        );
        assert_eq!(
            bond_from_ies(&[he_6ghz_160.as_slice(), &eht_320].concat(), 6135),
            (320, 6265)
        );
        assert_eq!(
            bond_from_ies(&[61, 9, 1], 5180),
            (20, 5180),
            "a length running past the end"
        );
        assert_eq!(
            bond_from_ies(&[192, 5, 1, 0, 0, 0, 0], 5180),
            (20, 5180),
            "zero centre segment is ignored"
        );
    }

    #[test]
    fn reads_nmcli() {
        let text = "*:AA\\:BB\\:CC\\:00\\:00\\:01:Home\\:Net:2437 MHz:70\n \
                    :AA\\:BB\\:CC\\:00\\:00\\:02::5180 MHz:40\n \
                    :AA\\:BB\\:CC\\:00\\:00\\:04:Broken:0 MHz:50\n \
                    :AA\\:BB\\:CC\\:00\\:00\\:03:Cafe\x1b[2J:2412 MHz:50\n";
        let networks = parse_nmcli(text);
        assert_eq!(networks.len(), 3);
        assert_eq!(networks[2].ssid.as_deref(), Some("Cafe[2J"));
        assert_eq!(networks[0].ssid.as_deref(), Some("Home:Net"));
        assert_eq!(networks[0].bssid.as_deref(), Some("aa:bb:cc:00:00:01"));
        assert_eq!(networks[0].freq_mhz, 2437);
        assert_eq!(networks[0].signal_dbm, -65);
        assert!(networks[0].connected);
        assert_eq!(networks[1].ssid, None);
        assert!(!networks[1].connected);
    }

    #[test]
    fn reads_iw() {
        let text = "\
BSS aa:bb:cc:00:00:01(on wlan0) -- associated
\tfreq: 5180.0
\tsignal: -48.00 dBm
\tSSID: Home
\tHT operation:
\t\t * primary channel: 36
\t\t * secondary channel offset: above
\t\t * STA channel width: any
\tVHT operation:
\t\t * channel width: 1 (80 MHz)
\t\t * center freq segment 1: 42
BSS aa:bb:cc:00:00:02(on wlan0)
\tfreq: 2412
\tsignal: -71.00 dBm
\tSSID: \\x00\\x00\\x00
\tHT operation:
\t\t * secondary channel offset: no secondary
BSS aa:bb:cc:00:00:03(on wlan0)
\tfreq: 2462
\tSSID: Caf\\xc3\\xa9 Attic
\tHT operation:
\t\t * primary channel: 11
\t\t * secondary channel offset: below
BSS aa:bb:cc:00:00:04(on wlan0)
\tfreq: 6135.0
\tSSID: Attic
\tHE Operation:
\t\tHE Operation Parameters: (0x020000)
\t\t\t6 GHz Operation Information Present
\t\t6 GHz Operation Information: 0x2503272f06
\t\t\tPrimary Channel: 37
\t\t\tChannel Width: 80+80 or 160 MHz
\t\t\tCenter Frequency Segment 0: 39
\t\t\tCenter Frequency Segment 1: 47
\tEHT Operation:
\t\tEHT Operation Parameters: (0x01)
\t\tEHT Operation Info: 0x042f3f
\t\t\tChannel Width: 320 MHz
\t\t\tCenter Frequency Segment 0: 47
\t\t\tCenter Frequency Segment 1: 63
BSS aa:bb:cc:00:00:05(on wlan0)
\tfreq: 5500
\tVHT operation:
\t\t * channel width: 1 (80 MHz)
\t\t * center freq segment 1: 106
\t\t * center freq segment 2: 114
";
        let networks = parse_iw(text);
        assert_eq!(networks.len(), 5);
        assert_eq!(networks[0].freq_mhz, 5180);
        assert_eq!(networks[0].width_mhz, Some(80));
        assert_eq!(networks[0].centre_mhz, Some(5210));
        assert_eq!(networks[0].signal_dbm, -48);
        assert!(networks[0].connected);
        assert_eq!(networks[1].ssid, None);
        assert_eq!(networks[1].width_mhz, Some(20));
        assert_eq!(networks[1].centre_mhz, Some(2412));
        assert_eq!(networks[1].bssid.as_deref(), Some("aa:bb:cc:00:00:02"));
        assert_eq!(networks[2].ssid.as_deref(), Some("Café Attic"));
        assert_eq!(networks[2].width_mhz, Some(40));
        assert_eq!(networks[2].centre_mhz, Some(2452));
        assert_eq!(networks[3].width_mhz, Some(320));
        assert_eq!(networks[3].centre_mhz, Some(6265));
        assert_eq!(networks[4].width_mhz, Some(160));
        assert_eq!(networks[4].centre_mhz, Some(5570));
    }
}
