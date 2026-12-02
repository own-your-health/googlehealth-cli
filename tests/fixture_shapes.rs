//! Each fixture through the FHIR mapping: the fields the export reads are
//! there, and the Observations carry what medrec reads (codes with their
//! names, UCUM units, the tag, the subject, the civil date).

use googlehealth::fhir::{self, Context};
use serde_json::Value;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

const CTX: Context<'static> = Context {
    patient: "0000example0001",
    pulled_at: "2026-03-05T00:00:00Z",
};

fn points(name: &str) -> Vec<Value> {
    fixture(name)["dataPoints"].as_array().unwrap().clone()
}

fn rollups(name: &str) -> Vec<Value> {
    fixture(name)["rollupDataPoints"]
        .as_array()
        .unwrap()
        .clone()
}

fn codes(o: &Value) -> Vec<(String, String)> {
    o["code"]["coding"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["system"].as_str().unwrap().to_string(),
                c["code"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// What every Observation must carry.
fn common(o: &Value, tag: &str) {
    assert_eq!(o["resourceType"], "Observation");
    assert_eq!(o["status"], "final");
    assert_eq!(o["subject"]["reference"], "Patient/0000example0001");
    assert!(o["id"].as_str().unwrap().starts_with("gh-"), "{o}");
    assert!(o["id"].as_str().unwrap().len() <= 64);
    assert_eq!(o["meta"]["tag"][0]["code"], tag, "{o}");
    assert!(o["meta"]["lastUpdated"].is_string());
    for c in o["code"]["coding"].as_array().unwrap() {
        assert!(c["display"].is_string(), "every code has its name: {c}");
    }
    if let Some(q) = o.get("valueQuantity") {
        assert_eq!(q["system"], "http://unitsofmeasure.org");
        assert!(q["code"].is_string() && q["value"].is_number(), "{q}");
    }
    assert!(googlehealth::export::civil_date_of(o).is_some(), "{o}");
}

#[test]
fn sleep_sessions_have_stages_and_their_night() {
    let pts = points("sleep_reconcile.json");
    let main = fhir::sleep(&pts[0], &CTX).unwrap();
    common(&main, fhir::SESSION);
    assert!(codes(&main).contains(&("http://loinc.org".into(), "93832-4".into())));
    assert_eq!(main["valueQuantity"]["value"], 400);
    assert_eq!(
        main["effectivePeriod"]["start"],
        "2026-03-02T23:10:00-05:00"
    );
    assert_eq!(main["effectivePeriod"]["end"], "2026-03-03T06:40:00-05:00");
    assert_eq!(
        googlehealth::export::civil_date_of(&main).unwrap(),
        "2026-03-03"
    );
    assert_eq!(main["meta"]["lastUpdated"], "2026-03-03T12:05:00Z");
    assert_eq!(main["note"][0]["text"], "Main sleep");
    let comps: Vec<&str> = main["component"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"]["coding"][0]["code"].as_str().unwrap())
        .collect();
    for c in [
        "93831-6",
        "93830-8",
        "93829-0",
        "93828-2",
        "sleep-time-in-bed",
        "sleep-latency",
    ] {
        assert!(comps.contains(&c), "{c} in {comps:?}");
    }
    let nap = fhir::sleep(&pts[1], &CTX).unwrap();
    assert_eq!(nap["note"][0]["text"], "Nap");
    assert_ne!(nap["id"], main["id"]);
}

#[test]
fn daily_types_map_to_one_observation_a_day() {
    for (file, dt, code, value) in [
        (
            "daily_resting_heart_rate.json",
            "daily-resting-heart-rate",
            "40443-4",
            60.0,
        ),
        (
            "daily_heart_rate_variability.json",
            "daily-heart-rate-variability",
            "hrv-rmssd",
            40.5,
        ),
        (
            "daily_oxygen_saturation.json",
            "daily-oxygen-saturation",
            "59408-5",
            96.0,
        ),
        (
            "daily_respiratory_rate.json",
            "daily-respiratory-rate",
            "9279-1",
            15.5,
        ),
        (
            "daily_sleep_temperature_derivations.json",
            "daily-sleep-temperature-derivations",
            "skin-temp-deviation",
            0.25,
        ),
        (
            "daily_vo2_max.json",
            "daily-vo2-max",
            "vo2-max-estimate",
            45.0,
        ),
    ] {
        let pts = points(file);
        let o = fhir::daily_point(dt, &pts[0], &CTX).unwrap_or_else(|| panic!("{file}"));
        common(&o, fhir::DAILY);
        assert!(codes(&o).iter().any(|(_, c)| c == code), "{file}: {o}");
        assert_eq!(o["effectiveDateTime"], "2026-03-02", "{file}");
        assert!(o["id"].as_str().unwrap().ends_with("-2026-03-02"), "{file}");
        assert_eq!(
            o["valueQuantity"]["value"].as_f64().unwrap(),
            value,
            "{file}"
        );
        assert_eq!(o["meta"]["lastUpdated"], CTX.pulled_at);
    }
}

#[test]
fn rollups_skip_unworn_days_and_keep_zeros() {
    let r = rollups("rollup_steps.json");
    let got: Vec<Option<Value>> = r.iter().map(|p| fhir::rollup("steps", p, &CTX)).collect();
    assert_eq!(got[0].as_ref().unwrap()["valueQuantity"]["value"], 8000);
    assert_eq!(got[1].as_ref().unwrap()["valueQuantity"]["value"], 0);
    assert!(got[2].is_none(), "an unworn day gives nothing");
    assert_eq!(got[0].as_ref().unwrap()["id"], "gh-steps-2026-03-02");
    for (file, dt, value) in [
        ("rollup_distance.json", "distance", 0.9),
        ("rollup_floors.json", "floors", 10.0),
        (
            "rollup_active_energy_burned.json",
            "active-energy-burned",
            500.5,
        ),
        ("rollup_heart_rate.json", "heart-rate", 70.0),
        ("rollup_active_minutes.json", "active-minutes", 130.0),
        (
            "rollup_active_zone_minutes.json",
            "active-zone-minutes",
            35.0,
        ),
    ] {
        let o = fhir::rollup(dt, &rollups(file)[0], &CTX).unwrap_or_else(|| panic!("{file}"));
        common(&o, fhir::DAILY);
        assert_eq!(
            o["valueQuantity"]["value"].as_f64().unwrap(),
            value,
            "{file}"
        );
        assert_eq!(o["effectiveDateTime"], "2026-03-02");
    }
}

#[test]
fn readings_and_sessions() {
    let w = fhir::weight(&points("weight_list.json")[0], &CTX).unwrap();
    common(&w, fhir::DAILY);
    assert_eq!(w["valueQuantity"]["value"], 70);
    assert_eq!(w["valueQuantity"]["unit"], "kg");
    assert_eq!(w["effectiveDateTime"], "2026-03-02T07:00:00-05:00");
    assert!(
        !w.to_string().contains("invented note"),
        "notes are never exported"
    );

    let b = fhir::body_fat(&points("body_fat_list.json")[0], &CTX).unwrap();
    common(&b, fhir::DAILY);
    assert_eq!(b["valueQuantity"]["value"], 20);

    let e = fhir::exercise(&points("exercise_list.json")[0], &CTX).unwrap();
    common(&e, fhir::SESSION);
    assert_eq!(e["code"]["text"], "Walking");
    assert_eq!(e["valueQuantity"]["value"], 35);
    assert_eq!(e["device"]["display"], "Example Band 1");
    assert!(!e.to_string().contains("invented note"));
    assert_eq!(e["component"].as_array().unwrap().len(), 4);

    let ecg = fhir::ecg(&points("electrocardiogram_list.json")[0], &CTX).unwrap();
    common(&ecg, fhir::SESSION);
    assert_eq!(ecg["valueCodeableConcept"]["text"], "Normal sinus rhythm");
    assert!(!ecg.to_string().contains("waveform"));

    let irn = fhir::irn(&points("irregular_rhythm_notification_list.json")[0], &CTX).unwrap();
    common(&irn, fhir::SESSION);
    assert!(irn["valueString"].as_str().unwrap().contains("1 of 2"));

    let hr = fhir::heart_rate_sample(&points("heart_rate_list.json")[0], &CTX).unwrap();
    common(&hr, fhir::SAMPLE);
    let st = fhir::steps_sample(&points("steps_list.json")[0], &CTX).unwrap();
    common(&st, fhir::SAMPLE);
}

#[test]
fn the_token_and_identity_fixtures_have_what_sign_in_reads() {
    let t = fixture("token.json");
    assert!(t["refresh_token"].is_string() && t["access_token"].is_string());
    assert_eq!(
        googlehealth::google::granted(t["scope"].as_str().unwrap()).len(),
        googlehealth::google::SCOPES.len()
    );
    assert!(fixture("identity.json")["healthUserId"].is_string());
}

#[test]
fn partial_points_keep_what_they_have() {
    // A skin temperature before Google has a baseline.
    let mut p = points("daily_sleep_temperature_derivations.json")[0].clone();
    p["dailySleepTemperatureDerivations"]
        .as_object_mut()
        .unwrap()
        .remove("baselineTemperatureCelsius");
    let o = fhir::daily_point("daily-sleep-temperature-derivations", &p, &CTX).unwrap();
    assert!(o.get("valueQuantity").is_none());
    assert_eq!(o["component"][0]["valueQuantity"]["value"], 34.25);

    // A stage without a type is left out; the night is kept.
    let whole = points("sleep_reconcile.json")[0].clone();
    let mut s = whole.clone();
    s["sleep"]["summary"]["stagesSummary"][0]
        .as_object_mut()
        .unwrap()
        .remove("type");
    let n = |o: &Value| o["component"].as_array().unwrap().len();
    let kept = fhir::sleep(&s, &CTX).unwrap();
    assert_eq!(n(&kept), n(&fhir::sleep(&whole, &CTX).unwrap()) - 1);

    // Points without a name get ids from when they happened.
    let mut a = points("weight_list.json")[0].clone();
    a.as_object_mut().unwrap().remove("name");
    let mut b = a.clone();
    b["weight"]["sampleTime"]["physicalTime"] = "2026-03-02T13:00:00Z".into();
    let (a, b) = (
        fhir::weight(&a, &CTX).unwrap(),
        fhir::weight(&b, &CTX).unwrap(),
    );
    assert_ne!(a["id"], b["id"]);
    common(&a, fhir::DAILY);
}
