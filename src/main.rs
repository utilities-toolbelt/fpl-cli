mod account;
mod cli;
mod client;
mod commands;
mod config;
mod credentials;
mod dates;
mod environment;
mod error;
mod mcp;
mod output;
mod profiles;
mod secrets;

use clap::Parser;

use cli::{Cli, Command};
use commands::Ctx;
use config::Config;
use error::AppError;

/// The binary, its vault and its keychain service (`piekstra.fpl`).
pub const BIN: &str = "fpl";

fn main() {
    let cli = Cli::parse();
    let json_mode = cli.json;
    if let Err(e) = run(cli) {
        std::process::exit(output::fail(&e, json_mode));
    }
}

fn run(cli: Cli) -> Result<(), AppError> {
    if let Command::Mcp(args) = &cli.command {
        return pk_cli_mcp::run(args, mcp::tools(&cli)?);
    }
    let free = Ctx {
        cli: &cli,
        account: None,
    };
    // A static document: it never fails on the config.
    if let Command::Info = &cli.command {
        return commands::info(&free);
    }
    let cfg = Config::load()?;
    let as_profile = |command: &dyn Fn(&Ctx) -> Result<(), AppError>| -> Result<(), AppError> {
        let name = cli.profile.require(&cfg.profiles, BIN)?;
        let store = credentials::Store::open()?;
        let account = account::Account::new(&store, &cfg, cfg.profiles.stored(&name)?)?;
        command(&Ctx {
            cli: &cli,
            account: Some(&account),
        })
    };
    match &cli.command {
        Command::Init(args) => {
            as_profile(&|ctx| commands::auth::run(ctx, &cli::AuthCommand::Login(clone_init(args))))
        }
        Command::SetCredential(args) => as_profile(&|ctx| {
            commands::auth::run(ctx, &cli::AuthCommand::SetCredential(clone_set(args)))
        }),
        Command::Auth(cli::AuthCommand::Reset(args)) => {
            let store = credentials::Store::open()?;
            let profiles = || Ok(Config::load()?.profiles);
            let items = || store.delete_items(&cfg.profiles);
            pk_cli_auth::reset::Reset::new(BIN, "FPL", &store.vault, &store.lock)
                .profiles(&profiles)
                .also(
                    "the keychain items of the passwords from before profiles: store each again \
                     with `fpl auth login --overwrite --profile <NAME>`",
                    &items,
                )
                .run(args, &common(&cli))
        }
        Command::Auth(cmd @ (cli::AuthCommand::Status { .. } | cli::AuthCommand::Retry(_)))
            if cli
                .profile
                .profile
                .as_deref()
                .is_none_or(|p| p.trim().is_empty())
                && cfg.profiles.is_empty() =>
        {
            match commands::auth::environment(&free, cmd)? {
                Some(()) => Ok(()),
                None => as_profile(&|ctx| commands::auth::run(ctx, cmd)),
            }
        }
        Command::Auth(cmd) => as_profile(&|ctx| commands::auth::run(ctx, cmd)),
        Command::Profiles(cmd) => pk_cli_config::profile::command::run(
            cmd,
            &profiles::Host {
                store: &credentials::Store::open()?,
            },
            &common(&cli),
        ),
        Command::Config(
            cmd @ (cli::ConfigCommand::Set { .. } | cli::ConfigCommand::Unset { .. }),
        ) => as_profile(&|ctx| commands::config::run(ctx, cmd)),
        Command::Config(cmd) => commands::config::run(&free, cmd),
        Command::Summary { account_id } => {
            as_profile(&|ctx| commands::summary::run(ctx, account_id.as_deref()))
        }
        Command::Accounts(cmd) => as_profile(&|ctx| commands::accounts::run(ctx, cmd)),
        Command::Bills(cmd) => as_profile(&|ctx| commands::bills::run(ctx, cmd)),
        Command::Documents(cmd) => as_profile(&|ctx| commands::documents::run(ctx, cmd)),
        Command::Payments(cmd) => as_profile(&|ctx| commands::payments::run(ctx, cmd)),
        Command::Usage(cmd) => as_profile(&|ctx| commands::usage::run(ctx, cmd)),
        Command::History(cmd) => as_profile(&|ctx| commands::history::run(ctx, cmd)),
        Command::Profile { account_id } => {
            as_profile(&|ctx| commands::profile::run(ctx, account_id.as_deref()))
        }
        Command::Meter { account_id } => {
            as_profile(&|ctx| commands::meter::run(ctx, account_id.as_deref()))
        }
        Command::Alerts { account_id } => {
            as_profile(&|ctx| commands::alerts::run(ctx, account_id.as_deref()))
        }
        Command::Lookup(cmd) => as_profile(&|ctx| commands::lookup::run(ctx, cmd)),
        Command::Outages(cmd) => commands::outages::run(&free, cmd),
        Command::Api(args) => as_profile(&|ctx| commands::api::run(ctx, args)),
        Command::SelfUpdate(args) => commands::update::run(&free, args),
        Command::Completions { shell } => {
            use clap::CommandFactory;
            clap_complete::generate(*shell, &mut Cli::command(), BIN, &mut std::io::stdout());
            Ok(())
        }
        Command::Info => unreachable!("served before the config is read"),
        Command::Mcp(_) => unreachable!("served before the context is built"),
    }
}

/// The family's flags, for the shared commands: fpl keeps its own.
fn common(cli: &Cli) -> pk_cli_core::CommonArgs {
    pk_cli_core::CommonArgs {
        json: cli.json,
        quiet: cli.quiet,
        verbose: cli.verbose,
        no_color: cli.no_color,
    }
}

fn clone_init(a: &cli::InitArgs) -> cli::InitArgs {
    cli::InitArgs {
        username: a.username.clone(),
        password_stdin: a.password_stdin,
        password_from_env: a.password_from_env.clone(),
        no_verify: a.no_verify,
        overwrite: a.overwrite,
        non_interactive: a.non_interactive,
        json: a.json,
    }
}

fn clone_set(a: &cli::SetCredentialArgs) -> cli::SetCredentialArgs {
    cli::SetCredentialArgs {
        stdin: a.stdin,
        from_env: a.from_env.clone(),
        overwrite: a.overwrite,
        json: a.json,
    }
}
