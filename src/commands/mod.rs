//! Command implementations. `main` builds a [`Ctx`] and dispatches; the
//! tests build one over an in-memory vault.

pub mod api;
pub mod auth;
pub mod config;
pub mod patients;
pub mod profiles;
pub mod records;
pub mod registration;

use std::sync::Arc;

use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_config::profile::{self, ProfileName};
use pk_cli_config::ConfigStore;
use pk_cli_core::{CliError, CommonArgs, Reason};
use pk_cli_http::BlockingTransport;
use pk_cli_secrets::CredentialStore;

use crate::config::{Config, ProfileSettings};
use crate::health::{Client, Session};
use crate::vault::{self, Vault};

pub const BIN: &str = crate::health::BIN;
pub const REPO: &str = "own-your-health/googlehealth-cli";

/// Names the Keychain service a run uses instead of `piekstra.googlehealth`.
/// For the test suite and for dogfooding error paths: a service that holds
/// nothing reads as signed out without a Keychain prompt. The vault's
/// entries move with it, to `vault.<service>/` beside the config file.
pub const KEYCHAIN_SERVICE_ENV: &str = "GOOGLEHEALTH_KEYCHAIN_SERVICE";

/// The environment's `--profile`.
pub const PROFILE_ENV: &str = "GOOGLEHEALTH_PROFILE";

/// Opens a sign-in address; whether something was launched.
/// Removes a profile's browser profile; whether there was one.
pub type ForgetBrowser = Box<dyn Fn(&ProfileName) -> Result<bool, CliError>>;

pub type Opener = Box<dyn Fn(&ProfileName, &str, bool) -> Result<bool, CliError>>;

pub struct Ctx {
    pub common: CommonArgs,
    /// `--profile`, before it is checked against the config.
    pub profile: Option<String>,
    pub store: ConfigStore,
    pub vault: Arc<dyn Vault>,
    /// The real vault, for `auth key`; `None` in memory.
    pub shared: Option<Arc<pk_cli_auth::vault::Vault>>,
    pub lock: RefreshLock,
    /// Opens the consent page: (profile, address, system browser).
    pub open: Opener,
    /// Removes a profile's browser profile; whether there was one.
    pub forget_browser: ForgetBrowser,
}

impl Ctx {
    pub fn for_binary(
        common: CommonArgs,
        config: Option<std::path::PathBuf>,
        profile: Option<String>,
    ) -> Result<Self, CliError> {
        let store = ConfigStore::new(BIN).with_override(config);
        let test = test_service();
        let vault = match &test {
            Some(service) => {
                let path = store.path()?;
                let dir = path.parent().unwrap_or(std::path::Path::new("."));
                pk_cli_auth::vault::Vault::new(
                    CredentialStore::new(service.clone()),
                    dir.join(format!("vault.{service}")),
                )
            }
            None => pk_cli_auth::vault::Vault::for_binary(BIN)?,
        };
        let vault = Arc::new(vault);
        let lock = match &test {
            Some(_) => {
                let path = store.path()?;
                let dir = path.parent().unwrap_or(std::path::Path::new("."));
                RefreshLock::at(dir.join("refresh.lock"))
            }
            None => RefreshLock::for_binary(BIN)?,
        };
        Ok(Ctx {
            common,
            profile,
            store,
            vault: vault.clone(),
            shared: Some(vault),
            lock,
            open: Box::new(|p: &ProfileName, url: &str, system: bool| {
                if !system {
                    if let Some(w) = crate::signin::open_chrome(p, url)? {
                        // The window stays open for the person after the
                        // sign-in; this process does not own it.
                        std::mem::forget(w);
                        return Ok(true);
                    }
                }
                Ok(pk_cli_auth::oauth::open_browser(url))
            }),
            forget_browser: if test.is_some() {
                Box::new(|_: &ProfileName| Ok(false))
            } else {
                Box::new(crate::signin::forget)
            },
        })
    }

    pub fn json(&self) -> bool {
        self.common.json
    }

    pub fn config(&self) -> Result<Config, CliError> {
        let cfg: Config = self.store.load()?;
        cfg.warn_ignored();
        Ok(cfg)
    }

    /// The profile this command runs as: `--profile`, else
    /// `GOOGLEHEALTH_PROFILE`, configured. Missing or unknown is exit 2,
    /// before any Keychain read or request.
    pub fn profile_name(&self) -> Result<ProfileName, CliError> {
        let cfg = self.config()?;
        profile::resolve(self.profile.as_deref(), PROFILE_ENV, &cfg.profiles, BIN)
    }

    pub fn settings(&self, p: &ProfileName) -> Result<ProfileSettings, CliError> {
        self.config()?.profiles.settings(p)
    }

    pub fn update_profile(
        &self,
        p: &ProfileName,
        change: impl FnOnce(&mut ProfileSettings),
    ) -> Result<(), CliError> {
        let mut cfg = self.config()?;
        let mut s: ProfileSettings = cfg.profiles.settings(p)?;
        change(&mut s);
        cfg.profiles.set_settings(p, &s)?;
        self.store.save(&cfg)
    }

    pub fn note(&self, msg: impl AsRef<str>) {
        if !self.common.quiet {
            eprintln!("{}", msg.as_ref());
        }
    }

    /// The configured client id, or the error that says how to set one,
    /// before anything is read from the Keychain.
    pub fn client_id(&self, cfg: &Config) -> Result<String, CliError> {
        cfg.client_id.clone().ok_or_else(|| {
            CliError::Usage("no OAuth client is configured".into()).with_remedy(format!(
                "create a Desktop OAuth client in your Google Cloud project \
                 (`{BIN} registration`, {}), then `{BIN} auth set-client --json-stdin < \
                 client_secret.json`",
                crate::commands::registration::DOC_URL
            ))
        })
    }

    /// The OAuth client, its secret read from the vault.
    pub fn client(&self, cfg: &Config) -> Result<Client, CliError> {
        let id = self.client_id(cfg)?;
        let secret = self.vault.read(vault::CLIENT_SECRET)?.ok_or_else(|| {
            CliError::Usage("the OAuth client's secret is not stored".into()).with_remedy(format!(
                "`{BIN} auth set-client --json-stdin < client_secret.json`, or \
                 `{BIN} auth set-client --stdin` with the secret on standard input"
            ))
        })?;
        Ok(Client {
            id,
            secret,
            token_url: cfg.token_url().to_string(),
        })
    }

    /// The profile's signed-in account: its healthUserId, before any
    /// Keychain read.
    pub fn signed_in_user(
        &self,
        p: &ProfileName,
        patient: Option<&str>,
    ) -> Result<String, CliError> {
        let s = self.settings(p)?;
        let user = s.health_user_id.clone().ok_or_else(|| {
            CliError::Auth(format!("profile {p} is not signed in"))
                .because(Reason::NoCredential)
                .with_remedy(format!("`{BIN} auth login --profile {p}`"))
        })?;
        if let Some(want) = patient {
            if want != user && s.label.as_deref() != Some(want) {
                return Err(CliError::Usage(format!(
                    "profile {p} holds no patient `{want}`; `{BIN} patients list --profile {p}` \
                     shows its account"
                )));
            }
        }
        Ok(user)
    }

    /// A session for the profile's account, its tokens read from the vault.
    pub fn session<'a>(
        &'a self,
        t: &'a BlockingTransport,
        p: &ProfileName,
        user: &str,
    ) -> Result<Session<'a, BlockingTransport>, CliError> {
        let cfg = self.config()?;
        let client = self.client(&cfg)?;
        let tokens = vault::load_tokens(self.vault.as_ref(), p, user)?.ok_or_else(|| {
            CliError::Auth(format!("profile {p}'s sign-in is not stored"))
                .because(Reason::NoCredential)
                .with_remedy(format!("`{BIN} auth login --profile {p}`"))
        })?;
        Ok(Session::new(
            t,
            self.vault.as_ref(),
            &self.lock,
            p.clone(),
            user.to_string(),
            client,
            cfg.api_base().to_string(),
            tokens,
        ))
    }
}

fn test_service() -> Option<String> {
    std::env::var(KEYCHAIN_SERVICE_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

pub fn transport() -> Result<BlockingTransport, CliError> {
    BlockingTransport::new()
}

pub fn to_json<T: serde::Serialize>(dto: &T) -> Result<serde_json::Value, CliError> {
    serde_json::to_value(dto).map_err(|e| CliError::Other(format!("serializing the output: {e}")))
}
