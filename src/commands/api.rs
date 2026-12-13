//! `googlehealth api GET <path>`: one read of the Google Health API as the
//! signed-in account, the body printed as Google sent it. POST only for
//! the read-only `:rollUp` and `:dailyRollUp`.

use pk_cli_core::CliError;

use super::{transport, Ctx};
use crate::cli::ApiArgs;

pub fn run(ctx: &Ctx, args: &ApiArgs) -> Result<(), CliError> {
    let path = args.path.trim().trim_start_matches('/');
    if path.is_empty() {
        return Err(CliError::Usage(
            "the path is empty (for example `v4/users/me/identity`)".into(),
        ));
    }
    if path.contains("://") || path.starts_with("//") || path.contains("..") {
        return Err(CliError::Usage(format!(
            "`{path}`: give a path under the API, not a URL; the sign-in is sent only to \
             Google's Health API"
        )));
    }
    let method = args.method.to_ascii_uppercase();
    let body = match (method.as_str(), &args.body) {
        ("GET", None) => None,
        ("GET", Some(_)) => {
            return Err(CliError::Usage("a GET takes no --body".into()));
        }
        ("POST", b) => {
            let route = path.split('?').next().unwrap_or(path);
            if !(route.ends_with(":rollUp") || route.ends_with(":dailyRollUp")) {
                return Err(CliError::Usage(
                    "googlehealth only reads: POST is only for `:rollUp` and `:dailyRollUp`".into(),
                ));
            }
            let text = b.as_deref().unwrap_or("{}");
            Some(
                serde_json::from_str::<serde_json::Value>(text)
                    .map_err(|e| CliError::Usage(format!("--body is not JSON: {e}")))?,
            )
        }
        (m, _) => {
            return Err(CliError::Usage(format!(
                "`{m}`: googlehealth only reads, so `api` takes GET (or POST for a roll-up)"
            )))
        }
    };
    let (p, s) = ctx.profile()?;
    let user = ctx.signed_in_user(&p, &s, None)?;
    let t = transport()?;
    let session = ctx.session(&t, &p, &user)?;
    let out = match body {
        None => session.get_raw(path)?,
        Some(b) => session.post(path, &b)?.to_string(),
    };
    println!("{}", out.trim_end());
    Ok(())
}
