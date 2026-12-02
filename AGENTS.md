# AGENTS.md — googlehealth-cli

`googlehealth` reads a household member's own wearable data through the
Google Health API (v4), as FHIR Observations in `records-stream/v1` for
medrec. It conforms to piekstra-cli/1 and the `health-records/v1` profile,
on the `pk-cli-*` crates from
[cli-common](https://github.com/piekstra/cli-common) (v0.40.0) and
`pk-med-records` from medical-common (v0.6.14).

## Layout

| File | Owns |
|---|---|
| `src/main.rs` | Dispatch, `info`, exit codes. |
| `src/cli.rs` | The clap tree. |
| `src/commands/*.rs` | One module per command group. `mod.rs` holds `Ctx`: config, `--profile`, the vault, the refresh lock, the browser opener. |
| `src/google.rs` | Google's endpoints and the five scopes. |
| `src/config.rs` | The client id, endpoint overrides (tests), and per-profile settings: the Google Health user id, label, granted scopes, last export's end. |
| `src/vault.rs` | The vault behind a trait (memory in tests). Entry names. |
| `src/health.rs` | `Session`: the access token, renewal under the lock, retries (429, 5xx with Retry-After; a 401 once after renewal), paging, `dailyRollUp`, and Google's errors mapped to exit codes. |
| `src/fhir.rs` | Data points to Observations: codes, units, ids, tags, civil dates. |
| `src/export.rs` | The data types, how each is read (reconcile, list, roll-up, day by day), filters, chunking to Google's range limits, skips, and the stream header. |
| `src/signin.rs` | A profile's own Chrome window. |
| `tests/support/mock.rs` | Google's token endpoint and API on 127.0.0.1, serving the fixtures. |
| `docs/api.md` | Google's behaviour and traps. Read it before changing sign-in or export, and change it in the same commit. |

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
the e2e tests use an in-memory vault), opens a browser
(`GOOGLEHEALTH_CHROME` points nowhere) or reaches Google.

## Keychain

Every new binary prompts once for the vault key. `googlehealth auth key`
checks it with someone at the screen; `--no-dialog` never prompts. A
`googlehealth` call that hangs is waiting on that dialog: stop calling it.
