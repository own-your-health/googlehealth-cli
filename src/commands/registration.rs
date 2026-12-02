//! `googlehealth registration`: what to set up in Google Cloud
//! (`registration/v2`). Reads no secret and makes no request.

use pk_cli_core::{output, CliError};
use serde_json::{json, Value};

use super::{Ctx, BIN};
use crate::google;

/// The walkthrough, which a binary installed without the repository can
/// open.
pub const DOC_URL: &str =
    "https://github.com/own-your-health/googlehealth-cli/blob/main/docs/registration.md";

pub const PORTAL: &str = "https://console.cloud.google.com";

pub fn registration() -> Value {
    json!({
        "schema": "registration/v2",
        "cli": BIN,
        "vendor": "Google Cloud (Google Health API)",
        "portal": PORTAL,
        "doc": DOC_URL,
        "command": format!("{BIN} registration"),
        "launch": "standalone",
        "client_type": "confidential",
        "pkce": "required",
        "redirect_uris": ["http://127.0.0.1 (any port; a Desktop client takes loopback redirects without registering them)"],
        "scopes": google::SCOPES.iter().map(|s| s.url()).collect::<Vec<_>>(),
        "fields": [
            {"label": "API to enable", "value": "Google Health API (health.googleapis.com)"},
            {"label": "OAuth client type", "value": "Desktop app"},
            {"label": "Audience user type", "value": "External"},
            {"label": "Publishing status", "value": "In production (unverified) keeps sign-ins; Testing ends them after 7 days"},
        ],
        "store": format!("{BIN} auth set-client --json-stdin < client_secret.json"),
        "notes": [
            "Google's consent page says the app is unverified until Google verifies it; continue through Advanced. Up to 100 people may sign in to an unverified client.",
            "Each Google account must first be set up in the Google Health (Fitbit) mobile app, or the API answers ACCOUNT_NOT_LINKED.",
            "Google calls most Health scopes restricted: verification, needed only past 100 people, includes a paid security assessment.",
        ],
    })
}

pub fn run(ctx: &Ctx) -> Result<(), CliError> {
    let r = registration();
    if ctx.json() {
        output::json(&r);
        return Ok(());
    }
    println!("Register googlehealth in your own Google Cloud project ({PORTAL}):");
    for f in r["fields"].as_array().into_iter().flatten() {
        println!(
            "  {}: {}",
            f["label"].as_str().unwrap_or(""),
            f["value"].as_str().unwrap_or("")
        );
    }
    println!("  Scopes (Data access):");
    for s in google::SCOPES {
        println!("    {}  ({})", s.url(), s.reads);
    }
    println!(
        "Then store the client: {}",
        r["store"].as_str().unwrap_or("")
    );
    for n in r["notes"].as_array().into_iter().flatten() {
        println!("Note: {}", n.as_str().unwrap_or(""));
    }
    println!("Step by step: {DOC_URL}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walkthrough_lists_every_scope() {
        let doc = include_str!("../../docs/registration.md");
        for s in google::SCOPES {
            assert!(doc.contains(&s.url()), "{}", s.url());
        }
        assert_eq!(
            doc.matches("https://www.googleapis.com/auth/googlehealth.")
                .count(),
            google::SCOPES.len()
        );
    }
}
