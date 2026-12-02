//! Google Health data points as FHIR R4 Observations.
//!
//! One Observation per day for a daily value, per session for sleep and
//! exercise, per reading for weight, body fat, ECG and irregular-rhythm
//! notifications. Codes are LOINC where LOINC has the measure, and this
//! CLI's own code system otherwise (README, "What the export holds").
//! Ids are stable, so an export read again replaces what it gave before:
//! `gh-<type>-<YYYY-MM-DD>` for a day, `gh-<type>-<Google's data point id>`
//! otherwise.

use pk_cli_core::dates::{civil_from_unix, fmt_iso, Civil};
use serde_json::{json, Map, Value};

pub const LOINC: &str = "http://loinc.org";
pub const UCUM: &str = "http://unitsofmeasure.org";
pub const CATEGORY: &str = "http://terminology.hl7.org/CodeSystem/observation-category";
const SITE: &str = "https://github.com/own-your-health/googlehealth-cli/fhir";

/// This CLI's code system, for measures LOINC does not name.
pub fn local_system() -> String {
    format!("{SITE}/code")
}

/// The tag system: `wearable-daily`, `wearable-session`, `wearable-sample`.
pub fn tag_system() -> String {
    format!("{SITE}/tag")
}

pub const DAILY: &str = "wearable-daily";
pub const SESSION: &str = "wearable-session";
pub const SAMPLE: &str = "wearable-sample";

/// What every Observation of one export shares.
pub struct Context<'a> {
    /// Google's `healthUserId`: `Observation.subject`.
    pub patient: &'a str,
    /// When the export started, RFC 3339: `meta.lastUpdated` where Google
    /// gives no update time, so a revised day replaces the one filed.
    pub pulled_at: &'a str,
}

/// A code: LOINC codes first, then this CLI's, with the text a person
/// reads.
#[derive(Clone, Copy)]
pub struct Code {
    pub loinc: &'static [(&'static str, &'static str)],
    pub local: Option<(&'static str, &'static str)>,
    pub text: &'static str,
}

impl Code {
    fn to_json(self) -> Value {
        let mut coding: Vec<Value> = self
            .loinc
            .iter()
            .map(|(c, d)| json!({"system": LOINC, "code": c, "display": d}))
            .collect();
        if let Some((c, d)) = self.local {
            coding.push(json!({"system": local_system(), "code": c, "display": d}));
        }
        json!({"coding": coding, "text": self.text})
    }
}

const fn local(code: &'static str, display: &'static str) -> Code {
    Code {
        loinc: &[],
        local: Some((code, display)),
        text: display,
    }
}

// The codes. LOINC displays are LOINC's long common names.
pub const SLEEP: Code = Code {
    loinc: &[("93832-4", "Sleep duration")],
    local: None,
    text: "Sleep",
};
pub const RESTING_HR: Code = Code {
    loinc: &[("40443-4", "Heart rate --resting")],
    local: None,
    text: "Resting heart rate",
};
pub const DAILY_HR: Code = Code {
    loinc: &[("41924-2", "Heart rate 24 hour mean")],
    local: None,
    text: "Heart rate, daily average",
};
pub const HRV: Code = local("hrv-rmssd", "Heart rate variability (RMSSD) during sleep");
pub const SPO2: Code = Code {
    loinc: &[
        (
            "59408-5",
            "Oxygen saturation in Arterial blood by Pulse oximetry",
        ),
        ("2708-6", "Oxygen saturation in Arterial blood"),
    ],
    local: None,
    text: "Blood oxygen (SpO2) during sleep",
};
pub const RESP_RATE: Code = Code {
    loinc: &[("9279-1", "Respiratory rate")],
    local: None,
    text: "Breathing rate during sleep",
};
pub const SKIN_TEMP: Code = local(
    "skin-temp-deviation",
    "Nightly skin temperature change from baseline",
);
pub const VO2MAX: Code = local("vo2-max-estimate", "Cardio fitness (VO2 max estimate)");
pub const WEIGHT: Code = Code {
    loinc: &[("29463-7", "Body weight")],
    local: None,
    text: "Weight",
};
pub const BODY_FAT: Code = Code {
    loinc: &[("41982-0", "Percentage of body fat Measured")],
    local: None,
    text: "Body fat",
};
pub const STEPS: Code = Code {
    loinc: &[("41950-7", "Number of steps in 24 hour Measured")],
    local: None,
    text: "Steps",
};
pub const FLOORS: Code = Code {
    loinc: &[("93833-2", "Flights climbed 24 hour")],
    local: None,
    text: "Floors climbed",
};
pub const DISTANCE: Code = local("distance-daily", "Distance, daily total");
pub const ACTIVE_ENERGY: Code = local("active-energy-daily", "Active energy burned, daily total");
pub const ACTIVE_MINUTES: Code = local("active-minutes-daily", "Active minutes, daily total");
pub const AZM: Code = local(
    "active-zone-minutes-daily",
    "Active zone minutes, daily total",
);
pub const EXERCISE: Code = Code {
    loinc: &[("55411-3", "Exercise duration")],
    local: None,
    text: "Exercise",
};
pub const ECG: Code = local("ecg-classification", "ECG reading");
pub const IRN: Code = local(
    "irregular-rhythm-notification",
    "Irregular rhythm notification",
);
pub const HR_SAMPLE: Code = Code {
    loinc: &[("8867-4", "Heart rate")],
    local: None,
    text: "Heart rate",
};
pub const STEPS_SAMPLE: Code = Code {
    loinc: &[("55423-8", "Number of steps in unspecified time Pedometer")],
    local: None,
    text: "Steps",
};

// Component codes.
const DEEP: Code = Code {
    loinc: &[("93831-6", "Deep sleep duration")],
    local: None,
    text: "Deep sleep",
};
const LIGHT: Code = Code {
    loinc: &[("93830-8", "Light sleep duration")],
    local: None,
    text: "Light sleep",
};
const REM: Code = Code {
    loinc: &[("93829-0", "REM sleep duration")],
    local: None,
    text: "REM sleep",
};
const AWAKE: Code = Code {
    loinc: &[("93828-2", "Nighttime awakening duration")],
    local: None,
    text: "Awake",
};
const ASLEEP: Code = local("sleep-asleep-unstaged", "Asleep, no stages");
const RESTLESS: Code = local("sleep-restless", "Restless");
const IN_BED: Code = local("sleep-time-in-bed", "Time in sleep period");
const LATENCY: Code = local("sleep-latency", "Minutes to fall asleep");
const MIN: Code = local("minimum", "Minimum");
const MAX: Code = local("maximum", "Maximum");
const LOWER: Code = local("lower-bound", "Lower bound");
const UPPER: Code = local("upper-bound", "Upper bound");
const NIGHTLY_SKIN: Code = Code {
    loinc: &[("39106-0", "Temperature of Skin")],
    local: None,
    text: "Nightly skin temperature",
};
const BASELINE: Code = local("skin-temp-baseline", "Baseline skin temperature");
const FITNESS_LEVEL: Code = local("cardio-fitness-level", "Cardio fitness level");
const CALORIES: Code = Code {
    loinc: &[("55421-2", "Calories burned Machine estimate")],
    local: None,
    text: "Calories",
};
const MEAN_HR: Code = Code {
    loinc: &[("103205-1", "Mean heart rate")],
    local: None,
    text: "Average heart rate",
};
const EX_STEPS: Code = STEPS_SAMPLE;
const EX_DISTANCE: Code = local("exercise-distance", "Distance");
const LIGHT_MIN: Code = local("active-minutes-light", "Light");
const MODERATE_MIN: Code = local("active-minutes-moderate", "Moderate");
const VIGOROUS_MIN: Code = local("active-minutes-vigorous", "Vigorous");
const AZM_FAT: Code = local("azm-fat-burn", "Fat burn zone");
const AZM_CARDIO: Code = local("azm-cardio", "Cardio zone");
const AZM_PEAK: Code = local("azm-peak", "Peak zone");

/// A number from Google's JSON: a number, or an int64 as a string.
pub fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn quantity(value: f64, unit: &str, code: &str) -> Value {
    // Whole numbers stay whole: 72 /min, not 72.0.
    let v = if value.fract() == 0.0 && value.abs() < 1e15 {
        json!(value as i64)
    } else {
        json!((value * 1000.0).round() / 1000.0)
    };
    json!({"value": v, "unit": unit, "system": UCUM, "code": code})
}

fn component(code: Code, value: f64, unit: &str, ucum: &str) -> Value {
    json!({"code": code.to_json(), "valueQuantity": quantity(value, unit, ucum)})
}

/// A civil `{year, month, day}`.
pub fn date_of(v: &Value) -> Option<Civil> {
    let y = v["year"].as_i64()?;
    let m = v["month"].as_u64()? as u32;
    let d = v["day"].as_u64()? as u32;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

/// `"-14400s"` as seconds.
pub fn offset_secs(v: &Value) -> i64 {
    v.as_str()
        .and_then(|s| s.trim_end_matches('s').parse::<f64>().ok())
        .map(|f| f as i64)
        .unwrap_or(0)
}

/// RFC 3339 `physical` as the person's local time with its offset
/// (`2026-03-04T02:05:00-05:00`).
pub fn local_time(physical: &str, offset: i64) -> Option<String> {
    let t = pk_med_records::Timestamp::parse(physical)?;
    let local = t.unix_seconds() + offset;
    let (y, m, d) = civil_from_unix(local);
    let s = local.rem_euclid(86_400);
    let sign = if offset < 0 { '-' } else { '+' };
    let o = offset.abs();
    Some(format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}{sign}{:02}:{:02}",
        s / 3600,
        s % 3600 / 60,
        s % 60,
        o / 3600,
        o % 3600 / 60
    ))
}

/// The civil date of RFC 3339 `physical` at `offset`.
pub fn local_date(physical: &str, offset: i64) -> Option<Civil> {
    let t = pk_med_records::Timestamp::parse(physical)?;
    Some(civil_from_unix(t.unix_seconds() + offset))
}

/// A FHIR id from Google's data point name: its last segment, kept to
/// FHIR's id characters, and hashed when it is long.
pub fn point_id(kind: &str, name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or(name);
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id = format!("gh-{kind}-{clean}");
    if id.len() <= 64 && !clean.is_empty() {
        id
    } else {
        format!("gh-{kind}-{:016x}", fnv(name))
    }
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The data point's own name: `name` from `list`, `dataPointName` from
/// `reconcile`.
pub fn point_name(point: &Value) -> Option<&str> {
    point["name"]
        .as_str()
        .or_else(|| point["dataPointName"].as_str())
        .filter(|n| !n.is_empty())
}

/// What names a point for its id: Google's name, or, for a point without
/// one, when it happened (its interval's start or its sample time), so
/// two unnamed points of a type never share an id.
pub fn point_key(point: &Value) -> String {
    if let Some(n) = point_name(point) {
        return n.to_string();
    }
    let when = point.as_object().into_iter().flatten().find_map(|(_, v)| {
        v["interval"]["startTime"]
            .as_str()
            .or_else(|| v["sampleTime"]["physicalTime"].as_str())
    });
    match when {
        Some(t) => format!("at-{t}"),
        None => point.to_string(),
    }
}

struct Obs {
    id: String,
    tag: &'static str,
    category: &'static str,
    code: Code,
    data_type: &'static str,
    civil_date: Option<Civil>,
    effective: (&'static str, Value),
    value: Option<(&'static str, Value)>,
    components: Vec<Value>,
    updated: Option<String>,
    source: Option<Value>,
    note: Option<String>,
}

impl Obs {
    fn build(self, ctx: &Context<'_>) -> Value {
        let mut o = Map::new();
        o.insert("resourceType".into(), "Observation".into());
        o.insert("id".into(), self.id.into());
        o.insert(
            "meta".into(),
            json!({
                "lastUpdated": self.updated.unwrap_or_else(|| ctx.pulled_at.to_string()),
                "tag": [{"system": tag_system(), "code": self.tag}],
            }),
        );
        let mut ext =
            vec![json!({"url": format!("{SITE}/data-type"), "valueString": self.data_type})];
        if let Some(d) = self.civil_date {
            ext.push(json!({"url": format!("{SITE}/civil-date"), "valueDate": fmt_iso(d)}));
        }
        if let Some(src) = &self.source {
            for (key, name) in [
                ("platform", "platform"),
                ("recordingMethod", "recording-method"),
            ] {
                if let Some(v) = src[key].as_str().filter(|v| !v.is_empty()) {
                    ext.push(json!({"url": format!("{SITE}/{name}"), "valueString": v}));
                }
            }
        }
        o.insert("extension".into(), ext.into());
        o.insert("status".into(), "final".into());
        o.insert(
            "category".into(),
            json!([{"coding": [{"system": CATEGORY, "code": self.category,
                "display": if self.category == "vital-signs" { "Vital Signs" } else { "Activity" }}]}]),
        );
        o.insert("code".into(), self.code.to_json());
        o.insert(
            "subject".into(),
            json!({"reference": format!("Patient/{}", ctx.patient)}),
        );
        o.insert(self.effective.0.into(), self.effective.1);
        if let Some((k, v)) = self.value {
            o.insert(k.into(), v);
        }
        if let Some(src) = &self.source {
            let dev = &src["device"];
            let name = [dev["manufacturer"].as_str(), dev["displayName"].as_str()]
                .into_iter()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !name.is_empty() {
                o.insert("device".into(), json!({"display": name}));
            }
        }
        if let Some(n) = self.note {
            o.insert("note".into(), json!([{"text": n}]));
        }
        if !self.components.is_empty() {
            o.insert("component".into(), self.components.into());
        }
        Value::Object(o)
    }
}

fn daily(
    kind: &'static str,
    data_type: &'static str,
    category: &'static str,
    code: Code,
    date: Civil,
    value: Option<(&'static str, Value)>,
    components: Vec<Value>,
) -> Obs {
    Obs {
        id: format!("gh-{kind}-{}", fmt_iso(date)),
        tag: DAILY,
        category,
        code,
        data_type,
        civil_date: Some(date),
        effective: ("effectiveDateTime", fmt_iso(date).into()),
        value,
        components,
        updated: None,
        source: None,
        note: None,
    }
}

/// The interval's start and end as a FHIR period in local time, and the
/// civil date of its end (the day a night's sleep counts for).
fn period(interval: &Value) -> Option<(Value, Civil, Civil)> {
    let start = interval["startTime"].as_str()?;
    let end = interval["endTime"].as_str()?;
    let so = offset_secs(&interval["startUtcOffset"]);
    let eo = offset_secs(&interval["endUtcOffset"]);
    Some((
        json!({"start": local_time(start, so)?, "end": local_time(end, eo)?}),
        local_date(start, so)?,
        local_date(end, eo)?,
    ))
}

/// One sleep session (from `reconcile`).
pub fn sleep(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let s = &point["sleep"];
    let (period, _, end_date) = period(&s["interval"])?;
    let sum = &s["summary"];
    let mut components = Vec::new();
    for st in sum["stagesSummary"].as_array().into_iter().flatten() {
        let code = match st["type"].as_str().unwrap_or_default() {
            "DEEP" => DEEP,
            "LIGHT" => LIGHT,
            "REM" => REM,
            "AWAKE" => AWAKE,
            "ASLEEP" => ASLEEP,
            "RESTLESS" => RESTLESS,
            _ => continue,
        };
        if let Some(m) = num(&st["minutes"]) {
            components.push(component(code, m, "min", "min"));
        }
    }
    if let Some(m) = num(&sum["minutesInSleepPeriod"]) {
        components.push(component(IN_BED, m, "min", "min"));
    }
    if let Some(m) = num(&sum["minutesToFallAsleep"]) {
        components.push(component(LATENCY, m, "min", "min"));
    }
    let meta = &s["metadata"];
    let kind = if meta["nap"].as_bool() == Some(true) {
        "Nap"
    } else if meta["mainSleep"].as_bool() == Some(true) {
        "Main sleep"
    } else {
        "Sleep"
    };
    let asleep = num(&sum["minutesAsleep"]);
    Some(
        Obs {
            id: point_id("sleep", &point_key(point)),
            tag: SESSION,
            category: "activity",
            code: SLEEP,
            data_type: "sleep",
            civil_date: Some(end_date),
            effective: ("effectivePeriod", period),
            value: asleep.map(|m| ("valueQuantity", quantity(m, "min", "min"))),
            components,
            updated: s["updateTime"].as_str().map(str::to_string),
            source: point.get("dataSource").cloned(),
            note: Some(kind.to_string()),
        }
        .build(ctx),
    )
}

/// One exercise session (from `list`).
pub fn exercise(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let e = &point["exercise"];
    let (period, start_date, _) = period(&e["interval"])?;
    let m = &e["metricsSummary"];
    let mut components = Vec::new();
    if let Some(v) = num(&m["caloriesKcal"]) {
        components.push(component(CALORIES, v, "kcal", "kcal"));
    }
    if let Some(v) = num(&m["averageHeartRateBeatsPerMinute"]) {
        components.push(component(MEAN_HR, v, "/min", "/min"));
    }
    if let Some(v) = num(&m["steps"]) {
        components.push(component(EX_STEPS, v, "steps", "{steps}"));
    }
    if let Some(v) = num(&m["distanceMillimeters"]) {
        components.push(component(EX_DISTANCE, v / 1_000_000.0, "km", "km"));
    }
    let active = e["activeDuration"]
        .as_str()
        .and_then(|d| d.trim_end_matches('s').parse::<f64>().ok())
        .map(|s| (s / 60.0 * 10.0).round() / 10.0);
    let name = e["displayName"]
        .as_str()
        .or_else(|| e["exerciseType"].as_str())
        .unwrap_or("Exercise")
        .to_string();
    let mut obs = Obs {
        id: point_id("exercise", &point_key(point)),
        tag: SESSION,
        category: "activity",
        code: EXERCISE,
        data_type: "exercise",
        civil_date: Some(start_date),
        effective: ("effectivePeriod", period),
        value: active.map(|m| ("valueQuantity", quantity(m, "min", "min"))),
        components,
        updated: e["updateTime"].as_str().map(str::to_string),
        source: point.get("dataSource").cloned(),
        note: None,
    }
    .build(ctx);
    // The activity's name (Google's, from its type) as the code's text.
    obs["code"]["text"] = name.into();
    Some(obs)
}

fn sample_time(st: &Value) -> Option<(String, Civil)> {
    let phys = st["physicalTime"].as_str()?;
    let off = offset_secs(&st["utcOffset"]);
    Some((local_time(phys, off)?, local_date(phys, off)?))
}

#[allow(clippy::too_many_arguments)]
fn sample(
    point: &Value,
    ctx: &Context<'_>,
    field: &str,
    kind: &'static str,
    data_type: &'static str,
    code: Code,
    category: &'static str,
    value: impl Fn(&Value) -> Option<Value>,
) -> Option<Value> {
    let v = &point[field];
    let (when, date) = sample_time(&v["sampleTime"])?;
    let q = value(v)?;
    Some(
        Obs {
            id: point_id(kind, &point_key(point)),
            tag: SAMPLE,
            category,
            code,
            data_type,
            civil_date: Some(date),
            effective: ("effectiveDateTime", when.into()),
            value: Some(("valueQuantity", q)),
            components: Vec::new(),
            updated: None,
            source: point.get("dataSource").cloned(),
            note: None,
        }
        .build(ctx),
    )
}

pub fn weight(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    sample(
        point,
        ctx,
        "weight",
        "weight",
        "weight",
        WEIGHT,
        "vital-signs",
        |v| num(&v["weightGrams"]).map(|g| quantity(g / 1000.0, "kg", "kg")),
    )
    .map(sample_to_reading)
}

pub fn body_fat(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    sample(
        point,
        ctx,
        "bodyFat",
        "body-fat",
        "body-fat",
        BODY_FAT,
        "vital-signs",
        |v| num(&v["percentage"]).map(|p| quantity(p, "%", "%")),
    )
    .map(sample_to_reading)
}

/// A weight or body-fat reading is a measurement medrec may chart like a
/// daily value: tagged daily, since a person takes few a day.
fn sample_to_reading(mut o: Value) -> Value {
    o["meta"]["tag"][0]["code"] = DAILY.into();
    o
}

/// One intraday heart-rate reading (`--intraday`).
pub fn heart_rate_sample(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    sample(
        point,
        ctx,
        "heartRate",
        "hr",
        "heart-rate",
        HR_SAMPLE,
        "vital-signs",
        |v| num(&v["beatsPerMinute"]).map(|b| quantity(b, "/min", "/min")),
    )
}

/// One intraday step interval (`--intraday`).
pub fn steps_sample(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let s = &point["steps"];
    let (period, date, _) = period(&s["interval"])?;
    let n = num(&s["count"])?;
    Some(
        Obs {
            id: point_id("steps", &point_key(point)),
            tag: SAMPLE,
            category: "activity",
            code: STEPS_SAMPLE,
            data_type: "steps",
            civil_date: Some(date),
            effective: ("effectivePeriod", period),
            value: Some(("valueQuantity", quantity(n, "steps", "{steps}"))),
            components: Vec::new(),
            updated: None,
            source: point.get("dataSource").cloned(),
            note: None,
        }
        .build(ctx),
    )
}

/// An ECG reading: its classification and average heart rate. The
/// waveform is left out.
pub fn ecg(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let e = &point["electrocardiogram"];
    let (period, date, _) = period(&e["interval"])?;
    let class = e["resultClassification"].as_str().unwrap_or("NOT_ANALYZED");
    let mut components = Vec::new();
    if let Some(b) = num(&e["beatsPerMinuteAvg"]) {
        components.push(component(MEAN_HR, b, "/min", "/min"));
    }
    Some(
        Obs {
            id: point_id("ecg", &point_key(point)),
            tag: SESSION,
            category: "vital-signs",
            code: ECG,
            data_type: "electrocardiogram",
            civil_date: Some(date),
            effective: ("effectivePeriod", period),
            value: Some((
                "valueCodeableConcept",
                json!({"coding": [{"system": local_system(), "code": class.to_ascii_lowercase().replace('_', "-")}],
                       "text": ecg_text(class)}),
            )),
            components,
            updated: None,
            source: point.get("dataSource").cloned(),
            note: None,
        }
        .build(ctx),
    )
}

fn ecg_text(class: &str) -> &'static str {
    match class {
        "NORMAL_SINUS_RHYTHM" => "Normal sinus rhythm",
        "ATRIAL_FIBRILLATION" => "Atrial fibrillation",
        "INCONCLUSIVE" => "Inconclusive",
        "INCONCLUSIVE_HIGH_HEART_RATE" => "Inconclusive: high heart rate",
        "INCONCLUSIVE_LOW_HEART_RATE" => "Inconclusive: low heart rate",
        "UNREADABLE" => "Unreadable",
        _ => "Not analyzed",
    }
}

/// An irregular-rhythm notification: the period it covers and how many of
/// its alert windows were positive.
pub fn irn(point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let n = &point["irregularRhythmNotification"];
    let (period, date, _) = period(&n["interval"])?;
    let windows = n["alertWindows"].as_array().map(Vec::len).unwrap_or(0);
    let positive = n["alertWindows"]
        .as_array()
        .map(|w| {
            w.iter()
                .filter(|a| a["positive"].as_bool() == Some(true))
                .count()
        })
        .unwrap_or(0);
    Some(
        Obs {
            id: point_id("irn", &point_key(point)),
            tag: SESSION,
            category: "vital-signs",
            code: IRN,
            data_type: "irregular-rhythm-notification",
            civil_date: Some(date),
            effective: ("effectivePeriod", period),
            value: Some((
                "valueString",
                format!(
                    "Irregular rhythm notification: {positive} of {windows} checks suggested \
                     an irregular rhythm"
                )
                .into(),
            )),
            components: Vec::new(),
            updated: None,
            source: point.get("dataSource").cloned(),
            note: None,
        }
        .build(ctx),
    )
}

/// A daily data type's point (`daily-*`, from `reconcile`).
pub fn daily_point(data_type: &str, point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let (field, kind, code, category) = match data_type {
        "daily-resting-heart-rate" => ("dailyRestingHeartRate", "rhr", RESTING_HR, "vital-signs"),
        "daily-heart-rate-variability" => ("dailyHeartRateVariability", "hrv", HRV, "vital-signs"),
        "daily-oxygen-saturation" => ("dailyOxygenSaturation", "spo2", SPO2, "vital-signs"),
        "daily-respiratory-rate" => ("dailyRespiratoryRate", "rr", RESP_RATE, "vital-signs"),
        "daily-sleep-temperature-derivations" => (
            "dailySleepTemperatureDerivations",
            "skin-temp",
            SKIN_TEMP,
            "vital-signs",
        ),
        "daily-vo2-max" => ("dailyVo2Max", "vo2max", VO2MAX, "activity"),
        _ => return None,
    };
    let v = &point[field];
    let date = date_of(&v["date"])?;
    let data_type: &'static str = match kind {
        "rhr" => "daily-resting-heart-rate",
        "hrv" => "daily-heart-rate-variability",
        "spo2" => "daily-oxygen-saturation",
        "rr" => "daily-respiratory-rate",
        "skin-temp" => "daily-sleep-temperature-derivations",
        _ => "daily-vo2-max",
    };
    let mut components = Vec::new();
    let value = match kind {
        "rhr" => num(&v["beatsPerMinute"]).map(|b| quantity(b, "/min", "/min")),
        "hrv" => {
            num(&v["averageHeartRateVariabilityMilliseconds"]).map(|m| quantity(m, "ms", "ms"))
        }
        "spo2" => {
            for (k, c) in [
                ("lowerBoundPercentage", LOWER),
                ("upperBoundPercentage", UPPER),
            ] {
                if let Some(x) = num(&v[k]) {
                    components.push(component(c, x, "%", "%"));
                }
            }
            num(&v["averagePercentage"]).map(|p| quantity(p, "%", "%"))
        }
        "rr" => num(&v["breathsPerMinute"]).map(|b| quantity(b, "/min", "/min")),
        "skin-temp" => {
            let nightly = num(&v["nightlyTemperatureCelsius"]);
            let base = num(&v["baselineTemperatureCelsius"]);
            if let Some(n) = nightly {
                components.push(component(NIGHTLY_SKIN, n, "Cel", "Cel"));
            }
            if let Some(b) = base {
                components.push(component(BASELINE, b, "Cel", "Cel"));
            }
            match (nightly, base) {
                (Some(n), Some(b)) => Some(quantity(n - b, "Cel", "Cel")),
                _ => None,
            }
        }
        _ => {
            if let Some(level) = v["cardioFitnessLevel"]
                .as_str()
                .filter(|l| *l != "CARDIO_FITNESS_LEVEL_UNSPECIFIED")
            {
                components.push(json!({
                    "code": FITNESS_LEVEL.to_json(),
                    "valueString": level.replace('_', " ").to_lowercase(),
                }));
            }
            num(&v["vo2Max"]).map(|x| quantity(x, "mL/kg/min", "mL/kg/min"))
        }
    };
    // A day whose headline value is missing (a skin temperature before
    // Google has a baseline) still carries what was measured.
    if value.is_none() && components.is_empty() {
        return None;
    }
    Some(
        daily(
            kind,
            data_type,
            category,
            code,
            date,
            value.map(|v| ("valueQuantity", v)),
            components,
        )
        .build(ctx),
    )
}

/// The day a `dailyRollUp` window covers.
pub fn rollup_date(point: &Value) -> Option<Civil> {
    date_of(&point["civilStartTime"]["date"])
}

/// A `dailyRollUp` window of `data_type`, or `None` for a day with no
/// value (an unworn day leaves the field out).
pub fn rollup(data_type: &str, point: &Value, ctx: &Context<'_>) -> Option<Value> {
    let date = rollup_date(point)?;
    let (kind, dt, code, value, components): (_, &'static str, _, _, Vec<Value>) = match data_type {
        "steps" => (
            "steps",
            "steps",
            STEPS,
            quantity(num(&point["steps"]["countSum"])?, "steps", "{steps}"),
            vec![],
        ),
        "floors" => (
            "floors",
            "floors",
            FLOORS,
            quantity(num(&point["floors"]["countSum"])?, "floors", "{floors}"),
            vec![],
        ),
        "distance" => (
            "distance",
            "distance",
            DISTANCE,
            quantity(
                num(&point["distance"]["millimetersSum"])? / 1_000_000.0,
                "km",
                "km",
            ),
            vec![],
        ),
        "active-energy-burned" => (
            "active-energy",
            "active-energy-burned",
            ACTIVE_ENERGY,
            quantity(
                num(&point["activeEnergyBurned"]["kcalSum"])?,
                "kcal",
                "kcal",
            ),
            vec![],
        ),
        "heart-rate" => {
            let h = &point["heartRate"];
            let mut c = Vec::new();
            if let Some(x) = num(&h["beatsPerMinuteMin"]) {
                c.push(component(MIN, x, "/min", "/min"));
            }
            if let Some(x) = num(&h["beatsPerMinuteMax"]) {
                c.push(component(MAX, x, "/min", "/min"));
            }
            (
                "hr",
                "heart-rate",
                DAILY_HR,
                quantity(num(&h["beatsPerMinuteAvg"])?, "/min", "/min"),
                c,
            )
        }
        "active-minutes" => {
            let mut c = Vec::new();
            let mut total = 0.0;
            for l in point["activeMinutes"]["activeMinutesRollupByActivityLevel"].as_array()? {
                let m = num(&l["activeMinutesSum"]).unwrap_or(0.0);
                total += m;
                let code = match l["activityLevel"].as_str() {
                    Some("LIGHT") => LIGHT_MIN,
                    Some("MODERATE") => MODERATE_MIN,
                    Some("VIGOROUS") => VIGOROUS_MIN,
                    _ => continue,
                };
                c.push(component(code, m, "min", "min"));
            }
            (
                "active-minutes",
                "active-minutes",
                ACTIVE_MINUTES,
                quantity(total, "min", "min"),
                c,
            )
        }
        "active-zone-minutes" => {
            let a = point.get("activeZoneMinutes")?;
            let mut c = Vec::new();
            let mut total = 0.0;
            for (k, code) in [
                ("sumInFatBurnHeartZone", AZM_FAT),
                ("sumInCardioHeartZone", AZM_CARDIO),
                ("sumInPeakHeartZone", AZM_PEAK),
            ] {
                if let Some(m) = num(&a[k]) {
                    total += m;
                    c.push(component(code, m, "min", "min"));
                }
            }
            (
                "azm",
                "active-zone-minutes",
                AZM,
                quantity(total, "min", "min"),
                c,
            )
        }
        _ => return None,
    };
    let category = if dt == "heart-rate" {
        "vital-signs"
    } else {
        "activity"
    };
    Some(
        daily(
            kind,
            dt,
            category,
            code,
            date,
            Some(("valueQuantity", value)),
            components,
        )
        .build(ctx),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_time_carries_the_offset() {
        assert_eq!(
            local_time("2026-03-04T07:05:00Z", -18000).unwrap(),
            "2026-03-04T02:05:00-05:00"
        );
        assert_eq!(
            local_time("2026-03-04T23:30:00Z", 19800).unwrap(),
            "2026-03-05T05:00:00+05:30"
        );
        assert_eq!(
            local_date("2026-03-04T03:00:00Z", -18000),
            Some((2026, 3, 3))
        );
    }

    #[test]
    fn ids_are_fhir_ids() {
        assert_eq!(
            point_id("sleep", "users/me/dataTypes/sleep/dataPoints/abc_123"),
            "gh-sleep-abc-123"
        );
        let long = point_id("sleep", &"x".repeat(100));
        assert!(long.len() <= 64 && long.starts_with("gh-sleep-"), "{long}");
        assert_eq!(long, point_id("sleep", &"x".repeat(100)));
    }

    #[test]
    fn numbers_read_from_strings_and_numbers() {
        assert_eq!(num(&json!("72")), Some(72.0));
        assert_eq!(num(&json!(97.5)), Some(97.5));
        assert_eq!(num(&json!(null)), None);
        assert_eq!(quantity(72.0, "/min", "/min")["value"], json!(72));
    }
}
