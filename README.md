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

One profile is one Google account. There is no default profile: every
command that uses a sign-in names one (`--profile` or
`GOOGLEHEALTH_PROFILE`). Each profile signs in through its own Chrome
profile, so one person's Google session never signs in another.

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
| `patients list` | The profile's signed-in account (`patient-list/v1`) |
| `records export` | The export above |
| `api GET <path>` | A read-only passthrough, e.g. `api GET v4/users/me/identity` |
| `profiles list`, `add`, `remove` | Profiles |
| `config path`, `show`, `set`, `unset` | Settings |
| `registration` | What Google Cloud needs |
| `info`, `self-update`, `completions` | Family standards |

`--json` on every command; exit codes 0 ok, 2 usage, 3 sign-in, 4 not
found, 5 upstream, 6 confirmation required.

## License

Copyright (C) 2026 Caleb Piekstra. Licensed under the GNU Affero General Public License,
version 3 only (AGPL-3.0-only); see LICENSE.
