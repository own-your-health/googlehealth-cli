//! Every command names its login, and nothing picks one silently
//! (medical-common DESIGN.md §1.1). The tests are pk-med-records'; this is
//! googlehealth's command table.

use clap::CommandFactory;
use pk_med_records::test_util::commands::{Commands, Needs::*};

fn commands() -> Commands {
    Commands::new(
        env!("CARGO_BIN_EXE_googlehealth"),
        googlehealth::cli::Cli::command(),
        // The arguments leave only the command's login missing.
        &[
            ("auth login", &["--no-browser"], Login),
            ("auth status", &["--check"], Login),
            ("auth logout", &["--revoke"], Login),
            ("auth set-client", &["--stdin"], Nothing),
            ("auth key", &[], Nothing),
            ("auth reset", &[], Nothing),
            ("patients list", &[], Records),
            ("records export", &["--ndjson"], Records),
            ("api", &["GET", "v4/users/me/identity"], Login),
            ("profiles list", &[], Nothing),
            ("profiles add", &["adult9"], Nothing),
            ("profiles rename", &["adult1", "adult9"], Nothing),
            ("profiles remove", &["adult1"], Nothing),
            ("profiles leftovers", &[], Nothing),
            ("config path", &[], Nothing),
            ("config show", &[], Nothing),
            (
                "config set",
                &["client_id", "000-example.apps.googleusercontent.com"],
                Nothing,
            ),
            ("config unset", &["client_id"], Nothing),
            ("registration", &[], Nothing),
            ("self-update", &["--check"], Nothing),
            ("completions", &["bash"], Nothing),
            ("info", &[], Nothing),
        ],
    )
    // `auth status` of a profile that never signed in does not open the vault.
    .reads_a_sign_in(&["profiles", "leftovers"])
}

pk_med_records::command_tests!(commands());
