//! Command handlers, one module per resource group. Shared session/account
//! resolution and prompt helpers live here on [`Ctx`].

pub mod accounts;
pub mod alerts;
pub mod api;
pub mod auth;
pub mod bills;
pub mod config;
pub mod documents;
pub mod history;
pub mod lookup;
pub mod meter;
pub mod outages;
pub mod payments;
pub mod profile;
pub mod summary;
pub mod update;
pub mod usage;

use std::io::{IsTerminal, Write};

use serde_json::Value;

use crate::account::Account;
use crate::cli::Cli;
use crate::client::Fpl;
use crate::error::AppError;

/// Pre-cli-common service name; entries are migrated on first read.
pub const LEGACY_SERVICE: &str = "fpl-cli";

/// `fpl info` — cli-info/v1 capability discovery.
pub fn info(_ctx: &Ctx) -> Result<(), AppError> {
    // `info` is a static document: a config that does not read leaves the field out.
    let environment = crate::mcp::environment_login().ok().flatten();
    use pk_cli_core::info::{AuthInfo, CliInfo};
    let info = CliInfo::new(
        "fpl",
        env!("CARGO_PKG_VERSION"),
        "https://github.com/utilities-toolbelt/fpl-cli",
        AuthInfo {
            required: true,
            method: "password".into(),
            login_hint: Some("fpl auth login --profile <NAME>".into()),
        },
        &[
            "profiles",
            "summary",
            "accounts",
            "bills",
            "documents",
            "payments",
            "usage",
            "history",
            "outages",
            "lookup",
            "config",
            "api",
            "mcp",
        ],
    )
    .with_profiles(&[pk_cli_utility::PROFILE, pk_cli_documents::PROFILE]);
    let mut v = serde_json::to_value(&info).unwrap_or_default();
    // Whom `fpl mcp` without `--profile` acts for: the extension's login. An addition
    // to cli-info/v1, present only then (README, "Claude Desktop").
    if let Some(username) = environment {
        v["mcp_environment_login"] = username.into();
    }
    crate::output::json(&v);
    Ok(())
}

/// Per-invocation context threaded to every command handler.
pub struct Ctx<'a> {
    pub cli: &'a Cli,
    /// The login of `--profile`, for a command that touches the account.
    pub account: Option<&'a Account<'a>>,
}

impl Ctx<'_> {
    /// The login of `--profile`: `main` gives one to every command that needs it.
    pub fn account(&self) -> &Account<'_> {
        self.account
            .expect("a command that touches the account runs as a profile")
    }

    /// Sign in with the profile's stored password.
    pub fn connect(&self) -> Result<Fpl, AppError> {
        self.account().connect()
    }

    /// Resolve the account to act on: explicit positional, then global
    /// `--account`, then the active account in config, then the first account.
    pub fn resolve_account(&self, positional: Option<&str>, fpl: &Fpl) -> Result<String, AppError> {
        if let Some(a) = positional.filter(|s| !s.is_empty()) {
            return Ok(a.to_string());
        }
        if let Some(a) = self.cli.account.clone().filter(|s| !s.is_empty()) {
            return Ok(a);
        }
        if let Some(a) = self.account.and_then(|a| a.active.clone()) {
            return Ok(a);
        }
        let list = fpl.accounts()?;
        list.into_iter()
            .next()
            .map(|a| a.account_number)
            .ok_or_else(|| {
                AppError::NotFound(
                    "no account found on this login — pass an account id or --account".into(),
                )
            })
    }
}

/// Premise, meter, and last-billed date (`MMDDYYYY`) from account detail —
/// needed by the usage and projected-bill endpoints.
pub struct AcctCtx {
    pub premise: String,
    pub meter: String,
    pub last_billed: String,
}

pub fn account_ctx(fpl: &Fpl, account: &str) -> Result<AcctCtx, AppError> {
    let detail = fpl.account_detail(account)?;
    let premise = Fpl::premise_of(&detail).ok_or_else(|| {
        AppError::NotFound("could not read the premise number from account detail".into())
    })?;
    let meter = detail_str(&detail, "meterNo").unwrap_or_default();
    let last_billed = detail_str(&detail, "currentBillDate")
        .and_then(|raw| mmddyyyy_from_raw(&raw))
        .ok_or_else(|| {
            AppError::NotFound("could not read the current bill date from account detail".into())
        })?;
    Ok(AcctCtx {
        premise,
        meter,
        last_billed,
    })
}

pub fn detail_str(detail: &Value, key: &str) -> Option<String> {
    let v = detail.pointer(&format!("/data/{key}"))?;
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// FPL bill dates arrive as `YYYY-MM-DD…` or `YYYYMMDD`; the usage and
/// projected-bill endpoints want `MMDDYYYY`.
pub fn mmddyyyy_from_raw(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 8 {
        return None;
    }
    let ymd = &digits[..8];
    Some(format!("{}{}{}", &ymd[4..6], &ymd[6..8], &ymd[0..4]))
}

/// Prompt for one line on a TTY (non-secret input, e.g. a username).
pub fn prompt_line(label: &str) -> Result<String, AppError> {
    if !stdin_is_tty() {
        return Err(AppError::Usage(format!(
            "{label} is required (run interactively or pass it as a flag)"
        )));
    }
    eprint!("{label}: ");
    std::io::stderr().flush().ok();
    let mut s = String::new();
    std::io::stdin()
        .read_line(&mut s)
        .map_err(|e| AppError::Other(format!("reading input: {e}")))?;
    let s = s.trim().to_string();
    if s.is_empty() {
        return Err(AppError::Usage(format!("{label} cannot be empty")));
    }
    Ok(s)
}

/// One-shot `y/N` safety confirmation. Reads from stdin.
pub fn confirm(prompt: &str) -> Result<bool, AppError> {
    eprint!("{prompt}");
    std::io::stderr().flush().ok();
    let mut s = String::new();
    std::io::stdin()
        .read_line(&mut s)
        .map_err(|e| AppError::Other(format!("reading input: {e}")))?;
    Ok(matches!(s.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub fn stdin_is_tty() -> bool {
    std::io::stdin().is_terminal()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mmddyyyy_reformats() {
        assert_eq!(
            mmddyyyy_from_raw("2024-06-15T00:00:00").as_deref(),
            Some("06152024")
        );
        assert_eq!(mmddyyyy_from_raw("20240615").as_deref(), Some("06152024"));
        assert_eq!(mmddyyyy_from_raw("2024").as_deref(), None);
    }

    #[test]
    fn detail_reads_nested_fields() {
        let d = json!({ "data": { "meterNo": "ABC123", "premiseNumber": 42 } });
        assert_eq!(detail_str(&d, "meterNo").as_deref(), Some("ABC123"));
        assert_eq!(detail_str(&d, "premiseNumber").as_deref(), Some("42"));
        assert_eq!(detail_str(&d, "missing"), None);
    }
}
