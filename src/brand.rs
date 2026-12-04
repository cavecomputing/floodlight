//! Every name in one place, so renaming the tool means editing this file. The binary name in
//! Cargo.toml (`name = "floodlight"`) and `.github/workflows/release.yml` (`BIN: floodlight`) are
//! the only exceptions; keep them in step with `BIN`.

/// The command people type.
pub const BIN: &str = "floodlight";

/// The GitHub repository `update` takes releases from (owner/name).
pub const REPO: &str = "cavecomputing/floodlight";

/// The folder under the OS's data directory that holds the macOS WiFi helper app.
#[cfg(target_os = "macos")]
pub const CONFIG_DIR: &str = "floodlight";

/// The macOS WiFi helper app, as it appears under Location Services in System Settings.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const WIFI_HELPER: &str = "Floodlight WiFi";

/// The helper app's bundle identifier, which macOS keys the Location permission on.
#[cfg(target_os = "macos")]
pub const WIFI_HELPER_ID: &str = "cavecomputing.floodlight.wifi";

/// The HTTP User-Agent sent to Cloudflare, GitHub, ipify and Sonos.
pub fn user_agent() -> String {
    format!("{BIN}/{}", env!("CARGO_PKG_VERSION"))
}
