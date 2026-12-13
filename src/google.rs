//! Google's OAuth 2.0 endpoints and the Google Health API's read-only
//! scopes. Every value here is from Google's public documentation
//! (developers.google.com/health/scopes, /setup; docs/api.md).

/// Google's authorization endpoint.
pub const AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

/// Google's token endpoint.
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// Google's revocation endpoint (RFC 7009).
pub const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// Where a person sees and removes what they allowed an app.
pub const CONNECTIONS_URL: &str = "https://myaccount.google.com/connections";

/// The Google Health API.
pub const API_BASE: &str = "https://health.googleapis.com";

/// The stable channel. `v4beta` may change without notice, so it is never
/// used for an export.
pub const API_VERSION: &str = "v4";

/// The scope prefix every Google Health API scope shares.
pub const SCOPE_PREFIX: &str = "https://www.googleapis.com/auth/googlehealth.";

/// The read-only categories a sign-in asks for. A person may grant only
/// some of them on Google's consent page; the export reads what was granted
/// and records the rest as skipped.
pub const SCOPES: &[Scope] = &[
    Scope {
        name: "sleep.readonly",
        reads: "sleep sessions with stages",
    },
    Scope {
        name: "health_metrics_and_measurements.readonly",
        reads: "resting heart rate, heart rate, heart rate variability, SpO2, breathing rate, \
                skin temperature, weight, body fat",
    },
    Scope {
        name: "activity_and_fitness.readonly",
        reads: "steps, distance, floors, active minutes, active energy, exercise sessions, VO2 max",
    },
    Scope {
        name: "ecg.readonly",
        reads: "ECG readings and their classification",
    },
    Scope {
        name: "irn.readonly",
        reads: "irregular rhythm notifications",
    },
];

/// One OAuth scope the CLI asks for.
#[derive(Debug, Clone, Copy)]
pub struct Scope {
    /// After [`SCOPE_PREFIX`].
    pub name: &'static str,
    /// What it lets the export read, for `registration` and the README.
    pub reads: &'static str,
}

impl Scope {
    pub fn url(&self) -> String {
        format!("{SCOPE_PREFIX}{}", self.name)
    }
}

/// Every scope, space-separated, as the authorization request takes them.
pub fn scope_string() -> String {
    SCOPES.iter().map(Scope::url).collect::<Vec<_>>().join(" ")
}

/// The short names (`sleep.readonly`) of the scopes in a granted scope
/// string, in [`SCOPES`] order. Scopes the CLI does not ask for are left
/// out.
pub fn granted(scope: &str) -> Vec<&'static str> {
    let words: Vec<&str> = scope.split_whitespace().collect();
    SCOPES
        .iter()
        .filter(|s| words.iter().any(|w| *w == s.url()))
        .map(|s| s.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scope_is_read_only_and_prefixed() {
        for s in SCOPES {
            assert!(s.name.ends_with(".readonly"), "{}", s.name);
            assert!(s
                .url()
                .starts_with("https://www.googleapis.com/auth/googlehealth."));
        }
        assert_eq!(scope_string().split(' ').count(), SCOPES.len());
    }

    #[test]
    fn granted_reads_only_the_scopes_asked_for() {
        let g = granted(
            "openid https://www.googleapis.com/auth/googlehealth.sleep.readonly \
             https://www.googleapis.com/auth/googlehealth.nutrition.readonly",
        );
        assert_eq!(g, ["sleep.readonly"]);
        assert!(granted("").is_empty());
    }
}
