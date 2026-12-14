//! Lumen's password vault: one encrypted file (`vault.json`), nothing stored in the clear.
//!
//! * Key: Argon2id (64 MiB, 3 passes) from the master password and a random 16-byte salt.
//! * Encryption: XChaCha20-Poly1305 (24-byte random nonce, fresh on every save). The KDF parameters and salt are
//!   bound into the authentication tag, so tampering with them makes decryption fail.
//! * The key and the decrypted entries live only in memory while the vault is unlocked, in buffers that are
//!   wiped when dropped (lock, auto-lock, exit).
//! * Writes go to a temporary file first and replace the vault atomically; the previous version is kept as `vault.json.bak`.
use crate::store;
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use zeroize::{Zeroize, Zeroizing};

pub const MIN_MASTER: usize = 10;
pub const KDF_M: u32 = 64 * 1024; // KiB
pub const KDF_T: u32 = 3;
pub const KDF_P: u32 = 1;
const MAX_ENTRIES: usize = 5000;

#[derive(Clone)]
pub struct Entry {
    pub id: u64,
    pub site: String,
    pub user: String,
    pub pass: Zeroizing<String>,
    pub note: String,
    pub updated: u64,
}

pub struct Vault {
    key: Zeroizing<[u8; 32]>,
    salt: [u8; 16],
    m: u32,
    t: u32,
    p: u32,
    pub entries: Vec<Entry>,
    next_id: u64,
}

pub fn path() -> PathBuf {
    store::dir().join("vault.json")
}

pub fn exists() -> bool {
    path().exists()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| format!("no secure random numbers: {e}"))?;
    Ok(b)
}

fn derive(master: &str, salt: &[u8; 16], m: u32, t: u32, p: u32) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(m, t, p, Some(32)).map_err(|e| e.to_string())?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(master.as_bytes(), salt, &mut out[..])
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn aad(salt: &[u8; 16], m: u32, t: u32, p: u32) -> Vec<u8> {
    format!("lumen-vault-v1|argon2id|{m}|{t}|{p}|{}", hex(salt)).into_bytes()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn clip(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n').take(n).collect()
}

/// Entries match a page only on the exact host (a leading "www." is ignored). No subdomain or "same company" guessing.
pub fn host_key(h: &str) -> String {
    let l = h.trim().to_ascii_lowercase();
    l.strip_prefix("www.").unwrap_or(&l).to_string()
}

impl Vault {
    /// A new empty vault protected by `master`. `m`/`t`/`p` are the Argon2 cost (tests use tiny values).
    pub fn create(master: &str, m: u32, t: u32, p: u32) -> Result<Vault, String> {
        if master.chars().count() < MIN_MASTER {
            return Err(format!("Use at least {MIN_MASTER} characters for the master password"));
        }
        let salt = random::<16>()?;
        let key = derive(master, &salt, m, t, p)?;
        Ok(Vault { key, salt, m, t, p, entries: Vec::new(), next_id: 1 })
    }

    pub fn open(file: &str, master: &str) -> Result<Vault, String> {
        const BAD: &str = "Wrong master password, or the vault file is damaged";
        let v: Value = serde_json::from_str(file).map_err(|_| "The vault file is damaged".to_string())?;
        if v.get("v").and_then(|x| x.as_u64()) != Some(1) {
            return Err("This vault was made by a newer version of Lumen".into());
        }
        let k = v.get("kdf").ok_or(BAD)?;
        if k.get("alg").and_then(|x| x.as_str()) != Some("argon2id") {
            return Err(BAD.into());
        }
        let g = |n: &str| k.get(n).and_then(|x| x.as_u64()).map(|x| x as u32);
        let (m, t, p) = (g("m").ok_or(BAD)?, g("t").ok_or(BAD)?, g("p").ok_or(BAD)?);
        // A damaged or hostile file must not be able to demand gigabytes of memory.
        if !(8..=512 * 1024).contains(&m) || !(1..=12).contains(&t) || !(1..=8).contains(&p) {
            return Err(BAD.into());
        }
        let salt: [u8; 16] = unhex(k.get("salt").and_then(|x| x.as_str()).ok_or(BAD)?).and_then(|b| b.try_into().ok()).ok_or(BAD)?;
        let nonce: [u8; 24] = unhex(v.get("nonce").and_then(|x| x.as_str()).ok_or(BAD)?).and_then(|b| b.try_into().ok()).ok_or(BAD)?;
        let ct = unhex(v.get("ct").and_then(|x| x.as_str()).ok_or(BAD)?).ok_or(BAD)?;
        let key = derive(master, &salt, m, t, p)?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key[..]).map_err(|_| BAD.to_string())?;
        let aad_bytes = aad(&salt, m, t, p);
        let pt = Zeroizing::new(
            cipher
                .decrypt(&XNonce::from(nonce), Payload { msg: &ct, aad: &aad_bytes })
                .map_err(|_| BAD.to_string())?,
        );
        let body: Value = serde_json::from_slice(&pt).map_err(|_| BAD.to_string())?;
        let mut entries = Vec::new();
        for e in body.get("entries").and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[]) {
            let s = |n: &str| e.get(n).and_then(|x| x.as_str()).unwrap_or("").to_string();
            let Some(id) = e.get("id").and_then(|x| x.as_u64()) else { continue };
            entries.push(Entry { id, site: s("site"), user: s("user"), pass: Zeroizing::new(s("pass")), note: s("note"), updated: e.get("updated").and_then(|x| x.as_u64()).unwrap_or(0) });
        }
        let next_id = entries.iter().map(|e| e.id).max().unwrap_or(0).max(body.get("next").and_then(|x| x.as_u64()).unwrap_or(1).saturating_sub(1)) + 1;
        Ok(Vault { key, salt, m, t, p, entries, next_id })
    }

    /// The encrypted file contents (fresh random nonce every time).
    pub fn seal(&self) -> Result<String, String> {
        let list: Vec<Value> = self
            .entries
            .iter()
            .map(|e| json!({"id": e.id, "site": e.site, "user": e.user, "pass": e.pass.as_str(), "note": e.note, "updated": e.updated}))
            .collect();
        let mut plain = Zeroizing::new(serde_json::to_vec(&json!({"next": self.next_id, "entries": list})).map_err(|e| e.to_string())?);
        let nonce = random::<24>()?;
        let cipher = XChaCha20Poly1305::new_from_slice(&self.key[..]).map_err(|e| e.to_string())?;
        let aad_bytes = aad(&self.salt, self.m, self.t, self.p);
        let ct = cipher.encrypt(&XNonce::from(nonce), Payload { msg: &plain, aad: &aad_bytes }).map_err(|_| "encryption failed".to_string())?;
        plain.zeroize();
        Ok(json!({
            "v": 1,
            "kdf": {"alg": "argon2id", "m": self.m, "t": self.t, "p": self.p, "salt": hex(&self.salt)},
            "nonce": hex(&nonce),
            "ct": hex(&ct),
        })
        .to_string())
    }

    /// Replaces the master password: new salt, new key, re-encrypted on the next save.
    pub fn change_master(&mut self, new_master: &str) -> Result<(), String> {
        if new_master.chars().count() < MIN_MASTER {
            return Err(format!("Use at least {MIN_MASTER} characters for the master password"));
        }
        let salt = random::<16>()?;
        let key = derive(new_master, &salt, self.m, self.t, self.p)?;
        self.salt = salt;
        self.key = key;
        Ok(())
    }

    fn check(site: &str, user: &str, pass: &str) -> Result<(), String> {
        if site.trim().is_empty() || site.chars().count() > 253 {
            return Err("Enter the site's address".into());
        }
        if user.chars().count() > 200 || pass.is_empty() || pass.chars().count() > 1024 {
            return Err("The username or password is empty or too long".into());
        }
        Ok(())
    }

    pub fn add(&mut self, site: &str, user: &str, pass: &str, note: &str) -> Result<u64, String> {
        Self::check(site, user, pass)?;
        if self.entries.len() >= MAX_ENTRIES {
            return Err("The vault is full".into());
        }
        let id = self.next_id;
        self.next_id += 1;
        self.entries.push(Entry { id, site: host_key(&clip(site, 253)), user: clip(user, 200), pass: Zeroizing::new(pass.to_string()), note: clip(note, 2000), updated: now() });
        Ok(id)
    }

    pub fn update(&mut self, id: u64, site: &str, user: &str, pass: &str, note: &str) -> Result<(), String> {
        Self::check(site, user, pass)?;
        let e = self.entries.iter_mut().find(|e| e.id == id).ok_or("That entry no longer exists")?;
        e.site = host_key(&clip(site, 253));
        e.user = clip(user, 200);
        e.pass = Zeroizing::new(pass.to_string());
        e.note = clip(note, 2000);
        e.updated = now();
        Ok(())
    }

    pub fn delete(&mut self, id: u64) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != n
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// What the UI may see: never the password.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn list_json(&self) -> Value {
        let mut v: Vec<&Entry> = self.entries.iter().collect();
        v.sort_by(|a, b| a.site.cmp(&b.site).then(a.user.cmp(&b.user)));
        Value::Array(v.into_iter().map(|e| json!({"id": e.id, "site": e.site, "user": e.user, "note": !e.note.is_empty(), "updated": e.updated})).collect())
    }

    pub fn for_host(&self, host: &str) -> Vec<&Entry> {
        let k = host_key(host);
        self.entries.iter().filter(|e| e.site == k).collect()
    }
}

/// Writes the vault atomically, keeping the previous file as vault.json.bak.
pub fn save(v: &Vault) -> Result<(), String> {
    let data = v.seal()?;
    let p = path();
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, data).map_err(|e| format!("could not write the vault: {e}"))?;
    if p.exists() {
        let _ = std::fs::copy(&p, p.with_extension("json.bak"));
    }
    std::fs::rename(&tmp, &p).map_err(|e| format!("could not replace the vault: {e}"))
}

/// A random password. Rejection sampling (no modulo bias); every selected character class appears at least once.
pub fn generate(len: usize, lower: bool, upper: bool, digits: bool, symbols: bool) -> Result<String, String> {
    let len = len.clamp(8, 128);
    let mut sets: Vec<&[u8]> = Vec::new();
    if lower {
        sets.push(b"abcdefghijkmnopqrstuvwxyz"); // no l
    }
    if upper {
        sets.push(b"ABCDEFGHJKLMNPQRSTUVWXYZ"); // no I, O
    }
    if digits {
        sets.push(b"23456789"); // no 0, 1
    }
    if symbols {
        sets.push(b"!@#$%^&*()-_=+[]{};:,.?");
    }
    if sets.is_empty() {
        return Err("Pick at least one kind of character".into());
    }
    let all: Vec<u8> = sets.iter().flat_map(|s| s.iter().copied()).collect();
    let pick = |pool: &[u8]| -> Result<u8, String> {
        let limit = 256 - (256 % pool.len());
        loop {
            let b = random::<1>()?[0] as usize;
            if b < limit {
                return Ok(pool[b % pool.len()]);
            }
        }
    };
    loop {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(pick(&all)?);
        }
        if sets.iter().all(|s| out.iter().any(|c| s.contains(c))) {
            return String::from_utf8(out).map_err(|e| e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tiny Argon2 cost so the tests run instantly; the real cost is KDF_M/T/P.
    fn weak(master: &str) -> Vault {
        Vault::create(master, 8, 1, 1).unwrap()
    }

    #[test]
    fn roundtrip_and_wrong_password() {
        let mut v = weak("correct horse battery");
        let id = v.add("https-site.example", "alice", "p@ss w0rd ünïcode", "a note\nline 2").unwrap();
        let file = v.seal().unwrap();
        assert!(!file.contains("alice") && !file.contains("p@ss") && !file.contains("https-site"), "nothing in the clear");
        let w = Vault::open(&file, "correct horse battery").unwrap();
        let e = w.get(id).unwrap();
        assert_eq!((e.site.as_str(), e.user.as_str(), e.pass.as_str(), e.note.as_str()), ("https-site.example", "alice", "p@ss w0rd ünïcode", "a note\nline 2"));
        assert!(Vault::open(&file, "correct horse batterY").is_err());
        assert!(Vault::open(&file, "").is_err());
    }

    #[test]
    fn tampering_is_detected() {
        let v = weak("correct horse battery");
        let file = v.seal().unwrap();
        let mut j: Value = serde_json::from_str(&file).unwrap();
        // flip one ciphertext nibble
        let ct = j["ct"].as_str().unwrap().to_string();
        let flipped = format!("{}{}", &ct[..ct.len() - 1], if ct.ends_with('0') { '1' } else { '0' });
        j["ct"] = json!(flipped);
        assert!(Vault::open(&j.to_string(), "correct horse battery").is_err());
        // changing a KDF parameter (even to another valid one) breaks the bound tag
        let mut j: Value = serde_json::from_str(&file).unwrap();
        j["kdf"]["t"] = json!(2);
        assert!(Vault::open(&j.to_string(), "correct horse battery").is_err());
        // hostile parameters are refused before any work is done
        let mut j: Value = serde_json::from_str(&file).unwrap();
        j["kdf"]["m"] = json!(4_000_000);
        assert!(Vault::open(&j.to_string(), "correct horse battery").is_err());
        assert!(Vault::open("not json", "x").is_err());
    }

    #[test]
    fn nonce_is_fresh_every_save() {
        let v = weak("correct horse battery");
        let a: Value = serde_json::from_str(&v.seal().unwrap()).unwrap();
        let b: Value = serde_json::from_str(&v.seal().unwrap()).unwrap();
        assert_ne!(a["nonce"], b["nonce"]);
        assert_ne!(a["ct"], b["ct"]);
    }

    #[test]
    fn master_rules_and_change() {
        assert!(Vault::create("short", 8, 1, 1).is_err());
        let mut v = weak("correct horse battery");
        v.add("a.example", "u", "p", "").unwrap();
        v.change_master("a different long passphrase").unwrap();
        let file = v.seal().unwrap();
        assert!(Vault::open(&file, "correct horse battery").is_err());
        assert_eq!(Vault::open(&file, "a different long passphrase").unwrap().entries.len(), 1);
        assert!(v.change_master("tiny").is_err());
    }

    #[test]
    fn crud_matching_and_list_hides_passwords() {
        let mut v = weak("correct horse battery");
        let a = v.add("https-site.example", "alice", "pw1", "").unwrap();
        v.add("WWW.Other.example", "bob", "pw2", "n").unwrap();
        assert_eq!(v.for_host("https-site.example").len(), 1);
        assert_eq!(v.for_host("www.other.example").len(), 1);
        assert_eq!(v.for_host("other.example").len(), 1);
        assert_eq!(v.for_host("evil-other.example").len(), 0);
        assert_eq!(v.for_host("sub.other.example").len(), 0, "no subdomain guessing");
        assert!(v.add("", "u", "p", "").is_err());
        assert!(v.add("x.example", "u", "", "").is_err());
        v.update(a, "https-site.example", "alice2", "pw1b", "").unwrap();
        assert_eq!(v.get(a).unwrap().pass.as_str(), "pw1b");
        let listed = v.list_json().to_string();
        assert!(!listed.contains("pw1b") && !listed.contains("pw2") && listed.contains("alice2"));
        assert!(v.delete(a) && !v.delete(a));
    }

    #[test]
    fn generator_respects_rules() {
        for _ in 0..200 {
            let p = generate(20, true, true, true, true).unwrap();
            assert_eq!(p.chars().count(), 20);
            assert!(p.chars().any(|c| c.is_ascii_lowercase()) && p.chars().any(|c| c.is_ascii_uppercase()));
            assert!(p.chars().any(|c| c.is_ascii_digit()) && p.chars().any(|c| !c.is_ascii_alphanumeric()));
            assert!(!p.contains(['l', 'I', 'O', '0', '1']));
        }
        assert_eq!(generate(3, true, false, false, false).unwrap().len(), 8, "length is clamped");
        assert_eq!(generate(500, true, false, false, false).unwrap().len(), 128);
        assert!(generate(16, false, false, false, false).is_err());
        assert!(generate(16, false, false, true, false).unwrap().chars().all(|c| c.is_ascii_digit()));
        assert_ne!(generate(32, true, true, true, true).unwrap(), generate(32, true, true, true, true).unwrap());
    }

    #[test]
    fn hex_roundtrip() {
        assert_eq!(unhex(&hex(&[0, 1, 254, 255])).unwrap(), vec![0, 1, 254, 255]);
        assert!(unhex("abc").is_none() && unhex("zz").is_none());
    }
}
