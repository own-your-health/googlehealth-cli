//! `googlehealth profiles`: the logins this install signs in as, one per
//! Google account. The commands are cli-common's; this is what googlehealth
//! keeps for a profile beside its config entry, which holds its settings: the
//! sign-in in the vault and the browser profile, under its storage name.

use std::cell::Cell;

use pk_cli_auth::sign_out::SignOut;
use pk_cli_config::profile::command::{
    run_without_adopt, update_in, Change, DropEntry, ProfileHost, ProfilesWithoutAdopt,
};
use pk_cli_config::profile::leftovers::{Leftover, Leftovers, LeftoversArgs};
use pk_cli_config::profile::{Profiles, StoredProfile};
use pk_cli_core::{output, CliError};
use serde_json::{json, Value};

use super::auth::same_sign_in;
use super::{Ctx, BIN};
use crate::config::{Config, ProfileSettings};
use crate::google;

pub fn run(ctx: &Ctx, cmd: &ProfilesWithoutAdopt) -> Result<(), CliError> {
    match cmd {
        ProfilesWithoutAdopt::List if !ctx.json() => {
            let rows = table(ctx)?;
            if rows.is_empty() {
                return run_without_adopt(cmd, &Host(ctx), &ctx.common);
            }
            output::table(&rows);
            Ok(())
        }
        _ => run_without_adopt(cmd, &Host(ctx), &ctx.common),
    }
}

/// `profiles list` at a terminal: each profile with its sign-in and where its
/// last export ended. `--json` is the family's profile-list/v1. Reads no
/// Keychain item.
pub fn table(ctx: &Ctx) -> Result<Vec<Value>, CliError> {
    let profiles = ctx.configured()?;
    let mut rows = Vec::new();
    for name in profiles.names() {
        let s: ProfileSettings = profiles.settings(name)?;
        let p = profiles.stored(name)?;
        let signed_in = match &s.health_user_id {
            Some(user) => ctx.secrets.contains(&p, user)?,
            None => false,
        };
        rows.push(json!({
            "profile": name.as_str(),
            "signed_in": signed_in,
            "label": s.label.unwrap_or_default(),
            "last_export_until": s.last_export_until.unwrap_or_default(),
        }));
    }
    Ok(rows)
}

/// What cli-common's `profiles` commands ask of googlehealth.
pub struct Host<'a>(pub &'a Ctx);

impl ProfileHost for Host<'_> {
    type Help = crate::cli::Help;
    fn bin(&self) -> &str {
        BIN
    }
    fn load(&self) -> Result<Profiles, CliError> {
        self.0.configured()
    }
    fn save(&self, profiles: &Profiles) -> Result<(), CliError> {
        self.update(&mut |now| {
            *now = profiles.clone();
            Ok(())
        })
    }
    fn update(&self, change: Change<'_>) -> Result<(), CliError> {
        update_in(&self.0.store, |c: &mut Config| &mut c.profiles, change)
    }
    /// Refused while Chrome is open on the browser profile or the keychain
    /// does not give the vault's key, with everything in place.
    fn remove_data(&self, gone: &StoredProfile, drop_entry: DropEntry<'_>) -> Result<(), CliError> {
        let ctx = self.0;
        let removed = Cell::new(0);
        SignOut {
            lock: &ctx.secrets.lock,
            read: &|| ctx.secrets.read_key().map(|_| Vec::new()),
            delete: &|| {
                let user = ctx.current(gone)?.and_then(|(_, s)| s.health_user_id);
                let n = ctx.secrets.delete(gone, user.as_deref())?;
                removed.set(removed.get() + n);
                Ok(n > 0)
            },
            same: &same_sign_in,
            end: &|_| true,
        }
        .remove(Some(&|| (ctx.browser.forget)(gone.storage())), drop_entry)?;
        if removed.get() > 0 {
            still_allowed(ctx);
        }
        Ok(())
    }
    fn leftovers(&self, args: &LeftoversArgs, found: &mut Leftovers) -> Result<(), CliError> {
        self.0.secrets.leftovers(args, found)?;
        for storage in (self.0.browser.kept)()? {
            found.browser_profile(storage);
        }
        Ok(())
    }
    /// The steps that can refuse come first, with everything then left in
    /// place: the keychain, then the browser profile (a Chrome open on it).
    fn remove_leftover(&self, left: &Leftover) -> Result<(), CliError> {
        let ctx = self.0;
        if left.entries > 0 {
            ctx.secrets.leftover_key()?;
        }
        (ctx.browser.forget)(&left.storage_name)?;
        ctx.secrets.remove_leftover(left)?;
        if left.entries > 0 {
            still_allowed(ctx);
        }
        Ok(())
    }
}

/// A removal tells Google nothing: what it granted stays listed there.
fn still_allowed(ctx: &Ctx) {
    ctx.note(format!(
        "Google was not told: googlehealth's access stays listed for that Google account until it is \
         removed at {}",
        google::CONNECTIONS_URL
    ));
}
