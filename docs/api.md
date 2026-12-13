# The Google Health API, as googlehealth uses it

Read this before changing sign-in or export, and change it in the same
commit. Sources: developers.google.com/health (reference, guides,
troubleshooting) and the v4 discovery document, read 2026-12-02.

## Sign-in

| Step | Endpoint |
|---|---|
| Authorize | `https://accounts.google.com/o/oauth2/v2/auth`, with `access_type=offline`, `prompt=consent`, PKCE S256, a loopback redirect on `127.0.0.1` and any port |
| Token | `https://oauth2.googleapis.com/token`; the secret goes in the body (`client_secret_post`) |
| Revoke | `https://oauth2.googleapis.com/revoke` |

- A revocation removes everything the Google account allowed the Cloud project,
  and ends the tokens of every client in it
  ([Token revocation](https://developers.google.com/identity/protocols/oauth2/web-server#tokenrevoke)),
  so only `auth logout --revoke` sends one. `400 invalid_token` says that it had ended.
- `prompt=consent` makes Google send a refresh token on every sign-in.
- A renewal answer carries no new refresh token; the one held is kept.
- The granted scopes come back in the token answer's `scope`. A category
  left unchecked on the consent page is absent there; googlehealth stores
  what was granted and skips the rest without asking.
- `invalid_grant` on renewal means the grant is gone: revoked, unused for
  six months, or (project in Testing) older than seven days. Exit 3, sign in
  again.
- After the code exchange, `GET v4/users/me/identity` gives
  `healthUserId`, which names the vault entry and the export's patient. It is
  read with the new sign-in before anything is stored.

## Errors

| Answer | Exit | Meaning |
|---|---|---|
| 400 `FAILED_PRECONDITION`, reason `ACCOUNT_NOT_LINKED` | 3 | The account has not been set up in the Google Health phone app |
| 403 with reason `MISSING_OAUTH_SCOPE`, `DISALLOWED_OAUTH_SCOPES` or `ACCESS_TOKEN_SCOPE_INSUFFICIENT` | 3 at sign-in; a `forbidden` skip in an export | The category was not granted |
| 403 `DATA_ACCESS_DENIED` or `RESOURCE_PERMISSION_DENIED` | a `forbidden` skip of that type, its reason saying a sign-in will not change it; the rest is read | This account's data of that type cannot be read |
| other 403 (`API_PRIVATE_PREVIEW_ACCESS_DENIED`, an API not enabled) | 3 | The account or project cannot use the API |
| 401 | 3, after one renewal and retry | Token refused |
| 404 | 4 | |
| 429, 503, 504 | retried up to 4 times, honouring `Retry-After` (at most 60 s) | 300 requests per user per minute |
| other 400 | 5 | A filter or range Google refused |

## Reading data

Base `https://health.googleapis.com/v4/users/me/dataTypes/{type}/dataPoints`.
Type names are kebab-case in paths and snake_case in filters. int64 values
arrive as strings.

| Read | Request | Used for |
|---|---|---|
| reconcile | `GET …:reconcile?filter=…&pageSize=…` | sleep, the daily types, weight, body fat, exercise: merges sources (a watch and the phone app) into one point per day, reading or session |
| list | `GET …?filter=…` | ECG, IRN (no reconcile), intraday samples |
| dailyRollUp | `POST …:dailyRollUp` with `{range: {start, end}, windowSizeDays: 1}` (civil date-times, unpadded numbers) | steps, distance, floors, active energy, heart rate, active minutes, Active Zone Minutes |

Filters accept only `>=`, `<` and `AND`:

| Type | Filter field |
|---|---|
| sleep | `sleep.interval.civil_end_time` (a night belongs to the day it ends) |
| daily types | `<type>.date` |
| weight, body fat, samples | `<type>.sample_time.civil_time` |
| exercise | `exercise.interval.civil_start_time` |
| electrocardiogram | `electrocardiogram.interval.start_time >=` only, no upper bound |
| irregular-rhythm-notification | undocumented; a 400 falls back to an unfiltered list |

Observations whose civil date falls outside the asked range are dropped,
which bounds the ECG and IRN reads.

Page sizes: default 1440, at most 10000, and 25 for sleep and exercise.
Paging stops after 2000 pages.

Roll-up ranges: at most 14 days for heart-rate and active-minutes, 90 for
the rest. googlehealth cuts the range into chunks of that size. A day with
no data has no value in the roll-up and gives no Observation; a worn day
with zero steps gives a zero.

Reconciled points carry `dataPointName` and no `dataSource`. Google
documents names as absent for some types; a point without one gets an id
from its data type and when it happened.

## Export ranges and quotas

The default range starts 3 days before the profile's `last_export_until`
(Google re-scores recent nights and late syncs), or 365 days back the first
time. An `--until` before it, with no `--since`, reads the year up to that
`--until`.

`last_export_until` moves to a complete run's end only when no day is left
unread:

- every type was read, or Google refuses it to this account (a type Google
  failed to serve, after 4 tries on 429 or 5xx, a refused range or the page
  cap, keeps it where it was, and the next default export reads the range
  again);
- the run starts no later than the day after it (a `--since` after a gap
  leaves it, and says so on stderr);
- with none set, the run covers the first export's year (or `--all`); a
  narrower one leaves it unset.

It is cleared, so the next default export reads the last year again
(`--all` for everything older), when a sign-in grants a category the profile
did not have, and when a type Google refused at an earlier export
and has not served since (`ProfileSettings.denied`) is served. A sign-in to
another Google account clears that list too.

## Terms

Google's API terms apply to every install: limited use of the data, no
advertising, selling or credit decisions, no use as a medical device, no
HIPAA use without Google's approval, tokens stored encrypted, and data
deleted when the person asks. googlehealth stores data at the granularity
Google returns, and only in the export file the person names.

## Sign-in evidence

The sign-in route is verified end to end against the live Google Health API
with v0.1.0:

- A Desktop OAuth client, in a project whose consent screen is external and
  unverified, signs in through the loopback redirect on 127.0.0.1 with PKCE
  (S256), `access_type=offline` and `prompt=consent`. Google shows its
  unverified-app warning before the consent page.
- Google grants all 5 read-only scopes and issues a refresh token.
- `users/me/identity` answers 200 at the end of sign-in.
- A first `records export` (365 days, daily data) completes with exit 0, no
  403 and no retry exhausted.

The verification records no identifier, value or count.
