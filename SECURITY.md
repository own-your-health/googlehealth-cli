# Security

Report a vulnerability privately through GitHub's "Report a vulnerability"
on this repository. Please do not open a public issue.

## What googlehealth protects

- **Tokens and the client secret** live only in the CLI's vault: encrypted
  files under the config directory, sealed with one key in the macOS
  Keychain (service `piekstra.googlehealth`). A sign-in's entry is named
  `<storage name>/google-health/<health user id>`. Every write and removal of
  one holds a lock, `~/.config/googlehealth/token-refresh.lock`. They are
  never printed, logged, written anywhere else, or passed in argv. The client
  secret arrives on stdin (`auth set-client --stdin` or `--json-stdin`).
- **The config** holds no secret. The first storage name written to it leaves a
  copy of the file as it was beside it, `config.json.before-storage-names`
  (`0600`), for going back to a release before; it holds the same kind of content.
- **The refresh token** keeps a sign-in usable until the person removes the
  app's access at myaccount.google.com, it goes unused for six months, or
  (for a project in Testing) seven days pass. `googlehealth auth logout
  --revoke` revokes it at Google while it is still stored, then deletes it; a
  revocation Google does not confirm is said, with where the person ends it.
  `auth logout`, `profiles remove`, `profiles leftovers --remove` and `auth
  reset` without it delete what is here and tell Google nothing. A sign-in that
  Google granted and googlehealth could not store is not revoked, since that
  would end every sign-in of the same Google account with any client of the Cloud
  project: the error says where it is listed.
- **A sign-in belongs to one profile.** It is stored only while the profile that
  asked for it is still in the config, and so is a renewal. A profile removed
  meanwhile, and added again under its name too, gets nothing.
- **Removal.** `auth logout` deletes the sign-in and then clears the account
  from the config. `profiles remove` starts with the Chrome profile and, with
  Chrome open on it, removes nothing; then it deletes the sign-in and the
  profile. Both read the vault's key first: when the keychain does not give it
  they stop with nothing changed, and when it is lost they go on. `profiles
  leftovers --remove` stops then, and `auth reset` is the way out: it removes
  every sign-in, the client's secret and the key, for every `--config`, since
  all of them share the vault.
- **Scopes** are read-only, and only the five Google Health categories.
  `api` sends GETs, and POSTs only to `:rollUp` and `:dailyRollUp`, which
  read.
- **Profiles** keep accounts apart. Every command that uses a sign-in names
  its profile with `--profile`: no default, and no environment variable. The
  config holds the profiles' names and storage names, each one's health user id,
  label and granted categories, and no token. Each profile signs in through its
  own Chrome profile (`browser-profile-<storage name>` under `~/Library/Application
  Support/googlehealth/`, owner only), so one Google account's cookies never sign
  in another.
- **The sign-in redirect** ends at `127.0.0.1`, and its `state` and PKCE
  S256 verifier are checked.
- **Tokens go only to Google's endpoints**, over https. The endpoint
  overrides (`api_base`, `token_url`, `authorize_url`, for tests) accept only
  Google's own hosts or this machine, and one edited into the config by hand
  outside those is ignored.
- **Exports** are written under a temporary name owner-only and renamed
  into place only when the stream is complete.
- **The repository** carries no personal data. `tests/no_personal_data.rs`
  scans every tracked file.
