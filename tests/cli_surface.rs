//! The binary's surface: help, exit codes, `--json` errors, `info`,
//! profiles. Every run uses its own config directory and a Keychain
//! service that holds nothing, so no test reads the real Keychain, opens a
//! browser, or makes a request.

use std::sync::atomic::{AtomicUsize, Ordering};

use assert_cmd::Command;
use serde_json::Value;

static N: AtomicUsize = AtomicUsize::new(0);

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = tempfile::Builder::new()
            .prefix(&format!("googlehealth-surface-{n}-"))
            .tempdir()
            .unwrap();
        Env { dir }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::cargo_bin("googlehealth").unwrap();
        c.env(
            "GOOGLEHEALTH_KEYCHAIN_SERVICE",
            "piekstra.googlehealth.hermetic-tests",
        )
        // `ConfigStore` keeps its lock file under HOME whatever --config says.
        .env("HOME", self.dir.path())
        .env("XDG_CONFIG_HOME", self.dir.path().join("config"))
        .env("XDG_DATA_HOME", self.dir.path().join("data"))
        .env("XDG_CACHE_HOME", self.dir.path().join("cache"))
        // A browser that cannot start: nothing launches.
        .env("GOOGLEHEALTH_CHROME", "/nonexistent/chrome")
        .env("BROWSER", "/nonexistent/browser")
        .env_remove("GOOGLEHEALTH_PROFILE")
        .env_remove("GOOGLEHEALTH_CONFIG");
        c
    }

    fn json(&self, args: &[&str], code: i32) -> Value {
        let out = self.cmd().args(args).arg("--json").output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        // Exactly one JSON document, or nothing.
        if text.trim().is_empty() {
            return Value::Null;
        }
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("one document: {e}: {text}"))
    }
}

#[test]
fn every_command_has_help() {
    let e = Env::new();
    for c in [
        vec![],
        vec!["auth"],
        vec!["auth", "login"],
        vec!["auth", "status"],
        vec!["auth", "logout"],
        vec!["auth", "set-client"],
        vec!["auth", "key"],
        vec!["patients", "list"],
        vec!["records", "export"],
        vec!["api"],
        vec!["profiles", "list"],
        vec!["profiles", "add"],
        vec!["profiles", "rename"],
        vec!["profiles", "remove"],
        vec!["profiles", "leftovers"],
        vec!["auth", "reset"],
        vec!["config", "set"],
        vec!["config", "show"],
        vec!["registration"],
        vec!["self-update"],
        vec!["info"],
    ] {
        e.cmd().args(&c).arg("--help").assert().success();
    }
}

#[test]
fn info_declares_the_records_profile_and_login_profiles() {
    let e = Env::new();
    let v = e.json(&["info"], 0);
    assert_eq!(v["schema"], "cli-info/v1");
    assert_eq!(v["name"], "googlehealth");
    assert!(v["profiles"]
        .as_array()
        .unwrap()
        .contains(&"health-records/v1".into()));
    let caps = v["capabilities"].as_array().unwrap();
    assert!(caps.contains(&"login-profiles".into()));
    assert!(caps.contains(&"registration".into()));
    assert_eq!(v["clients"][0]["configured"], false);
    assert!(v["build"].is_object());
}

#[test]
fn a_profile_not_signed_in_says_so_without_the_keychain() {
    let e = Env::new();
    e.json(&["profiles", "add", "adult1"], 0);
    let v = e.json(&["auth", "status", "--profile", "adult1"], 0);
    assert_eq!(v["schema"], "auth-status/v1");
    assert_eq!(v["authenticated"], false);
    assert_eq!(v["client_configured"], false);
    let v = e.json(&["patients", "list", "--profile", "adult1"], 0);
    assert_eq!(v["items"].as_array().unwrap().len(), 0);
    // No client: login stops before any browser or request, naming the doc.
    let v = e.json(&["auth", "login", "--profile", "adult1"], 2);
    assert!(v["error"]["remedy"]
        .as_str()
        .unwrap()
        .contains("registration"));
    let v = e.json(
        &[
            "records",
            "export",
            "--profile",
            "adult1",
            "--ndjson",
            "--since",
            "2026-01-01",
        ],
        3,
    );
    assert_eq!(v["error"]["code"], "auth");
}

/// The config names an account whose sign-in is not in the vault any more, as
/// after `auth reset`: not signed in, and said without the keychain.
#[test]
fn a_sign_in_that_is_gone_from_the_vault_is_not_signed_in() {
    let e = Env::new();
    let config = e.dir.path().join("config/googlehealth");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("config.json"),
        r#"{"profiles":{"adult1":{"health_user_id":"0000example0001"}}}"#,
    )
    .unwrap();
    let v = e.json(&["auth", "status", "--profile", "adult1"], 0);
    assert_eq!(v["authenticated"], false);
}

/// `patients list` tells it as `auth status` does, and the two commands that end
/// more than this profile's sign-in ask first: without a terminal they are exit
/// 6, with everything in place.
#[test]
fn what_ends_other_sign_ins_asks_first() {
    let e = Env::new();
    let config = e.dir.path().join("config/googlehealth");
    let vault = config.join("vault/piekstra.googlehealth.hermetic-tests");
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::write(vault.join("planted.pkv"), "sealed").unwrap();
    let text = r#"{"profiles":{"adult1":{"health_user_id":"0000example0001"}}}"#;
    std::fs::write(config.join("config.json"), text).unwrap();
    let v = e.json(&["patients", "list", "--profile", "adult1"], 0);
    assert_eq!(v["items"], serde_json::json!([]));
    let v = e.json(&["auth", "reset"], 6);
    assert_eq!(v["error"]["code"], "confirmation_required");
    let v = e.json(&["auth", "logout", "--revoke", "--profile", "adult1"], 6);
    assert!(v["error"]["message"].as_str().unwrap().contains("Cloud"));
    assert!(vault.join("planted.pkv").exists());
    let now = std::fs::read_to_string(config.join("config.json")).unwrap();
    assert_eq!(now, text);
}

#[test]
fn bad_arguments_fail_before_anything_is_read() {
    let e = Env::new();
    e.json(&["profiles", "add", "adult1"], 0);
    for args in [
        vec!["records", "export", "--profile", "adult1"],
        vec![
            "records",
            "export",
            "--profile",
            "adult1",
            "--ndjson",
            "--since",
            "2026-02-30",
        ],
        vec![
            "records",
            "export",
            "--profile",
            "adult1",
            "--ndjson",
            "--since",
            "2026-03-02",
            "--until",
            "2026-03-01",
        ],
        vec![
            "records",
            "export",
            "--profile",
            "adult1",
            "--ndjson",
            "--org",
            "elsewhere",
        ],
        vec![
            "api",
            "DELETE",
            "v4/users/me/identity",
            "--profile",
            "adult1",
        ],
        vec![
            "api",
            "POST",
            "v4/users/me/dataTypes/weight/dataPoints",
            "--profile",
            "adult1",
        ],
        vec![
            "api",
            "GET",
            "https://example.org/v4",
            "--profile",
            "adult1",
        ],
        vec!["auth", "login", "--profile", "adult1", "--timeout", "0"],
        vec!["auth", "set-client", "--client-id", "not-a-google-id"],
        vec!["config", "set", "api_base", "http://health.example.org"],
        vec!["config", "set", "nope", "x"],
    ] {
        e.json(&args, 2);
    }
}

#[test]
fn registration_lists_the_scopes_and_reads_nothing() {
    let e = Env::new();
    let v = e.json(&["registration"], 0);
    assert_eq!(v["schema"], "registration/v2");
    assert_eq!(v["scopes"].as_array().unwrap().len(), 5);
    assert!(v["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s.as_str().unwrap().ends_with(".readonly")));
}

#[test]
fn set_client_needs_something_to_set() {
    Env::new().json(&["auth", "set-client"], 2);
}

#[test]
fn no_color_is_honored() {
    let e = Env::new();
    e.cmd()
        .env("NO_COLOR", "1")
        .args(["info"])
        .assert()
        .success();
}

#[test]
fn completions_render() {
    let e = Env::new();
    e.cmd().args(["completions", "zsh"]).assert().success();
}

/// An export that fails before its stream begins, without --json, ends stderr
/// with its `--json` error document, for medrec to read its reason; stdout
/// stays empty.
#[test]
fn an_export_that_fails_before_its_header_ends_stderr_with_its_error_document() {
    let e = Env::new();
    e.json(&["profiles", "add", "adult1"], 0);
    let out = e
        .cmd()
        .args([
            "records",
            "export",
            "--profile",
            "adult1",
            "--ndjson",
            "--since",
            "2026-01-01",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let v: Value =
        serde_json::from_str(stderr.lines().last().unwrap()).unwrap_or_else(|_| panic!("{stderr}"));
    assert_eq!(v["error"]["code"], "auth", "{v}");
}
