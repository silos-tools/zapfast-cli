//! Updating from the project's GitHub releases. The repository is private, so
//! everything goes through the GitHub CLI and its login: no token is handled
//! here, and nothing but `update` goes online.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const REPOSITORY: &str = "silosreid/zapfast-cli";
const ASSET: &str = "zapfast-cli.exe";
const SUMS: &str = "SHA256SUMS";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

pub fn run(check_only: bool) -> Result<Value> {
    let answer = gh(&["release", "view", "--repo", REPOSITORY, "--json", "tagName"])?;
    let answer: Value = serde_json::from_str(&answer).context("gh gave an unreadable answer")?;
    let tag = answer["tagName"].as_str().context("The latest release has no tag")?;
    let latest = version(tag).with_context(|| format!("Unexpected release tag {tag}"))?;
    let newer = latest > version(CURRENT).context("This build has an unexpected version")?;
    let mut report = json!({
        "current": CURRENT,
        "latest": tag.trim_start_matches('v'),
        "update_available": newer,
        "updated": false,
    });
    if check_only || !newer {
        return Ok(report);
    }

    let exe = std::env::current_exe()?;
    // Beside the exe, so the final rename stays on one drive.
    let staging = exe.with_file_name(".zapfast-cli-update");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir(&staging).context("Could not create a folder for the download")?;
    let installed = download(tag, &staging).and_then(|new| swap(&exe, &new));
    let _ = fs::remove_dir_all(&staging);
    installed?;
    report["updated"] = true.into();
    Ok(report)
}

/// Puts the version replaced by the last update back.
pub fn rollback() -> Result<Value> {
    let exe = std::env::current_exe()?;
    let old = previous(&exe);
    ensure!(old.is_file(), "There is no previous version to go back to");
    // The running file can be renamed but not overwritten.
    let aside = exe.with_extension("rolled-back.exe");
    let _ = fs::remove_file(&aside);
    fs::rename(&exe, &aside)?;
    if let Err(error) = fs::rename(&old, &exe) {
        fs::rename(&aside, &exe)?;
        return Err(error.into());
    }
    Ok(json!({ "rolled_back": true }))
}

fn download(tag: &str, staging: &Path) -> Result<PathBuf> {
    let folder = staging.to_str().context("The install folder's path is not valid text")?;
    gh(&[
        "release", "download", tag, "--repo", REPOSITORY, "--dir", folder,
        "--pattern", ASSET, "--pattern", SUMS,
    ])?;
    let file = staging.join(ASSET);
    let sums = fs::read_to_string(staging.join(SUMS)).context("The release has no checksums")?;
    verify(&fs::read(&file).context("The release has no exe")?, &sums)?;
    Ok(file)
}

fn verify(bytes: &[u8], sums: &str) -> Result<()> {
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == ASSET)
        .map(|(sum, _)| sum.to_lowercase())
        .context("The checksums do not list the exe")?;
    let actual: String = Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect();
    ensure!(actual == expected, "The download does not match its checksum; nothing was changed");
    Ok(())
}

fn previous(exe: &Path) -> PathBuf {
    exe.with_extension("old.exe")
}

/// Replaces `exe` with `new`, keeping the old one. Restores it if `new` does
/// not run.
fn swap(exe: &Path, new: &Path) -> Result<()> {
    let runs = Command::new(new).arg("--version").output().is_ok_and(|out| out.status.success());
    ensure!(runs, "The downloaded version does not run; nothing was changed");
    let old = previous(exe);
    let _ = fs::remove_file(&old);
    fs::rename(exe, &old).context("Could not set the current version aside")?;
    if let Err(error) = fs::rename(new, exe) {
        fs::rename(&old, exe).context("Could not restore the current version")?;
        return Err(error).context("Could not install the new version");
    }
    Ok(())
}

/// Runs gh from the install folder, so that a tool which picks the GitHub
/// account by folder gives the same one wherever `update` is called from.
fn gh(arguments: &[&str]) -> Result<String> {
    let exe = std::env::current_exe()?;
    let home = exe.parent().context("The exe has no folder")?;
    let output = Command::new("gh")
        .args(arguments)
        .current_dir(home)
        .stdin(Stdio::null())
        .env("GH_PROMPT_DISABLED", "1")
        .output()
        .context("Could not run gh; install the GitHub CLI and run `gh auth login`")?;
    if !output.status.success() {
        bail!("gh failed: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}

/// `1.2.3` or `v1.2.3` as numbers that compare in release order.
fn version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim_start_matches('v').split('.').map(|part| part.parse().ok());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(version("v0.10.0") > version("0.9.9"));
        assert_eq!(version("v1.0"), None);
        assert_eq!(version("1.0.0-beta.1"), None);
    }

    #[test]
    fn a_download_must_match_its_checksum() {
        // SHA-256 of "abc".
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad *zapfast-cli.exe\n";
        assert!(verify(b"abc", sums).is_ok());
        assert!(verify(b"abd", sums).is_err());
        assert!(verify(b"abc", "").is_err());
    }
}
