//! `googlehealth patients list`: the profile's signed-in account as a
//! patient context (patient-list/v1). Reads no Keychain item.

use pk_cli_core::{output, CliError};
use pk_med_records::PatientContext;

use super::{to_json, Ctx, BIN};
use crate::cli::PatientsCmd;

pub fn run(ctx: &Ctx, cmd: &PatientsCmd) -> Result<(), CliError> {
    let PatientsCmd::List = cmd;
    let (p, s) = ctx.profile()?;
    // As `auth status` tells it: an account whose sign-in is gone from the vault
    // (`auth reset`) is not signed in. Reads no Keychain item.
    let signed_in = match s.health_user_id {
        Some(user) if ctx.secrets.contains(&p, &user)? => Some(user),
        _ => None,
    };
    let items: Vec<PatientContext> = signed_in
        .iter()
        .map(|id| context(id, s.label.clone()))
        .collect();
    let list = pk_med_records::patient_list(items);
    if ctx.json() {
        output::json(&to_json(&list)?);
        return Ok(());
    }
    match &signed_in {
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
