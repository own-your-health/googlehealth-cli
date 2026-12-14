//! `records export`: every data type googlehealth reads, over a bounded
//! date range, as FHIR Observations in a `records-stream/v1` stream.
//!
//! Each data type is read in the way Google recommends for it: `reconcile`
//! for sleep and the daily types (one authoritative value where two devices
//! overlap), `dailyRollUp` for daily totals of interval data, `list` for
//! readings and exercise sessions. Ranges are cut to Google's per-request
//! limits (14 days for heart rate and active minutes, 90 for the rest). A
//! type whose scope was not granted, or that Google refuses, is a skip in
//! the trailer; a sign-in problem stops the export.

use std::io::Write;

use pk_cli_core::dates::{civil_from_unix, fmt_iso, Civil};
use pk_cli_core::CliError;
use pk_med_records::stream::skip;
use pk_med_records::{Header, RawResource, RecordsWriter, Skip};
use serde_json::Value;

use crate::fhir::{self, Context};

/// What the export reads from: the signed-in session, or a test's stand-in.
pub trait Source {
    fn points(
        &self,
        data_type: &str,
        reconcile: bool,
        filter: Option<&str>,
        page_size: u32,
    ) -> Result<Vec<Value>, CliError>;
    fn daily_rollup(
        &self,
        data_type: &str,
        start: Civil,
        end: Civil,
    ) -> Result<Vec<Value>, CliError>;
    /// Whether the run's renewal failed: then no request of it can be
    /// answered, and an error is not a skip but the end of the export.
    fn renewal_failed(&self) -> bool {
        false
    }
}

impl<T: pk_cli_core::transport::Transport> Source for crate::health::Session<'_, T> {
    fn points(
        &self,
        data_type: &str,
        reconcile: bool,
        filter: Option<&str>,
        page_size: u32,
    ) -> Result<Vec<Value>, CliError> {
        crate::health::Session::points(self, data_type, reconcile, filter, page_size)
    }
    fn daily_rollup(
        &self,
        data_type: &str,
        start: Civil,
        end: Civil,
    ) -> Result<Vec<Value>, CliError> {
        crate::health::Session::daily_rollup(self, data_type, start, end)
    }
    fn renewal_failed(&self) -> bool {
        crate::health::Session::renewal_failed(self)
    }
}

/// How a data type is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// `reconcile`, filtered on `<snake>.date`.
    Daily,
    /// `reconcile`, filtered on the session's civil end time.
    Sleep,
    /// `list`, filtered on the sample's civil time.
    Sample,
    /// `list`, filtered on the session's civil start time.
    Session,
    /// `list`, filtered on the physical start time from below only (the
    /// only filter Google takes for these); the upper bound is applied here.
    Event,
    /// `dailyRollUp`, at most this many days a request.
    Rollup(i64),
    /// `list` of minute-level data, only with `--intraday`.
    Intraday,
}

/// One data type the export reads.
#[derive(Debug, Clone, Copy)]
pub struct Kind {
    /// Google's id in a path (`daily-resting-heart-rate`).
    pub data_type: &'static str,
    pub read: Read,
    /// The scope it needs, after `googlehealth.`.
    pub scope: &'static str,
}

const HM: &str = "health_metrics_and_measurements.readonly";
const AF: &str = "activity_and_fitness.readonly";

/// Every data type, in the order the export reads them.
pub const KINDS: &[Kind] = &[
    Kind {
        data_type: "sleep",
        read: Read::Sleep,
        scope: "sleep.readonly",
    },
    Kind {
        data_type: "daily-resting-heart-rate",
        read: Read::Daily,
        scope: HM,
    },
    Kind {
        data_type: "daily-heart-rate-variability",
        read: Read::Daily,
        scope: HM,
    },
    Kind {
        data_type: "daily-oxygen-saturation",
        read: Read::Daily,
        scope: HM,
    },
    Kind {
        data_type: "daily-respiratory-rate",
        read: Read::Daily,
        scope: HM,
    },
    Kind {
        data_type: "daily-sleep-temperature-derivations",
        read: Read::Daily,
        scope: HM,
    },
    Kind {
        data_type: "daily-vo2-max",
        read: Read::Daily,
        scope: AF,
    },
    Kind {
        data_type: "heart-rate",
        read: Read::Rollup(14),
        scope: HM,
    },
    Kind {
        data_type: "weight",
        read: Read::Sample,
        scope: HM,
    },
    Kind {
        data_type: "body-fat",
        read: Read::Sample,
        scope: HM,
    },
    Kind {
        data_type: "steps",
        read: Read::Rollup(90),
        scope: AF,
    },
    Kind {
        data_type: "distance",
        read: Read::Rollup(90),
        scope: AF,
    },
    Kind {
        data_type: "floors",
        read: Read::Rollup(90),
        scope: AF,
    },
    Kind {
        data_type: "active-energy-burned",
        read: Read::Rollup(90),
        scope: AF,
    },
    Kind {
        data_type: "active-minutes",
        read: Read::Rollup(14),
        scope: AF,
    },
    Kind {
        data_type: "active-zone-minutes",
        read: Read::Rollup(90),
        scope: AF,
    },
    Kind {
        data_type: "exercise",
        read: Read::Session,
        scope: AF,
    },
    Kind {
        data_type: "electrocardiogram",
        read: Read::Event,
        scope: "ecg.readonly",
    },
    Kind {
        data_type: "irregular-rhythm-notification",
        read: Read::Event,
        scope: "irn.readonly",
    },
];

/// Minute-level types, only with `--intraday`.
pub const INTRADAY: &[Kind] = &[
    Kind {
        data_type: "heart-rate",
        read: Read::Intraday,
        scope: HM,
    },
    Kind {
        data_type: "steps",
        read: Read::Intraday,
        scope: AF,
    },
];

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
pub fn days(c: Civil) -> i64 {
    let (y, m, d) = c;
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn add_days(c: Civil, n: i64) -> Civil {
    civil_from_unix((days(c) + n) * 86_400)
}

/// `[since, until]`, inclusive, as the export reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub since: Civil,
    pub until: Civil,
}

impl Range {
    /// The day after `until`: every filter's exclusive upper bound.
    pub fn end(&self) -> Civil {
        add_days(self.until, 1)
    }

    /// `[start, end)` windows of at most `n` days, oldest first.
    pub fn chunks(&self, n: i64) -> Vec<(Civil, Civil)> {
        let mut out = Vec::new();
        let end = days(self.end());
        let mut s = days(self.since);
        while s < end {
            let e = (s + n).min(end);
            out.push((civil_from_unix(s * 86_400), civil_from_unix(e * 86_400)));
            s = e;
        }
        out
    }
}

/// `data_type` as a filter spells it.
pub fn snake(data_type: &str) -> String {
    data_type.replace('-', "_")
}

/// The filter a `list` or `reconcile` of `kind` takes for `range`.
pub fn filter(kind: &Kind, range: &Range) -> Option<String> {
    let s = snake(kind.data_type);
    let a = fmt_iso(range.since);
    let b = fmt_iso(range.end());
    Some(match kind.read {
        Read::Daily => format!(r#"{s}.date >= "{a}" AND {s}.date < "{b}""#),
        Read::Sleep => format!(
            r#"{s}.interval.civil_end_time >= "{a}" AND {s}.interval.civil_end_time < "{b}""#
        ),
        Read::Sample => format!(
            r#"{s}.sample_time.civil_time >= "{a}T00:00:00" AND {s}.sample_time.civil_time < "{b}T00:00:00""#
        ),
        Read::Session => format!(
            r#"{s}.interval.civil_start_time >= "{a}" AND {s}.interval.civil_start_time < "{b}""#
        ),
        // A day early: the bound is physical (UTC) and the person's day may
        // start before it. The civil date is checked afterwards.
        Read::Event => format!(
            r#"{s}.interval.start_time >= "{}T00:00:00Z""#,
            fmt_iso(add_days(range.since, -1))
        ),
        Read::Intraday => match kind.data_type {
            "heart-rate" => format!(
                r#"{s}.sample_time.civil_time >= "{a}T00:00:00" AND {s}.sample_time.civil_time < "{b}T00:00:00""#
            ),
            _ => format!(
                r#"{s}.interval.civil_start_time >= "{a}T00:00:00" AND {s}.interval.civil_start_time < "{b}T00:00:00""#
            ),
        },
        Read::Rollup(_) => return None,
    })
}

fn page_size(kind: &Kind) -> u32 {
    match kind.read {
        Read::Sleep | Read::Session => 25,
        Read::Intraday => 10_000,
        _ => 1_000,
    }
}

/// The Observation a point of `kind` maps to, if any.
fn map(kind: &Kind, point: &Value, ctx: &Context<'_>) -> Option<Value> {
    match (kind.read, kind.data_type) {
        (Read::Sleep, _) => fhir::sleep(point, ctx),
        (Read::Daily, t) => fhir::daily_point(t, point, ctx),
        (Read::Rollup(_), t) => fhir::rollup(t, point, ctx),
        (_, "weight") => fhir::weight(point, ctx),
        (_, "body-fat") => fhir::body_fat(point, ctx),
        (_, "exercise") => fhir::exercise(point, ctx),
        (_, "electrocardiogram") => fhir::ecg(point, ctx),
        (_, "irregular-rhythm-notification") => fhir::irn(point, ctx),
        (Read::Intraday, "heart-rate") => fhir::heart_rate_sample(point, ctx),
        (Read::Intraday, "steps") => fhir::steps_sample(point, ctx),
        _ => None,
    }
}

/// The civil date an Observation is about (its `civil-date` extension).
pub fn civil_date_of(obs: &Value) -> Option<String> {
    obs["extension"]
        .as_array()?
        .iter()
        .find(|e| {
            e["url"]
                .as_str()
                .is_some_and(|u| u.ends_with("/civil-date"))
        })
        .and_then(|e| e["valueDate"].as_str())
        .map(str::to_string)
}

/// How many points one type gave and how many became Observations.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct TypeCount {
    pub data_type: String,
    pub points: usize,
    pub observations: usize,
}

/// What one run read.
#[derive(Debug, Default)]
pub struct Outcome {
    pub counts: Vec<TypeCount>,
    /// Types the run could not read for a reason that may pass (Google
    /// failing, a range it refused): their days in the range are not all
    /// in the stream, so the next default export must read them again.
    /// Types Google refuses this account (not granted, access denied) are
    /// not here: reading again would not change that.
    pub unread: Vec<String>,
    /// Types Google refused this account: a scope it would not honour, or
    /// `DATA_ACCESS_DENIED`. Each is a `forbidden` skip.
    pub denied: Vec<String>,
    /// Types this run read. Every list here names a type by its label
    /// (`heart-rate (intraday)` for an intraday read).
    pub served: Vec<String>,
}

impl Outcome {
    /// A profile's denied types after this run: the earlier ones this run
    /// did not read (not attempted, or failed), and the ones it was refused.
    pub fn denied_after(&self, before: &[String]) -> Vec<String> {
        let mut out: Vec<String> = before
            .iter()
            .filter(|t| !self.served.contains(t) && !self.denied.contains(t))
            .cloned()
            .collect();
        out.extend(self.denied.iter().cloned());
        out
    }

    /// The types refused before that this run read.
    pub fn now_served<'a>(&self, before: &'a [String]) -> Vec<&'a str> {
        before
            .iter()
            .filter(|t| self.served.contains(t))
            .map(String::as_str)
            .collect()
    }
}

/// Read every kind over `range` and write its Observations. A sign-in
/// error stops the run and is returned; Google refusing one type (a scope,
/// access to that data) is a `forbidden` skip, and any other error of one
/// type is that type's skip and listed in `Outcome::unread`.
pub fn run<W: Write>(
    source: &dyn Source,
    writer: &mut RecordsWriter<W>,
    ctx: &Context<'_>,
    range: &Range,
    granted: &[String],
    intraday: bool,
    progress: &dyn Fn(&str),
) -> Result<Outcome, CliError> {
    let mut counts = Vec::new();
    let mut unread = Vec::new();
    let mut denied = Vec::new();
    let mut served = Vec::new();
    let kinds = KINDS
        .iter()
        .chain(if intraday { INTRADAY } else { &[] }.iter());
    let lo = fmt_iso(range.since);
    let hi = fmt_iso(range.until);
    for kind in kinds {
        let label = match kind.read {
            Read::Intraday => format!("{} (intraday)", kind.data_type),
            _ => kind.data_type.to_string(),
        };
        if !granted.iter().any(|g| g == kind.scope) {
            writer.skip(Skip::search(
                format!("Observation?data-type={}", kind.data_type),
                skip::FORBIDDEN,
                format!(
                    "not read: the sign-in does not include Google's {} permission",
                    kind.scope
                ),
            ));
            continue;
        }
        progress(&label);
        let points = match read(source, kind, range) {
            Ok(p) => p,
            Err(e)
                if e.reason() == Some(crate::health::MISSING_SCOPE)
                    || e.reason() == Some(crate::health::DATA_DENIED) =>
            {
                denied.push(label.clone());
                let why = if e.reason() == Some(crate::health::DATA_DENIED) {
                    "Google refuses this account's data of this type; signing in again does \
                     not change it"
                } else {
                    "Google refuses the sign-in's permission for this type; sign in again and \
                     allow it"
                };
                writer.skip(Skip::search(
                    format!("Observation?data-type={}", kind.data_type),
                    skip::FORBIDDEN,
                    format!("{why}: {}", e.message()),
                ));
                continue;
            }
            // No token: none of the types left can be read either, so the
            // export ends incomplete rather than skip them all.
            Err(e) if e.exit_code() == 3 || source.renewal_failed() => return Err(e),
            Err(e) => {
                unread.push(label.clone());
                writer.skip(Skip::search(
                    format!("Observation?data-type={}", kind.data_type),
                    if e.exit_code() == 4 {
                        skip::NOT_FOUND
                    } else {
                        skip::UPSTREAM
                    },
                    e.message().to_string(),
                ));
                continue;
            }
        };
        served.push(label.clone());
        let mut c = TypeCount {
            data_type: label,
            points: points.len(),
            observations: 0,
        };
        for p in &points {
            let Some(obs) = map(kind, p, ctx) else {
                continue;
            };
            // Readings Google filters by physical time are kept only on the
            // person's days in the range.
            if let Some(d) = civil_date_of(&obs) {
                if d < lo || d > hi {
                    continue;
                }
            }
            let raw = RawResource::from_value(&obs)?;
            if writer.resource(&raw)? {
                c.observations += 1;
            }
        }
        counts.push(c);
    }
    Ok(Outcome {
        counts,
        unread,
        denied,
        served,
    })
}

fn read(source: &dyn Source, kind: &Kind, range: &Range) -> Result<Vec<Value>, CliError> {
    match kind.read {
        Read::Rollup(n) => {
            let mut out = Vec::new();
            for (s, e) in range.chunks(n) {
                out.extend(source.daily_rollup(kind.data_type, s, e)?);
            }
            Ok(out)
        }
        Read::Event => {
            let f = filter(kind, range);
            match source.points(kind.data_type, false, f.as_deref(), page_size(kind)) {
                // A type whose filter Google does not take is read whole
                // and cut to the range here.
                Err(e) if e.reason() == Some(pk_cli_core::Reason::BadRequest) => {
                    source.points(kind.data_type, false, None, page_size(kind))
                }
                other => other,
            }
        }
        Read::Intraday => {
            // A day at a time: a minute-level day is about 1,440 points.
            let mut out = Vec::new();
            for (s, e) in range.chunks(1) {
                let day = Range {
                    since: s,
                    until: add_days(e, -1),
                };
                out.extend(source.points(
                    kind.data_type,
                    false,
                    filter(kind, &day).as_deref(),
                    page_size(kind),
                )?);
            }
            Ok(out)
        }
        // Reconciled: one point where several sources (a watch and the
        // phone app) recorded the same night, reading or workout.
        Read::Daily | Read::Sleep | Read::Sample | Read::Session => source.points(
            kind.data_type,
            true,
            filter(kind, range).as_deref(),
            page_size(kind),
        ),
    }
}

/// The header's `method`: data a device recorded, read through its
/// vendor's API and mapped to FHIR here (medical-common `dto::method`).
pub const METHOD: &str = "device-api";

/// The export's header.
pub fn header(
    patient: pk_med_records::PatientContext,
    since: Option<Civil>,
    pulled_at: &str,
) -> Header {
    let org = organization();
    let mut h = Header::new(
        pk_med_records::Source::new(crate::health::BIN, env!("CARGO_PKG_VERSION")),
        org,
        patient,
        pulled_at,
    );
    h.since = since.map(fmt_iso);
    h.method = Some(METHOD.into());
    h
}

/// Google Health, as the stream's organization.
pub fn organization() -> pk_med_records::Organization {
    pk_med_records::Organization {
        id: "google-health".into(),
        name: "Google Health".into(),
        fhir_base: format!("{}/{}", crate::google::API_BASE, crate::google::API_VERSION),
        vendor: Some("google".into()),
        location: None,
        aliases: vec!["fitbit".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_types_are_remembered_until_one_is_read() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let before = v(&["irregular-rhythm-notification", "heart-rate (intraday)"]);
        // A plain export reads the daily heart-rate, not the intraday one,
        // and Google fails the IRN read: both stay owed.
        let o = Outcome {
            served: v(&["heart-rate", "sleep"]),
            unread: v(&["irregular-rhythm-notification"]),
            ..Default::default()
        };
        assert!(o.now_served(&before).is_empty());
        assert_eq!(o.denied_after(&before), before);
        // Then Google serves the IRN.
        let o = Outcome {
            served: v(&["irregular-rhythm-notification"]),
            ..Default::default()
        };
        assert_eq!(o.now_served(&before), ["irregular-rhythm-notification"]);
        assert_eq!(o.denied_after(&before), v(&["heart-rate (intraday)"]));
    }

    #[test]
    fn day_arithmetic_crosses_months_and_leap_days() {
        assert_eq!(days((1970, 1, 1)), 0);
        assert_eq!(add_days((2028, 2, 28), 1), (2028, 2, 29));
        assert_eq!(add_days((2026, 12, 31), 1), (2027, 1, 1));
        assert_eq!(add_days((2026, 3, 1), -1), (2026, 2, 28));
    }

    #[test]
    fn ranges_cut_to_googles_limits() {
        let r = Range {
            since: (2026, 1, 1),
            until: (2026, 1, 31),
        };
        let c = r.chunks(14);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], ((2026, 1, 1), (2026, 1, 15)));
        assert_eq!(c[2], ((2026, 1, 29), (2026, 2, 1)));
        let one = Range {
            since: (2026, 1, 1),
            until: (2026, 1, 1),
        };
        assert_eq!(one.chunks(90), [((2026, 1, 1), (2026, 1, 2))]);
    }

    #[test]
    fn filters_are_googles_syntax() {
        let r = Range {
            since: (2026, 3, 1),
            until: (2026, 3, 14),
        };
        let k = |t| KINDS.iter().find(|k| k.data_type == t).unwrap();
        assert_eq!(
            filter(k("sleep"), &r).unwrap(),
            r#"sleep.interval.civil_end_time >= "2026-03-01" AND sleep.interval.civil_end_time < "2026-03-15""#
        );
        assert_eq!(
            filter(k("daily-heart-rate-variability"), &r).unwrap(),
            r#"daily_heart_rate_variability.date >= "2026-03-01" AND daily_heart_rate_variability.date < "2026-03-15""#
        );
        assert_eq!(
            filter(k("body-fat"), &r).unwrap(),
            r#"body_fat.sample_time.civil_time >= "2026-03-01T00:00:00" AND body_fat.sample_time.civil_time < "2026-03-15T00:00:00""#
        );
        assert_eq!(
            filter(k("electrocardiogram"), &r).unwrap(),
            r#"electrocardiogram.interval.start_time >= "2026-02-28T00:00:00Z""#
        );
        assert!(filter(k("steps"), &r).is_none());
    }

    #[test]
    fn every_kind_has_a_granted_scope_name() {
        for k in KINDS.iter().chain(INTRADAY) {
            assert!(
                crate::google::SCOPES.iter().any(|s| s.name == k.scope),
                "{}",
                k.data_type
            );
        }
    }
}
