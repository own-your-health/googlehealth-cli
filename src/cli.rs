//! The command tree.

use clap::{Args, Parser, Subcommand};
use clap_complete::Shell;
use pk_cli_config::profile::command::ProfilesWithoutAdopt;
use pk_cli_config::profile::{FlagHelp, ProfileFlag};
use pk_cli_core::CommonArgs;
use pk_cli_selfupdate::SelfUpdateArgs;

/// What `--profile`'s help says.
pub struct Help;

impl FlagHelp for Help {
    const ABOUT: &'static str =
        "The login to use, one per Google account. Every command that uses a sign-in (auth login, \
         auth status, auth logout, patients, records, api) requires it; the others refuse it. \
         There is no default.";
    const SIGN_IN: &'static str = "auth login --profile <NAME>";
}

/// Export your own wearable data (Fitbit and other devices) from the Google
/// Health API as daily FHIR Observations. Read-only. Unofficial; not
/// affiliated with Google or Fitbit.
#[derive(Parser, Debug)]
#[command(name = "googlehealth", version, long_version = pk_cli_core::version!(), about, long_about = None)]
pub struct Cli {
    #[command(flatten)]
    pub common: CommonArgs,

    /// Config file location (default ~/.config/googlehealth/config.json).
    #[arg(long, global = true, value_name = "PATH", env = "GOOGLEHEALTH_CONFIG")]
    pub config: Option<std::path::PathBuf>,

    #[command(flatten)]
    pub profile: ProfileFlag<Help>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Sign in to a Google account, store the OAuth client's secret, and the
    /// stored sign-ins.
    #[command(subcommand)]
    Auth(AuthCmd),
    /// The signed-in Google account of each profile (patient-list/v1).
    #[command(subcommand)]
    Patients(PatientsCmd),
    /// Wearable data as a records-stream/v1 NDJSON stream.
    #[command(subcommand)]
    Records(RecordsCmd),
    /// One read of the Google Health API as the signed-in account:
    /// `googlehealth api GET v4/users/me/identity`.
    Api(ApiArgs),
    /// The logins this install signs in as, one per Google account: list,
    /// add, rename and remove them, and list what no profile has
    /// (profile-list/v1, profile-change/v1, profile-leftovers/v1).
    #[command(subcommand)]
    Profiles(ProfilesWithoutAdopt),
    /// Non-secret settings: the OAuth client id.
    #[command(subcommand)]
    Config(ConfigCmd),
    /// What to set up in Google Cloud for googlehealth: the API, the OAuth
    /// client type, the scopes, and the commands that store the client
    /// (registration/v2; docs/registration.md). Reads no secret and makes no
    /// request.
    Registration,
    /// Update to the latest release from GitHub.
    SelfUpdate(SelfUpdateArgs),
    /// Print a shell completion script.
    Completions { shell: Shell },
    /// Machine-readable capability discovery (cli-info/v1).
    Info,
}

#[derive(Subcommand, Debug)]
pub enum AuthCmd {
    /// Sign in to the profile's Google account and allow googlehealth to read
    /// its health data (Google's consent page, PKCE, a redirect to this
    /// machine). Run once per Google account.
    Login(LoginArgs),
    /// The profile's sign-in and whether it can still be used
    /// (auth-status/v1). Reads the Keychain only with --check.
    Status(StatusArgs),
    /// Remove the profile's stored sign-in; --revoke also asks Google to
    /// revoke it.
    Logout(LogoutArgs),
    /// Store the OAuth client: its id in the config, and its secret, read
    /// from standard input, in the Keychain vault.
    SetClient(SetClientArgs),
    /// Read the vault's key from the Keychain past every cache and say whether
    /// macOS had to ask (auth-key/v1). The first command to run after an
    /// install, with someone at the screen.
    Key(pk_cli_auth::key::KeyArgs),
    /// Remove every stored sign-in, the OAuth client's secret and the vault's
    /// key from the Keychain (auth-reset/v1): the way out when the key is
    /// lost. Every --config shares the one vault, so the sign-ins of the
    /// others go too. Google is not told. Asks first; without a terminal it
    /// needs --force (exit 6).
    Reset {
        /// Do not ask first.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Args, Debug)]
pub struct LoginArgs {
    /// A name for this person in this household (`adult1`), for the export's
    /// header and `patients list`.
    #[arg(long, value_name = "WHO")]
    pub label: Option<String>,
    /// The Google account to suggest on Google's page (an email address).
    #[arg(long, value_name = "EMAIL")]
    pub login_hint: Option<String>,
    /// Open the default browser instead of the profile's own Chrome window.
    #[arg(long, conflicts_with = "no_browser")]
    pub system_browser: bool,
    /// Print the sign-in address instead of opening a browser.
    #[arg(long)]
    pub no_browser: bool,
    /// How long to wait for the sign-in to finish, in minutes.
    #[arg(long, value_name = "MIN", default_value_t = 10)]
    pub timeout: u64,
}

#[derive(Args, Debug)]
pub struct StatusArgs {
    /// Also renew the access token and read the account's identity: one
    /// request to Google, which reads the Keychain.
    #[arg(long)]
    pub check: bool,
}

#[derive(Args, Debug)]
pub struct LogoutArgs {
    /// Also ask Google to revoke the sign-in. It ends every sign-in of this
    /// Google account with the same Cloud project, so the grant no longer shows
    /// under the Google account's third-party access.
    #[arg(long)]
    pub revoke: bool,
    /// Do not ask before --revoke.
    #[arg(long, requires = "revoke")]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct SetClientArgs {
    /// The Desktop OAuth client id (`….apps.googleusercontent.com`).
    #[arg(long, value_name = "ID")]
    pub client_id: Option<String>,
    /// Read the client secret from standard input (never from an argument).
    #[arg(long)]
    pub stdin: bool,
    /// Read the client id and secret from the JSON file Google Cloud offers
    /// to download for the client (`client_secret_….json`), from standard
    /// input.
    #[arg(long, conflicts_with_all = ["client_id", "stdin"])]
    pub json_stdin: bool,
}

#[derive(Subcommand, Debug)]
pub enum PatientsCmd {
    /// The signed-in account of the profile: Google's healthUserId and the
    /// household's label. Reads no Keychain item.
    #[command(visible_alias = "ls")]
    List,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCmd {
    /// Print the config file path.
    Path,
    /// Show the effective configuration.
    Show,
    /// Set a key: client_id; api_base, token_url and authorize_url, which
    /// accept only Google's own https hosts or this machine (a test server).
    Set { key: String, value: String },
    /// Remove a key.
    Unset { key: String },
}

#[derive(Subcommand, Debug)]
pub enum RecordsCmd {
    /// Daily values, sleep and exercise sessions and readings over a date
    /// range, as FHIR Observations in records-stream/v1 (what `medrec
    /// import --from googlehealth` runs and reads).
    Export(ExportArgs),
}

#[derive(Args, Debug)]
pub struct ExportArgs {
    /// The signed-in account: its healthUserId or label from `patients
    /// list`. Optional: a profile holds one account.
    #[arg(long, value_name = "ID")]
    pub patient: Option<String>,
    /// Accepted for medrec's import; only `google-health`.
    #[arg(long, value_name = "ORG")]
    pub org: Option<String>,
    /// The first day to read (YYYY-MM-DD). Default: three days before the
    /// last complete export's end, or 365 days ago on the first export.
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub since: Option<String>,
    /// The last day to read (YYYY-MM-DD). Default: today.
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub until: Option<String>,
    /// Read the whole history (from 2008-01-01, before the first Fitbit).
    #[arg(long, conflicts_with = "since")]
    pub all: bool,
    /// Also minute-level heart rate and steps. Large; not for medrec.
    #[arg(long)]
    pub intraday: bool,
    /// Write the stream to stdout.
    #[arg(long, conflicts_with = "output")]
    pub ndjson: bool,
    /// Write the stream to DIR/records.ndjson instead.
    #[arg(short, long, value_name = "DIR")]
    pub output: Option<std::path::PathBuf>,
}

#[derive(Args, Debug)]
pub struct ApiArgs {
    /// GET, or POST for Google's read-only `:dailyRollUp` and `:rollUp`.
    pub method: String,
    /// A path under https://health.googleapis.com (`v4/users/me/identity`,
    /// `v4/users/me/dataTypes/steps/dataPoints?pageSize=10`).
    pub path: String,
    /// A JSON request body, for POST.
    #[arg(long, value_name = "JSON")]
    pub body: Option<String>,
}
