//! Every name in one place, so renaming the tool means editing this file. The binary name in
//! Cargo.toml (`name = "floodlight"`) is the one unavoidable exception; keep it in step with `BIN`.

// The helper's names go unused on Windows, which needs no helper.
#![cfg_attr(windows, allow(dead_code))]

/// The command people type.
pub const BIN: &str = "floodlight";

/// The GitHub repository `update` takes releases from (owner/name).
pub const REPO: &str = "cavecomputing/floodlight";

/// The folder under the OS's data directory that holds the macOS WiFi helper app.
pub const CONFIG_DIR: &str = "floodlight";

/// The macOS WiFi helper app, as it appears under Location Services in System Settings.
pub const WIFI_HELPER: &str = "Floodlight WiFi";

/// The helper app's bundle identifier, which macOS keys the Location permission on.
pub const WIFI_HELPER_ID: &str = "cavecomputing.floodlight.wifi";

/// The HTTP User-Agent sent to Cloudflare, GitHub, ipify and Sonos.
pub fn user_agent() -> String {
    format!("{BIN}/{}", env!("CARGO_PKG_VERSION"))
}
