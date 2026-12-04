//! The WiFi around this machine: what it can hear and how the channels overlap. Nothing in here
//! draws anything, so all of it runs in tests.

pub mod channels;
mod macos;
mod parse;
pub mod survey;
pub mod trend;
#[cfg(windows)]
mod windows;
