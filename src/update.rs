//! Auto-update from GitHub Releases. Only builds signed with your private key are ever installed.
//!
//! Release assets expected:  lumen.exe  and  lumen.exe.sig  (see tools/sign_release.py)
//! The signature covers the version and the SHA-256 of the exe, so an old build can't be replayed.
use crate::store;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, process::Command};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Change this to your GitHub "owner/repo" (or set "update_repo" in settings.json).
pub const DEFAULT_REPO: &str = "YOUR-GITHUB-USER/lumen";
static PUBKEY: &[u8] = include_bytes!("../assets/update_pub.key");

#[derive(Clone, Debug)]
pub enum Outcome {
    UpToDate,
    Ready(String),
    Error(String),
}

pub fn repo_ok(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else { return false };
    let ok = |s: &str| !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    ok(a) && ok(b)
}

/// False until you have set a real repo and put your public key in assets/update_pub.key.
pub fn configured(repo: &str) -> bool {
    repo_ok(repo) && !repo.starts_with("YOUR-") && PUBKEY.len() == 32 && PUBKEY.iter().any(|b| *b != 0)
}

fn parse_ver(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let s = s.split(['-', '+']).next()?;
    let mut it = s.split('.');
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

pub fn newer(tag: &str, current: &str) -> bool {
    matches!((parse_ver(tag), parse_ver(current)), (Some(a), Some(b)) if a > b)
}

pub fn verify(pubkey: &[u8], version: &str, file: &[u8], sig: &[u8]) -> bool {
    let Ok(pk) = <[u8; 32]>::try_from(pubkey) else { return false };
    let Ok(sg) = <[u8; 64]>::try_from(sig) else { return false };
    let Ok(vk) = VerifyingKey::from_bytes(&pk) else { return false };
    let hash: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
    let msg = format!("lumen-update-v1\n{}\n{}", version.trim_start_matches('v'), hash);
    vk.verify_strict(msg.as_bytes(), &Signature::from_bytes(&sg)).is_ok()
}

fn update_dir() -> PathBuf {
    let d = store::dir().join("update");
    let _ = fs::create_dir_all(&d);
    d
}

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args(["-fsSL", "--max-time", "120", "--proto", "=https", "--proto-redir", "=https"]).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().map_err(|_| "curl.exe was not found on this PC".to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err("could not reach GitHub".into())
    }
}

fn staged_version() -> Option<String> {
    let v: Value = serde_json::from_str(&fs::read_to_string(update_dir().join("ready.json")).ok()?).ok()?;
    v.get("version")?.as_str().map(String::from)
}

fn clear_staged() {
    let d = update_dir();
    for f in ["lumen-new.exe", "lumen-new.exe.part", "lumen-new.sig", "ready.json"] {
        let _ = fs::remove_file(d.join(f));
    }
}

/// Looks for a newer release; if there is one, downloads it, verifies the signature and stages it.
pub fn check_and_stage(repo: &str) -> Outcome {
    if !configured(repo) {
        return Outcome::Error("Updates are not set up (set your GitHub repo and signing key)".into());
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = match curl(&["-H", "Accept: application/vnd.github+json", "-H", "User-Agent: Lumen-Updater", &url]) {
        Ok(b) => b,
        Err(e) => return Outcome::Error(e),
    };
    let Ok(rel) = serde_json::from_slice::<Value>(&body) else { return Outcome::Error("unexpected answer from GitHub".into()) };
    let tag = rel.get("tag_name").and_then(|t| t.as_str()).unwrap_or("").to_string();
    if !newer(&tag, CURRENT) {
        return Outcome::UpToDate;
    }
    let version = tag.trim_start_matches('v').to_string();
    if staged_version().as_deref() == Some(version.as_str()) {
        return Outcome::Ready(version);
    }
    let prefix = format!("https://github.com/{repo}/releases/download/");
    let find = |name: &str| -> Option<String> {
        rel.get("assets")?.as_array()?.iter().find_map(|a| {
            (a.get("name")?.as_str()? == name).then(|| a.get("browser_download_url")?.as_str().map(String::from))?
        })
        .filter(|u| u.starts_with(&prefix))
    };
    let (Some(exe_url), Some(sig_url)) = (find("lumen.exe"), find("lumen.exe.sig")) else {
        return Outcome::Error("the release has no signed lumen.exe".into());
    };
    clear_staged();
    let d = update_dir();
    let part = d.join("lumen-new.exe.part");
    let part_s = part.to_string_lossy().into_owned();
    if let Err(e) = curl(&["--max-filesize", "120000000", "-o", &part_s, &exe_url]) {
        clear_staged();
        return Outcome::Error(e);
    }
    let sig = match curl(&["--max-filesize", "1000", &sig_url]) {
        Ok(s) => s,
        Err(e) => {
            clear_staged();
            return Outcome::Error(e);
        }
    };
    let data = fs::read(&part).unwrap_or_default();
    if data.len() < 1_000_000 || !data.starts_with(b"MZ") || !verify(PUBKEY, &version, &data, &sig) {
        clear_staged();
        return Outcome::Error("the download failed the signature check, so it was discarded".into());
    }
    let ok = fs::rename(&part, d.join("lumen-new.exe")).is_ok()
        && fs::write(d.join("lumen-new.sig"), &sig).is_ok()
        && fs::write(d.join("ready.json"), json!({"version": version}).to_string()).is_ok();
    if ok {
        Outcome::Ready(version)
    } else {
        clear_staged();
        Outcome::Error("could not save the update".into())
    }
}

/// Installs a staged update (re-verifying it first). Ok(true) means the exe was replaced and
/// the caller should start it again and exit.
pub fn apply_staged() -> Result<bool, String> {
    let Some(version) = staged_version() else { return Ok(false) };
    let d = update_dir();
    let (new_exe, new_sig) = (d.join("lumen-new.exe"), d.join("lumen-new.sig"));
    let (Ok(data), Ok(sig)) = (fs::read(&new_exe), fs::read(&new_sig)) else {
        clear_staged();
        return Ok(false);
    };
    if !newer(&version, CURRENT) {
        clear_staged();
        return Ok(false);
    }
    if !verify(PUBKEY, &version, &data, &sig) {
        clear_staged();
        return Err("the staged update failed verification and was removed".into());
    }
    let cur = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = cur.parent().ok_or("no install folder")?;
    let (tmp, old) = (dir.join("lumen.update.tmp"), dir.join("lumen.old"));
    fs::copy(&new_exe, &tmp).map_err(|_| "could not write to the install folder (move Lumen out of Program Files)".to_string())?;
    let _ = fs::remove_file(&old);
    // A running exe can be renamed on Windows, just not overwritten.
    if let Err(e) = fs::rename(&cur, &old) {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    if let Err(e) = fs::rename(&tmp, &cur) {
        let _ = fs::rename(&old, &cur);
        return Err(e.to_string());
    }
    clear_staged();
    Ok(true)
}

pub fn relaunch() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).spawn();
    }
}

/// Removes the previous version left behind by the last update.
pub fn cleanup_old() {
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let _ = fs::remove_file(dir.join("lumen.old"));
            let _ = fs::remove_file(dir.join("lumen.update.tmp"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    // Produced by tools/sign_release.py's algorithm (Python `cryptography`), verified here in Rust.
    const PUB: &str = "2ceb1affd79c4fd648fb857ce78c62e10d2ba68fa2510117b1948bdd550c0d6b";
    const SIG: &str = "d4be52e615ff031a829b9aa22f6f6bdd1feddfa6ec0c938c126f82f0068795f80262e1852518f52f8240145d731ebcd5c238c9e73e30b6a7a957f9c746f5ca0d";

    #[test]
    fn verifies_python_signatures_and_rejects_tampering() {
        let (pk, sg) = (unhex(PUB), unhex(SIG));
        assert!(verify(&pk, "9.9.9", b"hello lumen", &sg));
        assert!(verify(&pk, "v9.9.9", b"hello lumen", &sg));
        assert!(!verify(&pk, "9.9.8", b"hello lumen", &sg), "version is part of the signature");
        assert!(!verify(&pk, "9.9.9", b"hello lumeN", &sg), "file is part of the signature");
        assert!(!verify(&[0u8; 32], "9.9.9", b"hello lumen", &sg));
        assert!(!verify(&pk, "9.9.9", b"hello lumen", &sg[..63]));
    }

    #[test]
    fn versions_and_repos() {
        assert!(newer("v0.2.0", "0.1.9") && newer("1.0.0", "0.99.99") && newer("v0.1.10", "0.1.9"));
        assert!(!newer("v0.1.0", "0.1.0") && !newer("v0.0.9", "0.1.0") && !newer("garbage", "0.1.0"));
        assert!(repo_ok("someone/lumen") && repo_ok("a-b/c_d.e"));
        assert!(!repo_ok("someone") && !repo_ok("a/b/c") && !repo_ok("a b/c"));
        assert!(!repo_ok("a/b c") && !repo_ok("/x") && !repo_ok("a/"));
        assert!(!configured(DEFAULT_REPO), "placeholder repo must not count as configured");
    }
}
