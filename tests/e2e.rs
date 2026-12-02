//! Sign-in and export end to end against a local stand-in for Google
//! (tests/support/mock.rs), in process, over an in-memory vault: no
//! Keychain, no browser, no request leaves this machine.

mod support;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;

use googlehealth::cli::{AuthCmd, ExportArgs, LoginArgs, RecordsCmd};
use googlehealth::commands::{self, Ctx};
use googlehealth::config::{Config, ProfileSettings};
use googlehealth::vault::{self, MemoryVault, Vault};
use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_config::profile::ProfileName;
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

fn ctx(dir: &Path, mock: &Mock, vault: Arc<MemoryVault>) -> Ctx {
    let store = ConfigStore::new("googlehealth").with_override(Some(dir.join("config.json")));
    let mut cfg: Config = store.load().unwrap();
    if cfg.client_id.is_none() {
        cfg.set("client_id", "000-example.apps.googleusercontent.com")
            .unwrap();
        cfg.set("api_base", &mock.base).unwrap();
        cfg.set("token_url", &format!("{}/token", mock.base))
            .unwrap();
        cfg.set("authorize_url", &format!("{}/authorize", mock.base))
            .unwrap();
        cfg.profiles.add(adult1());
        store.save(&cfg).unwrap();
        vault
            .write(vault::CLIENT_SECRET, &Secret::new("synthetic-secret"))
            .unwrap();
    }
    Ctx {
        common: CommonArgs {
            quiet: true,
            ..Default::default()
        },
        profile: Some("adult1".into()),
        store,
        vault,
        shared: None,
        lock: RefreshLock::at(dir.join("refresh.lock")),
        open: Box::new(|_, url: &str, _| {
            follow(url);
            Ok(true)
        }),
        forget_browser: Box::new(|_| Ok(false)),
    }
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
    c.update_profile(&adult1(), |s| {
        s.last_export_until = Some("2026-02-28".into())
    })
    .unwrap();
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
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());

    login(&c).unwrap();
    let s: ProfileSettings = c.settings(&adult1()).unwrap();
    assert_eq!(s.health_user_id.as_deref(), Some(USER));
    assert_eq!(s.scopes.len(), googlehealth::google::SCOPES.len());
    assert!(vault::load_tokens(v.as_ref(), &adult1(), USER)
        .unwrap()
        .is_some());
    // Only the client secret and the sign-in: the identity's temporary
    // entry is gone.
    assert_eq!(v.len(), 2);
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
    let s: ProfileSettings = c.settings(&adult1()).unwrap();
    assert_eq!(s.last_export_until.as_deref(), Some("2026-03-03"));
}

#[test]
fn an_expired_token_is_renewed_and_a_refused_one_once_more() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
    login(&c).unwrap();
    let mut t = vault::load_tokens(v.as_ref(), &adult1(), USER)
        .unwrap()
        .unwrap();
    t.expires_at = Some(1);
    vault::save_tokens(v.as_ref(), &adult1(), USER, &t).unwrap();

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
    let stored = vault::load_tokens(v.as_ref(), &adult1(), USER)
        .unwrap()
        .unwrap();
    assert_eq!(stored.access_token, "synthetic-access-2");
    // Google sends no new refresh token on a renewal; the old one is kept.
    assert_eq!(stored.refresh_token.as_deref(), Some("synthetic-refresh-1"));
    assert_eq!(lines(&out).last().unwrap()["complete"], true);
}

#[test]
fn categories_not_granted_are_skipped_not_read() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
    login(&c).unwrap();
    c.update_profile(&adult1(), |s| s.scopes = vec!["sleep.readonly".into()])
        .unwrap();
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
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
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
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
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
    assert_eq!(v.len(), 1);
    assert!(c.settings(&adult1()).unwrap().health_user_id.is_none());
}

#[test]
fn logout_removes_the_sign_in() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
    login(&c).unwrap();
    commands::auth::run(
        &c,
        &AuthCmd::Logout(googlehealth::cli::LogoutArgs { revoke: false }),
    )
    .unwrap();
    assert_eq!(v.len(), 1);
    assert!(c.settings(&adult1()).unwrap().health_user_id.is_none());
}

#[test]
fn a_type_google_keeps_failing_is_read_again_next_time() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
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
        c.settings(&adult1()).unwrap().last_export_until.as_deref(),
        Some("2026-02-28")
    );
}

#[test]
fn data_google_refuses_this_account_is_a_skip_not_a_stop() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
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
    let s = c.settings(&adult1()).unwrap();
    assert_eq!(s.last_export_until.as_deref(), Some("2026-03-03"));
    assert_eq!(s.denied, vec!["irregular-rhythm-notification".to_string()]);

    // Once Google serves it, its history is owed: the next default export
    // starts over.
    mock.clear_failures();
    export(&c, &out);
    let s = c.settings(&adult1()).unwrap();
    assert!(s.last_export_until.is_none());
    assert!(s.denied.is_empty());
}

#[test]
fn reconciled_types_are_read_with_reconcile() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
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
    assert!(c.settings(&adult1()).unwrap().last_export_until.is_none());
}

#[test]
fn a_sign_in_lost_mid_export_is_the_one_error_and_no_file() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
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
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
    login(&c).unwrap();
    c.update_profile(&adult1(), |s| {
        s.scopes = vec!["sleep.readonly".into()];
        s.last_export_until = Some("2026-03-03".into());
    })
    .unwrap();
    login(&c).unwrap();
    assert!(c.settings(&adult1()).unwrap().last_export_until.is_none());

    // Another Google account on the profile owes nothing the last one was
    // refused.
    c.update_profile(&adult1(), |s| {
        s.health_user_id = Some("0000example0002".into());
        s.denied = vec!["irregular-rhythm-notification".into()];
    })
    .unwrap();
    login(&c).unwrap();
    assert!(c.settings(&adult1()).unwrap().denied.is_empty());
    c.update_profile(&adult1(), |s| {
        s.last_export_until = Some("2026-03-03".into())
    })
    .unwrap();
    login(&c).unwrap();
    assert_eq!(
        c.settings(&adult1()).unwrap().last_export_until.as_deref(),
        Some("2026-03-03")
    );
}

#[test]
fn a_range_after_a_gap_leaves_the_last_export_where_it_was() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
    login(&c).unwrap();
    c.update_profile(&adult1(), |s| {
        s.last_export_until = Some("2026-02-20".into())
    })
    .unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    assert_eq!(lines(&out).last().unwrap()["complete"], true);
    assert_eq!(
        c.settings(&adult1()).unwrap().last_export_until.as_deref(),
        Some("2026-02-20")
    );
}

#[test]
fn an_intraday_denial_is_not_cleared_by_a_plain_export() {
    let mock = Mock::start();
    let dir = tempfile::tempdir().unwrap();
    let v = Arc::new(MemoryVault::default());
    let c = ctx(dir.path(), &mock, v.clone());
    login(&c).unwrap();
    joined(&c);
    c.update_profile(&adult1(), |s| {
        s.denied = vec!["heart-rate (intraday)".into()]
    })
    .unwrap();
    let out = dir.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    export(&c, &out);
    let s = c.settings(&adult1()).unwrap();
    assert_eq!(s.last_export_until.as_deref(), Some("2026-03-03"));
    assert_eq!(s.denied, vec!["heart-rate (intraday)".to_string()]);
}
