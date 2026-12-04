//! The macOS WiFi helper bundle and its parser. macOS hides network names from terminal tools
//! since 14.4, so `build.rs` compiles `helper.swift`, and this module writes it as a signed
//! background `.app` in the data folder, runs it through `open`, and reads its tab-separated
//! output. The parser stays compiled and tested on every OS so macOS can't break quietly.

use super::channels::Band;
use super::parse::{on_channel, ssid};
use super::survey::Network;
use crate::brand;
use crate::scan::hosts::normalize_mac;

/// The helper's program, compiled from helper.swift by build.rs.
#[cfg(target_os = "macos")]
const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wifi-helper"));

/// Runs the helper app through `open`, so macOS treats it as an app of its own (with its own
/// Location permission) rather than part of the terminal, and reads the list it writes. The
/// first run shows the Location prompt.
#[cfg(target_os = "macos")]
pub(super) async fn networks() -> Result<Vec<Network>, String> {
    let app = helper_app().map_err(|why| format!("couldn't set up the wifi helper: {why}"))?;
    let list = std::env::temp_dir().join(format!("{}-wifi-{}.txt", brand::BIN, std::process::id()));
    let _ = std::fs::remove_file(&list);
    let (app, list_arg) = (app.to_string_lossy(), list.to_string_lossy());
    super::survey::output("open", &["-W", "-n", "-a", &app, "--args", &list_arg])
        .await
        .ok_or("couldn't open the wifi helper")?;
    let text = std::fs::read_to_string(&list).map_err(|_| "the wifi helper didn't answer")?;
    let _ = std::fs::remove_file(&list);
    parse_helper(&text)
}

/// The helper as an app bundle in the data folder, written (and ad-hoc signed, which macOS
/// needs before it will run it) only when this build's copy differs from what's there.
#[cfg(target_os = "macos")]
fn helper_app() -> std::io::Result<std::path::PathBuf> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let dirs = directories::ProjectDirs::from("", "", brand::CONFIG_DIR)
        .ok_or_else(|| std::io::Error::other("no data folder on this OS"))?;
    let app = dirs.data_dir().join(format!("{}.app", brand::WIFI_HELPER));
    let program = app.join("Contents/MacOS").join(brand::WIFI_HELPER);
    let plist = app.join("Contents/Info.plist");
    // Signing rewrites the program inside the bundle, so it never matches this build's bytes
    // again. A copy of what was written is kept beside the bundle to compare with instead.
    let written = dirs
        .data_dir()
        .join(format!("{}.written", brand::WIFI_HELPER));
    let info = info_plist();
    if fs::read(&written).ok().as_deref() == Some(HELPER)
        && program.exists()
        && fs::read_to_string(&plist).ok().as_deref() == Some(info.as_str())
    {
        return Ok(app);
    }
    fs::create_dir_all(app.join("Contents/MacOS"))?;
    fs::write(&program, HELPER)?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    fs::write(&plist, info)?;
    let signed = std::process::Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&app)
        .output()?;
    if !signed.status.success() {
        return Err(std::io::Error::other("codesign refused it"));
    }
    fs::write(&written, HELPER)?;
    Ok(app)
}

/// The bundle's Info.plist: a background app (no Dock icon) that says why it wants Location.
#[cfg(target_os = "macos")]
fn info_plist() -> String {
    let why = format!(
        "macOS shows WiFi network names only to apps allowed Location. {} wireless needs them \
         to name the networks it hears; it never reads where you are.",
        brand::BIN
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleName</key><string>{name}</string>
  <key>CFBundleExecutable</key><string>{name}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSUIElement</key><true/>
  <key>NSLocationUsageDescription</key><string>{why}</string>
  <key>NSLocationWhenInUseUsageDescription</key><string>{why}</string>
</dict>
</plist>
"#,
        id = brand::WIFI_HELPER_ID,
        name = brand::WIFI_HELPER,
        version = env!("CARGO_PKG_VERSION"),
    )
}

/// What the helper wrote: a tab-separated line per network (ssid, bssid, channel, band, width,
/// signal, `joined`), or `denied`, or `error` and why.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_helper(text: &str) -> Result<Vec<Network>, String> {
    if text.trim() == "denied" {
        return Err(format!(
            "macOS hides wifi names: allow {} in System Settings › Privacy & Security › Location Services, then ^r",
            brand::WIFI_HELPER
        ));
    }
    if let Some(why) = text.strip_prefix("error\t") {
        return Err(why.trim().to_string());
    }
    let mut networks = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, bssid, channel, band, width, signal, joined] = fields.as_slice() else {
            continue;
        };
        let (Ok(channel), Ok(signal)) = (channel.parse(), signal.parse()) else {
            continue;
        };
        let band = match *band {
            "2" => Some(Band::Ghz2),
            "5" => Some(Band::Ghz5),
            "6" => Some(Band::Ghz6),
            _ => None,
        };
        networks.push(Network {
            ssid: ssid(name),
            bssid: normalize_mac(bssid),
            freq_mhz: on_channel(channel, band),
            width_mhz: width.parse().ok().filter(|mhz| *mhz > 0),
            centre_mhz: None,
            signal_dbm: signal,
            connected: *joined == "joined",
        });
    }
    Ok(networks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_macos_helper() {
        let text = "Home\taa:bb:cc:00:00:01\t149\t5\t80\t-54\tjoined\n\
                    \taa:bb:cc:00:00:02\t6\t2\t0\t-71\t\n\
                    Attic\t\t37\t6\t160\t-80\t\n";
        let networks = parse_helper(text).unwrap();
        assert_eq!(networks.len(), 3);
        assert_eq!(networks[0].ssid.as_deref(), Some("Home"));
        assert!(networks[0].connected);
        assert_eq!(networks[0].freq_mhz, 5745);
        assert_eq!(networks[0].width_mhz, Some(80));
        assert_eq!(networks[1].ssid, None);
        assert_eq!(networks[1].freq_mhz, 2437);
        assert_eq!(networks[1].width_mhz, None);
        assert_eq!(networks[1].signal_dbm, -71);
        assert_eq!(networks[2].bssid, None);
        assert_eq!(networks[2].freq_mhz, 6135);
        assert!(
            parse_helper("denied\n")
                .unwrap_err()
                .contains("Location Services")
        );
        assert_eq!(
            parse_helper("error\tno wifi card found\n").unwrap_err(),
            "no wifi card found"
        );
    }
}
