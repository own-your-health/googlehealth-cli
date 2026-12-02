//! Where a sign-in's Google consent page opens.
//!
//! By default in a Chrome window of the profile's own browser profile
//! (`<data dir>/googlehealth/browser-profile-<profile>`), so one login's
//! Google cookies never choose the account for another. Chrome runs plain:
//! no debugging port and no automation flag, which Google's sign-in refuses.
//! `--system-browser` opens the default browser instead, where the person
//! may already be signed in to Google; `--no-browser` prints the address.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use pk_cli_config::profile::ProfileName;
use pk_cli_core::CliError;

/// Names the Chrome to run instead of the usual one (a test's stand-in).
pub const CHROME_ENV: &str = "GOOGLEHEALTH_CHROME";

const MAC_CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/// The profile's browser profile directory.
pub fn profile_dir(profile: &ProfileName) -> Result<PathBuf, CliError> {
    let base = data_dir()?;
    Ok(base.join(format!("browser-profile-{profile}")))
}

fn data_dir() -> Result<PathBuf, CliError> {
    if let Some(d) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(d).join("googlehealth"));
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or_else(|| CliError::Other("no home directory".into()))?;
    let home = PathBuf::from(home);
    Ok(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/googlehealth")
    } else {
        home.join(".local/share/googlehealth")
    })
}

fn chrome() -> Option<PathBuf> {
    if let Some(c) = std::env::var_os(CHROME_ENV).filter(|c| !c.is_empty()) {
        return Some(PathBuf::from(c));
    }
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &[MAC_CHROME]
    } else {
        &[
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
        ]
    };
    candidates.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// A Chrome window left open for the person; the sign-in does not need it
/// once the code has arrived.
pub struct Window {
    _child: Child,
}

/// Open `url` in `profile`'s own Chrome window. `None` when no Chrome is
/// installed.
pub fn open_chrome(profile: &ProfileName, url: &str) -> Result<Option<Window>, CliError> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1") {
        return Err(CliError::Other(
            "refusing to open a non-https sign-in address".into(),
        ));
    }
    let Some(chrome) = chrome() else {
        return Ok(None);
    };
    let dir = profile_dir(profile)?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| CliError::Other(format!("creating {}: {e}", dir.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let child = Command::new(chrome)
        .arg(format!("--user-data-dir={}", dir.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--new-window")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CliError::Other(format!("starting Chrome: {e}")))?;
    Ok(Some(Window { _child: child }))
}

/// Remove `profile`'s browser profile; whether there was one.
pub fn forget(profile: &ProfileName) -> Result<bool, CliError> {
    let dir = profile_dir(profile)?;
    if !dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&dir)
        .map_err(|e| CliError::Other(format!("removing {}: {e}", dir.display())))?;
    Ok(true)
}
