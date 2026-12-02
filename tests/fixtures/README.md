# Fixtures

Every file here is written from Google's public Google Health API reference
(developers.google.com/health, its v4 discovery document and the examples on
its pages), read 2026-12-02. None is a capture: no value, date, device, count
or sequence comes from a real account. Every value is invented.

- `identity.json`, `token.json`, `token_refresh.json`: `users/me/identity`
  and Google's token endpoint answers. Ids and tokens are obvious dummies
  (`0000example0001`, `synthetic-…`).
- `sleep_reconcile.json`, `daily_*.json`: `dataPoints:reconcile` answers.
- `rollup_*.json`: `dataPoints:dailyRollUp` answers, one per data type the
  export rolls up. `rollup_steps.json` has a day with a zero and a day with
  no value, as Google documents for a worn day without steps and an unworn
  day.
- `*_list.json`: `dataPoints` list answers.
- `error_*.json`: Google's error shape, from its troubleshooting page.

Device names are `Example Band 1`. Text fields hold `invented note`.
`tests/fixture_shapes.rs` checks that these files keep the fields the export
reads, and `tests/no_personal_data.rs` scans every tracked file.
