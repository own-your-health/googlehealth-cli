use clap::{CommandFactory, Parser};
use pk_cli_core::info::{AuthInfo, CliInfo};
use pk_cli_core::{output, CliError};
use pk_cli_selfupdate::Updater;

use googlehealth::cli::{AuthCmd, Cli, Command, RecordsCmd};
use googlehealth::commands::{self, Ctx, BIN, REPO};

fn main() {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(0) => {}
        Ok(code) => std::process::exit(code),
        Err(e) => {
            // An export that failed before its stream began: after the line
            // people read, its `--json` document as stderr's last line, for
            // medrec to read its reason (medical-common v0.6.20). One that
            // failed after the header ended its stream and exited already.
            // With --json too (googlehealth takes both) the document goes to
            // stdout, as before.
            if let Command::Records(RecordsCmd::Export(a)) = &cli.command {
                if a.ndjson && !cli.common.json {
                    std::process::exit(pk_med_records::fail_before_header(&e));
                }
            }
            std::process::exit(output::fail(&e, cli.common.json));
        }
    }
}

/// The command; `Ok` with the exit code a report gave (`auth key`, whose
/// report is printed already).
fn run(cli: &Cli) -> Result<i32, CliError> {
    if let Command::Auth(AuthCmd::Key(a)) = &cli.command {
        let ctx = Ctx::for_binary(
            cli.common.clone(),
            cli.config.clone(),
            cli.profile.profile.clone(),
        )?;
        ctx.no_profile("auth key")?;
        return commands::auth::key(&ctx, a);
    }
    dispatch(cli).map(|()| 0)
}

/// A command that uses no one profile's sign-in, by the name its refusal of
/// `--profile` gives.
fn profile_free(command: &Command) -> Option<&'static str> {
    Some(match command {
        Command::Auth(AuthCmd::SetClient(_)) => "auth set-client",
        Command::Auth(AuthCmd::Key(_)) => "auth key",
        Command::Auth(AuthCmd::Reset { .. }) => "auth reset",
        Command::Auth(_) | Command::Patients(_) | Command::Records(_) | Command::Api(_) => {
            return None
        }
        Command::Profiles(_) => "profiles",
        Command::Config(_) => "config",
        Command::Registration => "registration",
        Command::SelfUpdate(_) => "self-update",
        Command::Completions { .. } => "completions",
        Command::Info => "info",
    })
}

fn dispatch(cli: &Cli) -> Result<(), CliError> {
    let ctx = Ctx::for_binary(
        cli.common.clone(),
        cli.config.clone(),
        cli.profile.profile.clone(),
    )?;
    if let Some(command) = profile_free(&cli.command) {
        ctx.no_profile(command)?;
    }
    match &cli.command {
        Command::Auth(cmd) => commands::auth::run(&ctx, cmd),
        Command::Patients(cmd) => commands::patients::run(&ctx, cmd),
        Command::Records(cmd) => commands::records::run(&ctx, cmd),
        Command::Api(args) => commands::api::run(&ctx, args),
        Command::Profiles(cmd) => commands::profiles::run(&ctx, cmd),
        Command::Config(cmd) => commands::config::run(&ctx, cmd),
        Command::Registration => commands::registration::run(&ctx),
        Command::SelfUpdate(args) => Updater {
            repo: REPO.into(),
            binary: BIN.into(),
            target: env!("BUILD_TARGET").into(),
            current: env!("CARGO_PKG_VERSION").into(),
        }
        .run(args, cli.common.json, cli.common.quiet),
        Command::Completions { shell } => {
            clap_complete::generate(*shell, &mut Cli::command(), BIN, &mut std::io::stdout());
            Ok(())
        }
        Command::Info => {
            let info = CliInfo::new(
                BIN,
                env!("CARGO_PKG_VERSION"),
                &format!("https://github.com/{REPO}"),
                AuthInfo {
                    required: true,
                    method: "browser-session".into(),
                    login_hint: Some(format!(
                        "{BIN} profiles add <NAME>; {BIN} auth login --profile <NAME> --label <WHO>"
                    )),
                },
                &[
                    "auth",
                    "patients",
                    "records",
                    "api",
                    "profiles",
                    "config",
                    pk_med_records::REGISTRATION,
                    pk_med_records::LOGIN_PROFILES,
                ],
            )
            .with_profiles(&[pk_med_records::PROFILE])
            .with_build(pk_cli_core::build_info!());
            let mut v = commands::to_json(&info)?;
            // Whether this install has its OAuth client. A config that does
            // not read has none: `info` still answers, and says why.
            let cfg = ctx.config().unwrap_or_else(|e| {
                eprintln!("warning: the config does not read: {}", e.message());
                googlehealth::config::Config::default()
            });
            v["clients"] = serde_json::json!([{
                "registration": "production",
                "configured": cfg.client_id.is_some(),
                "client_id": cfg.client_id,
            }]);
            output::json(&v);
            Ok(())
        }
    }
}
