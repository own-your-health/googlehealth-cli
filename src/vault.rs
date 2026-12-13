//! Where secrets are kept, the one seam that knows: the CLI's vault
//! (`pk_cli_auth::vault`: one Keychain item holding its key, and an
//! encrypted file per entry) and the lock held around every write and
//! removal of a sign-in.
//!
//! Entries:
//! - [`CLIENT_SECRET`]: the OAuth client's secret (`auth set-client`).
//! - `<storage name>/google-health/<healthUserId>`: a sign-in's
//!   `pk_cli_auth::oauth::TokenSet`, as JSON. The profile's storage name is
//!   what a rename leaves alone.

use std::sync::Arc;

use pk_cli_auth::oauth::TokenSet;
use pk_cli_auth::profile::{remove_vault_leftover, vault_leftovers};
use pk_cli_auth::refresh_lock::RefreshLock;
use pk_cli_auth::vault::{Held, KeyState, Vault, KEY_UNUSABLE};
use pk_cli_config::profile::leftovers::{Leftover, Leftovers, LeftoversArgs};
use pk_cli_config::profile::StoredProfile;
use pk_cli_core::{CliError, Reason};
use pk_cli_secrets::Secret;

use crate::health::BIN;

/// The vault entry holding the OAuth client's secret. It belongs to no
/// profile: `profiles leftovers` passes over a name that starts with `_`.
pub const CLIENT_SECRET: &str = "_client/secret";

/// The organization part of a sign-in's entry name.
pub const ORG: &str = "google-health";

/// A sign-in's entry after the storage name, and its account as `patients
/// list` names it (`google-health/<user>`), never the token.
pub fn entry_account(user: &str) -> String {
    format!("{ORG}/{user}")
}

/// The vault entry of `profile`'s sign-in as Google user `user`.
pub fn entry(profile: &StoredProfile, user: &str) -> String {
    profile.storage().entry(&entry_account(user))
}

/// The sign-ins and the client's secret. A clone is the same store.
#[derive(Clone)]
pub struct Store {
    pub vault: Arc<Vault>,
    /// Held around every write and removal of a sign-in.
    pub lock: Arc<RefreshLock>,
}

impl Store {
    pub fn new(vault: Vault, lock: RefreshLock) -> Store {
        Store {
            vault: Arc::new(vault),
            lock: Arc::new(lock),
        }
    }

    /// `profile`'s stored sign-in as `user`. An entry that can never be read is
    /// [`Held::Lost`], with the command that replaces it and nothing of what it
    /// holds. A keychain that did not give the key is an error: the entry is
    /// fine, and the same command works later.
    pub fn held(&self, profile: &StoredProfile, user: &str) -> Result<Held<TokenSet>, CliError> {
        let held = self.vault.held_json(&entry(profile, user))?;
        Ok(held.map_lost(|e| match e.reason() {
            Some(KEY_UNUSABLE) => lost_key(e),
            _ => CliError::Auth(format!(
                "the sign-in stored for profile {} does not read",
                profile.name()
            ))
            .because(Reason::CredentialUnreadable)
            .with_remedy(format!(
                "sign in again with `{BIN} auth login --profile {}`; the new sign-in replaces it",
                profile.name()
            )),
        }))
    }

    /// [`held`](Self::held), with a lost entry as an error: treating it as
    /// absent would read as an unexplained logout.
    pub fn tokens(
        &self,
        profile: &StoredProfile,
        user: &str,
    ) -> Result<Option<TokenSet>, CliError> {
        self.held(profile, user)?.into_result()
    }

    /// Store a sign-in. The caller holds the lock.
    pub fn put(
        &self,
        profile: &StoredProfile,
        user: &str,
        tokens: &TokenSet,
    ) -> Result<(), CliError> {
        self.vault
            .put_json(&entry(profile, user), tokens)
            .map_err(lost_key)
    }

    /// Whether a sign-in is stored. Reads no Keychain item.
    pub fn contains(&self, profile: &StoredProfile, user: &str) -> Result<bool, CliError> {
        self.vault.contains(&entry(profile, user))
    }

    pub fn client_secret(&self) -> Result<Option<Secret>, CliError> {
        self.vault.get(CLIENT_SECRET).map_err(|e| match e.reason() {
            Some(KEY_UNUSABLE) => lost_key(e),
            _ if e.key_not_given() => e,
            _ => e.with_remedy(format!(
                "`{BIN} auth set-client --json-stdin < client_secret.json` replaces it"
            )),
        })
    }

    pub fn put_client_secret(&self, secret: &Secret) -> Result<(), CliError> {
        let put = || self.vault.put(CLIENT_SECRET, secret).map_err(lost_key);
        self.lock.hold(put)
    }

    /// Whether the keychain gives the vault's key, asked before a secret is
    /// read or a browser opens: without it nothing could be stored.
    pub fn key_ready(&self) -> Result<(), CliError> {
        self.vault.before_signin().map_err(lost_key)
    }

    /// Read the vault's key before a removal. A key that is lost stops
    /// nothing; one the keychain did not give is an error, with everything
    /// still in place.
    pub fn read_key(&self) -> Result<KeyState, CliError> {
        self.vault.read_key()
    }

    /// Delete what the vault has for `profile`, and how many entries went:
    /// the sign-in as `user`, by its name, which needs no key; and any other
    /// entry under the storage name (a sign-in that v0.1.0 left unfinished),
    /// which is found with the key. With the key lost the first goes all the
    /// same. The caller holds the lock and has asked
    /// [`read_key`](Self::read_key).
    pub fn delete(&self, profile: &StoredProfile, user: Option<&str>) -> Result<usize, CliError> {
        let mut n = 0;
        if let Some(user) = user {
            let named = entry_account(user);
            n += self
                .vault
                .remove_entries(profile.storage(), &[named.as_str()])?;
        }
        if matches!(self.vault.read_key()?, KeyState::Read) {
            n += self.vault.remove_owned(profile)?.removed;
        }
        Ok(n)
    }

    /// Delete what a sign-in of `profile` as `user` replaces: the one as `former`,
    /// the account its settings had, and what v0.1.0 left unfinished. Any other
    /// entry under the storage name is another `--config`'s, whose profile of the
    /// same name v0.1.0 stored there too, and stays.
    pub fn delete_replaced(
        &self,
        profile: &StoredProfile,
        user: &str,
        former: Option<&str>,
    ) -> Result<usize, CliError> {
        let mut n = 0;
        if let Some(former) = former.filter(|f| *f != user) {
            let named = entry_account(former);
            n += self
                .vault
                .remove_entries(profile.storage(), &[named.as_str()])?;
        }
        let unfinished = entry_account("_pending-");
        let gone = self
            .vault
            .remove_profile_except(profile.storage(), |e| !e.starts_with(&unfinished))?;
        Ok(n + gone.removed)
    }

    /// The vault's part of `profiles leftovers`.
    pub fn leftovers(&self, args: &LeftoversArgs, found: &mut Leftovers) -> Result<(), CliError> {
        vault_leftovers(&self.vault, args, &[], found).map_err(lost_key)
    }

    /// The removal of a leftover needs the key: lost or not given, nothing of
    /// it goes.
    pub fn leftover_key(&self) -> Result<(), CliError> {
        match self.vault.read_key()? {
            KeyState::Lost(e) => Err(lost_key(e)),
            KeyState::NoEntries | KeyState::Read => Ok(()),
        }
    }

    /// Delete the entries counted in `left`, which no profile has.
    pub fn remove_leftover(&self, left: &Leftover) -> Result<(), CliError> {
        let removed = self
            .lock
            .forget(|| remove_vault_leftover(&self.vault, left));
        removed.map(drop).map_err(lost_key)
    }

    /// Remove every entry and the vault's key, for every `--config` (`auth
    /// reset`), and how many entries went. Through the lock, so a renewal that
    /// is finishing cannot put its sign-in back.
    pub fn clear(&self) -> Result<usize, CliError> {
        self.lock.forget(|| self.vault.clear())
    }
}

/// The error of a lost key, naming googlehealth's own way out.
pub fn lost_key(e: CliError) -> CliError {
    match e.reason() {
        Some(KEY_UNUSABLE) => e.with_remedy(format!(
            "`{BIN} auth reset` removes every sign-in, the OAuth client's secret and the key, for \
             every --config; then `{BIN} auth set-client` and sign in again"
        )),
        _ => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pk_cli_auth::vault::{MemoryKeys, Refusal};
    use pk_cli_config::profile::{ProfileName, Profiles};

    /// A profile v0.1.0 added: its storage name is its name.
    fn p(name: &str) -> StoredProfile {
        let all: Profiles = serde_json::from_str(&format!(r#"{{"{name}":{{}}}}"#)).unwrap();
        all.stored(&ProfileName::parse(name).unwrap()).unwrap()
    }

    fn store(dir: &std::path::Path, keys: &Arc<MemoryKeys>) -> Store {
        Store::new(
            Vault::new(keys.clone(), dir.join("vault")),
            RefreshLock::at(dir.join("refresh.lock")),
        )
    }

    fn tokens() -> TokenSet {
        serde_json::from_value(serde_json::json!({
            "access_token": "synthetic-access",
            "token_type": "Bearer",
            "refresh_token": "synthetic-refresh",
            "obtained_at": 1
        }))
        .unwrap()
    }

    #[test]
    fn tokens_round_trip_and_a_bad_entry_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let v = store(dir.path(), &Arc::new(MemoryKeys::new()));
        assert!(v.tokens(&p("adult1"), "u1").unwrap().is_none());
        v.put(&p("adult1"), "u1", &tokens()).unwrap();
        let back = v.tokens(&p("adult1"), "u1").unwrap().unwrap();
        assert_eq!(back.access_token, "synthetic-access");
        v.vault
            .put("adult1/google-health/u2", &Secret::new("{nope"))
            .unwrap();
        let e = v.tokens(&p("adult1"), "u2").unwrap_err();
        assert_eq!(e.exit_code(), 3);
        assert!(!e.to_string().contains("nope"));
        assert!(e.remedy().unwrap().contains("auth login --profile adult1"));
    }

    /// Entries: a sign-in, one v0.1.0 left unfinished, another profile's whose
    /// name starts the same, and the client's secret.
    fn filled(v: &Store) {
        v.put(&p("adult1"), "u1", &tokens()).unwrap();
        v.put(&p("adult1"), "_pending-7", &tokens()).unwrap();
        v.put(&p("adult10"), "u2", &tokens()).unwrap();
        v.put_client_secret(&Secret::new("x")).unwrap();
    }

    #[test]
    fn deleting_a_profile_leaves_the_others_and_the_client() {
        let dir = tempfile::tempdir().unwrap();
        let v = store(dir.path(), &Arc::new(MemoryKeys::new()));
        filled(&v);
        let one = p("adult1");
        assert_eq!(v.delete_replaced(&one, "u1", Some("u1")).unwrap(), 1);
        assert!(v.contains(&one, "u1").unwrap());
        v.put(&one, "u3", &tokens()).unwrap();
        assert_eq!(v.delete_replaced(&one, "u3", None).unwrap(), 0);
        assert!(v.contains(&one, "u1").unwrap(), "another config's");
        assert_eq!(v.delete_replaced(&one, "u1", Some("u3")).unwrap(), 1);
        assert_eq!(v.delete(&p("adult1"), Some("u1")).unwrap(), 1);
        assert_eq!(
            v.vault.names().unwrap(),
            [CLIENT_SECRET, "adult10/google-health/u2"]
        );
    }

    /// A key the keychain does not give deletes nothing beyond what needs no
    /// key, and a lost one stops neither the named sign-in's removal nor
    /// `auth reset`, which every lost-key error names.
    #[test]
    fn a_lost_key_still_lets_the_sign_in_go() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(MemoryKeys::new());
        filled(&store(dir.path(), &keys));
        for how in Refusal::ALL {
            keys.refuse(how);
            let v = store(dir.path(), &keys);
            for e in [
                v.read_key().map(drop).unwrap_err(),
                v.key_ready().unwrap_err(),
                v.held(&p("adult1"), "u1").map(drop).unwrap_err(),
                v.client_secret().map(drop).unwrap_err(),
            ] {
                assert!(e.key_not_given(), "{e}");
                let remedy = e.remedy().unwrap_or_default();
                assert!(!remedy.contains("auth reset") && !remedy.contains("set-client"));
            }
        }
        keys.reconnect();
        keys.forget();
        let v = store(dir.path(), &keys);
        for e in [
            v.key_ready().unwrap_err(),
            v.tokens(&p("adult1"), "u1").unwrap_err(),
            v.client_secret().map(drop).unwrap_err(),
            v.leftover_key().unwrap_err(),
        ] {
            assert!(e.remedy().unwrap().contains("auth reset"), "{e}");
        }
        assert_eq!(v.delete(&p("adult1"), Some("u1")).unwrap(), 1);
        assert!(!v.contains(&p("adult1"), "u1").unwrap());
        assert_eq!(v.clear().unwrap(), 3);
        assert!(v.key_ready().is_ok());
    }
}
