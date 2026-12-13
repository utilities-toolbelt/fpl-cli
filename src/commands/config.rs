//! `fpl config` — the piekstra-cli/1 standard `config path|show|set|unset`
//! surface over a profile's non-secret settings (`username`, `account`). The password
//! is deliberately not a config key (`fpl auth login`).

use crate::cli::ConfigCommand;
use crate::commands::Ctx;
use crate::config::{Config, Settings};
use crate::error::AppError;
use crate::output;

pub fn run(ctx: &Ctx, cmd: &ConfigCommand) -> Result<(), AppError> {
    match cmd {
        ConfigCommand::Path => {
            println!("{}", Config::path()?.display());
            Ok(())
        }
        ConfigCommand::Show => {
            let cfg = Config::load()?;
            let v = match ctx
                .cli
                .profile
                .profile
                .as_deref()
                .filter(|p| !p.trim().is_empty())
            {
                // The profile's effective settings, as the commands read them.
                Some(_) => {
                    let name = ctx.cli.profile.require(&cfg.profiles, crate::BIN)?;
                    let stored = cfg.profiles.stored(&name)?;
                    serde_json::json!({
                        "profile": name.as_str(),
                        "username": cfg.username(&stored)?,
                        "account": cfg.account(&stored)?,
                    })
                }
                None => serde_json::to_value(&cfg).unwrap_or_default(),
            };
            output::emit(ctx.cli.json, &v, output::render);
            Ok(())
        }
        ConfigCommand::Set { key, value } => set(ctx, key, Some(value)),
        ConfigCommand::Unset { key } => set(ctx, key, None),
    }
}

/// Set (or, with `value: None`, clear) a key of the profile's settings, in one locked
/// write. The profile that adopted the password from before profiles keeps the username
/// it is stored under: another login is another profile.
fn set(ctx: &Ctx, key: &str, value: Option<&str>) -> Result<(), AppError> {
    let profile = ctx.account().profile.clone();
    crate::config::store().update(|cfg: &mut Config| {
        let mut settings: Settings = cfg.profiles.settings(profile.name())?;
        apply_key(&mut settings, key, value)?;
        if key == "username" && profile.legacy_credential().is_some() {
            return Err(AppError::Usage(format!(
                "profile `{}` is the login whose password is stored under that username; \
                 another login is another profile (`fpl profiles add <NAME>`)",
                profile.name()
            )));
        }
        cfg.profiles.set_settings(profile.name(), &settings)
    })
}

/// Apply one key/value to a profile's [`Settings`] in memory, validating the key. Pure
/// (no IO) so it's unit-testable.
fn apply_key(cfg: &mut Settings, key: &str, value: Option<&str>) -> Result<(), AppError> {
    match key {
        "username" => cfg.username = value.map(String::from),
        "account" => cfg.account = value.map(String::from),
        other => {
            return Err(AppError::Usage(format!(
                "unknown config key {other:?} (settable: username, account)"
            )))
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_key_sets_clears_and_validates() {
        let mut cfg = Settings::default();

        apply_key(&mut cfg, "username", Some("me@example.com")).unwrap();
        assert_eq!(cfg.username.as_deref(), Some("me@example.com"));
        apply_key(&mut cfg, "username", None).unwrap();
        assert_eq!(cfg.username, None);

        apply_key(&mut cfg, "account", Some("1234567890")).unwrap();
        assert_eq!(cfg.account.as_deref(), Some("1234567890"));
        apply_key(&mut cfg, "account", None).unwrap();
        assert_eq!(cfg.account, None);

        // Unknown keys — and the password in particular — are usage errors.
        assert!(apply_key(&mut cfg, "password", Some("x")).is_err());
        assert!(apply_key(&mut cfg, "nope", Some("x")).is_err());
    }
}
