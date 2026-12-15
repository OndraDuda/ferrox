//! Šifrování dat Ferroxu.
//!
//! * **klíč profilu** (256 bit, náhodný) je uložený v trezoru operačního systému:
//!   Windows Správce přihlašovacích údajů (DPAPI), macOS Klíčenka, Linux Secret Service
//! * soubory profilu (historie, záložky, nastavení, stažené) jsou šifrované **ChaCha20-Poly1305**
//!   (AEAD = šifrování + kontrola, že soubor nikdo nezměnil)
//! * hlavní heslo k trezoru hesel se převádí na klíč přes **Argon2id** (64 MiB, 3 průchody) –
//!   odolné proti hádání hesla na grafických kartách
//! * klíče a hesla se po použití mažou z paměti (`zeroize`)

use crate::shields::data_dir;
use chacha20poly1305::{
    ChaCha20Poly1305, Key, Nonce,
    aead::{Aead, AeadCore, KeyInit, OsRng, Payload, rand_core::RngCore},
};
use std::{fs, path::PathBuf, sync::OnceLock};
use zeroize::Zeroizing;

const SERVICE: &str = "Ferrox";
const KEY_USER: &str = "trezor-hesel";

/// Klíč profilu + jestli ho chrání trezor systému (true) nebo jen soubor (false).
pub struct ProfileKey {
    pub key: Zeroizing<[u8; 32]>,
    pub os_protected: bool,
    /// Trezor systému, ve kterém je klíč profilu, teď neodpovídá → dočasný klíč jen do paměti.
    /// Profil se pak NEZAPISUJE (jinak by se uložil klíčem, který po restartu nikdo nemá).
    pub temporary: bool,
}

static PROFILE_KEY: OnceLock<ProfileKey> = OnceLock::new();

fn key_file() -> PathBuf {
    data_dir().join("hesla.key")
}

/// Značka „klíč profilu je v trezoru systému“ (bez ní nejde poznat, že trezor jen dočasně neodpovídá).
fn keyring_marker() -> PathBuf {
    data_dir().join("klic-v-trezoru-systemu")
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn to_key(bytes: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
    let arr: [u8; 32] = bytes.try_into().ok()?;
    Some(Zeroizing::new(arr))
}

pub fn random_key() -> Zeroizing<[u8; 32]> {
    let mut k = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(k.as_mut());
    k
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

/// Klíč profilu (načte se jednou za běh).
pub fn profile_key() -> &'static ProfileKey {
    PROFILE_KEY.get_or_init(load_profile_key)
}

fn load_profile_key() -> ProfileKey {
    // 1) trezor operačního systému
    if std::env::var_os("FERROX_NO_KEYRING").is_none() {
        if let Ok(entry) = keyring::Entry::new(SERVICE, KEY_USER) {
            // Profil už je zašifrovaný klíčem ze systému, ale trezor systému teď neodpovídá
            // (např. Secret Service se po přihlášení ještě nespustil) → chvíli počkat a zkusit
            // znovu; jinak by vznikl nový klíč a stará data by nešla přečíst.
            let profile_exists = fs::read_dir(data_dir())
                .map(|d| d.flatten().any(|e| e.path().extension().is_some_and(|x| x == "bin")))
                .unwrap_or(false);
            let mut result = entry.get_password();
            if profile_exists && !key_file().exists() {
                for _ in 0..5 {
                    if !matches!(result, Err(ref e) if !matches!(e, keyring::Error::NoEntry)) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    result = entry.get_password();
                }
            }
            match result {
                Ok(hex) => {
                    let hex = Zeroizing::new(hex);
                    if let Some(key) = from_hex(&hex).and_then(|b| to_key(&b)) {
                        let _ = fs::write(keyring_marker(), b"1");
                        return ProfileKey { key, os_protected: true, temporary: false };
                    }
                }
                Err(keyring::Error::NoEntry) => {
                    // první spuštění (nebo přechod ze souboru) → uložit klíč do systému
                    let key = fs::read_to_string(key_file())
                        .ok()
                        .and_then(|h| from_hex(&h))
                        .and_then(|b| to_key(&b))
                        .unwrap_or_else(random_key);
                    let hex = Zeroizing::new(to_hex(key.as_ref()));
                    if entry.set_password(&hex).is_ok() && entry.get_password().is_ok() {
                        let _ = fs::remove_file(key_file());
                        let _ = fs::write(keyring_marker(), b"1");
                        return ProfileKey { key, os_protected: true, temporary: false };
                    }
                }
                Err(e) => {
                    eprintln!("[šifrování] trezor systému není dostupný: {e}");
                    if keyring_marker().exists() && !key_file().exists() {
                        eprintln!("[šifrování] klíč profilu je v trezoru systému – tento běh profil neukládá");
                        return ProfileKey { key: random_key(), os_protected: false, temporary: true };
                    }
                }
            }
        }
    }
    // 2) záloha: soubor s klíčem (čitelný jen pro aktuálního uživatele)
    if let Some(key) = fs::read_to_string(key_file()).ok().and_then(|h| from_hex(&h)).and_then(|b| to_key(&b)) {
        return ProfileKey { key, os_protected: false, temporary: false };
    }
    let key = random_key();
    {
        use std::io::Write;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        // soubor vznikne rovnou s právy jen pro vlastníka (žádné okno, kdy je čitelný pro ostatní)
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut f) = opts.open(key_file()) {
            let _ = f.write_all(to_hex(key.as_ref()).as_bytes());
        }
    }
    ProfileKey { key, os_protected: false, temporary: false }
}

/// Zašifruje data klíčem. Formát: `magic(4) | nonce(12) | šifrovaný text + tag(16)`.
/// `magic` se zároveň ověřuje jako „associated data“ – soubor nejde zaměnit za jiný typ.
pub fn seal_with(key: &[u8; 32], magic: &[u8; 4], plain: &[u8]) -> Option<Vec<u8>> {
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ct = cipher.encrypt(&nonce, Payload { msg: plain, aad: magic }).ok()?;
    let mut out = Vec::with_capacity(4 + 12 + ct.len());
    out.extend_from_slice(magic);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Some(out)
}

pub fn open_with(key: &[u8; 32], magic: &[u8; 4], data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let rest = data.strip_prefix(magic.as_slice())?;
    if rest.len() < 12 + 16 {
        return None;
    }
    let (nonce, ct) = rest.split_at(12);
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key));
    cipher.decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: magic }).ok().map(Zeroizing::new)
}

/// Soubory profilu (historie, záložky…) klíčem profilu.
pub fn seal(plain: &[u8]) -> Option<Vec<u8>> {
    if profile_key().temporary {
        return None; // dočasný klíč → nic nepřepsat
    }
    seal_with(&profile_key().key, b"FRXE", plain)
}

pub fn open(data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    open_with(&profile_key().key, b"FRXE", data)
}

/// Hlavní heslo → klíč (Argon2id, 64 MiB paměti, 3 průchody).
pub fn derive_key(password: &str, salt: &[u8; 16]) -> Option<Zeroizing<[u8; 32]>> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let params = Params::new(64 * 1024, 3, 1, Some(32)).ok()?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon.hash_password_into(password.as_bytes(), salt, out.as_mut()).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zasifrovat_a_rozsifrovat() {
        let key = random_key();
        let data = seal_with(&key, b"TEST", b"tajna historie").unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("tajna"));
        assert_eq!(&open_with(&key, b"TEST", &data).unwrap()[..], b"tajna historie");
        // jiný klíč, jiný typ souboru nebo poškozená data → nic
        assert!(open_with(&random_key(), b"TEST", &data).is_none());
        let mut other = data.clone();
        other[..4].copy_from_slice(b"JINE");
        assert!(open_with(&key, b"JINE", &other).is_none());
        let mut broken = data.clone();
        let n = broken.len();
        broken[n - 3] ^= 0x40;
        assert!(open_with(&key, b"TEST", &broken).is_none());
    }

    #[test]
    fn argon2id() {
        let salt = [7u8; 16];
        let a = derive_key("heslo123", &salt).unwrap();
        let b = derive_key("heslo123", &salt).unwrap();
        let c = derive_key("heslo124", &salt).unwrap();
        assert_eq!(*a, *b);
        assert_ne!(*a, *c);
        assert_ne!(*a, *derive_key("heslo123", &[8u8; 16]).unwrap());
    }

    #[test]
    fn hex() {
        assert_eq!(from_hex(&to_hex(&[0, 255, 16])).unwrap(), vec![0, 255, 16]);
        assert!(from_hex("zz").is_none());
    }
}
