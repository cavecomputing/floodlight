//! Updating in place: the latest GitHub release's build for this system, written over the binary
//! that is running. Releases carry a Windows x86_64 `.exe` and a Linux x86_64 `.tar.gz` (see
//! `.github/workflows/release.yml`); anything else builds from source. No UI.

use crate::brand;
use crate::speedtest::cloudflare;
use anyhow::{Context, bail};
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::Agent;

/// Checks for a newer release and, if there is one, puts it where this binary is. Returns the
/// line to print.
pub fn run() -> anyhow::Result<String> {
    let current = env!("CARGO_PKG_VERSION");
    let agent: Agent = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .user_agent(format!("{}/{current}", brand::BIN))
        .build()
        .into();

    let latest_url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        brand::REPO
    );
    let latest = agent
        .get(&latest_url)
        .header("accept", "application/vnd.github+json")
        .call()
        .and_then(|mut answer| answer.body_mut().read_to_string())
        .context("couldn't ask GitHub for the latest release")?;
    let tag = cloudflare::field(&latest, "tag_name").context("GitHub's answer had no tag_name")?;
    if !newer(&tag, current) {
        return Ok(format!("v{current} is the latest release, nothing to do"));
    }
    let Some(asset) = asset(&tag) else {
        bail!(
            "{tag} is out, but no build is released for this system (only Windows and Linux on \
             x86_64): build it with cargo install --git https://github.com/{}",
            brand::REPO
        );
    };

    let download_url = format!(
        "https://github.com/{}/releases/download/{tag}/{asset}",
        brand::REPO
    );
    let mut download = Vec::new();
    agent
        .get(&download_url)
        .call()
        .context("couldn't download it")?
        .into_body()
        .into_reader()
        .read_to_end(&mut download)
        .with_context(|| format!("couldn't download {asset}"))?;
    let binary = unpack(download)?;

    let exe = std::env::current_exe().context("couldn't tell where this binary is")?;
    replace(&exe, &binary)?;
    Ok(format!("updated v{current} to {tag} · {}", exe.display()))
}

/// Whether the release tagged `tag` (`v0.7.1`) is newer than `current` (`0.7.0`), number by number.
fn newer(tag: &str, current: &str) -> bool {
    let numbers = |version: &str| -> Vec<u64> {
        version
            .trim_start_matches('v')
            .split(['.', '-'])
            .take(3)
            .map(|number| number.parse().unwrap_or(0))
            .collect()
    };
    numbers(tag) > numbers(current)
}

/// The release file built for this system, as release.yml names it; none for macOS or ARM.
fn asset(tag: &str) -> Option<String> {
    let system = if cfg!(all(windows, target_arch = "x86_64")) {
        "windows-x86_64.exe"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x86_64.tar.gz"
    } else {
        return None;
    };
    Some(format!("{}-{tag}-{system}", brand::BIN))
}

/// The binary from the download: Windows' is the `.exe` itself, Linux's is inside a `.tar.gz`,
/// which the system's own `tar` (on every Linux) writes out to us.
fn unpack(download: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    if cfg!(windows) {
        return Ok(download);
    }
    let archive = std::env::temp_dir().join(format!(
        "{}-update-{}.tar.gz",
        brand::BIN,
        std::process::id()
    ));
    fs::write(&archive, &download).context("couldn't save the download")?;
    let tar = std::process::Command::new("tar")
        .arg("-xzOf")
        .arg(&archive)
        .arg(brand::BIN)
        .output();
    let _ = fs::remove_file(&archive);
    let tar = tar.context("couldn't run tar to unpack the download")?;
    if !tar.status.success() || tar.stdout.is_empty() {
        bail!(
            "couldn't unpack the download: {}",
            String::from_utf8_lossy(&tar.stderr).trim()
        );
    }
    Ok(tar.stdout)
}

/// Writes `binary` beside `exe` and moves it into its place. Linux and macOS let a running
/// binary's file be replaced outright. Windows won't overwrite or delete a running `.exe` but will
/// rename it, so it goes aside as `.old` first, cleared away by the next update.
fn replace(exe: &Path, binary: &[u8]) -> anyhow::Result<()> {
    let beside = |suffix: &str| {
        let mut path = OsString::from(exe);
        path.push(suffix);
        PathBuf::from(path)
    };
    let (new, old) = (beside(".new"), beside(".old"));
    fs::write(&new, binary).with_context(|| {
        format!(
            "couldn't write {} (installed where only an administrator can write? \
             run it as one, with sudo on Linux)",
            new.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    }
    if cfg!(windows) {
        let _ = fs::remove_file(&old);
        fs::rename(exe, &old).context("couldn't move the running binary aside")?;
    }
    if let Err(error) = fs::rename(&new, exe) {
        if cfg!(windows) {
            let _ = fs::rename(&old, exe);
        }
        let _ = fs::remove_file(&new);
        return Err(error).with_context(|| format!("couldn't replace {}", exe.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_compares_number_by_number() {
        assert!(newer("v0.7.1", "0.7.0"));
        assert!(newer("v0.10.0", "0.9.3"));
        assert!(newer("v1.0.0", "0.99.99"));
        assert!(!newer("v0.7.0", "0.7.0"));
        assert!(!newer("v0.6.3", "0.7.0"));
    }

    #[test]
    fn asset_matches_release_yml() {
        let name = asset("v0.7.1");
        let expected = |system: &str| Some(format!("{}-v0.7.1-{system}", brand::BIN));
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(name, expected("linux-x86_64.tar.gz"));
        } else if cfg!(all(windows, target_arch = "x86_64")) {
            assert_eq!(name, expected("windows-x86_64.exe"));
        }
    }

    #[test]
    fn replace_swaps_the_file_and_leaves_nothing_beside_it() {
        let folder = std::env::temp_dir().join(format!("update-test-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder");
        let exe = folder.join("tool");
        fs::write(&exe, b"old").expect("the old binary");
        replace(&exe, b"new").expect("replaced");
        assert_eq!(fs::read(&exe).expect("read back"), b"new");
        assert!(!folder.join("tool.new").exists());
        fs::remove_dir_all(&folder).expect("cleaned up");
    }
}
