//! Reading the vault passphrase and the backup password.
//!
//! Each secret comes from an environment variable or, when this is an interactive terminal,
//! from a prompt that does not echo. Secrets go straight into `SecretString` (wiped from
//! memory when dropped) and are never printed or put into error messages.

use std::io::IsTerminal;

use anyhow::{Context, Result, bail};
use secrecy::{ExposeSecret, SecretString};

/// Environment variable holding the case vault passphrase.
pub const PASSPHRASE_ENV: &str = "EVAULT_PASSPHRASE";
/// Environment variable holding an encrypted backup's password.
pub const BACKUP_PASSWORD_ENV: &str = "EVAULT_BACKUP_PASSWORD";

/// Passphrases shorter than this get a warning when a vault is created.
const SHORT_PASSPHRASE: usize = 12;

/// The passphrase of an existing vault.
pub fn vault_passphrase() -> Result<SecretString> {
    if let Some(secret) = from_env(PASSPHRASE_ENV)? {
        return Ok(secret);
    }
    prompt("Case vault passphrase: ", PASSPHRASE_ENV)
}

/// A passphrase for a new vault: asked twice when typed, so a typo cannot lock the case.
pub fn new_vault_passphrase() -> Result<SecretString> {
    let secret = match from_env(PASSPHRASE_ENV)? {
        Some(secret) => secret,
        None => {
            let first = prompt("New case vault passphrase: ", PASSPHRASE_ENV)?;
            let second = prompt("Type it again: ", PASSPHRASE_ENV)?;
            if first.expose_secret() != second.expose_secret() {
                bail!("the two passphrases do not match; nothing was created");
            }
            first
        }
    };
    if secret.expose_secret().chars().count() < SHORT_PASSPHRASE {
        eprintln!(
            "Warning: this passphrase is short. Anyone who copies the vault folder can try to \
             guess it; a phrase of four or more unrelated words is much safer."
        );
    }
    Ok(secret)
}

/// The password of an encrypted iPhone backup (the one set in Finder / iTunes).
pub fn backup_password() -> Result<SecretString> {
    if let Some(secret) = from_env(BACKUP_PASSWORD_ENV)? {
        return Ok(secret);
    }
    prompt(
        "This backup is encrypted. Backup password: ",
        BACKUP_PASSWORD_ENV,
    )
}

fn from_env(name: &str) -> Result<Option<SecretString>> {
    match std::env::var(name) {
        Ok(value) if value.is_empty() => bail!("{name} is set but empty"),
        Ok(value) => Ok(Some(SecretString::from(value))),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => bail!("{name} is not valid UTF-8"),
    }
}

fn prompt(label: &str, env_name: &str) -> Result<SecretString> {
    // Never block waiting on a terminal the user cannot see (scripts, tests, pipes).
    if !std::io::stdin().is_terminal() {
        bail!("no terminal to ask for the secret; set {env_name} instead");
    }
    let typed = rpassword::prompt_password(label).context("could not read the hidden input")?;
    let secret = SecretString::from(typed);
    if secret.expose_secret().is_empty() {
        bail!("nothing was typed");
    }
    Ok(secret)
}
