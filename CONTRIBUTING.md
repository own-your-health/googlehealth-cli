# Contributing

1. `make verify` must pass: formatting, clippy with warnings denied, the
   offline tests and the smoke run.
2. Test data is invented (`tests/fixtures/README.md`). Never commit a
   capture of a real account's data, token or response.
3. Change `docs/api.md` with any change to how googlehealth talks to
   Google, and `docs/registration.md` with any change to the scopes.
4. Keep `records-stream/v1` exactly as medical-common defines it; medrec
   reads it.

Pull requests are reviewed before merge; `main` is protected.
