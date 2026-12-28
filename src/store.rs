//! Finding ZapFast's accounts and opening their encrypted archives read-only.
//!
//! The key derivation follows ZapFast's `src/archive/encryption.rs`: the
//! Windows Credential Manager holds one 32-byte key per account folder, named
//! by the SHA-256 of that folder's canonical path.

use anyhow::{Context, Result, bail, ensure};
use directories::ProjectDirs;
use keyring_core::api::CredentialStoreApi;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zeroize::Zeroizing;

const SERVICE: &str = "rocks.zapfast.ZapFast";

pub struct Dirs {
    data: PathBuf,
    config: PathBuf,
}

impl Dirs {
    pub fn zapfast() -> Result<Self> {
        let project = ProjectDirs::from("me", "paolino", "zapfast")
            .context("Could not find the home directory")?;
        Ok(Self {
            data: project.data_local_dir().to_owned(),
            config: project.config_dir().to_owned(),
        })
    }

    /// Account ids in ZapFast's order, and the active one.
    pub fn accounts(&self) -> Result<(Vec<String>, String)> {
        let path = self.config.join("accounts.json");
        let text = fs::read_to_string(&path).with_context(|| {
            format!("No ZapFast accounts at {}. Open ZapFast and link a phone.", path.display())
        })?;
        let roster: Value = serde_json::from_str(&text).context("accounts.json is not valid")?;
        let order: Vec<String> = roster["order"]
            .as_array()
            .context("accounts.json has no account list")?
            .iter()
            .filter_map(Value::as_str)
            // Ids become folder names, so anything but plain names is refused.
            .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
            .map(str::to_owned)
            .collect();
        ensure!(!order.is_empty(), "ZapFast has no accounts yet");
        let active = roster["active"].as_str().unwrap_or(&order[0]).to_owned();
        Ok((order, active))
    }

    pub fn open(&self, account: &str) -> Result<Connection> {
        let path = self.data.join("accounts").join(account).join("archive.db");
        ensure!(path.is_file(), "Account {account} has no archive yet");
        let key = key_for(&path)?;
        // Read-only: ZapFast owns the archive and may be writing to it.
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        unlock(&connection, &key)?;
        Ok(connection)
    }
}

fn unlock(connection: &Connection, key: &[u8; 32]) -> Result<()> {
    let mut literal = Zeroizing::new(String::from("x'"));
    for byte in key {
        literal.push_str(&format!("{byte:02x}"));
    }
    literal.push('\'');
    connection.pragma_update(None, "key", literal.as_str())?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get::<_, i64>(0))
        .context("The archive could not be unlocked with its key")?;
    connection.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(())
}

fn key_for(archive: &Path) -> Result<Zeroizing<[u8; 32]>> {
    let store = windows_native_keyring_store::Store::new()
        .map_err(|error| anyhow::anyhow!("Windows Credential Manager: {error}"))?;
    let parent = archive.parent().context("Archive has no parent folder")?.canonicalize()?;
    // Packaged Windows launchers can redirect AppData, and then the real file
    // sits in another folder than the one asked for. Try that one too.
    let real = archive.canonicalize()?.parent().map(Path::to_owned);
    for folder in [Some(parent), real].into_iter().flatten() {
        let entry = store
            .build(SERVICE, &identity(&folder), None)
            .map_err(|error| anyhow::anyhow!("Windows Credential Manager: {error}"))?;
        match entry.get_secret() {
            Ok(secret) => {
                let secret = Zeroizing::new(secret);
                ensure!(secret.len() == 32, "The stored archive key is invalid");
                let mut key = Zeroizing::new([0; 32]);
                key.copy_from_slice(&secret);
                return Ok(key);
            }
            Err(keyring_core::Error::NoEntry) => continue,
            Err(error) => bail!("Windows Credential Manager: {error}"),
        }
    }
    bail!("Windows Credential Manager has no key for this archive")
}

fn identity(folder: &Path) -> String {
    let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("archive-{hex}")
}
