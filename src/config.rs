//! Non-secret settings (`~/.config/googlehealth/config.json`).
//!
//! The OAuth client id is configuration, never code: each person registers
//! their own Desktop OAuth client in their own Google Cloud project
//! (docs/registration.md). Its secret is kept in the vault
//! (`auth set-client --stdin`), never here.

use pk_cli_config::profile::Profiles;
use pk_cli_core::CliError;
use serde::{Deserialize, Serialize};

pub const KEYS: &str = "client_id, api_base, token_url";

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
}

impl Config {
    pub fn authorize_url(&self) -> &str {
        self.authorize_url
            .as_deref()
            .unwrap_or(crate::google::AUTHORIZE_URL)
    }

    pub fn token_url(&self) -> &str {
        self.token_url
            .as_deref()
            .unwrap_or(crate::google::TOKEN_URL)
    }

    pub fn api_base(&self) -> &str {
        self.api_base.as_deref().unwrap_or(crate::google::API_BASE)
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
        c.set("api_base", "http://127.0.0.1:9/").unwrap();
        assert_eq!(c.api_base(), "http://127.0.0.1:9");
        assert_eq!(c.set("nope", "x").unwrap_err().exit_code(), 2);
    }
}
