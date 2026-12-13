//! `fpl mcp`: the shared `utility/v1` tools (`pk_cli_utility::mcp`) over FPL.
//!
//! This module supplies what is FPL's own: [`Portal`], the reads the commands
//! already make, and [`FplSource`], which maps them with the commands' mappers
//! in `output.rs`. Tests put fixtures behind [`Portal`], so nothing here needs a
//! login to test.
//!
//! The server signs in as the commands do, once, and keeps the session while it runs.
//! With `--profile` it uses that profile's stored password, and keeps what came of each
//! try beside it. Without, and only while no profile exists, it uses the extension's
//! `$FPL_USERNAME` and `$FPL_PASSWORD`, and keeps what came of each try in the vault
//! ([`environment`]). Either way a password FPL refused is not sent again, also after a
//! restart, until a person acts.
//!
//! The commands' mappers are best-effort, for a person who can see the raw
//! payload. A tool's answer goes to a model as fact, so here an answer FPL did
//! not give (a balance no field states, rows none of which can be read) is an
//! upstream error, never 0.00 or an empty list.

use std::sync::{Mutex, PoisonError};

use pk_cli_mcp::Server;
use pk_cli_utility::mcp::{UtilityAccount, UtilitySource, UtilityTools};
use pk_cli_utility::{Payment, Statement, UsagePeriod, UtilitySummary};
use serde_json::Value;

use pk_cli_auth::password_guard::Unsigned;
use pk_cli_config::profile::Pinned;

use crate::account::Account;
use crate::cli::Cli;
use crate::client::{AccountSummary, Fpl};
use crate::config::Config;
use crate::credentials::Store;
use crate::environment::{self, Kept};
use crate::error::AppError;
use crate::output;
use crate::secrets::Secret;
use crate::BIN;

/// The password's environment variable, read before the keychain, so a Claude
/// Desktop extension can pass what its settings hold.
const PASSWORD_ENV: &str = "FPL_PASSWORD";
/// The username the extension passes beside it.
const USERNAME_ENV: &str = "FPL_USERNAME";

/// The username of the extension's login, when `fpl mcp` without `--profile` would act
/// for it: both variables set, and no profile in the config at all.
pub fn environment_login() -> Result<Option<String>, AppError> {
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    match (set(USERNAME_ENV), set(PASSWORD_ENV)) {
        (Some(username), Some(_)) if Config::load()?.profiles.is_empty() => Ok(Some(username)),
        _ => Ok(None),
    }
}

/// The tools `fpl mcp` serves, for the login of `--profile`. Without one, and only while
/// no profile exists at all, for the login `$FPL_USERNAME` and `$FPL_PASSWORD` give: the
/// Claude Desktop extension's, which passes `--profile` empty when its field is.
pub fn tools(cli: &Cli) -> Result<UtilityTools<FplSource<LivePortal>>, AppError> {
    let given = cli.profile.profile.clone().filter(|p| !p.trim().is_empty());
    let cfg = Config::load()?;
    let account = cli.account.clone().filter(|a| !a.is_empty());
    let login = match (given, environment_login()?) {
        (None, Some(username)) => Login::Environment(username),
        (None, None) if !cfg.profiles.is_empty() => {
            // A profile chosen by nobody: the error lists the names.
            cli.profile.require(&cfg.profiles, BIN)?;
            unreachable!("no profile was given")
        }
        (given, _) => Login::Profile(Pinned::at_start(given.as_deref(), || {
            Ok(Config::load()?.profiles)
        })),
    };
    let acting = match &login {
        Login::Environment(username) => Some(format!(
            "These tools act for the FPL login {username}, from the settings of the program \
             that started this server."
        )),
        Login::Profile(pinned) => pinned
            .name(&cfg.profiles)
            .map(|name| format!("These tools act for the FPL login of the fpl profile `{name}`.")),
    };
    let environment = matches!(login, Login::Environment(_));
    let source = FplSource {
        portal: LivePortal::new(login, account),
    };
    Ok(with_source(source, environment, acting))
}

fn with_source<P: Portal>(
    source: FplSource<P>,
    password_in_env: bool,
    acting: Option<String>,
) -> UtilityTools<FplSource<P>> {
    let about = "FPL access here is read-only: no tool can make a payment or change anything. \
                 Payments come from FPL's 25 most recent ledger entries, so an older payment is \
                 not listed. Usage is the kWh on each bill. A bill's paid state is not reported.";
    let about = match acting {
        Some(acting) => format!("{acting} {about}"),
        None => about.to_string(),
    };
    let mut server = Server::new("fpl", env!("CARGO_PKG_VERSION"), "FPL", "fpl")
        .instructions(about)
        .with_profiles();
    // The password is the extension's, and a Claude Desktop extension bundles its
    // binary, so `fpl auth login` would fix nothing.
    if password_in_env {
        server = server.hosted(
            "through the open-source `fpl` tool; the password stays on the user's machine, in \
             the settings of the program that started this server",
            "ask the user to update the FPL password where it is set: for the Claude Desktop \
             extension, in its settings; otherwise $FPL_PASSWORD. A password FPL refused is \
             not sent again, also after a restart, until it changes or the user runs `fpl auth \
             retry`. Better, the user adopts an fpl profile (`fpl profiles adopt <NAME>`) and \
             puts its name in the extension's profile field",
        );
    }
    UtilityTools::new(server, source).metering("electricity use")
}

/// The FPL reads the tools need. The JSON is FPL's own, as `output.rs` maps it.
pub trait Portal {
    /// `--account`, or the active account of the login.
    fn default_account(&self) -> Result<Option<String>, AppError>;
    fn accounts(&self) -> Result<Vec<AccountSummary>, AppError>;
    fn account_detail(&self, account: &str) -> Result<Value, AppError>;
    fn bill_history(&self, account: &str) -> Result<Value, AppError>;
    fn account_history(&self, account: &str) -> Result<Value, AppError>;
}

/// Whose login the tools use.
pub enum Login {
    /// The login of an fpl profile, the one `--profile` names, also after a rename.
    Profile(Pinned),
    /// The extension's: `$FPL_USERNAME` with `$FPL_PASSWORD`. Only what came of the
    /// password's last try is stored ([`environment`]).
    Environment(String),
}

/// `Portal` over fpl.com.
pub struct LivePortal {
    login: Login,
    /// `--account`.
    account: Option<String>,
    /// The extension's login: its session.
    state: Mutex<SignIn<Fpl>>,
    /// A profile's session, with the profile's storage name.
    session: Mutex<Option<(String, Fpl)>>,
}

/// The extension's kept session, with the username it went with: a running server sees
/// the sign-in the user does next. What came of a password's last try is in the vault
/// ([`environment`]), so a refusal outlives the server.
struct SignIn<S> {
    session: Option<(String, S)>,
}

impl<S> Default for SignIn<S> {
    fn default() -> Self {
        Self { session: None }
    }
}

impl<S> SignIn<S> {
    /// One read on the kept session, signing in when there is none and once
    /// more when FPL says the session has lapsed.
    fn read<T>(
        &mut self,
        kept: &impl Kept,
        now: u64,
        username: &str,
        password: impl Fn() -> Result<Secret, AppError>,
        login: impl Fn(&Secret) -> Result<S, Unsigned>,
        op: impl Fn(&S) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let current = |kept: &Option<(String, S)>| matches!(kept, Some((u, _)) if u == username);
        if !current(&self.session) {
            self.sign_in(kept, now, username, &password, &login)?;
        }
        let session = |kept: &Option<(String, S)>| -> Result<T, AppError> {
            let (_, session) = kept.as_ref().expect("signed in above");
            op(session)
        };
        match session(&self.session) {
            Err(AppError::Auth(_)) => {
                self.session = None;
                self.sign_in(kept, now, username, &password, &login)?;
                session(&self.session)
            }
            other => other,
        }
    }

    fn sign_in(
        &mut self,
        kept: &impl Kept,
        now: u64,
        username: &str,
        password: &impl Fn() -> Result<Secret, AppError>,
        login: &impl Fn(&Secret) -> Result<S, Unsigned>,
    ) -> Result<(), AppError> {
        let password = password()?;
        // A session for another username must not outlive a failed switch.
        self.session = None;
        let session = environment::send(kept, username, &password, now, login)?;
        self.session = Some((username.to_string(), session));
        Ok(())
    }
}

impl LivePortal {
    fn new(login: Login, account: Option<String>) -> Self {
        Self {
            login,
            account,
            state: Mutex::default(),
            session: Mutex::default(),
        }
    }

    fn read<T>(&self, op: impl Fn(&Fpl) -> Result<T, AppError>) -> Result<T, AppError> {
        let pinned = match &self.login {
            Login::Profile(pinned) => pinned,
            Login::Environment(username) => {
                // A profile made since the server started ends the extension's login: the
                // record of its password went with it, so nothing may be sent on it now.
                let profiles = Config::load()?.profiles;
                if !profiles.is_empty() {
                    pk_cli_config::profile::ProfileArg::new(None).require(&profiles, BIN)?;
                }
                let store = Store::open()?;
                return self
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .read(
                        &store,
                        crate::account::now(),
                        username,
                        || resolve_password(PASSWORD_ENV),
                        |password| Fpl::login(username, password),
                        op,
                    );
            }
        };
        let cfg = Config::load()?;
        let profile = pinned.now(&cfg.profiles, BIN)?;
        let key = profile.storage().as_str().to_string();
        let mut kept = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((storage, fpl)) = kept.as_ref() {
            match op(fpl) {
                Err(e) if *storage == key && e.is_auth() && !e.key_not_given() => {}
                done if *storage == key => return done,
                _ => {}
            }
        }
        *kept = None;
        let store = Store::open()?;
        let fpl = Account::new(&store, &cfg, profile)?.connect()?;
        let done = op(&fpl);
        *kept = Some((key, fpl));
        done
    }
}

impl Portal for LivePortal {
    fn default_account(&self) -> Result<Option<String>, AppError> {
        if let Some(account) = &self.account {
            return Ok(Some(account.clone()));
        }
        let cfg = Config::load()?;
        match &self.login {
            Login::Environment(_) => Ok(cfg.account.filter(|a| !a.is_empty())),
            Login::Profile(pinned) => cfg.account(&pinned.now(&cfg.profiles, BIN)?),
        }
    }

    fn accounts(&self) -> Result<Vec<AccountSummary>, AppError> {
        self.read(Fpl::accounts)
    }

    fn account_detail(&self, account: &str) -> Result<Value, AppError> {
        self.read(|fpl| fpl.account_detail(account))
    }

    fn bill_history(&self, account: &str) -> Result<Value, AppError> {
        self.read(|fpl| fpl.bill_history(account))
    }

    fn account_history(&self, account: &str) -> Result<Value, AppError> {
        self.read(|fpl| fpl.account_history(account))
    }
}

/// The extension's password, from the variable alone: in that mode nothing stored is
/// read.
fn resolve_password(env: &str) -> Result<Secret, AppError> {
    match std::env::var(env) {
        Ok(v) if !v.is_empty() => Ok(Secret::new(v)),
        // A credential problem, which no tool argument can fix.
        _ => Err(AppError::Auth(format!("{env} is not set, or empty"))),
    }
}

/// [`UtilitySource`] over a [`Portal`].
pub struct FplSource<P> {
    portal: P,
}

impl<P: Portal> FplSource<P> {
    /// The named account, else the default, else the login's first, the order
    /// the commands use.
    fn account(&self, named: Option<&str>) -> Result<String, AppError> {
        if let Some(account) = named {
            return Ok(account.to_string());
        }
        if let Some(account) = self.portal.default_account()? {
            return Ok(account);
        }
        self.portal
            .accounts()?
            .into_iter()
            .next()
            .map(|a| a.account_number)
            .ok_or_else(|| AppError::NotFound("no account found on this login".into()))
    }

    /// The bill-history rows, which nest under `data.data` or sit in `data`.
    fn bill_rows(&self, account: &str) -> Result<Vec<Value>, AppError> {
        let history = self.portal.bill_history(account)?;
        history
            .pointer("/data/data")
            .and_then(Value::as_array)
            .or_else(|| history.get("data").and_then(Value::as_array))
            .cloned()
            .ok_or_else(|| shape_error("bill history"))
    }
}

/// A body with no list where one belongs. An empty result here would read as
/// "no bills" when the truth is that FPL changed its answer.
fn shape_error(what: &str) -> AppError {
    AppError::Upstream(format!("FPL's {what} did not have the expected shape"))
}

/// Rows FPL sent, none of which could be read, mean its answer changed. Passing
/// that on as an empty list would read as "no bills".
fn none_read_is_an_error<R, T>(rows: &[R], read: &[T], what: &str) -> Result<(), AppError> {
    if !rows.is_empty() && read.is_empty() {
        return Err(shape_error(what));
    }
    Ok(())
}

impl<P: Portal> UtilitySource for FplSource<P> {
    async fn accounts(&self) -> Result<Vec<UtilityAccount>, AppError> {
        Ok(self
            .portal
            .accounts()?
            .into_iter()
            .map(|a| UtilityAccount {
                id: a.account_number,
                name: a.address,
            })
            .collect())
    }

    async fn summary(&self, account: Option<&str>) -> Result<UtilitySummary, AppError> {
        let account = self.account(account)?;
        let detail = self.portal.account_detail(&account)?;
        if output::balance_of(&detail).is_none() {
            return Err(shape_error("account detail"));
        }
        Ok(output::utility_summary_dto(&detail, &account))
    }

    async fn statements(&self, account: Option<&str>) -> Result<Vec<Statement>, AppError> {
        let account = self.account(account)?;
        let rows = self.bill_rows(&account)?;
        let mut statements: Vec<Statement> = rows
            .iter()
            .filter(|r| output::states_an_amount(r))
            .filter_map(output::statement_of)
            .collect();
        none_read_is_an_error(&rows, &statements, "bill history")?;
        statements.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(statements)
    }

    async fn payments(
        &self,
        account: Option<&str>,
        _since: Option<&str>,
    ) -> Result<Vec<Payment>, AppError> {
        let account = self.account(account)?;
        let ledger = self.portal.account_history(&account)?;
        let rows = ledger
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| shape_error("account history"))?;
        // Rows that no longer say what they are would all read as "not a payment".
        if !rows.is_empty() && !rows.iter().any(output::states_a_ledger_code) {
            return Err(shape_error("account history"));
        }
        let payment_rows: Vec<&Value> = rows.iter().filter(|r| output::is_payment_row(r)).collect();
        let mut payments: Vec<Payment> = payment_rows
            .iter()
            .filter_map(|r| output::payment_of(r))
            .collect();
        none_read_is_an_error(&payment_rows, &payments, "account history")?;
        payments.sort_by(|a, b| b.date.cmp(&a.date));
        Ok(payments)
    }

    async fn usage(&self, account: Option<&str>) -> Result<Vec<UsagePeriod>, AppError> {
        let account = self.account(account)?;
        let rows = self.bill_rows(&account)?;
        let mut usage: Vec<UsagePeriod> = rows.iter().filter_map(output::usage_of).collect();
        none_read_is_an_error(&rows, &usage, "bill history")?;
        usage.sort_by(|a, b| b.period.cmp(&a.period));
        Ok(usage)
    }
}

#[cfg(test)]
mod tests;
