//! googlehealth: a person's own wearable data from the Google Health API
//! (`health.googleapis.com/v4`), as FHIR R4 Observations in a
//! `records-stream/v1` export for medrec.

pub mod cli;
pub mod commands;
pub mod config;
pub mod export;
pub mod fhir;
pub mod google;
pub mod health;
pub mod signin;
pub mod vault;
