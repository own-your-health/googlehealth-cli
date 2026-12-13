//! `googlehealth auth login|status|logout|set-client|key|reset`.

use std::cell::Cell;
use std::io::Read;
use std::time::Duration;

use pk_cli_auth::oauth::{AuthorizationCodeFlow, OAuthClient, TokenSet};
use pk_cli_auth::profile::browser_signin;
use pk_cli_auth::sign_out::SignOut;
use pk_cli_auth::vault::KEY_UNUSABLE;
use pk_cli_config::profile::leftovers::{Leftovers, LeftoversArgs};
use pk_cli_config::profile::StoredProfile;
use pk_cli_core::{block_on, confirm, output, CliError, Reason};
use pk_cli_secrets::Secret;
use serde_json::{json, Value};

use super::{not_signed_in, transport, Ctx, BIN};
use crate::cli::{AuthCmd, LoginArgs, LogoutArgs, SetClientArgs, StatusArgs};
use crate::config::{Config, ProfileSettings};
use crate::google;
use crate::health::{now, Client};
use crate::vault::lost_key;

pub fn run(ctx: &Ctx, cmd: &AuthCmd) -> Result<(), CliError> {
    match cmd {
        AuthCmd::Login(a) => login(ctx, a),
        AuthCmd::Status(a) => status(ctx, a),
        AuthCmd::Logout(a) => logout(ctx, a),
        AuthCmd::SetClient(a) => set_client(ctx, a),
        AuthCmd::Key(a) => key(ctx, a),
        AuthCmd::Reset { force } => reset(ctx, *force),
    }
}

/// `auth key`: a lost key names `auth reset`, as every other read of the
/// vault does.
fn key(ctx: &Ctx, a: &pk_cli_auth::key::KeyArgs) -> Result<(), CliError> {
    let check = ctx.secrets.vault.check_key(a)?;
    let lost = check
        .failure()
        .filter(|f| f.reason() == Some(KEY_UNUSABLE))
        .map(|f| lost_key(f.clone()));
    let code = match lost {
        None => check.emit(ctx.json()),
        Some(e) => {
            if ctx.json() {
                let mut dto = check.to_json();
                dto["error"] = e.to_json()["error"].clone();
                output::json(&dto);
            } else {
                check.render();
            }
            output::fail(&e, false)
        }
    };
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// What a sign-in got from Google, before anything of it is stored.
struct Granted {
    tokens: TokenSet,
    /// The short names of the scopes allowed.
    scopes: Vec<String>,
    /// The account's healthUserId.
    user: String,
}

fn login(ctx: &Ctx, a: &LoginArgs) -> Result<(), CliError> {
    if a.timeout == 0 {
        return Err(CliError::Usage(
            "--timeout must be at least 1 minute".into(),
        ));
    }
    if let Some(h) = &a.login_hint {
        if !h.contains('@') || h.chars().any(char::is_whitespace) {
            return Err(CliError::Usage(
                "--login-hint takes an email address".into(),
            ));
        }
    }
    let cfg = ctx.config()?;
    let p = ctx.stored(&cfg)?;
    ctx.client_id(&cfg)?;
    // Before a browser opens: without the vault's key the sign-in could not be
    // stored.
    ctx.secrets.key_ready()?;
    let client = ctx.client(&cfg)?;
    let (got, label) = browser_signin(
        &ctx.secrets.lock,
        || ctx.configured(),
        &p,
        || ask_google(ctx, a, &cfg, &p, &client),
        |_, got| keep(ctx, &p, a.label.as_deref(), got),
        |storage| (ctx.browser.forget)(storage),
    )?;
    let missing: Vec<&str> = google::SCOPES
        .iter()
        .map(|s| s.name)
        .filter(|n| !got.scopes.iter().any(|g| g == n))
        .collect();
    output::emit(
        ctx.json(),
        "auth-login",
        json!({
            "profile": p.name().as_str(),
            "health_user_id": got.user,
            "label": label,
            "scopes": got.scopes,
            "not_granted": missing,
            "expires_at": got.tokens.expires_at_rfc3339(),
        }),
        |v| {
            println!(
                "Signed in profile {} (Google health user {}).",
                p.name(),
                got.user
            );
            if let Some(m) = v["not_granted"].as_array().filter(|m| !m.is_empty()) {
                let names: Vec<&str> = m.iter().filter_map(Value::as_str).collect();
                println!(
                    "Not granted, so not exported: {}. Sign in again to allow them.",
                    names.join(", ")
                );
            }
        },
    );
    Ok(())
}

/// Google's consent page, and the account and the categories it answers with.
fn ask_google(
    ctx: &Ctx,
    a: &LoginArgs,
    cfg: &Config,
    p: &StoredProfile,
    client: &Client,
) -> Result<Granted, CliError> {
    let mut flow = AuthorizationCodeFlow::new(BIN, cfg.authorize_url(), client.id.clone())
        .scope(google::scope_string())
        // A refresh token, and Google's page shown even for an account that
        // granted before, so a person can change what they allow.
        .param("access_type", "offline")
        .param("prompt", "consent");
    if let Some(h) = &a.login_hint {
        flow = flow.param("login_hint", h.clone());
    }
    let pending = flow.start()?;
    let opened = if a.no_browser {
        false
    } else {
        (ctx.browser.open)(p, pending.url(), a.system_browser)?
    };
    if opened {
        ctx.note(format!(
            "Sign in to Google in the window that opened and allow googlehealth to read the \
             health data. Waiting up to {} minutes.",
            a.timeout
        ));
    } else {
        // The address carries no secret: PKCE keeps the code useless to
        // anyone but this process.
        eprintln!("Open this address to sign in:\n{}", pending.url());
    }
    let code = pending.wait_for_code_with(Duration::from_secs(a.timeout * 60), |reason| {
        eprintln!("{reason}. Still waiting; press Ctrl-C to start again.")
    })?;
    let t = transport()?;
    let oauth_client = OAuthClient::new(&t, BIN, env!("CARGO_PKG_VERSION"));
    let answer = block_on(oauth_client.token(
        &client.token_url,
        &client.auth(),
        &pending.token_request(&code),
    ))?;
    let tokens = TokenSet::from_response(answer, now(), None);
    if tokens.refresh_token.is_none() {
        return Err(CliError::Upstream(
            "Google gave no refresh token, so the sign-in would last an hour".into(),
        )
        .with_remedy(format!(
            "remove googlehealth's access at {} and run \
             `{BIN} auth login --profile {}` again",
            google::CONNECTIONS_URL,
            p.name()
        )));
    }
    let scopes: Vec<String> = google::granted(tokens.scope.as_deref().unwrap_or_default())
        .into_iter()
        .map(str::to_string)
        .collect();
    if scopes.is_empty() {
        return Err(CliError::Auth(
            "Google's page granted none of the health categories googlehealth reads".into(),
        )
        .because(Reason::Forbidden)
        .with_remedy(format!(
            "run `{BIN} auth login --profile {}` again and tick the categories on Google's page",
            p.name()
        )));
    }
    // The account's healthUserId names the sign-in's entry.
    let identity = ctx
        .session_of(&t, cfg, p, tokens.clone(), None)
        .identity()?;
    let user = identity["healthUserId"]
        .as_str()
        .filter(|u| {
            !u.is_empty()
                && u.len() <= 63
                && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        .ok_or_else(|| CliError::Upstream("Google's identity answer has no healthUserId".into()))?
        .to_string();
    Ok(Granted {
        tokens,
        scopes,
        user,
    })
}

/// Store a sign-in and the profile's settings, with the refresh lock held and
/// the profile still there. The sign-in of another account it replaces goes.
fn keep(
    ctx: &Ctx,
    p: &StoredProfile,
    label: Option<&str>,
    got: Granted,
) -> Result<(Granted, Option<String>), CliError> {
    let Granted {
        tokens,
        scopes,
        user,
    } = &got;
    let kept = ctx.secrets.put(p, user, tokens).and_then(|()| {
        ctx.update(|cfg| {
            let name = cfg.profiles.holder(p)?;
            let before: ProfileSettings = cfg.profiles.settings(&name)?;
            let mut s = before.clone();
            s.health_user_id = Some(user.clone());
            s.label = label.map(str::to_string).or(s.label);
            s.scopes = scopes.clone();
            let changed_account = before.health_user_id.as_deref() != Some(user.as_str());
            if changed_account {
                // What Google refused the last account says nothing of this one.
                s.denied.clear();
            }
            // A category granted now that was not before is missing from past
            // exports: the next default export reads the last year again.
            if changed_account || scopes.iter().any(|g| !before.scopes.contains(g)) {
                s.last_export_until = None;
            }
            cfg.profiles.set_settings(&name, &s)?;
            Ok((before, s.label))
        })
    });
    // A revocation would end every sign-in of this Google account with this
    // Cloud project, another profile's or the one stored before too, so a
    // sign-in that is not kept is named, not revoked.
    let (before, label) = kept.map_err(|e| {
        e.with_note(format_args!(
            "Google did allow googlehealth; that stays listed at {} until it is removed there",
            google::CONNECTIONS_URL
        ))
    })?;
    let former = before.health_user_id.as_deref();
    ctx.secrets.delete_replaced(p, user, former)?;
    if former.is_some_and(|old| old != user) {
        ctx.note(format!(
            "note: profile {} was signed in to another Google account; that sign-in is removed",
            p.name()
        ));
    }
    Ok((got, label))
}

fn status(ctx: &Ctx, a: &StatusArgs) -> Result<(), CliError> {
    let cfg = ctx.config()?;
    let (p, s) = ctx.profile()?;
    // Whether it is stored: the vault can have been reset. Reads no key.
    let stored = match &s.health_user_id {
        Some(user) => ctx.secrets.contains(&p, user)?,
        None => false,
    };
    let mut v = json!({
        "required": true,
        "method": "browser-session",
        "profile": p.name().as_str(),
        "authenticated": stored,
        "account": s.health_user_id,
        "label": s.label,
        "scopes": s.scopes,
        "client_configured": cfg.client_id.is_some(),
        "browser_profile": crate::signin::profile_dir(p.storage()).map(|d| d.exists()).unwrap_or(false),
    });
    let mut code = 0;
    if a.check {
        match check(ctx, &p, s.health_user_id.as_deref()) {
            Ok(expires) => {
                v["session_valid"] = true.into();
                v["credential_in_keychain"] = true.into();
                v["verified"] = true.into();
                v["expires_at"] = expires.into();
            }
            // The keychain did not give the key: that says nothing of the
            // sign-in.
            Err(e) if e.key_not_given() => return Err(e),
            Err(e) => {
                v["session_valid"] = false.into();
                v["authenticated"] = false.into();
                v["error"] = e.to_json()["error"].clone();
                code = e.exit_code();
            }
        }
    }
    output::emit(ctx.json(), "auth-status", v, |v| {
        let p = p.name();
        let who = v["account"].as_str().unwrap_or("-");
        if v["authenticated"] == true {
            println!("Profile {p}: signed in (Google health user {who})");
        } else if let Some(m) = v["error"]["message"].as_str() {
            println!("Profile {p}: not usable: {m}");
        } else {
            println!("Profile {p}: not signed in (`{BIN} auth login --profile {p}`)");
        }
        if v["client_configured"] != true {
            println!("No OAuth client is configured (`{BIN} registration`).");
        }
    });
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Renew if due and read the identity: proof the sign-in works.
fn check(ctx: &Ctx, p: &StoredProfile, user: Option<&str>) -> Result<Option<String>, CliError> {
    let user = user.ok_or_else(|| not_signed_in(p.name()))?;
    let t = transport()?;
    let session = ctx.session(&t, p, user)?;
    let id = session.identity()?;
    if id["healthUserId"].as_str() != Some(user) {
        return Err(CliError::Auth(
            "the stored sign-in is for another Google account than the profile records".into(),
        )
        .with_remedy(format!("`{BIN} auth login --profile {}`", p.name())));
    }
    Ok(ctx
        .secrets
        .tokens(p, user)?
        .and_then(|t| t.expires_at_rfc3339()))
}

/// Whether two are one sign-in to Google: a renewal keeps the refresh token.
pub(super) fn same_sign_in(a: &TokenSet, b: &TokenSet) -> bool {
    a.refresh_token == b.refresh_token
}

fn logout(ctx: &Ctx, a: &LogoutArgs) -> Result<(), CliError> {
    let (p, _) = ctx.profile()?;
    if a.revoke {
        confirm::gate(
            &ctx.common,
            a.force,
            "Revoke the sign-in at Google? That signs out every tool that uses this Google account \
             with a client of the same Google Cloud project, not only this profile",
        )?;
    }
    let user = || -> Result<Option<String>, CliError> {
        Ok(ctx.current(&p)?.and_then(|(_, s)| s.health_user_id))
    };
    let deleted = Cell::new(0);
    let done = SignOut {
        lock: &ctx.secrets.lock,
        read: &|| {
            ctx.secrets.read_key()?;
            match user()?.filter(|_| a.revoke) {
                Some(user) => Ok(vec![ctx.secrets.held(&p, &user)?]),
                None => Ok(Vec::new()),
            }
        },
        delete: &|| {
            let n = ctx.secrets.delete(&p, user()?.as_deref())?;
            deleted.set(deleted.get() + n);
            ctx.update(|cfg| {
                // Another removal took the profile, and its settings with it.
                let Ok(name) = cfg.profiles.holder(&p) else {
                    return Ok(());
                };
                let mut s: ProfileSettings = cfg.profiles.settings(&name)?;
                s.health_user_id = None;
                s.scopes.clear();
                s.last_export_until = None;
                s.denied.clear();
                cfg.profiles.set_settings(&name, &s)
            })?;
            Ok(n > 0)
        },
        same: &same_sign_in,
        end: &|tokens| revoke(ctx, tokens),
    }
    .logout(None)?;
    for e in &done.lost {
        eprintln!("warning: the stored sign-in did not read: {e}");
    }
    if done.ended == Some(false) || !done.lost.is_empty() {
        eprintln!(
            "warning: the sign-in is deleted here and may still be live at Google: remove \
             googlehealth's access at {}",
            google::CONNECTIONS_URL
        );
    }
    let (deleted, revoked) = (
        deleted.get(),
        done.ended == Some(true) && done.lost.is_empty(),
    );
    output::emit(
        ctx.json(),
        "auth-logout",
        json!({"profile": p.name().as_str(), "sign_ins_deleted": deleted, "revoked": revoked}),
        |_| {
            println!(
                "Profile {}: {deleted} stored sign-in{} removed{}",
                p.name(),
                if deleted == 1 { "" } else { "s" },
                if revoked {
                    ", and revoked at Google"
                } else {
                    ""
                }
            )
        },
    );
    Ok(())
}

/// End a sign-in at Google, best effort. Whether Google says it is ended: it
/// revoked it, or knew it no more.
fn revoke(ctx: &Ctx, tokens: &TokenSet) -> bool {
    use pk_cli_core::transport::{HttpRequest, Transport};
    let token = tokens
        .refresh_token
        .as_deref()
        .unwrap_or(&tokens.access_token);
    let sent = transport().and_then(|t| {
        let req = HttpRequest::new("POST", ctx.revoke_url.clone())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .user_agent(BIN, env!("CARGO_PKG_VERSION"))
            .body(format!(
                "token={}",
                pk_cli_core::transport::percent_encode(token)
            ));
        block_on(t.send(req))
    });
    let why = match sent {
        Ok(r) if r.is_success() => return true,
        Ok(r) if r.status == 400 && r.body.contains("invalid_token") => return true,
        Ok(r) => format!("HTTP {}", r.status),
        Err(e) => e.to_string(),
    };
    eprintln!("warning: Google did not confirm the revocation: {why}");
    false
}

/// What `auth reset` asks. One vault serves every `--config`, so it names how
/// many entries no profile of this one has, when the vault can be listed
/// without a Keychain dialog; its key is often why one resets it.
pub fn reset_question(ctx: &Ctx) -> String {
    let quietly = LeftoversArgs {
        no_dialog: true,
        ..Default::default()
    };
    let others = ctx.configured().and_then(|profiles| {
        let mut found = Leftovers::new(BIN, &profiles)?;
        ctx.secrets.leftovers(&quietly, &mut found)?;
        let found = found.list().leftovers;
        Ok(found.iter().map(|l| l.entries).sum::<usize>())
    });
    let others = match others {
        Ok(0) | Err(_) => String::new(),
        Ok(1) => ", 1 of them of no profile in this config".into(),
        Ok(n) => format!(", {n} of them of no profile in this config"),
    };
    format!(
        "Remove every sign-in in {BIN}'s vault{others}, the OAuth client's secret and the vault's \
         key? Google is not told. Every --config shares the vault. The client is stored again \
         (`{BIN} auth set-client`) and each profile signs in again after"
    )
}

/// `auth reset`: every entry in the vault and its key, whichever `--config`
/// they are of. For a key that is lost, when no entry reads; the profiles,
/// their settings and their browser profiles stay. It asks on a terminal and
/// needs `--force` otherwise (exit 6), decided before the vault is opened.
fn reset(ctx: &Ctx, force: bool) -> Result<(), CliError> {
    let what = "remove every --config's sign-ins, the OAuth client's secret and the vault's key";
    confirm::require_confirmable(force, ctx.common.interactive(), what)?;
    if !force {
        confirm::confirm(force, &reset_question(ctx))?;
    }
    let removed = ctx.secrets.clear()?;
    output::emit(
        ctx.json(),
        "auth-reset",
        json!({ "entries_removed": removed }),
        |_| {
            println!(
                "Removed {removed} entr{} (sign-ins and the OAuth client's secret) and the vault's \
                 key. Google was not told: what it allowed stays listed at {}",
                if removed == 1 { "y" } else { "ies" },
                google::CONNECTIONS_URL
            );
        },
    );
    Ok(())
}

fn set_client(ctx: &Ctx, a: &SetClientArgs) -> Result<(), CliError> {
    let reads = a.json_stdin || a.stdin;
    if reads {
        // Before the secret is read: without the vault's key it could not be
        // stored.
        ctx.secrets.key_ready()?;
    }
    let (id, secret) = if a.json_stdin {
        let (id, secret, web) = client_of(&read_stdin()?)?;
        if web {
            ctx.note("note: this is a Web client; a Desktop client is what googlehealth expects");
        }
        (Some(id), Some(secret))
    } else {
        if a.client_id.is_none() && !a.stdin {
            return Err(CliError::Usage(
                "give --client-id, --stdin (the secret), or --json-stdin".into(),
            ));
        }
        let secret = if a.stdin {
            let s = read_stdin()?;
            let s = s.expose().trim().to_string();
            if s.is_empty() {
                return Err(CliError::Usage("no secret on standard input".into()));
            }
            Some(Secret::new(s))
        } else {
            None
        };
        (a.client_id.clone(), secret)
    };
    if let Some(id) = &id {
        // A refused id stores no secret.
        Config::default().set("client_id", id)?;
    }
    if let Some(s) = &secret {
        ctx.secrets.put_client_secret(s)?;
    }
    let client_id = ctx.update(|cfg| {
        if let Some(id) = &id {
            cfg.set("client_id", id)?;
        }
        Ok(cfg.client_id.clone())
    })?;
    output::emit(
        ctx.json(),
        "auth-set-client",
        json!({
            "client_id": client_id,
            "secret_stored": secret.is_some(),
        }),
        |v| {
            println!(
                "OAuth client {} set{}",
                v["client_id"].as_str().unwrap_or("-"),
                if secret.is_some() {
                    "; its secret is in the Keychain vault"
                } else {
                    ""
                }
            )
        },
    );
    Ok(())
}

/// The id and the secret in the JSON file Google Cloud offers for a client, and
/// whether it is a Web client's.
fn client_of(text: &Secret) -> Result<(String, Secret, bool), CliError> {
    let v: Value = serde_json::from_str(text.expose())
        .map_err(|_| CliError::Usage("standard input is not the client's JSON file".into()))?;
    let c = v.get("installed").or_else(|| v.get("web")).ok_or_else(|| {
        CliError::Usage(
            "the JSON has no `installed` client: download the Desktop client's JSON".into(),
        )
    })?;
    let id = c["client_id"].as_str().unwrap_or_default().to_string();
    let secret = c["client_secret"].as_str().unwrap_or_default().to_string();
    if id.is_empty() || secret.is_empty() {
        return Err(CliError::Usage(
            "the JSON lacks client_id or client_secret".into(),
        ));
    }
    Ok((id, Secret::new(secret), v.get("installed").is_none()))
}

fn read_stdin() -> Result<Secret, CliError> {
    let mut s = String::new();
    std::io::stdin()
        .take(64 * 1024)
        .read_to_string(&mut s)
        .map_err(|e| CliError::Usage(format!("reading standard input: {e}")))?;
    Ok(Secret::new(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_read_from_googles_file_only() {
        for input in ["{}", "not json", r#"{"installed":{"client_id":"x"}}"#] {
            let e = client_of(&Secret::new(input)).map(drop).unwrap_err();
            assert_eq!(e.exit_code(), 2, "{input}");
        }
        let file = r#"{"web":{"client_id":"x","client_secret":"synthetic-secret"}}"#;
        let (id, secret, web) = client_of(&Secret::new(file)).unwrap();
        assert_eq!(
            (id.as_str(), secret.expose(), web),
            ("x", "synthetic-secret", true)
        );
    }
}
