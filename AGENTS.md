# AGENTS.md — googlehealth-cli

`googlehealth` reads a household member's own wearable data through the
Google Health API (v4), as FHIR Observations in `records-stream/v1` for
medrec. It conforms to piekstra-cli/1 and the `health-records/v1` profile,
on the `pk-cli-*` crates from
[cli-common](https://github.com/piekstra/cli-common) (v0.56.0) and
`pk-med-records` from medical-common (v0.6.17).

## Layout

| File | Owns |
|---|---|
| `src/main.rs` | Dispatch, `info`, exit codes. |
| `src/cli.rs` | The clap tree. |
| `src/commands/*.rs` | One module per command group. `mod.rs` holds `Ctx`: config, `--profile`, the `Store`, the browser, the revocation endpoint. |
| `src/google.rs` | Google's endpoints and the five scopes. |
| `src/config.rs` | The client id, endpoint overrides (tests), and per-profile settings: the Google Health user id, label, granted scopes, last export's end. |
| `src/vault.rs` | `Store`: the vault and the lock. Entry names, and what a lost key or a damaged entry says. |
| `src/health.rs` | `Session`: the access token, renewal under the lock, retries (429, 5xx with Retry-After; a 401 once after renewal), paging, `dailyRollUp`, and Google's errors mapped to exit codes. |
| `src/fhir.rs` | Data points to Observations: codes, units, ids, tags, civil dates. |
| `src/export.rs` | The data types, how each is read (reconcile, list, roll-up, day by day), filters, chunking to Google's range limits, skips, and the stream header. |
| `src/signin.rs` | A profile's own Chrome window, and its Chrome profile listed and removed. |
| `tests/profile_required.rs` | The command table: what each command must be given. A new command is added here. |
| `tests/support/mock.rs` | Google's token endpoint and API on 127.0.0.1, serving the fixtures. |
| `docs/api.md` | Google's behaviour and traps. Read it before changing sign-in or export, and change it in the same commit. |

## Profiles

Every command that uses a sign-in requires `--profile` (`Ctx::profile`). There
is no default, no environment variable names one, and a lone one is never
picked. Every other command refuses the flag (`profile_free` in `main.rs`).

What is kept for a profile is named by `StoredProfile::storage()`, never by the
profile's name, which a rename changes. After a request, find the profile again
with `Profiles::holder` (`Ctx::current`, `Ctx::update_settings`), not by its
name. The config is written with `Ctx::update` only.

Every write and removal of a sign-in holds `Store::lock`, which is not
re-entrant. A sign-in is stored through `browser_signin`, a renewal through
`store_renewal`: both check that the profile is still there. An error of
`Store::held` is a keychain that did not give the key: it stops `auth login`,
`auth logout` and `profiles remove` with nothing changed.

Never revoke a sign-in on your own: Google ends every sign-in of that account
with every client of the Cloud project (docs/api.md). Only `auth logout --revoke` does.

## Medical data

- The repository carries no personal data. Fixtures are invented
  (`tests/fixtures/README.md`), checked by `tests/no_personal_data.rs` and
  `tests/fixture_shapes.rs`.
- Develop against the mock. A check against a real account reports counts,
  statuses and exit codes only.
- Never send exported data to an outside service.

## Tests

`make verify` runs fmt, clippy, the tests and the smoke run. None reads the
real Keychain (`GOOGLEHEALTH_KEYCHAIN_SERVICE` names an empty test service;
the e2e tests keep the vault in a folder of their own, its key in memory), opens a browser
(`GOOGLEHEALTH_CHROME` points nowhere) or reaches Google.

## Keychain

Every new binary prompts once for the vault key. `googlehealth auth key`
raises that dialog once (answer Always Allow); `--no-dialog` never prompts. A
`googlehealth` call that hangs is waiting on that dialog: stop calling it.
