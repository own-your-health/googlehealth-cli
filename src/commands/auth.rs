//! `googlehealth auth login|status|logout|set-client|key`.

use std::io::Read;
use std::time::Duration;

use pk_cli_auth::oauth::{AuthorizationCodeFlow, OAuthClient, TokenSet};
use pk_cli_core::{block_on, output, CliError, Reason};
use pk_cli_secrets::Secret;
use serde_json::{json, Value};

use super::{transport, Ctx, BIN};
use crate::cli::{AuthCmd, LoginArgs, LogoutArgs, SetClientArgs, StatusArgs};
use crate::google;
use crate::health::{now, Session};
use crate::vault;

pub fn run(ctx: &Ctx, cmd: &AuthCmd) -> Result<(), CliError> {
    match cmd {
        AuthCmd::Login(a) => login(ctx, a),
        AuthCmd::Status(a) => status(ctx, a),
        AuthCmd::Logout(a) => logout(ctx, a),
        AuthCmd::SetClient(a) => set_client(ctx, a),
        AuthCmd::Key(a) => {
            let Some(v) = &ctx.shared else {
                return Err(CliError::Other("no Keychain vault in this context".into()));
            };
            let code = v.check_key(a)?.emit(ctx.json());
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
    }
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
    let p = ctx.profile_name()?;
    let cfg = ctx.config()?;
    ctx.client_id(&cfg)?;
    ctx.lock.before_signin()?;
    let client = ctx.client(&cfg)?;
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
        (ctx.open)(&p, pending.url(), a.system_browser)?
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
            "remove googlehealth's access at https://myaccount.google.com/connections and run \
             `{BIN} auth login --profile {p}` again"
        )));
    }
    let granted: Vec<String> = google::granted(tokens.scope.as_deref().unwrap_or_default())
        .into_iter()
        .map(str::to_string)
        .collect();
    if granted.is_empty() {
        return Err(CliError::Auth(
            "Google's page granted none of the health categories googlehealth reads".into(),
        )
        .because(Reason::Forbidden)
        .with_remedy(format!(
            "run `{BIN} auth login --profile {p}` again and tick the categories on Google's page"
        )));
    }
    // The account's healthUserId names the sign-in. A temporary entry holds
    // the tokens for the one identity read.
    let temp = format!("_pending-{}", std::process::id());
    vault::save_tokens(ctx.vault.as_ref(), &p, &temp, &tokens)?;
    let identity = {
        let session = Session::new(
            &t,
            ctx.vault.as_ref(),
            &ctx.lock,
            p.clone(),
            temp.clone(),
            ctx.client(&cfg)?,
            cfg.api_base().to_string(),
            tokens.clone(),
        );
        session.identity()
    };
    let latest = vault::load_tokens(ctx.vault.as_ref(), &p, &temp)?.unwrap_or(tokens);
    ctx.vault.delete(&vault::entry(&p, &temp))?;
    let identity = identity?;
    let user = identity["healthUserId"]
        .as_str()
        .filter(|u| {
            !u.is_empty()
                && u.len() <= 63
                && u.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        .ok_or_else(|| CliError::Upstream("Google's identity answer has no healthUserId".into()))?
        .to_string();
    let before = ctx.settings(&p)?;
    ctx.lock
        .store_signin(|| vault::save_tokens(ctx.vault.as_ref(), &p, &user, &latest))?;
    if let Some(old) = before.health_user_id.as_deref().filter(|o| *o != user) {
        ctx.vault.delete(&vault::entry(&p, old))?;
        ctx.note(format!(
            "note: profile {p} was signed in to another Google account; that sign-in is removed"
        ));
    }
    let label = a.label.clone().or(before.label.clone());
    let changed_account = before.health_user_id.as_deref() != Some(user.as_str());
    // A category granted now that was not before is missing from past
    // exports: the next default export reads the last year again.
    let newly_granted = granted.iter().any(|g| !before.scopes.contains(g));
    ctx.update_profile(&p, |s| {
        s.health_user_id = Some(user.clone());
        s.label = label.clone();
        s.scopes = granted.clone();
        if changed_account {
            // What Google refused the last account says nothing of this one.
            s.denied.clear();
        }
        if changed_account || newly_granted {
            s.last_export_until = None;
        }
    })?;
    let missing: Vec<&str> = google::SCOPES
        .iter()
        .map(|s| s.name)
        .filter(|n| !granted.iter().any(|g| g == n))
        .collect();
    output::emit(
        ctx.json(),
        "auth-login",
        json!({
            "profile": p.as_str(),
            "health_user_id": user,
            "label": label,
            "scopes": granted,
            "not_granted": missing,
            "expires_at": latest.expires_at_rfc3339(),
        }),
        |v| {
            println!("Signed in profile {p} (Google health user {user}).");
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

fn status(ctx: &Ctx, a: &StatusArgs) -> Result<(), CliError> {
    let p = ctx.profile_name()?;
    let s = ctx.settings(&p)?;
    let cfg = ctx.config()?;
    let mut v = json!({
        "required": true,
        "method": "browser-session",
        "profile": p.as_str(),
        "authenticated": s.health_user_id.is_some(),
        "account": s.health_user_id,
        "label": s.label,
        "scopes": s.scopes,
        "client_configured": cfg.client_id.is_some(),
        "browser_profile": crate::signin::profile_dir(&p).map(|d| d.exists()).unwrap_or(false),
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
            Err(e) => {
                v["session_valid"] = false.into();
                v["authenticated"] = false.into();
                v["error"] = e.to_json()["error"].clone();
                code = e.exit_code();
            }
        }
    }
    output::emit(ctx.json(), "auth-status", v, |v| {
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
fn check(
    ctx: &Ctx,
    p: &pk_cli_config::profile::ProfileName,
    user: Option<&str>,
) -> Result<Option<String>, CliError> {
    let user = user.ok_or_else(|| {
        CliError::Auth(format!("profile {p} is not signed in"))
            .because(Reason::NoCredential)
            .with_remedy(format!("`{BIN} auth login --profile {p}`"))
    })?;
    let t = transport()?;
    let session = ctx.session(&t, p, user)?;
    let id = session.identity()?;
    if id["healthUserId"].as_str() != Some(user) {
        return Err(CliError::Auth(
            "the stored sign-in is for another Google account than the profile records".into(),
        )
        .with_remedy(format!("`{BIN} auth login --profile {p}`")));
    }
    Ok(vault::load_tokens(ctx.vault.as_ref(), p, user)?.and_then(|t| t.expires_at_rfc3339()))
}

fn logout(ctx: &Ctx, a: &LogoutArgs) -> Result<(), CliError> {
    let p = ctx.profile_name()?;
    let s = ctx.settings(&p)?;
    let mut revoked = false;
    if a.revoke {
        if let Some(user) = &s.health_user_id {
            if let Some(tokens) = vault::load_tokens(ctx.vault.as_ref(), &p, user)? {
                let token = tokens
                    .refresh_token
                    .clone()
                    .unwrap_or(tokens.access_token.clone());
                revoked = revoke(&token)?;
            }
        }
    }
    let deleted = ctx
        .lock
        .forget(|| vault::delete_profile(ctx.vault.as_ref(), &p))?;
    ctx.update_profile(&p, |s| {
        s.health_user_id = None;
        s.scopes.clear();
        s.last_export_until = None;
        s.denied.clear();
    })?;
    output::emit(
        ctx.json(),
        "auth-logout",
        json!({"profile": p.as_str(), "sign_ins_deleted": deleted, "revoked": revoked}),
        |_| {
            println!(
                "Profile {p}: {deleted} stored sign-in{} removed{}",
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

fn revoke(token: &str) -> Result<bool, CliError> {
    use pk_cli_core::transport::{HttpRequest, Transport};
    let t = transport()?;
    let req = HttpRequest::new("POST", google::REVOKE_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .user_agent(BIN, env!("CARGO_PKG_VERSION"))
        .body(format!(
            "token={}",
            pk_cli_core::transport::percent_encode(token)
        ));
    let resp = block_on(t.send(req))?;
    // 400 invalid_token: already revoked or expired; nothing is left to undo.
    Ok(resp.is_success())
}

fn set_client(ctx: &Ctx, a: &SetClientArgs) -> Result<(), CliError> {
    let (id, secret) = if a.json_stdin {
        let text = read_stdin()?;
        let v: Value = serde_json::from_str(text.expose())
            .map_err(|_| CliError::Usage("standard input is not the client's JSON file".into()))?;
        let c = v.get("installed").or_else(|| v.get("web")).ok_or_else(|| {
            CliError::Usage(
                "the JSON has no `installed` client: download the Desktop client's JSON".into(),
            )
        })?;
        if v.get("installed").is_none() {
            ctx.note("note: this is a Web client; a Desktop client is what googlehealth expects");
        }
        let id = c["client_id"].as_str().unwrap_or_default().to_string();
        let secret = c["client_secret"].as_str().unwrap_or_default().to_string();
        if id.is_empty() || secret.is_empty() {
            return Err(CliError::Usage(
                "the JSON lacks client_id or client_secret".into(),
            ));
        }
        (Some(id), Some(Secret::new(secret)))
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
    let mut cfg = ctx.config()?;
    if let Some(id) = &id {
        cfg.set("client_id", id)?;
    }
    if let Some(s) = &secret {
        ctx.vault.write(vault::CLIENT_SECRET, s)?;
    }
    ctx.store.save(&cfg)?;
    output::emit(
        ctx.json(),
        "auth-set-client",
        json!({
            "client_id": cfg.client_id,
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

fn read_stdin() -> Result<Secret, CliError> {
    let mut s = String::new();
    std::io::stdin()
        .take(64 * 1024)
        .read_to_string(&mut s)
        .map_err(|e| CliError::Usage(format!("reading standard input: {e}")))?;
    Ok(Secret::new(s))
}
