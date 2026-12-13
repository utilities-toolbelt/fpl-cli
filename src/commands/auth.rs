//! `fpl auth` (and `fpl init`, `fpl set-credential`): the profile's password, and what is
//! known of it. FPL keeps no session between commands: each sign-in is one try of the
//! password, which `Account::send` alone makes.

use pk_cli_auth::password_guard::{RetryArgs, RetryDone, Sender};
use pk_cli_auth::{AuthMethod, AuthStatus};
use pk_cli_core::{confirm, CliError};
use serde_json::json;

use crate::account::Account;
use crate::cli::{AuthCommand, InitArgs, SetCredentialArgs};
use crate::commands::{stdin_is_tty, Ctx};
use crate::config::{self, Config, Settings};
use crate::credentials::Credentials;
use crate::error::AppError;
use crate::output;
use crate::secrets::{self, Secret};
use crate::BIN;

pub fn run(ctx: &Ctx, cmd: &AuthCommand) -> Result<(), AppError> {
    let account = ctx.account();
    match cmd {
        AuthCommand::Login(args) => login(ctx, args),
        AuthCommand::SetCredential(args) => set_credential(ctx, args),
        AuthCommand::Status { json } => status(ctx, *json || ctx.cli.json),
        AuthCommand::Logout { forget } => logout(ctx, *forget),
        AuthCommand::Retry(args) => retry(ctx, args),
        AuthCommand::Key(args) => {
            match account
                .store
                .check_keys(&account.profile, args, ctx.cli.json)?
            {
                0 => Ok(()),
                // The document is out; an error returned would print another.
                code => std::process::exit(code),
            }
        }
        AuthCommand::Reset(_) => unreachable!("needs no profile"),
    }
}

/// The profile's username: the configured one, or for a profile that has none `--username`,
/// which is kept as its own. The adopted profile's is the name its password is kept under.
fn username(account: &Account, given: Option<&str>, interactive: bool) -> Result<String, CliError> {
    let given = given.map(str::trim).filter(|u| !u.is_empty());
    match (account.configured_username().as_deref(), given) {
        (Some(now), Some(given)) if !now.eq_ignore_ascii_case(given) => {
            Err(CliError::Usage(format!(
                "profile `{}` is for another username; another login is another profile (`{BIN} \
             profiles add <NAME>`)",
                account.name()
            )))
        }
        (Some(now), _) => Ok(now.to_string()),
        (None, Some(given)) => keep_username(account, given),
        (None, None) if interactive => {
            let typed = crate::commands::prompt_line("FPL username (email)")?;
            keep_username(account, &typed)
        }
        (None, None) => Err(CliError::Usage(format!(
            "no FPL username is configured for profile `{}`: pass --username <EMAIL>",
            account.name()
        ))),
    }
}

fn keep_username(account: &Account, username: &str) -> Result<String, CliError> {
    let profile = account.name();
    account.set_username(username);
    config::store().update(|cfg: &mut Config| {
        let mut settings: Settings = cfg.profiles.settings(profile)?;
        settings.username = Some(username.to_string());
        cfg.profiles.set_settings(profile, &settings)
    })?;
    Ok(username.to_string())
}

/// `auth login` and `init`: with a password given, it is stored with the try it gets, so
/// a refused one is on record and not sent again. Without one, the stored one is tried,
/// unless an earlier try stopped it.
fn login(ctx: &Ctx, args: &InitArgs) -> Result<(), AppError> {
    let account = ctx.account();
    let interactive = !args.non_interactive && stdin_is_tty();
    let given = match (args.password_stdin, &args.password_from_env) {
        (true, Some(_)) => {
            return Err(AppError::Usage(
                "--password-stdin and --password-from-env are mutually exclusive".into(),
            ))
        }
        (true, None) => Some(secrets::read_stdin()?),
        (false, Some(var)) => Some(secrets::read_from_env(var)?),
        (false, None) => None,
    };
    account.store.before_signin(&account.profile)?;
    let stored = account.stored()?;
    let password = match given {
        Some(p) => Some(p),
        None if stored.password.is_none() || args.overwrite => {
            if !interactive {
                return Err(AppError::Usage(
                    "no password: pass --password-stdin or --password-from-env <VAR>".into(),
                ));
            }
            let name = username(account, args.username.as_deref(), interactive)?;
            Some(Secret::prompt(&format!("FPL password for {name}"))?)
        }
        None => None,
    };
    if password.as_ref().is_some_and(Secret::is_empty) {
        return Err(AppError::Usage("empty password — nothing stored".into()));
    }
    let username = username(account, args.username.as_deref(), interactive)?;
    if password.is_some() && stored.password.is_some() && !args.overwrite {
        return Err(AppError::Usage(format!(
            "a password for {username:?} is already stored — pass --overwrite to replace it"
        )));
    }

    let verified = account.store.lock.hold(|| {
        let mut latest = account.latest()?;
        if let Some(new) = &password {
            latest = Credentials::new_password(&username, new)?;
        } else {
            account.check_owner(&latest)?;
        }
        if args.no_verify {
            account.put(&latest)?;
            return Ok(None);
        }
        if let Some(block) = latest.beside.guard.record() {
            return Err(account.blocked(block));
        }
        account.send(&mut latest, Sender::Run).map(Some)
    })?;
    let mut active = account.active.clone();
    if let (Some(fpl), None) = (&verified, &active) {
        if let Some(first) = fpl.accounts().ok().and_then(|l| l.into_iter().next()) {
            let number = first.account_number;
            config::store().update(|cfg: &mut Config| {
                let mut settings: Settings = cfg.profiles.settings(account.name())?;
                settings.account = Some(number.clone());
                cfg.profiles.set_settings(account.name(), &settings)
            })?;
            active = Some(number);
        }
    }
    if !ctx.cli.quiet {
        match (&active, verified.is_some()) {
            (Some(a), true) => eprintln!("signed in as {username}; active account {a}"),
            (_, true) => eprintln!("signed in as {username}"),
            (_, false) => eprintln!("password stored for {username}, not tried (--no-verify)"),
        }
    }
    if args.json || ctx.cli.json {
        output::json(&json!({
            "status": "ok",
            "username": username,
            "account": active,
            "verified": verified.is_some(),
        }));
    }
    Ok(())
}

/// `set-credential`: a password stored as it is given, tried by the next command.
fn set_credential(ctx: &Ctx, args: &SetCredentialArgs) -> Result<(), AppError> {
    let account = ctx.account();
    let secret = match (args.stdin, &args.from_env) {
        (true, Some(_)) => {
            return Err(AppError::Usage(
                "--stdin and --from-env are mutually exclusive".into(),
            ))
        }
        (true, None) => secrets::read_stdin()?,
        (false, Some(var)) => secrets::read_from_env(var)?,
        (false, None) => {
            return Err(AppError::Usage(
                "provide the secret via --stdin or --from-env <VAR>".into(),
            ))
        }
    };
    if secret.is_empty() {
        return Err(AppError::Usage("empty secret — nothing stored".into()));
    }
    let username = account.username()?;
    let existed = account.store.lock.hold(|| {
        let latest = account.latest()?;
        let existed = latest.password.is_some();
        if existed && !args.overwrite {
            return Err(AppError::Usage(format!(
                "a credential for {username:?} already exists — pass --overwrite to replace it"
            )));
        }
        account.put(&Credentials::new_password(&username, &secret)?)?;
        Ok(existed)
    })?;
    if !ctx.cli.quiet {
        eprintln!(
            "stored password for {username} (profile `{}`)",
            account.name()
        );
    }
    if args.json || ctx.cli.json {
        output::json(&json!({
            "status": "stored",
            "key": "password",
            "username": username,
            "overwritten": existed,
        }));
    }
    Ok(())
}

/// What is stored, with no request.
fn status(ctx: &Ctx, json_flag: bool) -> Result<(), AppError> {
    let account = ctx.account();
    let stored = account.stored()?;
    let mismatch = account.check_owner(&stored).err();
    let usable = stored.password.is_some()
        && mismatch.is_none()
        && stored.beside.guard.blocked(crate::account::now()).is_none();
    let mut st = AuthStatus::new(true, usable, AuthMethod::Password);
    st.username = account.configured_username();
    st.account = account.active.clone();
    st.credential_in_keychain = Some(stored.password.is_some());
    let record = stored.beside.guard.record();
    if json_flag {
        let mut v = st.to_json();
        v["profile"] = json!(account.name().as_str());
        if let Some(block) = record {
            v["password_block"] = serde_json::to_value(block.status())
                .map_err(|e| CliError::Other(format!("encoding the status: {e}")))?;
        }
        if let Some(e) = &mismatch {
            v["mismatch"] = e.to_json()["error"].clone();
        }
        output::json(&v);
    } else {
        st.render();
    }
    if !ctx.cli.quiet {
        if let Some(block) = record {
            eprintln!("{}", account.blocked(block));
        }
        if let Some(e) = &mismatch {
            eprintln!("{e}");
        }
    }
    Ok(())
}

/// `auth logout` removes the profile's password and what came of its last try, by name,
/// with no request: FPL keeps no session to end. `--forget` also removes the connector
/// token of `fpl mcp --http`. The profile stays.
fn logout(ctx: &Ctx, forget: bool) -> Result<(), AppError> {
    let account = ctx.account();
    let removed = account
        .store
        .lock
        .forget(|| account.store.delete(&account.profile))?;
    account.store.vault.clear_if_empty()?;
    let token = match forget {
        true => Some(
            pk_cli_secrets::CredentialStore::for_binary(BIN).delete(pk_cli_mcp::HTTP_TOKEN_ACCOUNT),
        ),
        false => None,
    };
    if !ctx.cli.quiet {
        eprintln!(
            "{}",
            match removed {
                true => format!(
                    "removed the password stored for profile `{}`",
                    account.name()
                ),
                false => format!("no password was stored for profile `{}`", account.name()),
            }
        );
        if let Some(Ok(removed)) = &token {
            eprintln!("{}", pk_cli_mcp::forget_note(BIN, *removed));
        }
    }
    match token {
        Some(Err(e)) => Err(AppError::Keychain(format!(
            "the connector token of `fpl mcp --http` could not be removed ({}) and would still \
             open the connector; run `fpl auth logout --forget --profile {}` again",
            e.message(),
            account.name()
        ))),
        _ => Ok(()),
    }
}

/// `auth retry`: a person has the stored password sent once more, after a try that stops
/// every command from doing so.
fn retry(ctx: &Ctx, args: &RetryArgs) -> Result<(), AppError> {
    let account = ctx.account();
    confirm::require_confirmable(
        args.force,
        stdin_is_tty(),
        "send the stored password once more",
    )?;
    let stored = account.stored()?;
    let Some(block) = stored.beside.guard.record().cloned() else {
        let done = RetryDone::nothing(stored.password.is_some(), None);
        if ctx.cli.json {
            output::json(&serde_json::to_value(&done).unwrap_or_default());
        } else if !ctx.cli.quiet {
            eprintln!(
                "nothing to retry: no failed try holds back the password of profile `{}`",
                account.name()
            );
        }
        return Ok(());
    };
    confirm::confirm(
        args.force,
        &format!(
            "The password was sent on {} and FPL {}. Send it once more? Failed sign-ins can \
             lock the account",
            block.at,
            block.why.said()
        ),
    )?;
    account.store.lock.hold(|| {
        let mut latest = account.latest()?;
        account.check_owner(&latest)?;
        account.send(&mut latest, Sender::Person(&block)).map(drop)
    })?;
    if ctx.cli.json {
        output::json(&serde_json::to_value(RetryDone::new(None)).unwrap_or_default());
    } else if !ctx.cli.quiet {
        eprintln!("signed in; commands send the password again");
    }
    Ok(())
}

/// `auth status` and `auth retry` without `--profile` while no profile exists: the
/// extension's login, when what came of its password's last try is kept. `None` when
/// there is no such record, so the command asks for a profile as any other does.
pub fn environment(ctx: &Ctx, cmd: &AuthCommand) -> Result<Option<()>, AppError> {
    use crate::environment::{self, Kept};
    use pk_cli_auth::vault::Held;
    let store = crate::credentials::Store::open()?;
    match cmd {
        AuthCommand::Status { json } => {
            let Some(record) = store.load()? else {
                return Ok(None);
            };
            let now = crate::account::now();
            let block = record.guard.record();
            let usable = record.guard.blocked(now).is_none();
            let mut st = AuthStatus::new(true, usable, AuthMethod::Password);
            st.username = Some(record.username.clone());
            if *json || ctx.cli.json {
                let mut v = st.to_json();
                // The password is the extension's, in its settings: none is stored here.
                v["method"] = json!("environment");
                v["profile"] = serde_json::Value::Null;
                if let Some(block) = block {
                    v["password_block"] = serde_json::to_value(block.status())
                        .map_err(|e| CliError::Other(format!("encoding the status: {e}")))?;
                }
                output::json(&v);
            } else {
                println!(
                    "login: {} (the Claude Desktop extension's; no profile)",
                    record.username
                );
            }
            if let (Some(block), false) = (block, ctx.cli.quiet) {
                eprintln!("{}", environment::blocked(&record.username, block));
            }
        }
        AuthCommand::Retry(args) => {
            let (asked, about) = match store.held()? {
                Held::Nothing => return Ok(None),
                Held::Is(record) => match record.guard.record() {
                    Some(block) => (
                        format!(
                            "The extension's password for {} was sent on {} and FPL {}.",
                            record.username,
                            block.at,
                            block.why.said()
                        ),
                        true,
                    ),
                    None => (String::new(), false),
                },
                Held::Lost(e) => (
                    format!("What came of the extension's last try does not read ({e})."),
                    true,
                ),
            };
            if !about {
                let done = RetryDone::nothing(false, None);
                if ctx.cli.json {
                    output::json(&serde_json::to_value(&done).unwrap_or_default());
                } else if !ctx.cli.quiet {
                    eprintln!(
                        "nothing to retry: no failed try holds back the extension's password"
                    );
                }
                return Ok(Some(()));
            }
            confirm::require_confirmable(
                args.force,
                stdin_is_tty(),
                "clear the extension's record, so its next tool call sends the password once more",
            )?;
            confirm::confirm(
                args.force,
                &format!(
                    "{asked} Clear that record, so that the extension's next tool call sends the \
                     password once more? Nothing is sent now. Failed sign-ins can lock the account"
                ),
            )?;
            store.clear_environment()?;
            if ctx.cli.json {
                let mut v =
                    serde_json::to_value(RetryDone::nothing(false, None)).unwrap_or_default();
                v["cleared"] = json!(true);
                output::json(&v);
            } else if !ctx.cli.quiet {
                eprintln!(
                    "cleared the extension's record; nothing was sent. Its next tool call sends \
                     the password once more"
                );
            }
        }
        _ => return Ok(None),
    }
    Ok(Some(()))
}
