//! Where a sign-in's Google consent page opens.
//!
//! By default in a Chrome window of the profile's own browser profile
//! (`<data dir>/googlehealth/browser-profile-<storage name>`), so one login's
//! Google cookies never choose the account for another. Chrome runs plain:
//! no debugging port and no automation flag, which Google's sign-in refuses.
//! `--system-browser` opens the default browser instead, where the person
//! may already be signed in to Google; `--no-browser` prints the address.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use pk_cli_config::profile::StorageName;
use pk_cli_core::CliError;

/// Names the Chrome to run instead of the usual one (a test's stand-in).
pub const CHROME_ENV: &str = "GOOGLEHEALTH_CHROME";

const KEPT: &str = "browser-profile-";

const MAC_CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/// The browser profile directory kept under `storage`.
pub fn profile_dir(storage: &StorageName) -> Result<PathBuf, CliError> {
    Ok(data_dir()?.join(format!("{KEPT}{storage}")))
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

/// Open `url` in a Chrome window on the browser profile of `storage`. `None` when no Chrome is
/// installed.
pub fn open_chrome(storage: &StorageName, url: &str) -> Result<Option<Window>, CliError> {
    if !url.starts_with("https://") && !url.starts_with("http://127.0.0.1") {
        return Err(CliError::Other(
            "refusing to open a non-https sign-in address".into(),
        ));
    }
    let Some(chrome) = chrome() else {
        return Ok(None);
    };
    let dir = profile_dir(storage)?;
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

/// The storage names a browser profile is kept under, sorted.
pub fn kept() -> Result<Vec<StorageName>, CliError> {
    kept_in(&data_dir()?)
}

fn kept_in(base: &Path) -> Result<Vec<StorageName>, CliError> {
    let failed = |e: std::io::Error| CliError::Other(format!("reading {}: {e}", base.display()));
    let dirs = match std::fs::read_dir(base) {
        Ok(dirs) => dirs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(failed(e)),
    };
    let mut names = Vec::new();
    for dir in dirs {
        let name = dir.map_err(failed)?.file_name();
        let kept = name.to_str().and_then(|n| n.strip_prefix(KEPT));
        names.extend(kept.and_then(|n| StorageName::parse(n).ok()));
    }
    names.sort();
    Ok(names)
}

/// Remove the browser profile of `storage`; whether there was one. Refused
/// while its Chrome window is open: Chrome would write the profile, with
/// Google's cookies in it, back.
pub fn forget(storage: &StorageName) -> Result<bool, CliError> {
    forget_dir(&profile_dir(storage)?, chrome_runs)
}

/// The pid Chrome's own lock (`SingletonLock`, a link to `<host>-<pid>`)
/// names. It stays after a crash, so the caller looks whether that runs.
fn lock_pid(dir: &Path) -> Option<u32> {
    let to = std::fs::read_link(dir.join("SingletonLock")).ok()?;
    to.to_str()?.rsplit_once('-')?.1.parse().ok()
}

/// Whether `pid` is a running Chrome or Chromium.
fn chrome_runs(pid: u32) -> bool {
    Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| {
            let name = String::from_utf8_lossy(&o.stdout).to_ascii_lowercase();
            name.contains("chrom")
        })
}

fn forget_dir(dir: &Path, runs: impl Fn(u32) -> bool) -> Result<bool, CliError> {
    if !dir.exists() {
        return Ok(false);
    }
    if let Some(pid) = lock_pid(dir).filter(|pid| runs(*pid)) {
        return Err(CliError::Other(format!(
            "a Chrome window (pid {pid}) is open on the browser profile {}",
            dir.display()
        ))
        .with_remedy("close that Chrome window, then run the command again"));
    }
    std::fs::remove_dir_all(dir)
        .map_err(|e| CliError::Other(format!("removing {}: {e}", dir.display())))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_profiles_are_listed_by_storage_name() {
        let base = tempfile::tempdir().unwrap();
        assert!(kept_in(&base.path().join("none")).unwrap().is_empty());
        for d in [
            "browser-profile-adult2.k3",
            "browser-profile-adult1",
            "other",
        ] {
            std::fs::create_dir(base.path().join(d)).unwrap();
        }
        let names: Vec<String> = kept_in(base.path())
            .unwrap()
            .iter()
            .map(|n| n.to_string())
            .collect();
        assert_eq!(names, ["adult1", "adult2.k3"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_open_chrome_keeps_its_browser_profile() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("browser-profile-adult1");
        assert!(!forget_dir(&dir, |_| true).unwrap());
        std::fs::create_dir(&dir).unwrap();
        std::os::unix::fs::symlink("some-host-4242", dir.join("SingletonLock")).unwrap();
        let e = forget_dir(&dir, |pid| pid == 4242).unwrap_err();
        assert!(e.remedy().unwrap().contains("close"), "{e}");
        assert!(dir.exists());
        // This process is no Chrome.
        assert!(!chrome_runs(std::process::id()));
        assert!(forget_dir(&dir, |_| false).unwrap());
        assert!(!dir.exists());
    }
}
