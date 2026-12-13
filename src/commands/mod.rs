//! Command implementations. `main` builds a [`Ctx`] and dispatches; the
//! tests build one over a vault with an in-memory key.

pub mod api;
pub mod auth;
pub mod config;
pub mod patients;
pub mod profiles;
pub mod records;
pub mod registration;

use pk_cli_auth::oauth::TokenSet;
use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_auth::vault::Vault;
use pk_cli_config::profile::{ProfileName, Profiles, StorageName, StoredProfile};
use pk_cli_config::ConfigStore;
use pk_cli_core::{CliError, CommonArgs, Reason};
use pk_cli_http::BlockingTransport;
use pk_cli_secrets::CredentialStore;
use pk_med_records::{refuse_profile, require_profile, EarlierSignIns};

use crate::config::{Config, ProfileSettings};
use crate::health::{Client, Renewal, Session};
use crate::vault::Store;

pub const BIN: &str = crate::health::BIN;
pub const REPO: &str = "own-your-health/googlehealth-cli";

/// Names the Keychain service a run uses instead of `piekstra.googlehealth`.
/// For the test suite and for dogfooding error paths: a service that holds
/// nothing reads as signed out without a Keychain prompt. The vault's
/// entries move with it, to `vault/<service>/` beside the config file, and no
/// browser profile is listed or removed.
pub const KEYCHAIN_SERVICE_ENV: &str = "GOOGLEHEALTH_KEYCHAIN_SERVICE";

/// Opens a sign-in address (profile, address, system browser); whether
/// something was launched.
pub type Opener = Box<dyn Fn(&StoredProfile, &str, bool) -> Result<bool, CliError>>;

/// Removes the browser profile kept under a storage name; whether there was
/// one.
pub type ForgetBrowser = Box<dyn Fn(&StorageName) -> Result<bool, CliError>>;

/// What a run does outside the config and the vault: the binary's
/// ([`Ctx::for_binary`]), or a test's.
pub struct Browser {
    pub open: Opener,
    pub forget: ForgetBrowser,
    /// The storage names a browser profile is kept under.
    pub kept: Box<dyn Fn() -> Result<Vec<StorageName>, CliError>>,
}

pub struct Ctx {
    pub common: CommonArgs,
    /// `--profile`, before it is checked against the config.
    pub profile: Option<String>,
    pub store: ConfigStore,
    pub secrets: Store,
    pub browser: Browser,
    /// Google's revocation endpoint, or a test's.
    pub revoke_url: String,
}

impl Ctx {
    pub fn for_binary(
        common: CommonArgs,
        config: Option<std::path::PathBuf>,
        profile: Option<String>,
    ) -> Result<Self, CliError> {
        let store = ConfigStore::new(BIN).with_override(config);
        let secrets = match test_service() {
            Some(service) => {
                let path = store.path()?;
                let dir = path.parent().unwrap_or(std::path::Path::new("."));
                let entries = dir.join("vault").join(&service);
                Store::new(
                    Vault::new(CredentialStore::new(service), entries),
                    RefreshLock::at(dir.join("refresh.lock")),
                )
            }
            None => Store::new(Vault::for_binary(BIN)?, RefreshLock::for_binary(BIN)?),
        };
        let hermetic = test_service().is_some();
        Ok(Ctx {
            common,
            profile,
            store,
            secrets,
            browser: Browser {
                open: Box::new(|p: &StoredProfile, url: &str, system: bool| {
                    if !system {
                        if let Some(w) = crate::signin::open_chrome(p.storage(), url)? {
                            // The window stays open for the person after the
                            // sign-in; this process does not own it.
                            std::mem::forget(w);
                            return Ok(true);
                        }
                    }
                    Ok(pk_cli_auth::oauth::open_browser(url))
                }),
                forget: Box::new(move |storage: &StorageName| match hermetic {
                    true => Ok(false),
                    false => crate::signin::forget(storage),
                }),
                kept: Box::new(move || match hermetic {
                    true => Ok(Vec::new()),
                    false => crate::signin::kept(),
                }),
            },
            revoke_url: crate::google::REVOKE_URL.into(),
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

    /// Change the config as it is now and write it, as one step no other
    /// googlehealth comes between.
    pub fn update<T>(
        &self,
        change: impl FnOnce(&mut Config) -> Result<T, CliError>,
    ) -> Result<T, CliError> {
        self.store.update(change)
    }

    /// The profiles in the config as it is now.
    pub fn configured(&self) -> Result<Profiles, CliError> {
        Ok(self.store.load::<Config>()?.profiles)
    }

    /// The profile this command runs as: `--profile`, which must be given and
    /// configured (exit 2), before any Keychain read or request. There is no
    /// default. googlehealth has had profiles from its first release.
    pub fn stored(&self, cfg: &Config) -> Result<StoredProfile, CliError> {
        let given = self.profile.as_deref();
        require_profile(given, &cfg.profiles, BIN, EarlierSignIns::Never)
    }

    /// [`stored`](Self::stored) with its settings.
    pub fn profile(&self) -> Result<(StoredProfile, ProfileSettings), CliError> {
        let cfg = self.config()?;
        let p = self.stored(&cfg)?;
        let s = cfg.profiles.settings(p.name())?;
        Ok((p, s))
    }

    /// For a command that uses no one profile's sign-in: `--profile` is exit 2.
    pub fn no_profile(&self, command: &str) -> Result<(), CliError> {
        refuse_profile(self.profile.as_deref(), BIN, command)
    }

    /// `p` as the config has it now, whatever it was renamed to, and its
    /// settings; `None` once it was removed, also when a profile of the same
    /// name was added since.
    pub fn current(
        &self,
        p: &StoredProfile,
    ) -> Result<Option<(ProfileName, ProfileSettings)>, CliError> {
        let profiles = self.configured()?;
        let Ok(name) = profiles.holder(p) else {
            return Ok(None);
        };
        let s = profiles.settings(&name)?;
        Ok(Some((name, s)))
    }

    /// Change the settings a run as `user` keeps for `p`. Refused once the
    /// profile was removed, or signed in to another account: what the run
    /// read says nothing of that one.
    pub fn update_settings(
        &self,
        p: &StoredProfile,
        user: &str,
        change: impl FnOnce(&mut ProfileSettings),
    ) -> Result<(), CliError> {
        self.update(|cfg| {
            let name = cfg.profiles.holder(p)?;
            let mut s: ProfileSettings = cfg.profiles.settings(&name)?;
            if s.health_user_id.as_deref() != Some(user) {
                return Err(CliError::Auth(format!(
                    "profile {name} was signed out, or in to another Google account, while the \
                     command ran"
                ))
                .because(Reason::AccountMismatch));
            }
            change(&mut s);
            cfg.profiles.set_settings(&name, &s)
        })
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
        let secret = self.secrets.client_secret()?.ok_or_else(|| {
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
        p: &StoredProfile,
        s: &ProfileSettings,
        patient: Option<&str>,
    ) -> Result<String, CliError> {
        let p = p.name();
        let user = s.health_user_id.clone().ok_or_else(|| not_signed_in(p))?;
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
        p: &StoredProfile,
        user: &str,
    ) -> Result<Session<'a, BlockingTransport>, CliError> {
        let cfg = self.config()?;
        let client = self.client(&cfg)?;
        let tokens = self.secrets.tokens(p, user)?.ok_or_else(|| {
            CliError::Auth(format!("profile {}'s sign-in is not stored", p.name()))
                .because(Reason::NoCredential)
                .with_remedy(format!("`{BIN} auth login --profile {}`", p.name()))
        })?;
        Ok(self.session_of(t, &cfg, p, tokens, Some((user, client))))
    }

    /// A session over `tokens`. `renewal` names the stored sign-in they are
    /// of, and the client that renews it; `None` while they are not stored.
    pub fn session_of<'a>(
        &'a self,
        t: &'a BlockingTransport,
        cfg: &Config,
        p: &StoredProfile,
        tokens: TokenSet,
        renewal: Option<(&str, Client)>,
    ) -> Session<'a, BlockingTransport> {
        let renewal = renewal.map(|(user, client)| Renewal {
            store: &self.secrets,
            profiles: Box::new(|| self.configured()),
            user: user.to_string(),
            client,
        });
        Session::new(t, p.clone(), cfg.api_base().to_string(), tokens, renewal)
    }
}

/// A profile with no sign-in: exit 3, naming the command.
pub fn not_signed_in(p: &ProfileName) -> CliError {
    CliError::Auth(format!("profile {p} is not signed in"))
        .because(Reason::NoCredential)
        .with_remedy(format!("`{BIN} auth login --profile {p}`"))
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
