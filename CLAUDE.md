# CLAUDE.md

See **[AGENTS.md](AGENTS.md)**, the canonical guide for this repo. Claude-specific notes:

- Never read, print or summarize a real data point. Use the tests' mock or
  the synthetic fixtures; against a real account, report counts, statuses
  and exit codes only.
- A sign-in is the owner's to do (Google's consent page). Record it as a
  `twapp action` with the exact command, and make one attempt per account.
- If a `googlehealth` call hangs, it is waiting on a Keychain approval. Stop
  calling it; a retry only raises another dialog.
- Read `docs/api.md` before changing sign-in or export, and update it in the
  same change.
