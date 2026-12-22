//! Správce hesel – šifrovaný trezor.
//!
//! Struktura souboru `hesla.bin` (formát FRX2):
//! ```text
//! "FRX2" | režim (1 B) | sůl (16 B) | obalený datový klíč (4+12+32+16 B) | data (šifrovaná)
//! ```
//! * **datový klíč** (náhodných 256 bit) šifruje seznam přihlašovacích údajů (ChaCha20-Poly1305)
//! * datový klíč je „obalený“ (zašifrovaný) **klíčem k odemčení**:
//!   * režim 0 – klíč profilu z trezoru systému (Windows / Klíčenka / Secret Service) → odemyká se sám
//!   * režim 1 – **hlavní heslo** přes Argon2id → po spuštění je trezor zamčený, po nečinnosti se zamkne
//! * změna hlavního hesla = jen nově obalit datový klíč (data se nepřešifrovávají)
//! * hesla se vyplňují jen na **přesně stejném původu** (schéma + doména + port), jen v hlavním rámu

use crate::crypto::{self, derive_key, open_with, random_bytes, random_key, seal_with};
use crate::shields::data_dir;
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Login {
    /// např. `https://www.seznam.cz`
    pub origin: String,
    pub username: String,
    pub password: String,
    pub created: u64,
    pub used: u64,
}

impl Drop for Login {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

const MODE_OS: u8 = 0;
const MODE_MASTER: u8 = 1;

pub struct Vault {
    /// datový klíč – `None` = trezor je zamčený
    data_key: Option<Zeroizing<[u8; 32]>>,
    pub logins: Vec<Login>,
    mode: u8,
    salt: [u8; 16],
    /// obalený datový klíč (jen v režimu hlavního hesla, aby šel trezor odemknout)
    wrapped: Vec<u8>,
    /// zašifrovaná data, dokud je trezor zamčený
    sealed: Vec<u8>,
    /// nové hlavní heslo, kterým se má datový klíč při příštím uložení obalit
    pending_master: Option<Zeroizing<String>>,
    path: PathBuf,
    /// čas souboru při posledním čtení / zápisu (pozná změnu z jiného okna Ferroxu)
    seen: Option<std::time::SystemTime>,
}

fn vault_path() -> PathBuf {
    data_dir().join("hesla.bin")
}

fn file_time(path: &std::path::Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn wrap(kek: &[u8; 32], data_key: &[u8; 32], mode: u8) -> Option<Vec<u8>> {
    seal_with(kek, &[b'W', b'K', b'1', mode], data_key)
}

fn unwrap(kek: &[u8; 32], wrapped: &[u8], mode: u8) -> Option<Zeroizing<[u8; 32]>> {
    let plain = open_with(kek, &[b'W', b'K', b'1', mode], wrapped)?;
    let arr: [u8; 32] = plain.as_slice().try_into().ok()?;
    Some(Zeroizing::new(arr))
}

impl Vault {
    pub fn open() -> Self {
        Self::open_at(vault_path())
    }

    fn open_at(path: PathBuf) -> Self {
        let mut v = Self {
            data_key: None,
            logins: Vec::new(),
            mode: MODE_OS,
            salt: random_bytes(),
            wrapped: Vec::new(),
            sealed: Vec::new(),
            pending_master: None,
            seen: file_time(&path),
            path,
        };
        let Ok(bytes) = fs::read(&v.path) else {
            // nový trezor
            v.data_key = Some(random_key());
            return v;
        };
        if let Some(rest) = bytes.strip_prefix(b"FRX2") {
            if rest.len() < 1 + 16 + 2 {
                v.data_key = Some(random_key());
                return v;
            }
            v.mode = rest[0];
            v.salt.copy_from_slice(&rest[1..17]);
            let wlen = u16::from_le_bytes([rest[17], rest[18]]) as usize;
            let body = &rest[19..];
            if body.len() < wlen {
                return v;
            }
            v.wrapped = body[..wlen].to_vec();
            v.sealed = body[wlen..].to_vec();
            if v.mode == MODE_OS {
                let key = unwrap(&crypto::profile_key().key, &v.wrapped, MODE_OS);
                if let Some(k) = key {
                    v.unlock_with(k);
                } else {
                    eprintln!("[hesla] trezor nejde odemknout klíčem profilu");
                }
            }
        } else if let Some(plain) = open_with(&crypto::profile_key().key, b"FRX1", &bytes)
            .or_else(|| legacy_open(&bytes))
        {
            // starší formát (v0.2 dev) → převést
            v.logins = serde_json::from_slice(&plain).unwrap_or_default();
            v.data_key = Some(random_key());
            v.save();
        }
        v
    }

    fn unlock_with(&mut self, key: Zeroizing<[u8; 32]>) -> bool {
        let logins = if self.sealed.is_empty() {
            Some(Vec::new())
        } else {
            open_with(&key, b"FRXD", &self.sealed).and_then(|p| serde_json::from_slice(&p).ok())
        };
        match logins {
            Some(l) => {
                self.logins = l;
                self.data_key = Some(key);
                true
            }
            None => false,
        }
    }

    /// Trezor mezitím uložilo jiné okno Ferroxu → převzít jeho změny (jinak by je další uložené
    /// heslo z tohohle okna přepsalo). Odemčený trezor zůstane odemčený.
    pub fn sync(&mut self) {
        let now = file_time(&self.path);
        if now.is_none() || now == self.seen {
            return;
        }
        let key = self.data_key.take();
        let mut fresh = Self::open_at(self.path.clone());
        if let (true, Some(key)) = (fresh.is_locked(), key) {
            fresh.unlock_with(key);
        }
        *self = fresh;
    }

    pub fn is_locked(&self) -> bool {
        self.data_key.is_none()
    }

    pub fn has_master(&self) -> bool {
        self.mode == MODE_MASTER
    }

    /// Odemkne trezor hlavním heslem.
    pub fn unlock(&mut self, password: &str) -> bool {
        if !self.is_locked() {
            return true;
        }
        let Some(kek) = derive_key(password, &self.salt) else { return false };
        match unwrap(&kek, &self.wrapped, MODE_MASTER) {
            Some(key) => self.unlock_with(key),
            None => false,
        }
    }

    /// Zamkne trezor (jen s hlavním heslem – jinak by šel hned zase odemknout).
    pub fn lock(&mut self) {
        if self.has_master() {
            self.data_key = None;
            self.logins.clear(); // Drop u Login vymaže hesla z paměti
        }
    }

    /// Nastaví / změní hlavní heslo (trezor musí být odemčený).
    pub fn set_master(&mut self, password: &str) -> bool {
        if self.is_locked() || password.chars().count() < 8 {
            return false;
        }
        let (old_mode, old_salt, old_wrapped) = (self.mode, self.salt, self.wrapped.clone());
        self.mode = MODE_MASTER;
        self.salt = random_bytes();
        self.pending_master = Some(Zeroizing::new(password.to_string()));
        if self.save() {
            return true;
        }
        // uložení selhalo → nechat trezor přesně jak byl (jinak by po restartu chtěl heslo,
        // které se nikam neuložilo)
        self.mode = old_mode;
        self.salt = old_salt;
        self.wrapped = old_wrapped;
        self.pending_master = None;
        false
    }

    /// Zruší hlavní heslo (ověří ho) → trezor zase chrání trezor systému.
    pub fn remove_master(&mut self, password: &str) -> bool {
        if !self.has_master() {
            return true;
        }
        let Some(kek) = derive_key(password, &self.salt) else { return false };
        let Some(key) = unwrap(&kek, &self.wrapped, MODE_MASTER) else { return false };
        // zamčený trezor nejdřív odemknout (bez datového klíče by uložení selhalo a v paměti
        // by zůstal přepnutý režim → příští uložení by tiše zrušilo ochranu heslem)
        if self.is_locked() && !self.unlock_with(key) {
            return false;
        }
        let old_wrapped = self.wrapped.clone();
        self.mode = MODE_OS;
        if self.save_with_kek(Some(crypto::profile_key().key.clone())) {
            return true;
        }
        self.mode = MODE_MASTER;
        self.wrapped = old_wrapped;
        false
    }

    fn save(&mut self) -> bool {
        self.save_with_kek(None)
    }

    /// `master_kek` = už odvozený klíč (aby se Argon2 nepočítal dvakrát)
    fn save_with_kek(&mut self, kek: Option<Zeroizing<[u8; 32]>>) -> bool {
        // anonymní okno trezor jen čte (zápis by přepsal změny z běžného okna)
        if crate::store::is_private() {
            return false;
        }
        let Some(data_key) = &self.data_key else { return false };
        let Ok(plain) = serde_json::to_vec(&self.logins) else { return false };
        let plain = Zeroizing::new(plain);
        let Some(sealed) = seal_with(data_key, b"FRXD", &plain) else { return false };
        self.sealed = sealed;
        self.wrapped = match self.mode {
            MODE_OS => {
                if crypto::profile_key().temporary {
                    return false; // trezor systému neodpovídá → neukládat
                }
                let kek = kek.unwrap_or_else(|| crypto::profile_key().key.clone());
                match wrap(&kek, data_key, MODE_OS) {
                    Some(w) => w,
                    None => return false,
                }
            }
            _ => {
                // obalený klíč se při ukládání dat nemění – jen při změně hesla (set_master)
                if let Some(pw) = self.pending_master.take() {
                    let Some(kek) = derive_key(&pw, &self.salt) else { return false };
                    match wrap(&kek, data_key, MODE_MASTER) {
                        Some(w) => w,
                        None => return false,
                    }
                } else {
                    self.wrapped.clone()
                }
            }
        };
        let mut out = Vec::with_capacity(32 + self.wrapped.len() + self.sealed.len());
        out.extend_from_slice(b"FRX2");
        out.push(self.mode);
        out.extend_from_slice(&self.salt);
        out.extend_from_slice(&(self.wrapped.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.wrapped);
        out.extend_from_slice(&self.sealed);
        let tmp = self.path.with_extension("tmp");
        if fs::write(&tmp, out).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            }
            let ok = fs::rename(&tmp, &self.path).is_ok();
            self.seen = file_time(&self.path);
            return ok;
        }
        false
    }

    /// Ověří hlavní heslo (bez změny stavu).
    pub fn verify_master(&self, password: &str) -> bool {
        self.has_master()
            && derive_key(password, &self.salt).is_some_and(|kek| unwrap(&kek, &self.wrapped, MODE_MASTER).is_some())
    }

    /// Heslo jednoho uloženého přihlášení (jen když je trezor odemčený).
    pub fn password_of(&self, origin: &str, username: &str) -> Option<Zeroizing<String>> {
        if self.is_locked() {
            return None;
        }
        self.logins
            .iter()
            .find(|l| l.origin == origin && l.username == username)
            .map(|l| Zeroizing::new(l.password.clone()))
    }

    pub fn for_origin(&self, origin: &str) -> Vec<&Login> {
        let mut v: Vec<&Login> = self.logins.iter().filter(|l| l.origin == origin).collect();
        v.sort_by(|a, b| b.used.cmp(&a.used));
        v
    }

    /// Co udělat s nově odeslaným heslem?
    pub fn check(&self, origin: &str, username: &str, password: &str) -> SaveKind {
        match self.logins.iter().find(|l| l.origin == origin && l.username == username) {
            Some(l) if l.password == password => SaveKind::Same,
            Some(_) => SaveKind::Update,
            None => SaveKind::New,
        }
    }

    pub fn upsert(&mut self, origin: &str, username: &str, password: &str, now: u64) {
        if self.is_locked() {
            return;
        }
        match self.logins.iter_mut().find(|l| l.origin == origin && l.username == username) {
            Some(l) => {
                l.password.zeroize();
                l.password = password.into();
                l.used = now;
            }
            None => self.logins.push(Login {
                origin: origin.into(),
                username: username.into(),
                password: password.into(),
                created: now,
                used: now,
            }),
        }
        self.save();
    }

    pub fn touch(&mut self, origin: &str, username: &str, now: u64) {
        if let Some(l) = self.logins.iter_mut().find(|l| l.origin == origin && l.username == username) {
            l.used = now;
            self.save();
        }
    }

    pub fn remove(&mut self, origin: &str, username: &str) {
        if self.is_locked() {
            return;
        }
        self.logins.retain(|l| !(l.origin == origin && l.username == username));
        self.save();
    }
}

/// První vývojová verze ukládala data šifrovaná přímo klíčem bez „associated data“.
fn legacy_open(data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce, aead::Aead};
    let rest = data.strip_prefix(b"FRX1")?;
    if rest.len() < 12 {
        return None;
    }
    let (nonce, ct) = rest.split_at(12);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(crypto::profile_key().key.as_ref()));
    cipher.decrypt(Nonce::from_slice(nonce), ct).ok().map(Zeroizing::new)
}

#[derive(Debug, PartialEq)]
pub enum SaveKind {
    New,
    Update,
    Same,
}

/// Původ stránky (`https://www.seznam.cz/prihlaseni` → `https://www.seznam.cz`).
pub fn origin_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    Some(u.origin().ascii_serialization())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ferrox-test-{}-{name}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        dir.join("hesla.bin")
    }

    #[test]
    fn puvod() {
        assert_eq!(origin_of("https://www.seznam.cz/prihlaseni?x=1").unwrap(), "https://www.seznam.cz");
        assert_eq!(origin_of("http://localhost:3000/a").unwrap(), "http://localhost:3000");
        assert!(origin_of("ferrox://hesla").is_none());
    }

    #[test]
    fn trezor_s_hlavnim_heslem() {
        // SAFETY: test běží v jednom vlákně před prvním použitím klíče profilu
        unsafe { std::env::set_var("FERROX_NO_KEYRING", "1") };
        let path = temp_path("master");
        let _ = fs::remove_file(&path);

        let mut v = Vault::open_at(path.clone());
        assert!(!v.is_locked());
        v.upsert("https://a.cz", "ondra", "tajneHeslo", 1);
        assert_eq!(v.check("https://a.cz", "ondra", "tajneHeslo"), SaveKind::Same);
        assert_eq!(v.check("https://a.cz", "ondra", "jine"), SaveKind::Update);

        // soubor neobsahuje heslo ani jméno čitelně
        let raw = fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("tajneHeslo") && !text.contains("ondra"));

        // bez hlavního hesla se odemkne samo
        let v2 = Vault::open_at(path.clone());
        assert!(!v2.is_locked());
        assert_eq!(v2.logins.len(), 1);

        // hlavní heslo
        assert!(!v.set_master("kratke"));
        assert!(v.set_master("Moje-Hlavni-Heslo-2026"));
        let mut v3 = Vault::open_at(path.clone());
        assert!(v3.is_locked());
        assert!(v3.logins.is_empty());
        assert!(!v3.unlock("spatne-heslo-xyz"));
        assert!(v3.unlock("Moje-Hlavni-Heslo-2026"));
        assert_eq!(v3.logins[0].password, "tajneHeslo");

        // zamknutí a zrušení hlavního hesla
        v3.lock();
        assert!(v3.is_locked() && v3.logins.is_empty());
        assert!(v3.unlock("Moje-Hlavni-Heslo-2026"));
        assert!(!v3.remove_master("spatne-heslo-xyz"));
        assert!(v3.remove_master("Moje-Hlavni-Heslo-2026"));
        let v4 = Vault::open_at(path.clone());
        assert!(!v4.is_locked());
        assert_eq!(v4.logins[0].username, "ondra");
        let _ = fs::remove_file(&path);
    }
}
