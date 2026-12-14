//! The Google Health API client: a signed-in session's reads, paged,
//! retried on Google's transient answers, and Google's errors mapped onto
//! the family's exit codes. Read-only: `list`, `reconcile` and
//! `dailyRollUp` (a POST that writes nothing), and `users/me/identity`.

use std::time::Duration;

use pk_cli_auth::oauth::{ClientAuth, OAuthClient, TokenRequest, TokenSet};
use pk_cli_auth::profile::store_renewal;
use pk_cli_auth::refresh_lock::Renewing;
use pk_cli_config::profile::{ProfileName, Profiles, StoredProfile};
use pk_cli_core::transport::{percent_encode, HttpRequest, HttpResponse, Transport};
use pk_cli_core::{block_on, CliError, Reason};
use pk_cli_secrets::Secret;
use serde_json::{json, Value};

use crate::google::API_VERSION;
use crate::vault::Store;

pub const BIN: &str = "googlehealth";

/// Google's reason when the account has not been linked in the Google
/// Health app.
pub const ACCOUNT_NOT_LINKED: Reason = Reason::Provider("account_not_linked");

/// Google's reason when the sign-in lacks the data type's scope.
pub const MISSING_SCOPE: Reason = Reason::Provider("missing_oauth_scope");

/// Google's reason when this account's data of one type cannot be read
/// (`DATA_ACCESS_DENIED`, `RESOURCE_PERMISSION_DENIED`): that type is
/// skipped, the rest is read.
pub const DATA_DENIED: Reason = Reason::Provider("data_access_denied");

/// How many times one request is tried on a 429, 503 or 504.
const ATTEMPTS: u32 = 4;

/// The longest a `Retry-After` is honored before giving up.
const MAX_WAIT: Duration = Duration::from_secs(60);

/// A runaway pager stops here (Google's own page size is at most 10,000).
pub const MAX_PAGES: usize = 2000;

/// Renews an expiring access token five minutes early.
const SKEW_SECS: u64 = 300;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The OAuth client a session renews with.
pub struct Client {
    pub id: String,
    pub secret: Secret,
    pub token_url: String,
}

impl Client {
    pub fn auth(&self) -> ClientAuth {
        ClientAuth::SecretPost {
            client_id: self.id.clone(),
            secret: Secret::new(self.secret.expose().to_string()),
        }
    }
}

/// How a stored sign-in is renewed: where it is kept, and the client that
/// renews it.
pub struct Renewal<'a> {
    pub store: &'a Store,
    /// The profiles in the config as it is now: a renewal is stored only for
    /// a profile that is still there.
    pub profiles: Box<dyn Fn() -> Result<Profiles, CliError> + 'a>,
    /// The account (`healthUserId`). It is in the entry's name, so what is read
    /// again there is never another account's.
    pub user: String,
    pub client: Client,
}

/// One profile's signed-in Google account, for a run of requests.
pub struct Session<'a, T: Transport> {
    transport: &'a T,
    profile: StoredProfile,
    api_base: String,
    tokens: std::cell::RefCell<TokenSet>,
    /// `None` for a sign-in that is not stored yet: it is an hour from its end.
    renewal: Option<Renewal<'a>>,
    /// The run's renewals: the first that fails answers every later one, so
    /// an export of many requests asks Google for a token once.
    run: pk_cli_auth::reauth::RunRenewal,
    /// How a wait between tries is spent; the tests pass one that returns.
    pub sleep: fn(Duration),
}

impl<'a, T: Transport> Session<'a, T> {
    pub fn new(
        transport: &'a T,
        profile: StoredProfile,
        api_base: String,
        tokens: TokenSet,
        renewal: Option<Renewal<'a>>,
    ) -> Self {
        Session {
            transport,
            profile,
            api_base,
            tokens: std::cell::RefCell::new(tokens),
            renewal,
            run: Default::default(),
            sleep: std::thread::sleep,
        }
    }

    /// The current access token, renewed first when it is due.
    fn access_token(&self) -> Result<String, CliError> {
        let due = self.tokens.borrow().is_expired(now(), SKEW_SECS);
        if due {
            self.renew(None)?;
        }
        Ok(self.tokens.borrow().access_token.clone())
    }

    /// Renew under the family's lock. With `refused`, only when the stored
    /// token is still the one Google refused (another process may have
    /// renewed meanwhile); without, when the stored one is due.
    fn renew(&self, refused: Option<&str>) -> Result<(), CliError> {
        self.run.renew(|| self.renew_once(refused))
    }

    /// Whether a renewal of this run failed: every later request gives the
    /// same error.
    pub fn renewal_failed(&self) -> bool {
        self.run.failed()
    }

    /// Whether the sign-in this run read is still stored: `auth logout`,
    /// `profiles remove` or `auth reset` in another process ends the run at
    /// its next request, with nothing sent. The entry's file is looked at; no
    /// key is read.
    fn still_stored(&self) -> Result<(), CliError> {
        let Some(r) = &self.renewal else {
            return Ok(());
        };
        let entry = crate::vault::entry(&self.profile, &r.user);
        if r.store.vault.contains(&entry)? {
            return Ok(());
        }
        Err(CliError::Auth(format!(
            "the sign-in of profile `{}` was removed while this command ran; nothing more was sent",
            self.profile.name()
        ))
        .because(Reason::NoCredential)
        .with_remedy(login_remedy(self.profile.name())))
    }

    fn renew_once(&self, refused: Option<&str>) -> Result<(), CliError> {
        let Some(r) = &self.renewal else {
            return Err(
                CliError::Auth("Google refused the sign-in it had just given".into())
                    .because(Reason::CredentialRefused)
                    .with_remedy(login_remedy(self.profile.name())),
            );
        };
        let fresh = r.store.lock.renew(
            Renewing::KeyNamesTheAccount,
            || {
                // Before the refresh token is used: a profile removed meanwhile
                // is read and renewed no more.
                (r.profiles)()?.holder(&self.profile)?;
                r.store.tokens(&self.profile, &r.user)?.ok_or_else(|| {
                    CliError::Auth("the sign-in was removed".into())
                        .because(Reason::NoCredential)
                        .with_remedy(login_remedy(self.profile.name()))
                })
            },
            |latest| match refused {
                Some(token) => latest.access_token == token,
                None => latest.is_expired(now(), SKEW_SECS),
            },
            |latest| {
                let refresh = latest.refresh_token().ok_or_else(|| {
                    CliError::Auth("the stored sign-in has no refresh token".into())
                        .because(Reason::CredentialRefused)
                        .with_remedy(login_remedy(self.profile.name()))
                })?;
                let oauth = OAuthClient::new(self.transport, BIN, env!("CARGO_PKG_VERSION"));
                let answer = block_on(oauth.token(
                    &r.client.token_url,
                    &r.client.auth(),
                    &TokenRequest::refresh(&refresh),
                ))
                .map_err(|e| {
                    if e.is_auth() {
                        CliError::Auth(format!(
                            "Google no longer accepts this sign-in ({}): it was revoked, \
                             unused for about six months, or the OAuth client is in Testing \
                             mode, where sign-ins last 7 days",
                            e.message()
                        ))
                        .because(Reason::CredentialRefused)
                        .with_remedy(login_remedy(self.profile.name()))
                    } else {
                        e
                    }
                })?;
                let fresh = TokenSet::from_response(answer, now(), Some(&latest));
                store_renewal(&r.profiles, &self.profile, |_| {
                    r.store.put(&self.profile, &r.user, &fresh)
                })?;
                Ok(fresh)
            },
        )?;
        *self.tokens.borrow_mut() = fresh;
        Ok(())
    }

    /// `path` under the API base (`v4/users/me/...`).
    pub fn url(&self, path: &str) -> String {
        format!("{}/{}", self.api_base, path.trim_start_matches('/'))
    }

    /// One request, with the token, retried on Google's transient answers
    /// and once more after a renewal on a 401.
    fn send(&self, build: impl Fn() -> HttpRequest) -> Result<HttpResponse, CliError> {
        let mut renewed = false;
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.still_stored()?;
            let token = self.access_token()?;
            let req = build()
                .header("Authorization", format!("Bearer {token}"))
                .header("Accept", "application/json")
                .user_agent(BIN, env!("CARGO_PKG_VERSION"));
            let resp = block_on(self.transport.send(req))?;
            match resp.status {
                200..=299 => return Ok(resp),
                401 if !renewed => {
                    renewed = true;
                    self.renew(Some(&token))?;
                }
                429 | 500 | 502 | 503 | 504 if attempt < ATTEMPTS => {
                    let wait = resp
                        .retry_after(now() as i64)
                        .unwrap_or(Duration::from_secs(1 << attempt));
                    if wait > MAX_WAIT {
                        return Err(google_error(&resp, self.profile.name()));
                    }
                    (self.sleep)(wait);
                }
                _ => return Err(google_error(&resp, self.profile.name())),
            }
        }
    }

    pub fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value, CliError> {
        let url = self.url(path);
        let resp = self.send(|| HttpRequest::get(url.clone()).query(query))?;
        parse(&resp)
    }

    /// The raw body of a GET, for `api`.
    pub fn get_raw(&self, path_and_query: &str) -> Result<String, CliError> {
        let url = self.url(path_and_query);
        Ok(self.send(|| HttpRequest::get(url.clone()))?.body)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, CliError> {
        let url = self.url(path);
        let text = body.to_string();
        let resp = self.send(|| {
            HttpRequest::new("POST", url.clone())
                .header("Content-Type", "application/json")
                .body(text.clone())
        })?;
        parse(&resp)
    }

    /// `users/me/identity`: `{name, healthUserId, legacyUserId}`.
    pub fn identity(&self) -> Result<Value, CliError> {
        self.get(&format!("{API_VERSION}/users/me/identity"), &[])
    }

    /// Every data point `list` (or `reconcile`) gives for `data_type` and
    /// `filter`, across pages, newest first as Google orders them.
    pub fn points(
        &self,
        data_type: &str,
        reconcile: bool,
        filter: Option<&str>,
        page_size: u32,
    ) -> Result<Vec<Value>, CliError> {
        let path = format!(
            "{API_VERSION}/users/me/dataTypes/{data_type}/dataPoints{}",
            if reconcile { ":reconcile" } else { "" }
        );
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut q: Vec<(&str, String)> = vec![("pageSize", page_size.to_string())];
            if let Some(f) = filter {
                q.push(("filter", f.to_string()));
            }
            if let Some(t) = &token {
                q.push(("pageToken", t.clone()));
            }
            let page = self.get(&path, &q)?;
            if let Some(items) = page["dataPoints"].as_array() {
                out.extend(items.iter().cloned());
            }
            match page["nextPageToken"].as_str().filter(|t| !t.is_empty()) {
                Some(t) => token = Some(t.to_string()),
                None => return Ok(out),
            }
        }
        Err(CliError::Upstream(format!(
            "{data_type}: Google kept paging past {MAX_PAGES} pages"
        )))
    }

    /// `dailyRollUp` over `[start, end)` (civil dates), one window a day,
    /// across pages.
    pub fn daily_rollup(
        &self,
        data_type: &str,
        start: (i64, u32, u32),
        end: (i64, u32, u32),
    ) -> Result<Vec<Value>, CliError> {
        let path = format!("{API_VERSION}/users/me/dataTypes/{data_type}/dataPoints:dailyRollUp");
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut body = json!({
                "range": {"start": civil(start), "end": civil(end)},
                "windowSizeDays": 1,
            });
            if let Some(t) = &token {
                body["pageToken"] = t.clone().into();
            }
            let page = self.post(&path, &body)?;
            if let Some(items) = page["rollupDataPoints"].as_array() {
                out.extend(items.iter().cloned());
            }
            match page["nextPageToken"].as_str().filter(|t| !t.is_empty()) {
                Some(t) => token = Some(t.to_string()),
                None => return Ok(out),
            }
        }
        Err(CliError::Upstream(format!(
            "{data_type}: Google kept paging past {MAX_PAGES} pages"
        )))
    }
}

/// A civil date at midnight as `dailyRollUp` takes it. Numbers, never
/// zero-padded strings: Google refuses `01` as an octal literal.
pub fn civil((y, m, d): (i64, u32, u32)) -> Value {
    json!({
        "date": {"year": y, "month": m, "day": d},
        "time": {"hours": 0, "minutes": 0, "seconds": 0, "nanos": 0}
    })
}

fn parse(resp: &HttpResponse) -> Result<Value, CliError> {
    if resp.body.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&resp.body).map_err(|_| {
        CliError::Upstream(format!(
            "Google answered HTTP {} with something other than JSON",
            resp.status
        ))
    })
}

pub fn login_remedy(profile: &ProfileName) -> String {
    format!("sign in again with `{BIN} auth login --profile {profile}`")
}

/// Google's `ErrorInfo.reason` in an error body, when there is one.
pub fn error_reason(body: &Value) -> Option<String> {
    body["error"]["details"]
        .as_array()?
        .iter()
        .find_map(|d| d["reason"].as_str().map(str::to_string))
}

/// Google's error answer as the family's error. Google's message is
/// quoted; it names the request, never the person.
pub fn google_error(resp: &HttpResponse, profile: &ProfileName) -> CliError {
    let body: Value = serde_json::from_str(&resp.body).unwrap_or(Value::Null);
    let status = body["error"]["status"].as_str().unwrap_or("");
    let reason = error_reason(&body).unwrap_or_default();
    let message: String = body["error"]["message"]
        .as_str()
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect();
    let what = match (status.is_empty(), reason.is_empty()) {
        (true, _) => format!("HTTP {}", resp.status),
        (false, true) => format!("HTTP {} {status}", resp.status),
        (false, false) => format!("HTTP {} {status} {reason}", resp.status),
    };
    let text = if message.is_empty() {
        format!("Google Health API: {what}")
    } else {
        format!("Google Health API: {what}: {message}")
    };
    match (resp.status, reason.as_str()) {
        (_, "ACCOUNT_NOT_LINKED") => CliError::Auth(text)
            .because(ACCOUNT_NOT_LINKED)
            .with_remedy(
                "open the Google Health app (Fitbit) on a phone, sign in with this Google \
                 account and finish its setup, then run the command again",
            ),
        (
            403,
            "MISSING_OAUTH_SCOPE" | "DISALLOWED_OAUTH_SCOPES" | "ACCESS_TOKEN_SCOPE_INSUFFICIENT",
        ) => CliError::Auth(text)
            .because(MISSING_SCOPE)
            .with_remedy(format!(
                "sign in again with `{BIN} auth login --profile {profile}` and allow every \
                 category on Google's page"
            )),
        (401, _) => CliError::Auth(text)
            .because(Reason::CredentialRefused)
            .with_remedy(login_remedy(profile)),
        (403, "DATA_ACCESS_DENIED" | "RESOURCE_PERMISSION_DENIED") => {
            CliError::Auth(text).because(DATA_DENIED)
        }
        (403, _) => CliError::Auth(text).because(Reason::Forbidden),
        (404, _) => CliError::NotFound(text),
        (400, _) => CliError::Upstream(text).because(Reason::BadRequest),
        _ => CliError::Upstream(text),
    }
}

/// `q` percent-encoded as a query value, for building an `api` path.
pub fn encode(q: &str) -> String {
    percent_encode(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p() -> ProfileName {
        ProfileName::parse("adult1").unwrap()
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn an_unlinked_account_is_a_sign_in_problem_with_a_phone_remedy() {
        let e = google_error(
            &HttpResponse::new(400, fixture("error_account_not_linked.json")),
            &p(),
        );
        assert_eq!(e.exit_code(), 3);
        assert_eq!(e.reason(), Some(ACCOUNT_NOT_LINKED));
        assert!(e.remedy().unwrap().contains("Google Health app"));
    }

    #[test]
    fn a_missing_scope_asks_for_a_new_sign_in() {
        let e = google_error(
            &HttpResponse::new(403, fixture("error_missing_scope.json")),
            &p(),
        );
        assert_eq!(e.exit_code(), 3);
        assert_eq!(e.reason(), Some(MISSING_SCOPE));
        assert!(e.to_string().contains("MISSING_OAUTH_SCOPE"), "{e}");
    }

    #[test]
    fn other_statuses_keep_the_family_codes() {
        for (status, code) in [(404, 4), (429, 5), (500, 5), (400, 5), (401, 3)] {
            let e = google_error(&HttpResponse::new(status, "not json"), &p());
            assert_eq!(e.exit_code(), code, "{status}");
        }
    }

    #[test]
    fn a_civil_date_is_numbers() {
        let c = civil((2026, 1, 5)).to_string();
        assert!(
            c.contains(r#""month":1"#) && c.contains(r#""day":5"#),
            "{c}"
        );
    }
}
