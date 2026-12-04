//! The networks this machine can hear, read from the OS's own tool, which needs no privileges:
//! nmcli (NetworkManager) or iw on Linux, the wifi service itself on Windows (windows.rs), and
//! a small helper app on macOS (macos.rs / helper.swift).

use super::channels::{self, Band};
use super::trend::Trend;
use std::time::{Duration, Instant};

/// How long iwd gets to finish the fresh scan it was asked for.
#[cfg(all(not(windows), not(target_os = "macos")))]
const SCAN_WAIT: Duration = Duration::from_secs(3);

/// One access point as heard from here.
#[derive(Clone, Debug)]
pub struct Network {
    /// None for a hidden network.
    pub ssid: Option<String>,
    /// `aa:bb:cc:dd:ee:ff`. None when the OS didn't say.
    pub bssid: Option<String>,
    /// The centre of its primary channel.
    pub freq_mhz: u32,
    /// None where the OS doesn't say (nmcli), which then counts as 20 MHz.
    pub width_mhz: Option<u32>,
    /// The centre of the whole bonded channel, where the beacon said (iw, Windows): a 40 MHz
    /// network on 2.4 GHz channel 6 is centred 10 MHz above or below it. None where only the
    /// width is known (macOS) or nothing is (nmcli); the slice is then guessed from the width.
    pub centre_mhz: Option<u32>,
    /// nmcli gives a percentage, turned into dBm the way Windows maps them.
    pub signal_dbm: i32,
    /// The one this machine is joined to.
    pub connected: bool,
}

impl Network {
    pub fn span(&self) -> (u32, u32) {
        channels::span(self.freq_mhz, self.width_mhz, self.centre_mhz)
    }
}

/// Every network heard, by band and channel, loudest first on each channel. The error says
/// what's missing in a few words.
pub async fn survey() -> Result<Vec<Network>, String> {
    // Windows reads its wifi service directly (windows.rs); macOS runs its helper app (macos.rs);
    // Linux asks nmcli or iw below.
    #[cfg(windows)]
    let mut networks = super::windows::networks()?;
    #[cfg(target_os = "macos")]
    let mut networks = super::macos::networks().await?;
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut networks = linux().await?;
    in_order(&mut networks);
    Ok(networks)
}

/// Surveys again and again for `long`, keeping every network heard in any scan, so a weak one
/// that only answers now and then still makes the list. A scan that fails is skipped.
pub async fn survey_for(long: Duration) -> Result<Vec<Network>, String> {
    let started = Instant::now();
    let mut trend = Trend::default();
    trend.record(&survey().await?);
    while started.elapsed() < long {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Ok(latest) = survey().await {
            trend.record(&latest);
        }
    }
    Ok(trend
        .networks()
        .into_iter()
        .map(|(network, _)| network)
        .collect())
}

/// By band and channel, loudest first on each channel.
fn in_order(networks: &mut [Network]) {
    networks.sort_by_key(|network| {
        (
            Band::of(network.freq_mhz),
            network.freq_mhz,
            -network.signal_dbm,
        )
    });
}

/// NetworkManager's list where it runs (most desktops), else the kernel's last scan through iw
/// (iwd setups such as Omarchy), after asking iwd for a fresh one. iw's own scan needs root,
/// but reading the results doesn't.
#[cfg(all(not(windows), not(target_os = "macos")))]
async fn linux() -> Result<Vec<Network>, String> {
    use super::parse::{parse_iw, parse_nmcli};

    // Ask for a fresh scan first; NetworkManager refuses one too soon after the last, which is
    // fine, while NotFound means nmcli isn't installed at all.
    let rescan = tokio::process::Command::new("nmcli")
        .args(["device", "wifi", "rescan"])
        .env("LC_ALL", "C")
        .output()
        .await;
    if rescan.is_ok() {
        let fields = "IN-USE,BSSID,SSID,FREQ,SIGNAL";
        if let Some(text) = output("nmcli", &["-t", "-f", fields, "device", "wifi", "list"]).await {
            return Ok(parse_nmcli(&text));
        }
    }
    let interfaces: Vec<String> = std::fs::read_dir("/sys/class/net")
        .map_err(|why| why.to_string())?
        .flatten()
        .filter(|entry| entry.path().join("wireless").exists())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    if interfaces.is_empty() {
        return Err("no wifi card found".to_string());
    }
    let mut networks = Vec::new();
    for interface in interfaces {
        if output("iwctl", &["station", &interface, "scan"])
            .await
            .is_some()
        {
            tokio::time::sleep(SCAN_WAIT).await;
        }
        let text = output("iw", &["dev", &interface, "scan", "dump"])
            .await
            .ok_or("listing networks needs nmcli (NetworkManager) or iw")?;
        networks.extend(parse_iw(&text));
    }
    Ok(networks)
}

/// The program's output, when it ran and succeeded.
#[cfg(not(windows))]
pub(super) async fn output(program: &str, args: &[&str]) -> Option<String> {
    let output = tokio::process::Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}
