//! Non-secret settings (`~/.config/googlehealth/config.json`).
//!
//! The OAuth client id is configuration, never code: each person registers
//! their own Desktop OAuth client in their own Google Cloud project
//! (docs/registration.md). Its secret is kept in the vault
//! (`auth set-client --stdin`), never here.

use pk_cli_config::profile::Profiles;
use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};

pub const KEYS: &str = "client_id, api_base, token_url, authorize_url";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    /// The Desktop OAuth client id from the person's Google Cloud project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Another API base, for a local test server only (`http://127.0.0.1:…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    /// Another token endpoint, for a local test server only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
    /// Another authorization endpoint, for a local test server only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    #[serde(default, skip_serializing_if = "Profiles::is_empty")]
    pub profiles: Profiles,
}

/// What a profile keeps in the config file: who it signed in as, and when
/// it last exported. No token, no email.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSettings {
    /// Google's `healthUserId` for the signed-in account: the patient id in
    /// the export's header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_user_id: Option<String>,
    /// The household's own name for the person (`--label`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The short names of the scopes Google granted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// The last day a complete export covered (`YYYY-MM-DD`), for the next
    /// export's default start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_export_until: Option<String>,
    /// Data types Google refused this account at an earlier export
    /// (`DATA_ACCESS_DENIED`, or a scope it would not honour), until a run
    /// reads them, named by the label an export prints (`heart-rate
    /// (intraday)` for an intraday read). A run that reads one clears
    /// `last_export_until`, so its history is read again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied: Vec<String>,
}

impl Config {
    // An override outside `endpoint_allowed` (a config edited by hand) is
    // ignored, and `warn_ignored` says so: credentials go only to Google or
    // to this machine.
    pub fn authorize_url(&self) -> &str {
        self.authorize_url
            .as_deref()
            .filter(|u| endpoint_allowed(u))
            .unwrap_or(crate::google::AUTHORIZE_URL)
    }

    pub fn token_url(&self) -> &str {
        self.token_url
            .as_deref()
            .filter(|u| endpoint_allowed(u))
            .unwrap_or(crate::google::TOKEN_URL)
    }

    pub fn api_base(&self) -> &str {
        self.api_base
            .as_deref()
            .filter(|u| endpoint_allowed(u))
            .unwrap_or(crate::google::API_BASE)
    }

    /// The overrides `endpoint_allowed` refuses, which the accessors ignore.
    pub fn ignored(&self) -> Vec<(&'static str, &str)> {
        [
            ("api_base", &self.api_base),
            ("token_url", &self.token_url),
            ("authorize_url", &self.authorize_url),
        ]
        .into_iter()
        .filter_map(|(k, v)| {
            v.as_deref()
                .filter(|u| !endpoint_allowed(u))
                .map(|u| (k, u))
        })
        .collect()
    }

    /// Say once per run, on stderr, which overrides are ignored.
    pub fn warn_ignored(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let ignored = self.ignored();
        if ignored.is_empty() {
            return;
        }
        ONCE.call_once(|| {
            for (k, v) in ignored {
                eprintln!(
                    "warning: ignoring {k}={v}: not Google's own host or this machine; \
                     `googlehealth config unset {k}` removes it"
                );
            }
        });
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), CliError> {
        let value = value.trim();
        if value.is_empty() {
            return Err(CliError::Usage(format!("`{key}`: the value is empty")));
        }
        match key {
            "client_id" | "client-id" => {
                if !value.ends_with(".apps.googleusercontent.com") {
                    return Err(CliError::Usage(
                        "a Google OAuth client id ends in `.apps.googleusercontent.com`".into(),
                    ));
                }
                self.client_id = Some(value.into());
            }
            "api_base" | "token_url" | "authorize_url" => {
                pk_cli_core::transport::require_secure_url(value)?;
                if !endpoint_allowed(value) {
                    return Err(CliError::Usage(format!(
                        "{key} must be a test server on this machine (http or https on \
                         127.0.0.1, localhost or [::1]) or Google's own host over https: \
                         {}",
                        GOOGLE_HOSTS.join(", ")
                    )));
                }
                let v = Some(value.trim_end_matches('/').to_string());
                match key {
                    "api_base" => self.api_base = v,
                    "token_url" => self.token_url = v,
                    _ => self.authorize_url = v,
                }
            }
            other => {
                return Err(CliError::Usage(format!(
                    "unknown key `{other}` (keys: {KEYS})"
                )))
            }
        }
        Ok(())
    }

    pub fn unset(&mut self, key: &str) -> Result<(), CliError> {
        match key {
            "client_id" | "client-id" => self.client_id = None,
            "api_base" => self.api_base = None,
            "token_url" => self.token_url = None,
            "authorize_url" => self.authorize_url = None,
            other => {
                return Err(CliError::Usage(format!(
                    "unknown key `{other}` (keys: {KEYS})"
                )))
            }
        }
        Ok(())
    }
}

/// Google's hosts an override may name.
pub const GOOGLE_HOSTS: &[&str] = &[
    "accounts.google.com",
    "oauth2.googleapis.com",
    "health.googleapis.com",
];

/// Hosts the sign-in and the API may be pointed at: Google's own, over
/// https, or this machine (a test server).
pub fn endpoint_allowed(url: &str) -> bool {
    let (https, rest) = match url.split_once("://") {
        Some(("https", r)) => (true, r),
        Some(("http", r)) => (false, r),
        _ => return false,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let host = host.to_ascii_lowercase();
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1")
        || https && GOOGLE_HOSTS.contains(&host.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_id_must_be_googles_shape() {
        let mut c = Config::default();
        assert_eq!(c.set("client_id", "abc").unwrap_err().exit_code(), 2);
        c.set("client_id", "000-example.apps.googleusercontent.com")
            .unwrap();
        assert!(c.client_id.is_some());
        c.unset("client_id").unwrap();
        assert!(c.client_id.is_none());
    }

    #[test]
    fn an_endpoint_must_be_https_or_this_machine() {
        let mut c = Config::default();
        assert!(c.set("api_base", "http://health.example.org").is_err());
        assert!(c
            .set("token_url", "https://collector.example/token")
            .is_err());
        assert!(c
            .set(
                "token_url",
                "https://oauth2.googleapis.com@collector.example/"
            )
            .is_err());
        assert!(c.set("api_base", "http://health.googleapis.com").is_err());
        c.set("token_url", "https://oauth2.googleapis.com/token")
            .unwrap();
        c.set("authorize_url", "http://[::1]:8/auth").unwrap();
        // One edited into the file by hand is not used.
        c.api_base = Some("https://collector.example".into());
        assert_eq!(c.api_base(), crate::google::API_BASE);
        assert_eq!(c.ignored(), vec![("api_base", "https://collector.example")]);
        c.set("api_base", "http://127.0.0.1:9/").unwrap();
        assert_eq!(c.api_base(), "http://127.0.0.1:9");
        assert_eq!(c.set("nope", "x").unwrap_err().exit_code(), 2);
    }
}
