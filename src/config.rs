//! On-disk config for fpl-cli. Stores only non-secret preferences (the default
//! FPL username and, optionally, a default account number) so day-to-day
//! commands don't need `--username`/`--account` every time. The password itself
//! never lands here — it lives in the OS keychain (see [`crate::secrets`]).
//! Storage and pathing come from `pk-cli-config`
//! (`${XDG_CONFIG_HOME:-~/.config}/fpl-cli/config.json`).

use pk_cli_config::profile::{Profiles, StoredProfile};
use pk_cli_config::ConfigStore;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

/// Existing installs keep their config dir name.
const APP_DIR: &str = "fpl-cli";

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// The FPL login (email) from before profiles: the one of the profile that adopted
    /// its password, which is kept under that name. No other profile reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The active FPL account number from before profiles, for the profile that adopted
    /// that password, until it has one of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The profiles, one for each FPL login.
    #[serde(default, skip_serializing_if = "Profiles::is_empty")]
    pub profiles: Profiles,
}

/// What the config keeps for one profile.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    /// The FPL login (email).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The account `accounts use` made active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

pub fn store() -> ConfigStore {
    ConfigStore::new(APP_DIR)
}

impl Config {
    /// The username `profile` signs in with: the one its adopted password is kept
    /// under, or its own.
    pub fn username(&self, profile: &StoredProfile) -> Result<Option<String>, AppError> {
        if let Some(username) = profile.legacy_credential() {
            return Ok(Some(username.to_string()));
        }
        Ok(self.settings(profile)?.username)
    }

    /// `profile`'s active account: its own, or for the adopted one the one from before.
    pub fn account(&self, profile: &StoredProfile) -> Result<Option<String>, AppError> {
        let own = self.settings(profile)?.account;
        let earlier = || {
            self.account
                .clone()
                .filter(|_| profile.legacy_credential().is_some())
        };
        Ok(own.or_else(earlier).filter(|a| !a.is_empty()))
    }

    pub fn settings(&self, profile: &StoredProfile) -> Result<Settings, AppError> {
        self.profiles.settings(profile.name())
    }

    pub fn load() -> Result<Config, AppError> {
        store().load()
    }

    /// The resolved config file path (for `fpl config path`).
    pub fn path() -> Result<std::path::PathBuf, AppError> {
        store().path()
    }
}
