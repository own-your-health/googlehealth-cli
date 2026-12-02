//! `googlehealth profiles list|add|remove`: the logins this install signs
//! in as, one per Google account.

use pk_cli_config::profile::ProfileName;
use pk_cli_core::{confirm, output, CliError};
use serde_json::json;

use super::{to_json, Ctx, BIN};
use crate::cli::ProfilesCmd;
use crate::config::ProfileSettings;

pub fn run(ctx: &Ctx, cmd: &ProfilesCmd) -> Result<(), CliError> {
    match cmd {
        ProfilesCmd::List => list(ctx),
        ProfilesCmd::Add { name } => add(ctx, name),
        ProfilesCmd::Remove { name, force } => remove(ctx, name, *force),
    }
}

fn list(ctx: &Ctx) -> Result<(), CliError> {
    let cfg = ctx.config()?;
    let list = cfg.profiles.list();
    if ctx.json() {
        output::json(&to_json(&list)?);
        return Ok(());
    }
    if list.profiles.is_empty() {
        println!("No profiles: `{BIN} profiles add <NAME>`, one per Google account");
        return Ok(());
    }
    let mut rows = Vec::new();
    for name in cfg.profiles.names() {
        let s: ProfileSettings = cfg.profiles.settings(name)?;
        rows.push(json!({
            "profile": name.as_str(),
            "signed_in": s.health_user_id.is_some(),
            "label": s.label.unwrap_or_default(),
            "last_export_until": s.last_export_until.unwrap_or_default(),
        }));
    }
    output::table(&rows);
    Ok(())
}

fn add(ctx: &Ctx, name: &str) -> Result<(), CliError> {
    let name = ProfileName::parse(name)?;
    let mut cfg = ctx.config()?;
    let added = cfg.profiles.add(name.clone());
    if added {
        ctx.store.save(&cfg)?;
    }
    output::emit(
        ctx.json(),
        "profile-add",
        json!({ "profile": name.as_str(), "added": added }),
        |_| {
            if added {
                println!("Added profile {name}. Sign in: `{BIN} auth login --profile {name}`");
            } else {
                println!("Profile {name} is already configured");
            }
        },
    );
    Ok(())
}

/// The profile's sign-in, its browser profile, then the profile. Asks
/// first unless `--force`; exit 6 when it cannot ask.
fn remove(ctx: &Ctx, name: &str, force: bool) -> Result<(), CliError> {
    let name = ProfileName::parse(name)?;
    let cfg = ctx.config()?;
    if !cfg.profiles.contains(&name) {
        return Err(CliError::NotFound(format!("no profile `{name}`"))
            .with_remedy(format!("`{BIN} profiles list` shows the configured ones")));
    }
    confirm::gate(
        &ctx.common,
        force,
        &format!("Remove profile {name}, its sign-in and its browser profile?"),
    )?;
    let deleted = ctx
        .lock
        .forget(|| crate::vault::delete_profile(ctx.vault.as_ref(), &name))?;
    let browser = (ctx.forget_browser)(&name)?;
    let mut cfg = ctx.config()?;
    cfg.profiles.remove(&name);
    ctx.store.save(&cfg)?;
    output::emit(
        ctx.json(),
        "profile-remove",
        json!({
            "profile": name.as_str(),
            "sign_ins_deleted": deleted,
            "browser_profile_removed": browser,
        }),
        |_| {
            println!(
                "Removed profile {name}: {deleted} sign-in{} deleted{}",
                if deleted == 1 { "" } else { "s" },
                if browser {
                    ", browser profile removed"
                } else {
                    ""
                }
            )
        },
    );
    Ok(())
}
