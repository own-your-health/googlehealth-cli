//! Sign-in and export end to end against a local stand-in for Google
//! (tests/support/mock.rs), in process, over a vault whose key is in memory: no
//! Keychain, no browser, no request leaves this machine.

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;

use googlehealth::cli::{AuthCmd, ExportArgs, LoginArgs, RecordsCmd};
use googlehealth::commands::{self, Browser, Ctx};
use googlehealth::config::{Config, ProfileSettings};
use googlehealth::vault::Store;
use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_auth::vault::{MemoryKeys, Refusal, Vault};
use pk_cli_config::profile::command::ProfilesWithoutAdopt;
use pk_cli_config::profile::{ProfileName, StoredProfile};
use pk_cli_config::ConfigStore;
use pk_cli_core::CommonArgs;
use pk_cli_secrets::Secret;
use serde_json::Value;
use support::mock::Mock;

const USER: &str = "0000example0001";

fn adult1() -> ProfileName {
    ProfileName::parse("adult1").unwrap()
}

/// Follow Google's redirect the way a browser would: GET the loopback
/// redirect with a code and the request's state.
fn follow(url: &str) {
    let q = url.split_once('?').unwrap().1;
    let param = |name: &str| {
        q.split('&')
            .find_map(|kv| kv.strip_prefix(&format!("{name}=")))
            .map(|v| v.replace("%3A", ":").replace("%2F", "/"))
            .unwrap()
    };
    let redirect = param("redirect_uri");
    let state = param("state");
    let target = format!("{redirect}?code=synthetic-code&state={state}");
    let rest = target.strip_prefix("http://").unwrap();
    let (host, path) = rest.split_once('/').unwrap();
    std::thread::spawn({
        let host = host.to_string();
        let path = format!("/{path}");
        move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let mut s = TcpStream::connect(&host).unwrap();
            write!(
                s,
                "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            let mut buf = String::new();
            let _ = s.read_to_string(&mut buf);
        }
    });
}

/// The vault's entries, opened afresh: no key is cached.
fn store(dir: &Path, keys: &Arc<MemoryKeys>) -> Store {
    Store::new(
        Vault::new(keys.clone(), dir.join("vault")),
        RefreshLock::at(dir.join("refresh.lock")),
    )
}

/// A run of the binary, with no browser to open or forget.
fn run_in(dir: &Path, keys: &Arc<MemoryKeys>, profile: &str) -> Ctx {
    Ctx {
        common: CommonArgs {
            quiet: true,
            ..Default::default()
        },
        profile: Some(profile.into()),
        store: ConfigStore::new("googlehealth")
            .with_override(Some(dir.join("config.json")))
            .with_lock_dir(dir),
        secrets: store(dir, keys),
        browser: Browser {
            open: Box::new(|_, url: &str, _| {
                follow(url);
                Ok(true)
            }),
            forget: Box::new(|_| Ok(false)),
            kept: Box::new(|| Ok(Vec::new())),
        },
        revoke_url: "http://127.0.0.1:9/revoke".into(),
    }
}

fn ctx(dir: &Path, mock: &Mock, keys: &Arc<MemoryKeys>) -> Ctx {
    let mut c = run_in(dir, keys, "adult1");
    c.revoke_url = format!("{}/revoke", mock.base);
    if c.config().unwrap().client_id.is_none() {
        c.update(|cfg| {
            cfg.set("client_id", "000-example.apps.googleusercontent.com")?;
            point_at(cfg, mock);
            cfg.profiles.add(adult1());
            Ok(())
        })
        .unwrap();
        c.secrets
            .put_client_secret(&Secret::new("synthetic-secret"))
            .unwrap();
    }
    c
}

fn point_at(cfg: &mut Config, mock: &Mock) {
    cfg.set("api_base", &mock.base).unwrap();
    cfg.set("token_url", &format!("{}/token", mock.base))
        .unwrap();
    cfg.set("authorize_url", &format!("{}/authorize", mock.base))
        .unwrap();
}

/// The run's profile, and its settings.
fn p(c: &Ctx) -> StoredProfile {
    c.profile().unwrap().0
}

fn settings(c: &Ctx) -> ProfileSettings {
    c.profile().unwrap().1
}

fn set(c: &Ctx, change: impl FnOnce(&mut ProfileSettings)) {
    c.update(|cfg| {
        let mut s: ProfileSettings = cfg.profiles.settings(&adult1())?;
        change(&mut s);
        cfg.profiles.set_settings(&adult1(), &s)
    })
    .unwrap();
}

fn names(c: &Ctx) -> Vec<String> {
    c.secrets.vault.names().unwrap()
}

fn login(c: &Ctx) -> Result<(), pk_cli_core::CliError> {
    commands::auth::run(
        c,
        &AuthCmd::Login(LoginArgs {
            label: Some("adult1".into()),
            login_hint: None,
            system_browser: false,
            no_browser: false,
            timeout: 1,
        }),
    )
    .map(drop)
}

fn export(c: &Ctx, out: &Path) {
    commands::records::run(
        c,
        &RecordsCmd::Export(ExportArgs {
            patient: None,
            org: None,
            since: Some("2026-03-01".into()),
            until: Some("2026-03-03".into()),
            all: false,
            intraday: false,
            ndjson: false,
            output: Some(out.to_path_buf()),
        }),
    )
    .unwrap();
}

/// A last export that ended the day before the tests' range, so a whole
/// run moves it.
fn joined(c: &Ctx) {
    set(c, |s| s.last_export_until = Some("2026-02-28".into()));
}

fn lines(out: &Path) -> Vec<Value> {
    std::fs::read_to_string(out.join("records.ndjson"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn sign_in_then_export_a_range() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));

    login(&c).unwrap();
    let s: ProfileSettings = settings(&c);
    assert_eq!(s.health_user_id.as_deref(), Some(USER));
    assert_eq!(s.scopes.len(), googlehealth::google::SCOPES.len());
    assert!(c.secrets.tokens(&p(&c), USER).unwrap().is_some());
    // Only the client secret and the sign-in: the identity's temporary
    // entry is gone.
    assert_eq!(names(&c).len(), 2);
    let token_req = mock
        .hits()
        .into_iter()
        .find(|h| h.path == "/token")
        .unwrap();
    for part in [
        "grant_type=authorization_code",
        "code_verifier=",
        "client_secret=",
        "redirect_uri=",
    ] {
        assert!(token_req.body.contains(part), "{part}");
    }

    joined(&c);
    // One transient 429 on a roll-up is retried.
    mock.fail_once(":dailyRollUp", 429);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let l = lines(&out);
    let head = &l[0];
    assert_eq!(head["schema"], "records-stream/v1");
    assert_eq!(head["method"], "device-api");
    assert_eq!(head["patient"]["id"], USER);
    assert_eq!(head["organization"]["id"], "google-health");
    assert_eq!(head["since"], "2026-03-01");
    let trailer = l.last().unwrap();
    assert_eq!(trailer["schema"], "records-stream-end/v1");
    assert_eq!(trailer["complete"], true, "{trailer}");
    assert_eq!(trailer["skipped"].as_array().unwrap().len(), 0, "{trailer}");
    let obs = &l[1..l.len() - 1];
    assert_eq!(trailer["counts"]["Observation"], obs.len());
    assert_eq!(
        obs.len(),
        22,
        "{:#?}",
        obs.iter().map(|o| o["id"].clone()).collect::<Vec<_>>()
    );
    // The ECG outside the range is dropped; the one inside is kept.
    assert_eq!(
        obs.iter()
            .filter(|o| o["id"].as_str().unwrap().starts_with("gh-ecg-"))
            .count(),
        1
    );
    // Sleep came in two pages.
    assert!(mock
        .hits()
        .iter()
        .any(|h| h.query.contains("pageToken=page2")));
    // Filters went as Google takes them.
    let sleep = mock
        .hits()
        .into_iter()
        .find(|h| h.path.ends_with("sleep/dataPoints:reconcile"))
        .unwrap();
    assert!(
        sleep.query.contains("filter=sleep.interval.civil_end_time"),
        "{}",
        sleep.query
    );
    assert!(!mock
        .hits()
        .iter()
        .any(|h| h.method != "GET" && h.method != "POST"));
    assert!(mock
        .hits()
        .iter()
        .filter(|h| h.method == "POST")
        .all(|h| h.path == "/token" || h.path.ends_with(":dailyRollUp")));
    let s: ProfileSettings = settings(&c);
    assert_eq!(s.last_export_until.as_deref(), Some("2026-03-03"));
}

#[test]
fn an_expired_token_is_renewed_and_a_refused_one_once_more() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    let mut t = c.secrets.tokens(&p(&c), USER).unwrap().unwrap();
    t.expires_at = Some(1);
    c.secrets.put(&p(&c), USER, &t).unwrap();

    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    mock.fail_once("dataTypes/weight", 401);
    export(&c, &out);
    let refreshes = mock
        .hits()
        .iter()
        .filter(|h| h.path == "/token" && h.body.contains("grant_type=refresh_token"))
        .count();
    // Once because it had expired, once more after the 401.
    assert_eq!(refreshes, 2);
    let stored = c.secrets.tokens(&p(&c), USER).unwrap().unwrap();
    assert_eq!(stored.access_token, "synthetic-access-2");
    // Google sends no new refresh token on a renewal; the old one is kept.
    assert_eq!(stored.refresh_token.as_deref(), Some("synthetic-refresh-1"));
    assert_eq!(lines(&out).last().unwrap()["complete"], true);
}

#[test]
fn categories_not_granted_are_skipped_not_read() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    set(&c, |s| s.scopes = vec!["sleep.readonly".into()]);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let l = lines(&out);
    let trailer = l.last().unwrap();
    assert_eq!(trailer["complete"], true);
    assert_eq!(trailer["counts"]["Observation"], 2);
    let skipped = trailer["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), googlehealth::export::KINDS.len() - 1);
    assert!(skipped.iter().all(|s| s["code"] == "forbidden"));
    assert!(!mock
        .hits()
        .iter()
        .any(|h| h.path.contains("dataTypes/steps")));
}

#[test]
fn a_missing_scope_at_google_is_a_skip_and_the_rest_is_exported() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    let body = std::fs::read_to_string(format!(
        "{}/tests/fixtures/error_missing_scope.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    mock.fail_always("dataTypes/electrocardiogram", 403, &body);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let trailer = lines(&out).last().unwrap().clone();
    assert_eq!(trailer["complete"], true);
    assert_eq!(trailer["counts"]["Observation"], 21);
    assert_eq!(trailer["skipped"][0]["code"], "forbidden");
    assert!(trailer["skipped"][0]["search"]
        .as_str()
        .unwrap()
        .contains("electrocardiogram"));
}

#[test]
fn an_unlinked_account_stores_nothing() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    let body = std::fs::read_to_string(format!(
        "{}/tests/fixtures/error_account_not_linked.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    mock.fail_always("/identity", 400, &body);
    let e = login(&c).unwrap_err();
    assert_eq!(e.exit_code(), 3);
    assert!(e.remedy().unwrap().contains("Google Health app"));
    // Only the client's secret: no sign-in, no leftover temporary entry.
    assert_eq!(names(&c).len(), 1);
    assert!(settings(&c).health_user_id.is_none());
}

#[test]
fn logout_removes_the_sign_in() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    commands::auth::run(
        &c,
        &AuthCmd::Logout(googlehealth::cli::LogoutArgs {
            revoke: false,
            force: false,
        }),
    )
    .unwrap();
    assert_eq!(names(&c).len(), 1);
    assert!(settings(&c).health_user_id.is_none());
}

#[test]
fn a_type_google_keeps_failing_is_read_again_next_time() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    mock.fail_always(
        "dataTypes/heart-rate/",
        503,
        r#"{"error":{"code":503,"status":"UNAVAILABLE","message":"try later"}}"#,
    );
    joined(&c);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let trailer = lines(&out).last().unwrap().clone();
    assert_eq!(trailer["complete"], true);
    assert_eq!(trailer["skipped"][0]["code"], "upstream");
    // Four tries, then the type is skipped and the rest read.
    let tries = mock
        .hits()
        .iter()
        .filter(|h| h.path.contains("dataTypes/heart-rate/"))
        .count();
    assert_eq!(tries, 4);
    assert_eq!(
        settings(&c).last_export_until.as_deref(),
        Some("2026-02-28")
    );
}

#[test]
fn data_google_refuses_this_account_is_a_skip_not_a_stop() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    mock.fail_always(
        "dataTypes/irregular-rhythm-notification",
        403,
        r#"{"error":{"code":403,"status":"PERMISSION_DENIED","message":"Data can't be accessed.","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"DATA_ACCESS_DENIED","domain":"health.googleapis.com"}]}}"#,
    );
    joined(&c);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let trailer = lines(&out).last().unwrap().clone();
    assert_eq!(trailer["complete"], true);
    assert_eq!(trailer["counts"]["Observation"], 21);
    assert_eq!(trailer["skipped"][0]["code"], "forbidden");
    assert!(
        trailer["skipped"][0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("refuses this account's data"),
        "{trailer}"
    );
    let s = settings(&c);
    assert_eq!(s.last_export_until.as_deref(), Some("2026-03-03"));
    assert_eq!(s.denied, vec!["irregular-rhythm-notification".to_string()]);

    // Once Google serves it, its history is owed: the next default export
    // starts over.
    mock.clear_failures();
    export(&c, &out);
    let s = settings(&c);
    assert!(s.last_export_until.is_none());
    assert!(s.denied.is_empty());
}

#[test]
fn reconciled_types_are_read_with_reconcile() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let hits = mock.hits();
    for t in ["sleep", "weight", "body-fat", "exercise", "daily-vo2-max"] {
        let path = format!("/v4/users/me/dataTypes/{t}/dataPoints:reconcile");
        assert!(hits.iter().any(|h| h.path == path), "{t}");
        let list = format!("/v4/users/me/dataTypes/{t}/dataPoints");
        assert!(!hits.iter().any(|h| h.path == list), "{t} listed");
    }
    // A narrow first export leaves the year owed.
    assert!(settings(&c).last_export_until.is_none());
}

#[test]
fn a_sign_in_lost_mid_export_is_the_one_error_and_no_file() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    mock.fail_always(
        "dataTypes/weight",
        401,
        r#"{"error":{"code":401,"status":"UNAUTHENTICATED","message":"no"}}"#,
    );
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let e = commands::records::run(
        &c,
        &RecordsCmd::Export(ExportArgs {
            patient: None,
            org: None,
            since: Some("2026-03-01".into()),
            until: Some("2026-03-03".into()),
            all: false,
            intraday: false,
            ndjson: false,
            output: Some(out.clone()),
        }),
    )
    // With -o the error comes back for main to print as stdout's one
    // document, rather than ending the process here.
    .unwrap_err();
    assert_eq!(e.exit_code(), 3);
    assert!(!out.join("records.ndjson").exists());
}

#[test]
fn a_new_category_at_sign_in_reads_history_again() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    set(&c, |s| {
        s.scopes = vec!["sleep.readonly".into()];
        s.last_export_until = Some("2026-03-03".into());
    });
    login(&c).unwrap();
    assert!(settings(&c).last_export_until.is_none());

    // Another Google account on the profile owes nothing the last one was
    // refused.
    set(&c, |s| {
        s.health_user_id = Some("0000example0002".into());
        s.denied = vec!["irregular-rhythm-notification".into()];
    });
    login(&c).unwrap();
    assert!(settings(&c).denied.is_empty());
    set(&c, |s| s.last_export_until = Some("2026-03-03".into()));
    login(&c).unwrap();
    assert_eq!(
        settings(&c).last_export_until.as_deref(),
        Some("2026-03-03")
    );
}

#[test]
fn a_range_after_a_gap_leaves_the_last_export_where_it_was() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    set(&c, |s| s.last_export_until = Some("2026-02-20".into()));
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    assert_eq!(lines(&out).last().unwrap()["complete"], true);
    assert_eq!(
        settings(&c).last_export_until.as_deref(),
        Some("2026-02-20")
    );
}

#[test]
fn an_intraday_denial_is_not_cleared_by_a_plain_export() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    joined(&c);
    set(&c, |s| s.denied = vec!["heart-rate (intraday)".into()]);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let s = settings(&c);
    assert_eq!(s.last_export_until.as_deref(), Some("2026-03-03"));
    assert_eq!(s.denied, vec!["heart-rate (intraday)".to_string()]);
}

/// Every file of the config and the vault, with its bytes.
fn files(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let vault = std::fs::read_dir(dir.join("vault")).unwrap();
    let mut all: Vec<_> = vault.map(|f| f.unwrap().path()).collect();
    all.retain(|f| f.extension().is_some_and(|e| e == "pkv"));
    all.push(dir.join("config.json"));
    all.sort();
    let read = |f: std::path::PathBuf| (f.clone(), std::fs::read(f).unwrap());
    all.into_iter().map(read).collect()
}

fn profiles(c: &Ctx, cmd: ProfilesWithoutAdopt) -> Result<(), pk_cli_core::CliError> {
    commands::profiles::run(c, &cmd)
}

fn remove(name: &str) -> ProfilesWithoutAdopt {
    ProfilesWithoutAdopt::Remove {
        name: name.into(),
        force: true,
    }
}

fn add(name: &str) -> ProfilesWithoutAdopt {
    ProfilesWithoutAdopt::Add { name: name.into() }
}

fn rename(from: &str, to: &str) -> ProfilesWithoutAdopt {
    ProfilesWithoutAdopt::Rename {
        from: from.into(),
        to: to.into(),
    }
}

fn logout(c: &Ctx, revoke: bool) -> Result<(), pk_cli_core::CliError> {
    commands::auth::run(
        c,
        &AuthCmd::Logout(googlehealth::cli::LogoutArgs {
            revoke,
            force: revoke,
        }),
    )
    .map(drop)
}

fn expire(c: &Ctx) {
    let mut t = c.secrets.tokens(&p(c), USER).unwrap().unwrap();
    t.expires_at = Some(1);
    c.secrets.put(&p(c), USER, &t).unwrap();
}

fn read_identity(c: &Ctx) -> Result<(), pk_cli_core::CliError> {
    commands::api::run(
        c,
        &googlehealth::cli::ApiArgs {
            method: "GET".into(),
            path: "v4/users/me/identity".into(),
            body: None,
        },
    )
}

fn hits(mock: &Mock, path: &str) -> usize {
    mock.hits().iter().filter(|h| h.path == path).count()
}

/// Without the vault's key nothing could be stored: no browser opens, and
/// nothing is asked of Google.
#[test]
fn a_sign_in_asks_for_the_vaults_key_before_a_browser_opens() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    ctx(dir.path(), &mock, &keys);
    let sign_in = || {
        let mut c = run_in(dir.path(), &keys, "adult1");
        c.browser.open = Box::new(|_, _, _| panic!("a browser opened"));
        login(&c).unwrap_err()
    };
    for how in Refusal::ALL {
        keys.refuse(how);
        assert!(sign_in().key_not_given());
        // Nor is a client's secret read from standard input.
        let set = googlehealth::cli::SetClientArgs {
            client_id: None,
            stdin: true,
            json_stdin: false,
        };
        let c = run_in(dir.path(), &keys, "adult1");
        let e = commands::auth::run(&c, &AuthCmd::SetClient(set)).unwrap_err();
        assert!(e.key_not_given(), "{e}");
    }
    keys.reconnect();
    keys.forget();
    let e = sign_in();
    assert!(e.remedy().unwrap().contains("auth reset"), "{e}");
    assert!(mock.hits().is_empty());
}

/// The profile is removed, and one of its name added, while Google answers: the
/// sign-in is stored for neither, and its browser profile goes.
#[test]
fn a_sign_in_stores_nothing_for_a_profile_removed_meanwhile() {
    for added_again in [false, true] {
        let mock = Mock::start();
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeys::new());
        let mut c = ctx(dir.path(), &mock, &keys);
        let forgotten = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = forgotten.clone();
        c.browser.forget = Box::new(move |storage| {
            seen.borrow_mut().push(storage.to_string());
            Ok(true)
        });
        let (at, other) = (dir.path().to_path_buf(), keys.clone());
        mock.meanwhile("/identity", move || {
            let c = run_in(&at, &other, "adult1");
            profiles(&c, remove("adult1")).unwrap();
            if added_again {
                profiles(&c, add("adult1")).unwrap();
            }
        });
        let storage = p(&c).storage().to_string();
        let e = login(&c).unwrap_err();
        assert!(e.message().contains("was removed while"), "{e}");
        assert_eq!(names(&c), ["_client/secret"]);
        assert_eq!(*forgotten.borrow(), [storage]);
        if added_again {
            assert!(settings(&c).health_user_id.is_none());
        }
    }
}

/// A sign-in to another account replaces the one before, and what a sign-in of
/// v0.1.0 left unfinished goes too.
#[test]
fn a_profile_holds_one_sign_in() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    let t = c.secrets.tokens(&p(&c), USER).unwrap().unwrap();
    for user in ["0000example0002", "_pending-7"] {
        c.secrets.put(&p(&c), user, &t).unwrap();
    }
    set(&c, |s| s.health_user_id = Some("0000example0002".into()));
    login(&c).unwrap();
    let own = googlehealth::vault::entry(&p(&c), USER);
    assert_eq!(names(&c), ["_client/secret", own.as_str()]);
}

/// A profile removed while a read runs: before the renewal the refresh token is
/// not used, after it nothing is stored, with a profile of its name added too.
#[test]
fn a_renewal_stores_nothing_for_a_removed_profile() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let c = ctx(dir.path(), &mock, &keys);
    login(&c).unwrap();
    let gone = {
        let (at, other) = (dir.path().to_path_buf(), keys.clone());
        move || {
            // The config alone: the run holds the lock a whole removal waits for.
            run_in(&at, &other, "adult1")
                .update(|cfg| {
                    cfg.profiles.remove(&adult1());
                    cfg.profiles.add(adult1());
                    Ok(())
                })
                .unwrap();
        }
    };
    mock.fail_once("/identity", 401);
    mock.meanwhile("/identity", gone.clone());
    let tokens = hits(&mock, "/token");
    let before = files(dir.path());
    let e = read_identity(&c).unwrap_err();
    assert!(e.message().contains("was removed while"), "{e}");
    assert_eq!(hits(&mock, "/token"), tokens, "a refresh token was used");
    assert_eq!(names(&c).len(), 2);

    for (file, bytes) in &before {
        std::fs::write(file, bytes).unwrap();
    }
    expire(&c);
    mock.meanwhile("/token", gone);
    let stored = files(dir.path());
    let e = read_identity(&c).unwrap_err();
    assert!(e.message().contains("was removed while"), "{e}");
    assert_eq!(hits(&mock, "/token"), tokens + 1);
    let entries = |all: Vec<(std::path::PathBuf, Vec<u8>)>| -> Vec<_> {
        let vault = |(f, _): &(std::path::PathBuf, _)| f.extension().is_some_and(|e| e == "pkv");
        all.into_iter().filter(vault).collect()
    };
    assert_eq!(entries(files(dir.path())), entries(stored));
}

/// Where the last export ended is kept for the profile the export started as: a
/// rename takes it along, and one that was removed keeps nothing, under the
/// same name either: its run stops at the next request, since the sign-in went
/// with it (0.3.0).
#[test]
fn the_exports_end_goes_to_the_profile_it_started_as() {
    for removed in [false, true] {
        let mock = Mock::start();
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeys::new());
        let c = ctx(dir.path(), &mock, &keys);
        login(&c).unwrap();
        joined(&c);
        let (at, other) = (dir.path().to_path_buf(), keys.clone());
        mock.meanwhile("dataTypes/weight", move || {
            let c = run_in(&at, &other, "adult1");
            if removed {
                profiles(&c, remove("adult1")).unwrap();
                profiles(&c, add("adult1")).unwrap();
            } else {
                profiles(&c, rename("adult1", "home")).unwrap();
            }
        });
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        let ran = commands::records::run(
            &c,
            &RecordsCmd::Export(ExportArgs {
                patient: None,
                org: None,
                since: Some("2026-03-01".into()),
                until: Some("2026-03-03".into()),
                all: false,
                intraday: false,
                ndjson: false,
                output: Some(out.clone()),
            }),
        );
        if removed {
            // Its sign-in went with the profile: the run stops at its next
            // request (0.3.0), and nothing of it is kept for the new profile.
            let e = ran.unwrap_err();
            assert_eq!(e.reason(), Some(pk_cli_core::Reason::NoCredential), "{e}");
        } else {
            ran.unwrap();
            assert_eq!(lines(&out).last().unwrap()["complete"], true);
        }
        let now = run_in(dir.path(), &keys, if removed { "adult1" } else { "home" });
        let end = settings(&now).last_export_until;
        assert_eq!(end.as_deref(), (!removed).then_some("2026-03-03"));
    }
}

/// The profile is signed in to another account, or out, while an export runs: what
/// the export learned says nothing of that one, whose own record stays.
#[test]
fn an_exports_end_is_not_kept_for_another_account() {
    for now in [Some("0000example0002"), None] {
        let mock = Mock::start();
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeys::new());
        let c = ctx(dir.path(), &mock, &keys);
        login(&c).unwrap();
        joined(&c);
        let (at, other) = (dir.path().to_path_buf(), keys.clone());
        mock.meanwhile("dataTypes/weight", move || {
            set(&run_in(&at, &other, "adult1"), |s| {
                s.health_user_id = now.map(str::to_string);
                s.last_export_until = Some("2026-01-31".into());
                s.denied = vec!["theirs".into()];
            });
        });
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        export(&c, &out);
        assert_eq!(lines(&out).last().unwrap()["complete"], true);
        let s = settings(&c);
        assert_eq!(s.last_export_until.as_deref(), Some("2026-01-31"));
        assert_eq!(s.denied, ["theirs"]);
    }
}

/// `auth status --check` with a key the keychain does not give is that error. It
/// does not say that the sign-in, which is fine, is not valid.
#[test]
fn a_status_check_without_the_key_says_nothing_of_the_sign_in() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    login(&ctx(dir.path(), &mock, &keys)).unwrap();
    for how in Refusal::ALL {
        keys.refuse(how);
        let c = run_in(dir.path(), &keys, "adult1");
        let check = googlehealth::cli::StatusArgs { check: true };
        let e = commands::auth::run(&c, &AuthCmd::Status(check)).unwrap_err();
        assert!(e.key_not_given(), "{e}");
    }
}

/// Two configs of v0.1.0 that each have a profile `adult1` keep both sign-ins
/// under that name in the one vault. A sign-in under the one leaves the other's.
#[test]
fn a_sign_in_leaves_another_configs_account() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let config = |name: &str| {
        let mut c = run_in(dir.path(), &keys, "adult1");
        c.store = ConfigStore::new("googlehealth")
            .with_override(Some(dir.path().join(name)))
            .with_lock_dir(dir.path());
        c
    };
    for name in ["a.json", "b.json"] {
        let theirs = r#"{"profiles":{"adult1":{"health_user_id":"0000example0002"}}}"#;
        let ours = r#"{"profiles":{"adult1":{}}}"#;
        let text = if name == "b.json" { theirs } else { ours };
        std::fs::write(dir.path().join(name), text).unwrap();
        config(name)
            .update(|cfg| {
                cfg.set("client_id", "000-example.apps.googleusercontent.com")?;
                point_at(cfg, &mock);
                Ok(())
            })
            .unwrap();
    }
    let (a, b) = (config("a.json"), config("b.json"));
    a.secrets
        .put_client_secret(&Secret::new("synthetic-secret"))
        .unwrap();
    login(&a).unwrap();
    let t = a.secrets.tokens(&p(&a), USER).unwrap().unwrap();
    b.secrets.put(&p(&b), "0000example0002", &t).unwrap();
    login(&a).unwrap();
    assert!(a.secrets.contains(&p(&a), USER).unwrap());
    assert!(b.secrets.contains(&p(&b), "0000example0002").unwrap());
}

/// `--revoke` ends the sign-in at Google while it is still stored. One Google
/// knew no more counts as ended; one it did not confirm is deleted all the same.
#[test]
fn a_revocation_goes_before_the_sign_in_does() {
    for (status, body) in [
        (200, "{}"),
        (400, r#"{"error":"invalid_token"}"#),
        (503, "{}"),
    ] {
        let mock = Mock::start();
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeys::new());
        let c = ctx(dir.path(), &mock, &keys);
        login(&c).unwrap();
        mock.fail_always("/revoke", status, body);
        let (at, other) = (dir.path().to_path_buf(), keys.clone());
        let (tell, told) = std::sync::mpsc::channel();
        mock.meanwhile("/revoke", move || {
            tell.send(names(&run_in(&at, &other, "adult1")).len())
                .unwrap();
        });
        logout(&c, true).unwrap();
        assert_eq!(told.recv().unwrap(), 2, "the entry went first");
        let sent: Vec<String> = mock.hits().into_iter().map(|h| h.body).collect();
        assert!(sent.contains(&"token=synthetic-refresh-1".to_string()));
        assert_eq!(hits(&mock, "/revoke"), 1);
        assert_eq!(names(&c), ["_client/secret"]);
        assert!(settings(&c).health_user_id.is_none());
        // Nothing is left to revoke.
        logout(&c, true).unwrap();
        assert_eq!(hits(&mock, "/revoke"), 1);
    }
}

/// A keychain that does not give the key stops a sign-out and a removal with
/// nothing changed, the browser profile too. A key that is lost stops neither.
#[test]
fn a_removal_without_the_vaults_key() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let first = ctx(dir.path(), &mock, &keys);
    login(&first).unwrap();
    profiles(&first, add("adult2")).unwrap();
    login(&run_in(dir.path(), &keys, "adult2")).unwrap();
    let before = files(dir.path());
    for how in Refusal::ALL {
        keys.refuse(how);
        let mut c = run_in(dir.path(), &keys, "adult1");
        c.browser.forget = Box::new(|_| panic!("the browser profile went"));
        for e in [
            logout(&c, false).unwrap_err(),
            logout(&c, true).unwrap_err(),
            profiles(&c, remove("adult1")).unwrap_err(),
        ] {
            assert!(e.key_not_given(), "{e}");
        }
        assert_eq!(files(dir.path()), before);
    }
    keys.reconnect();
    // A Chrome open on the browser profile refuses, with everything in place.
    let mut c = run_in(dir.path(), &keys, "adult1");
    c.browser.forget = Box::new(|_| Err(pk_cli_core::CliError::Other("in use".into())));
    profiles(&c, remove("adult1")).unwrap_err();
    assert_eq!(files(dir.path()), before);

    let c = run_in(dir.path(), &keys, "adult1");
    profiles(&c, remove("adult1")).unwrap();
    let two = run_in(dir.path(), &keys, "adult2");
    assert_eq!(names(&two).len(), 2);
    assert!(two.secrets.contains(&p(&two), USER).unwrap());
    keys.forget();
    let two = run_in(dir.path(), &keys, "adult2");
    profiles(&two, remove("adult2")).unwrap();
    assert!(two.configured().unwrap().is_empty());
    // The client's secret is what is left, with no key that opens it.
    assert_eq!(files(dir.path()).len(), 2);
    commands::auth::run(&two, &AuthCmd::Reset { force: true }).unwrap();
    assert_eq!(files(dir.path()).len(), 1);
}

/// `profiles leftovers --remove` reads the key once for the list and the
/// removal, and takes the browser profile along.
#[test]
fn a_leftover_goes_with_its_browser_profile() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let first = ctx(dir.path(), &mock, &keys);
    login(&first).unwrap();
    let storage = p(&first).storage().clone();
    first
        .update(|cfg| {
            cfg.profiles.remove(&adult1());
            Ok(())
        })
        .unwrap();
    let mut c = run_in(dir.path(), &keys, "adult1");
    let left = storage.to_string();
    c.browser.kept = Box::new(move || Ok(vec![storage.clone()]));
    let gone = std::rc::Rc::new(std::cell::Cell::new(0));
    let count = gone.clone();
    c.browser.forget = Box::new(move |_| {
        count.set(count.get() + 1);
        Ok(true)
    });
    let reads = keys.reads();
    let args = pk_cli_config::profile::leftovers::LeftoversArgs {
        remove: Some(left),
        force: true,
        wait: Some(5),
        ..Default::default()
    };
    profiles(&c, ProfilesWithoutAdopt::Leftovers(args)).unwrap();
    assert_eq!((keys.reads(), gone.get()), (reads + 1, 1));
    assert_eq!(names(&c), ["_client/secret"]);
}

/// What v0.1.0 stored (`fixtures/written-by-v0.1.0.json`) is read with no new
/// sign-in and no new key. A rename moves nothing, and the config keeps the
/// shape v0.1.0 reads until then.
#[test]
fn what_v0_1_0_stored_works_without_a_new_sign_in() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use pk_cli_auth::vault::KeyStore;
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let old: Value = serde_json::from_str(include_str!("fixtures/written-by-v0.1.0.json")).unwrap();
    std::fs::write(dir.path().join("config.json"), old["config"].to_string()).unwrap();
    std::fs::create_dir_all(dir.path().join("vault")).unwrap();
    for (file, sealed) in old["vault"].as_object().unwrap() {
        let bytes = STANDARD.decode(sealed.as_str().unwrap()).unwrap();
        std::fs::write(dir.path().join("vault").join(file), bytes).unwrap();
    }
    let key = Secret::new(old["vault_key"].as_str().unwrap());
    keys.set("vault-key", &key).unwrap();

    let c = run_in(dir.path(), &keys, "adult1");
    c.update(|cfg| {
        point_at(cfg, &mock);
        Ok(())
    })
    .unwrap();
    let raw = || std::fs::read_to_string(dir.path().join("config.json")).unwrap();
    assert!(!raw().contains("storage_name"), "{}", raw());
    read_identity(&c).unwrap();
    assert_eq!(settings(&c).label.as_deref(), Some("adult1"));
    let table = commands::profiles::table(&c).unwrap();
    assert_eq!(
        (&table[0]["signed_in"], &table[0]["last_export_until"]),
        (&Value::from(true), &Value::from("2026-02-28"))
    );
    let before = names(&c);
    profiles(&c, rename("adult1", "home")).unwrap();
    let home = run_in(dir.path(), &keys, "home");
    read_identity(&home).unwrap();
    assert_eq!(names(&home), before);
    assert_eq!(keys.writes(), 1, "the key stays the one that was there");

    // A profile added under the old name is another one, with no sign-in.
    profiles(&home, add("adult1")).unwrap();
    let again = run_in(dir.path(), &keys, "adult1");
    assert_eq!(read_identity(&again).unwrap_err().exit_code(), 3);

    // The other profile's unfinished sign-in of v0.1.0 goes with it.
    assert_eq!(before.len(), 4);
    profiles(&home, remove("adult2")).unwrap();
    assert_eq!(names(&home).len(), 2);
}

/// An export whose token cannot be renewed (the token endpoint fails) asks for
/// one once: every later request of the run gives the same error, with nothing
/// sent (cli-common's `RunRenewal`).
#[test]
fn the_first_failed_renewal_ends_the_run() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let c = ctx(dir.path(), &mock, &Arc::new(MemoryKeys::new()));
    login(&c).unwrap();
    expire(&c);
    mock.fail_always("/token", 503, "{}");
    let tokens = hits(&mock, "/token");
    let reads = mock.hits().len();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let e = commands::records::run(
        &c,
        &RecordsCmd::Export(ExportArgs {
            patient: None,
            org: None,
            since: Some("2026-03-01".into()),
            until: Some("2026-03-03".into()),
            all: false,
            intraday: false,
            ndjson: false,
            output: Some(out.clone()),
        }),
    );
    // The run's error is the renewal's: no type is read, and none is left as a
    // skip of an export that says it is whole.
    let e = e.unwrap_err();
    assert_eq!(e.exit_code(), 5, "{e}");
    assert!(e.message().contains("token endpoint"), "{e}");
    assert_eq!(hits(&mock, "/token"), tokens + 1, "asked for a token again");
    assert_eq!(
        mock.hits().len(),
        reads + 1,
        "a request after the failed renewal"
    );
}

/// A sign-in removed while a read runs (another process's `auth logout`):
/// the run stops at its next request, with nothing more sent, and says so.
#[test]
fn a_run_whose_sign_in_was_removed_stops_at_its_next_request() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let c = ctx(dir.path(), &mock, &keys);
    login(&c).unwrap();
    let entry = googlehealth::vault::entry(&p(&c), USER);
    let remove = {
        let (at, other) = (dir.path().to_path_buf(), keys.clone());
        move || {
            store(&at, &other).vault.delete(&entry).unwrap();
        }
    };
    mock.meanwhile("dataTypes", remove);
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let before = mock.hits().len();
    let e = commands::records::run(
        &c,
        &RecordsCmd::Export(ExportArgs {
            patient: None,
            org: None,
            since: Some("2026-03-01".into()),
            until: Some("2026-03-03".into()),
            all: false,
            intraday: false,
            ndjson: false,
            output: Some(out.clone()),
        }),
    );
    // The request that was answering when it went, and none after.
    assert_eq!(mock.hits().len(), before + 1, "{e:?}");
    // The sign-in went before the stream began: the run's error says so, with
    // the command that signs in again.
    let e = e.unwrap_err();
    assert_eq!(e.reason(), Some(pk_cli_core::Reason::NoCredential), "{e}");
    assert!(
        e.message().contains("was removed while this command ran"),
        "{e}"
    );
    assert!(
        e.remedy().unwrap().contains("auth login --profile adult1"),
        "{e}"
    );
}
