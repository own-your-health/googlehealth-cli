# googlehealth

`googlehealth` reads your own wearable data (Fitbit and other devices that
sync to Google) through the
[Google Health API](https://developers.google.com/health), and writes it as
FHIR Observations for [medrec](https://github.com/own-your-health/medrec-cli).
It only reads: every scope it asks for is `.readonly`, and `api` sends only
GETs and roll-up queries.

Unofficial; not affiliated with or endorsed by Google or Fitbit.

It is part of the [own-your-health](https://github.com/own-your-health)
family, built on [cli-common](https://github.com/piekstra/cli-common) and
[medical-common](https://github.com/own-your-health/medical-common).

## Install

```sh
gh release download --repo own-your-health/googlehealth-cli \
  --pattern 'googlehealth-aarch64-apple-darwin.tar.gz*'
shasum -a 256 -c googlehealth-aarch64-apple-darwin.tar.gz.sha256
tar xzf googlehealth-aarch64-apple-darwin.tar.gz && mv googlehealth ~/.local/bin/
```

Or from source: `make install`. Later versions: `googlehealth self-update`.

## Set up

Google Health API access needs an OAuth client in your own Google Cloud
project. [docs/registration.md](docs/registration.md) walks through it
(`googlehealth registration` prints the same in short). Then:

```sh
googlehealth auth set-client --json-stdin < client_secret_XXXX.json
googlehealth profiles add adult1
googlehealth auth login --profile adult1 --label "Adult 1"
googlehealth auth status --profile adult1 --check
```

One profile is one Google account. Every command that uses a sign-in names one
with `--profile`. There is no default, no environment variable names one, and a
lone one is never picked: without it the command is exit 2 and lists the
configured ones. Each profile signs in through its own Chrome profile, so one
person's Google session never signs in another.

The account must be linked in the Google Health (formerly Fitbit) phone app
first; an unlinked account gets exit 3 with that remedy.

## Export

```sh
googlehealth records export --profile adult1 -o ~/exports/googlehealth
googlehealth records export --profile adult1 --ndjson --since 2026-01-01 --until 2026-01-31
```

The output is `records-stream/v1`: a header, one FHIR Observation per line,
and a trailer with counts and anything skipped. medrec runs it itself:
`medrec import --from googlehealth --from-profile adult1`.

| Range flag | Meaning |
|---|---|
| none | From 3 days before the last complete export, or the last 365 days the first time, to today |
| `--since`, `--until` | `YYYY-MM-DD`, inclusive |
| `--all` | From 2008-01-01 |
| `--intraday` | Adds per-sample heart rate and per-minute steps. Large: one request per day per type |

What it exports, one Observation per day unless noted:

| Data | Code | Scope |
|---|---|---|
| Sleep, one per session, with stage minutes | LOINC 93832-4, stages 93831-6, 93830-8, 93829-0, 93828-2 | sleep |
| Resting heart rate | LOINC 40443-4 | health metrics |
| Heart rate variability (RMSSD) | local `hrv-rmssd` | health metrics |
| Oxygen saturation | LOINC 59408-5 | health metrics |
| Breathing rate | LOINC 9279-1 | health metrics |
| Skin temperature deviation from baseline | local `skin-temp-deviation` | health metrics |
| VO2 max estimate | local `vo2-max-estimate` | activity |
| Heart rate (daily mean, with min and max) | LOINC 41924-2 | health metrics |
| Weight, body fat (each reading) | LOINC 29463-7, 41982-0 | health metrics |
| Steps, distance, floors, active calories | LOINC 41950-7, local, 93833-2, local | activity |
| Active minutes, Active Zone Minutes | local | activity |
| Exercise, one per session | LOINC 55411-3, with calories, distance, steps, mean heart rate | activity |
| ECG result (classification only, no waveform) | local | ECG |
| Irregular rhythm notifications | local | IRN |

Local codes are under
`https://github.com/own-your-health/googlehealth-cli/fhir/code`. Every
Observation carries a `wearable-daily`, `wearable-session` or
`wearable-sample` tag, its data type and its civil date as extensions.
Free-text notes are never exported.

A type that was not read is listed in the trailer's `skipped`: a category
whose scope was not granted, or data Google refuses this account, is
`forbidden` (its reason says which; only the first is cured by signing in
again); one Google failed to serve is `upstream`, and the next default
export reads that range again. [docs/api.md](docs/api.md) has the API's behaviour
and limits.

## Commands

| Command | Does |
|---|---|
| `auth login`, `status`, `logout`, `set-client`, `key` | Sign-in and the OAuth client |
| `auth reset` | Remove every sign-in, the client's secret and the vault's key, for every `--config` (`auth-reset/v1`): the way out when the key is lost. Asks first |
| `patients list` | The profile's signed-in account (`patient-list/v1`) |
| `records export` | The export above |
| `api GET <path>` | A read-only passthrough, e.g. `api GET v4/users/me/identity` |
| `profiles list`, `add`, `rename`, `remove`, `leftovers` | Profiles (`profile-list/v1`, `profile-change/v1`, `profile-leftovers/v1`, `profile-leftover-removed/v1`) |
| `config path`, `show`, `set`, `unset` | Settings |
| `registration` | What Google Cloud needs |
| `info`, `self-update`, `completions` | Family standards |

`--json` on every command. Exit codes:

| Code | Meaning |
|---|---|
| 0 | Done |
| 1 | Something on this machine, with `error.reason` `key_not_read` when the vault's key was not given: its Keychain dialog was denied, or the keychain is locked with nobody to ask; for every command but `auth key`. At a terminal the command waits while the dialog is open; without one it waits 60 seconds and is exit 3 (`key_not_read`): do not run it again at once, since each run raises another dialog; answer it, or run `googlehealth auth key` at the screen. `GOOGLEHEALTH_KEYCHAIN_WAIT` sets another wait in seconds, `0` for none |
| 2 | Usage, `--profile` missing or unknown included |
| 3 | A sign-in is missing, ended or refused, or was removed while the command ran (`no_credential`). With `error.reason` `key_not_read` it is the Keychain instead: `auth key` was refused or not answered, `profiles leftovers` with `--no-dialog` or `--wait` did not get the key, or a read without a terminal ran past its wait. Answer the dialog; a new sign-in does not help |
| 4 | Not found |
| 5 | Google, or a keychain out of reach (`error.reason` `keychain_unreachable`: the process outlived its login session, or runs with another HOME), or another googlehealth holding the sign-in lock |
| 6 | Needs a confirmation (`profiles remove`, `profiles leftovers --remove`, `auth reset`, `auth logout --revoke`): pass `--force` |

A key that was not given is exit 1 from every command but `auth key`, and exit 3
from `auth key` (cli-common's `auth key` contract, DESIGN.md §1.4). A script that
must tell "allow the keychain's dialog" from "sign in again" reads
`error.reason`: `key_not_read` is the dialog, whatever the exit code.

A run asks Google for a new token once: when that fails, every later request of
the run gives the same error with nothing sent. A sign-in removed while a run
reads (`auth logout`, `profiles remove` or `auth reset` elsewhere) ends it at
its next request, exit 3 with `error.reason` `no_credential`; an export that
had begun ends incomplete.

`records export --ndjson` that fails before its stream begins, without
`--json`, prints the error line, then its `--json` error document as the last
line of stderr, so medrec reads why; stdout stays empty.

## Profiles

`profiles rename <FROM> <TO>` changes the name and nothing else: the profile
stays signed in and the next export starts where the last one ended. `medrec
refresh` finds a source's login by the profile's name, so bind the source again
after a rename: `medrec --profile <FOLDER> refresh add --source <ID>
--provider-profile <NEW NAME>`.

What googlehealth keeps for a profile is the vault entry `<storage
name>/google-health/<health user id>` and the Chrome profile
`browser-profile-<storage name>`. A storage name is a profile's own and never
changes: the name the profile was added with, or for one added since `profiles
rename` came, that name and 16 random hex digits (`storage_name` in the
config). So a profile removed and added again, or a config made anew, starts
signed out.

`profiles remove` removes the sign-in and the Chrome profile. It is refused,
with nothing changed, while a Chrome window is open on that profile. `auth
logout` removes the sign-in and leaves the Chrome profile. Neither tells Google:
what it allowed stays listed at <https://myaccount.google.com/connections>.
`auth logout --revoke` ends it there too, after asking. That ends every sign-in of the same
Google account with any client of your Google Cloud project: another profile's,
and another tool's that uses the project.

`profiles leftovers` lists what is kept that no profile in this config has, and
`--remove <STORAGE_NAME>` deletes one after asking. Another `--config` of yours
may still use a listed one.

## Upgrading

### To v0.3.0

On cli-common v0.57.0 and medical-common v0.6.21. Nothing to do for sign-ins.
Scripts change where they relied on one of these:

- `auth reset` is cli-common's: `auth-reset/v1` keeps `entries_removed` and adds
  `sessions_removed` (the same count), `shared_removed` (the OAuth client's
  secret, when it was there), `ended_at_provider: false` and, where the names
  read without a dialog, `entries_of_no_profile`. Its question and its line on
  stderr are worded anew.
- A run's first failed renewal is its last, and a run whose sign-in was removed
  stops at its next request (exit 3, `no_credential`): an export that went on
  with the tokens it held now ends there.
- A command that nobody watches no longer waits for ever for the keychain:
  without a terminal it ends after 60 seconds with exit 3 (`key_not_read`).
- A missing, unknown or malformed `--profile` has a reason in the JSON error:
  `profile_required`, `profile_unknown`, `profile_invalid`. Exit 2, as before.
- `records export --ndjson` without `--json` that fails before its stream begins
  ends stderr with its error document.

Going back: the first `profiles add` or `rename` of this release keeps
the config as it was, in `config.json.before-storage-names`. To return to
v0.2.0, install it and put that file in the place of `config.json`. Profiles
added since are not in it.

### To v0.2.0

Nothing to do for sign-ins: the profiles you have keep their names, sign-ins,
Chrome profiles and settings. Scripts change where they relied on one of these:

- `GOOGLEHEALTH_PROFILE` is not read. Pass `--profile`.
- `profiles add` and `profiles remove` print `profile-change/v1`: `action` says
  what happened, `name` is what was `profile`, and `added`, `sign_ins_deleted`
  and `browser_profile_removed` are gone.
- `profiles add` of a configured profile is exit 2 (it was 0), and `profiles
  remove` of one that is not is exit 2 (it was 4). A setup step that may run
  twice checks `profiles list --json` first.
- `--profile` is exit 2 with a command that uses no sign-in (`config`,
  `profiles`, `registration`, `info`, `auth set-client`, `auth key` and so on).
- A keychain that is out of reach is exit 5 (it was 1), with `error.reason`
  `keychain_unreachable`. An ordinary command whose Keychain dialog was denied is
  exit 1 as before, now with `error.reason` `key_not_read`, also from `auth
  status --check`, which said the sign-in was not valid.
- `auth login` and `auth set-client` ask the keychain before a browser opens or
  the secret is read.
- `auth status` says `"authenticated": true` only when the sign-in is in the
  vault, and `patients list` lists the account only then. Both went by the config
  alone. `profiles list` at a terminal does the same.
- `auth logout --revoke` asks first, since it signs out every tool that uses the
  account with the same Google Cloud project. Without a terminal it needs
  `--force` (exit 6).
- `auth logout --revoke` removes the sign-in here when Google does not confirm
  the revocation too, with a warning. It stopped before, when Google could not
  be reached.
- An export whose last day could not be kept in the config succeeds with a
  warning. It failed, after the whole export was written.

Going back to v0.1.0 works until a profile is added or renamed. After that
v0.1.0 refuses the config (exit 1, "was written by a newer version") and
changes nothing. Before going back, remove each profile added since and rename
each renamed one back, with this release. A profile removed for this is added
and signed in again there.

## License

Copyright (C) 2026 Caleb Piekstra. Licensed under the GNU Affero General Public License,
version 3 only (AGPL-3.0-only); see LICENSE.
