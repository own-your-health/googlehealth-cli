//! `googlehealth patients list`: the profile's signed-in account as a
//! patient context (patient-list/v1). Reads the config file only.

use pk_cli_core::{output, CliError};
use pk_med_records::PatientContext;

use super::{to_json, Ctx, BIN};
use crate::cli::PatientsCmd;

pub fn run(ctx: &Ctx, cmd: &PatientsCmd) -> Result<(), CliError> {
    let PatientsCmd::List = cmd;
    let (p, s) = ctx.profile()?;
    let items: Vec<PatientContext> = s
        .health_user_id
        .iter()
        .map(|id| context(id, s.label.clone()))
        .collect();
    let list = pk_med_records::patient_list(items);
    if ctx.json() {
        output::json(&to_json(&list)?);
        return Ok(());
    }
    match &s.health_user_id {
        Some(id) => println!(
            "{id}  {}  google-health  self",
            s.label.as_deref().unwrap_or("-")
        ),
        None => println!(
            "Profile {0} is not signed in (`{BIN} auth login --profile {0}`)",
            p.name()
        ),
    }
    Ok(())
}

/// The signed-in account as the export's patient.
pub fn context(id: &str, label: Option<String>) -> PatientContext {
    PatientContext {
        id: id.to_string(),
        organization: "google-health".into(),
        label,
        relationship: Some(pk_med_records::dto::relationship::SELF.into()),
        kind: Some(pk_med_records::dto::kind::PATIENT.into()),
        member_role: None,
        fhir_user: None,
        name: None,
        session: Some(crate::vault::entry_account(id)),
    }
}
