//! `googlehealth records export`: the signed-in account's wearable data
//! over a date range as `records-stream/v1`, on stdout (`--ndjson`) or in
//! `<DIR>/records.ndjson` (`-o`).

use std::io::Write;

use pk_cli_core::dates::{fmt_iso, parse_iso, today_local, Civil};
use pk_cli_core::{output, CliError};
use pk_med_records::{RecordsExport, RecordsWriter, EXPORT_FILE};

use super::{transport, Ctx, BIN};
use crate::cli::{ExportArgs, RecordsCmd};
use crate::export::{self, add_days, days, Range};
use crate::fhir::Context;

/// The first day `--all` reads: before the first Fitbit.
pub const ALL_SINCE: Civil = (2008, 1, 1);

/// Days the default start reaches back before the last export's end:
/// Google revises recent days (a night re-scored, a late sync).
pub const OVERLAP_DAYS: i64 = 3;

/// The first export's default reach.
pub const FIRST_DAYS: i64 = 365;

pub fn run(ctx: &Ctx, cmd: &RecordsCmd) -> Result<(), CliError> {
    let RecordsCmd::Export(a) = cmd;
    export_cmd(ctx, a)
}

/// `YYYY-MM-DD`, a day the month has.
fn date(flag: &str, text: &str) -> Result<Civil, CliError> {
    let c = parse_iso(text)?;
    if add_days(c, 0) != c {
        return Err(CliError::Usage(format!("{flag} {text}: no such day")));
    }
    Ok(c)
}

/// The range from the flags and the profile's last export, checked before
/// anything is read.
pub fn range(a: &ExportArgs, last: Option<&str>, today: Civil) -> Result<Range, CliError> {
    let until = match &a.until {
        Some(u) => date("--until", u)?,
        None => today,
    };
    if days(until) > days(today) + 1 {
        return Err(CliError::Usage(format!(
            "--until {} is in the future",
            fmt_iso(until)
        )));
    }
    let since = if a.all {
        ALL_SINCE
    } else if let Some(s) = &a.since {
        date("--since", s)?
    } else if let Some(l) = last.and_then(|l| parse_iso(l).ok()) {
        add_days(l, -OVERLAP_DAYS)
    } else {
        add_days(until, -(FIRST_DAYS - 1))
    };
    // A derived start after the end: an `--until` before the last export
    // reads that end's year; an export already up to date reads today.
    let since = match (a.since.is_none(), a.until.is_some()) {
        (true, true) if days(since) > days(until) => add_days(until, -(FIRST_DAYS - 1)),
        (true, false) if days(since) > days(until) => until,
        _ => since,
    };
    if days(since) > days(until) {
        return Err(CliError::Usage(format!(
            "--since {} is after --until {}",
            fmt_iso(since),
            fmt_iso(until)
        )));
    }
    Ok(Range { since, until })
}

fn export_cmd(ctx: &Ctx, a: &ExportArgs) -> Result<(), CliError> {
    if !a.ndjson && a.output.is_none() {
        return Err(CliError::Usage(format!(
            "say where the records go: --ndjson for stdout or -o <DIR>; `medrec import --from \
             {BIN} --from-profile <NAME>` runs this export itself"
        )));
    }
    if let Some(org) = &a.org {
        let o = org.trim().to_ascii_lowercase();
        if o != "google-health" && o != "fitbit" {
            return Err(CliError::Usage(format!(
                "--org {org}: googlehealth reads one organization, `google-health`"
            )));
        }
    }
    let (p, settings) = ctx.profile()?;
    let r = range(a, settings.last_export_until.as_deref(), today_local())?;
    let user = ctx.signed_in_user(&p, &settings, a.patient.as_deref())?;
    let file = a
        .output
        .as_deref()
        .map(pk_med_records::create_export_file)
        .transpose()?;
    let t = transport()?;
    let session = ctx.session(&t, &p, &user)?;
    let pulled_at = pk_cli_core::dates::fmt_rfc3339(crate::health::now() as i64);
    let head = export::header(
        super::patients::context(&user, settings.label.clone()),
        Some(r.since),
        &pulled_at,
    );
    let fctx = Context {
        patient: &user,
        pulled_at: &pulled_at,
    };
    let verbose = ctx.common.verbose;
    let quiet = ctx.common.quiet;
    let progress = move |t: &str| {
        if verbose && !quiet {
            eprintln!("reading {t}");
        }
    };
    ctx.note(format!(
        "exporting {} to {} for profile {}",
        fmt_iso(r.since),
        fmt_iso(r.until),
        p.name()
    ));
    let (finished, result, path) = match file {
        None => {
            let stdout = std::io::stdout();
            let mut w = RecordsWriter::start(std::io::BufWriter::new(stdout.lock()), &head)?;
            let result = export::run(
                &session,
                &mut w,
                &fctx,
                &r,
                &settings.scopes,
                a.intraday,
                &progress,
            );
            let finished = match w.finish(rfc3339_now(), result.as_ref().err()) {
                Ok(f) => f,
                // stdout already holds the stream: the error goes to stderr.
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(e.exit_code());
                }
            };
            (finished, result, None)
        }
        Some(mut file) => {
            let mut out = std::io::BufWriter::new(file.file());
            let mut w = RecordsWriter::start(&mut out, &head)?;
            let result = export::run(
                &session,
                &mut w,
                &fctx,
                &r,
                &settings.scopes,
                a.intraday,
                &progress,
            );
            let finished = w.finish(rfc3339_now(), result.as_ref().err())?;
            out.flush()
                .map_err(|e| CliError::Other(format!("writing the export: {e}")))?;
            drop(out);
            let path = file.commit(&finished)?;
            (finished, result, Some(path))
        }
    };
    let trailer = &finished.trailer;
    match result {
        Ok(outcome) => {
            let last = settings.last_export_until.as_deref();
            // A type Google refused before that this run read: its history
            // is owed, so the next default export starts over.
            let now_served = outcome.now_served(&settings.denied);
            let watermark = if !trailer.complete {
                Watermark::Keep
            } else if !now_served.is_empty() {
                Watermark::Clear
            } else {
                advances(&outcome, last, &r)
            };
            // An incomplete stream changes nothing in the profile.
            if watermark != Watermark::Keep {
                let denied = outcome.denied_after(&settings.denied);
                let kept = ctx.update_settings(&p, &user, |s| {
                    s.denied = denied.clone();
                    match watermark {
                        Watermark::Move => {
                            let until = fmt_iso(r.until);
                            if s.last_export_until
                                .as_deref()
                                .is_none_or(|l| l < until.as_str())
                            {
                                s.last_export_until = Some(until);
                            }
                        }
                        Watermark::Clear => s.last_export_until = None,
                        _ => {}
                    }
                });
                // The export is written and whole: what could not be kept is
                // where the next one starts.
                if let Err(e) = kept {
                    eprintln!(
                        "warning: this export is complete, but its last day was not kept for \
                         profile {}: {e}; the next default export reads these days again",
                        p.name()
                    );
                }
            }
            if !quiet {
                match watermark {
                    Watermark::Unread => eprintln!(
                        "not read: {}; the next export reads this range again",
                        outcome.unread.join(", ")
                    ),
                    Watermark::Gap => eprintln!(
                        "the last export's end ({}) is unchanged: this range starts after the \
                         day after it, so the next export reads from there",
                        last.unwrap_or_default()
                    ),
                    Watermark::Partial => eprintln!(
                        "no earlier complete export, and this range is shorter than a year: \
                         the next default export reads the last year"
                    ),
                    Watermark::Clear => eprintln!(
                        "Google now serves {}: the next default export reads the last year \
                         again (`--all` for everything)",
                        now_served.join(", ")
                    ),
                    _ => {}
                }
            }
            if !quiet {
                for c in &outcome.counts {
                    if c.points > 0 || verbose {
                        eprintln!(
                            "  {:<36} {:>6} points  {:>6} observations",
                            c.data_type, c.points, c.observations
                        );
                    }
                }
            }
            match path {
                None => ctx.note(format!(
                    "exported {} observations ({} skipped)",
                    trailer.total(),
                    trailer.skipped.len()
                )),
                Some(path) => {
                    let payload = RecordsExport::new(path.display().to_string(), &finished);
                    if ctx.json() {
                        output::json(&super::to_json(&payload)?);
                    } else {
                        println!(
                            "wrote {} observations to {} ({} skipped)",
                            trailer.total(),
                            path.display(),
                            trailer.skipped.len()
                        );
                    }
                }
            }
            Ok(())
        }
        Err(e) => match path {
            // stdout holds the stream, which ends in its incomplete
            // trailer: the error goes to stderr alone.
            None => {
                eprintln!("error: {e}");
                if let Some(r) = e.remedy() {
                    eprintln!("remedy: {r}");
                }
                std::process::exit(e.exit_code());
            }
            // stdout is free: the error is its one document.
            Some(path) => {
                let complete = path.with_file_name(EXPORT_FILE);
                if !quiet && complete != path && complete.is_file() {
                    eprintln!(
                        "the last complete export, {}, is unchanged",
                        complete.display()
                    );
                }
                Err(e)
            }
        },
    }
}

/// What a complete run does to the profile's `last_export_until`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watermark {
    /// Move it to the run's end.
    Move,
    /// Clear it: history is owed (a type Google now serves).
    Clear,
    /// Leave it: the stream is incomplete.
    Keep,
    /// Leave it: a type was not read.
    Unread,
    /// Leave it: the range starts after the day after it.
    Gap,
    /// Leave it unset: no earlier export, and the range is shorter than
    /// the first export's year.
    Partial,
}

/// Whether a complete run moves `last_export_until` to its end: every
/// type was read (or Google refuses it to this account), and no day is
/// left unread before the range: it starts no later than the day after the
/// last export's end, or, with none, covers the first export's year.
pub fn advances(outcome: &export::Outcome, last: Option<&str>, r: &Range) -> Watermark {
    if !outcome.unread.is_empty() {
        return Watermark::Unread;
    }
    match last.and_then(|l| parse_iso(l).ok()) {
        Some(l) if days(r.since) > days(l) + 1 => Watermark::Gap,
        Some(_) => Watermark::Move,
        None if days(r.since) > days(r.until) - (FIRST_DAYS - 1) => Watermark::Partial,
        None => Watermark::Move,
    }
}

fn rfc3339_now() -> String {
    pk_cli_core::dates::fmt_rfc3339(crate::health::now() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(since: Option<&str>, until: Option<&str>, all: bool) -> ExportArgs {
        ExportArgs {
            patient: None,
            org: None,
            since: since.map(str::to_string),
            until: until.map(str::to_string),
            all,
            intraday: false,
            ndjson: true,
            output: None,
        }
    }

    const TODAY: Civil = (2026, 6, 15);

    #[test]
    fn the_first_export_reads_a_year_and_later_ones_overlap() {
        let r = range(&args(None, None, false), None, TODAY).unwrap();
        assert_eq!((r.since, r.until), ((2025, 6, 16), TODAY));
        let r = range(&args(None, None, false), Some("2026-06-10"), TODAY).unwrap();
        assert_eq!(r.since, (2026, 6, 7));
        let r = range(&args(None, None, true), Some("2026-06-10"), TODAY).unwrap();
        assert_eq!(r.since, ALL_SINCE);
    }

    #[test]
    fn bad_ranges_are_usage_errors() {
        for (s, u) in [
            (Some("2026-06-10"), Some("2026-06-01")),
            (Some("2026-13-01"), None),
            (Some("2026-02-30"), None),
            (None, Some("2027-01-01")),
        ] {
            assert_eq!(
                range(&args(s, u, false), None, TODAY)
                    .unwrap_err()
                    .exit_code(),
                2
            );
        }
    }

    #[test]
    fn an_until_before_the_last_export_reads_its_year() {
        let r = range(
            &args(None, Some("2026-05-31"), false),
            Some("2026-06-10"),
            TODAY,
        )
        .unwrap();
        assert_eq!((r.since, r.until), ((2025, 6, 1), (2026, 5, 31)));
    }

    #[test]
    fn only_a_whole_joined_run_moves_the_watermark() {
        let r = |s, u| Range { since: s, until: u };
        let ok = export::Outcome::default();
        let gap = export::Outcome {
            unread: vec!["heart-rate".into()],
            ..Default::default()
        };
        let june = r((2026, 6, 7), TODAY);
        let year = r((2025, 6, 16), TODAY);
        assert_eq!(advances(&ok, Some("2026-06-10"), &june), Watermark::Move);
        assert_eq!(advances(&gap, Some("2026-06-10"), &june), Watermark::Unread);
        // A range after a gap since the last export leaves it where it is.
        assert_eq!(advances(&ok, Some("2026-06-06"), &june), Watermark::Move);
        assert_eq!(advances(&ok, Some("2026-06-05"), &june), Watermark::Gap);
        // With none, only a run over the first export's year sets it.
        assert_eq!(advances(&ok, None, &june), Watermark::Partial);
        assert_eq!(advances(&ok, None, &year), Watermark::Move);
        assert_eq!(advances(&ok, None, &r(ALL_SINCE, TODAY)), Watermark::Move);
    }

    #[test]
    fn an_export_already_up_to_date_reads_today() {
        let r = range(&args(None, None, false), Some("2026-06-20"), TODAY).unwrap();
        assert_eq!(r.since, TODAY);
    }
}
