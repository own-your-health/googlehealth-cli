# Security

Report a vulnerability privately through GitHub's "Report a vulnerability"
on this repository. Please do not open a public issue.

## What googlehealth protects

- **Tokens and the client secret** live only in the CLI's vault: encrypted
  files under the config directory, sealed with one key in the macOS
  Keychain (service `piekstra.googlehealth`). They are never printed,
  logged, written anywhere else, or passed in argv. The client secret
  arrives on stdin (`auth set-client --stdin` or `--json-stdin`).
- **The refresh token** keeps a sign-in usable until the person removes the
  app's access at myaccount.google.com, it goes unused for six months, or
  (for a project in Testing) seven days pass. `googlehealth auth logout
  --revoke` revokes it at Google and deletes it.
- **Scopes** are read-only, and only the five Google Health categories.
  `api` sends GETs, and POSTs only to `:rollUp` and `:dailyRollUp`, which
  read.
- **Profiles** keep accounts apart. Every command that uses a sign-in names
  its profile, with no default. Each profile signs in through its own
  Chrome profile (`~/Library/Application Support/googlehealth/`, owner
  only), so one Google account's cookies never sign in another.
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
