//! Where secrets are kept: the CLI's one-key vault in the binary
//! (`pk_cli_auth::vault`: one Keychain item holding its key, and an
//! encrypted file per entry), an in-memory map in the tests.
//!
//! Entries:
//! - [`CLIENT_SECRET`]: the OAuth client's secret (`auth set-client --stdin`).
//! - `<profile>/google-health/<healthUserId>`: a sign-in's
//!   `pk_cli_auth::oauth::TokenSet`, as JSON.

use std::collections::HashMap;
use std::sync::Mutex;

use pk_cli_auth::oauth::TokenSet;
use pk_cli_config::profile::ProfileName;
use pk_cli_core::{CliError, Reason};
use pk_cli_secrets::Secret;

/// The vault entry holding the OAuth client's secret.
pub const CLIENT_SECRET: &str = "_client/secret";

/// The organization part of a sign-in's entry name.
pub const ORG: &str = "google-health";

pub trait Vault: Send + Sync {
    fn read(&self, name: &str) -> Result<Option<Secret>, CliError>;
    fn write(&self, name: &str, value: &Secret) -> Result<(), CliError>;
    /// `true` when something was removed.
    fn delete(&self, name: &str) -> Result<bool, CliError>;
    /// The names of every entry, without reading the key when there are
    /// none.
    fn names(&self) -> Result<Vec<String>, CliError>;
}

impl Vault for pk_cli_auth::vault::Vault {
    fn read(&self, name: &str) -> Result<Option<Secret>, CliError> {
        self.get(name)
    }
    fn write(&self, name: &str, value: &Secret) -> Result<(), CliError> {
        self.put(name, value)
    }
    fn delete(&self, name: &str) -> Result<bool, CliError> {
        pk_cli_auth::vault::Vault::delete(self, name)
    }
    fn names(&self) -> Result<Vec<String>, CliError> {
        pk_cli_auth::vault::Vault::names(self)
    }
}

/// The vault entry of `profile`'s sign-in as Google user `user`.
pub fn entry(profile: &ProfileName, user: &str) -> String {
    format!("{profile}/{ORG}/{user}")
}

/// A sign-in's account as `patients list` names it (`google-health/<user>`),
/// never the token.
pub fn entry_account(user: &str) -> String {
    format!("{ORG}/{user}")
}

/// The prefix every entry of `profile` starts with.
pub fn prefix(profile: &ProfileName) -> String {
    format!("{profile}/")
}

/// `profile`'s stored sign-in as `user`. A present entry that does not
/// read is an error, never `None`: treating it as absent would read as an
/// unexplained logout.
pub fn load_tokens(
    vault: &dyn Vault,
    profile: &ProfileName,
    user: &str,
) -> Result<Option<TokenSet>, CliError> {
    let Some(text) = vault.read(&entry(profile, user))? else {
        return Ok(None);
    };
    serde_json::from_str(text.expose()).map(Some).map_err(|_| {
        CliError::Auth("the stored sign-in does not read".into())
            .because(Reason::CredentialUnreadable)
            .with_remedy(format!(
                "sign in again with `googlehealth auth login --profile {profile}`; the new \
                 sign-in replaces it"
            ))
    })
}

pub fn save_tokens(
    vault: &dyn Vault,
    profile: &ProfileName,
    user: &str,
    tokens: &TokenSet,
) -> Result<(), CliError> {
    let text = serde_json::to_string(tokens)
        .map_err(|_| CliError::Other("a sign-in did not serialize".into()))?;
    vault.write(&entry(profile, user), &Secret::new(text))
}

/// Remove every entry of `profile`; how many there were.
pub fn delete_profile(vault: &dyn Vault, profile: &ProfileName) -> Result<usize, CliError> {
    let p = prefix(profile);
    let mut n = 0;
    for name in vault.names()? {
        if name.starts_with(&p) {
            n += usize::from(vault.delete(&name)?);
        }
    }
    Ok(n)
}

/// An in-memory vault for tests.
#[derive(Default)]
pub struct MemoryVault {
    items: Mutex<HashMap<String, String>>,
}

impl MemoryVault {
    fn items(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.items.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn len(&self) -> usize {
        self.items().len()
    }

    pub fn is_empty(&self) -> bool {
        self.items().is_empty()
    }
}

impl Vault for MemoryVault {
    fn read(&self, name: &str) -> Result<Option<Secret>, CliError> {
        Ok(self.items().get(name).map(|v| Secret::new(v.clone())))
    }
    fn write(&self, name: &str, value: &Secret) -> Result<(), CliError> {
        self.items().insert(name.into(), value.expose().to_string());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<bool, CliError> {
        Ok(self.items().remove(name).is_some())
    }
    fn names(&self) -> Result<Vec<String>, CliError> {
        let mut v: Vec<String> = self.items().keys().cloned().collect();
        v.sort();
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str) -> ProfileName {
        ProfileName::parse(name).unwrap()
    }

    #[test]
    fn tokens_round_trip_and_a_bad_entry_is_an_error() {
        let v = MemoryVault::default();
        assert!(load_tokens(&v, &p("adult1"), "u1").unwrap().is_none());
        let t: TokenSet = serde_json::from_value(serde_json::json!({
            "access_token": "synthetic-access",
            "token_type": "Bearer",
            "refresh_token": "synthetic-refresh",
            "obtained_at": 1
        }))
        .unwrap();
        save_tokens(&v, &p("adult1"), "u1", &t).unwrap();
        let back = load_tokens(&v, &p("adult1"), "u1").unwrap().unwrap();
        assert_eq!(back.access_token, "synthetic-access");
        v.write("adult1/google-health/u2", &Secret::new("{nope"))
            .unwrap();
        let e = load_tokens(&v, &p("adult1"), "u2").unwrap_err();
        assert_eq!(e.exit_code(), 3);
        assert!(!e.to_string().contains("nope"));
    }

    #[test]
    fn deleting_a_profile_leaves_the_others_and_the_client() {
        let v = MemoryVault::default();
        for n in [
            "adult1/google-health/u1",
            "adult10/google-health/u2",
            CLIENT_SECRET,
        ] {
            v.write(n, &Secret::new("x")).unwrap();
        }
        assert_eq!(delete_profile(&v, &p("adult1")).unwrap(), 1);
        assert_eq!(v.len(), 2);
    }
}
