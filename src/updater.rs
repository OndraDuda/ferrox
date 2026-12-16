//! Automatické aktualizace.
//!
//! Hotové instalačky jsou ve veřejném repozitáři `OndraDuda/ferrox-releases` (zdrojový kód
//! zůstává soukromý). Ferrox se po spuštění a pak každých 6 hodin podívá na poslední vydání:
//! když je novější než běžící verze, stáhne instalačku na pozadí, ověří kontrolní součet
//! (SHA256SUMS.txt) a v liště ukáže tlačítko **Aktualizovat**. Po kliknutí:
//!
//! * **Windows** – instalátor se spustí potichu (`/S`) do stejné složky, Ferrox se zavře
//!   a po instalaci se sám znovu spustí (`/relaunch`, viz `installer.nsi`),
//! * **Linux** – nový AppImage nahradí ten běžící (proměnná `APPIMAGE`) a spustí se,
//! * **macOS** – z DMG se zkopíruje nová `Ferrox.app` přes tu stávající a spustí se.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Poslední vydání ve veřejném repozitáři s instalačkami.
const LATEST: &str = "https://api.github.com/repos/OndraDuda/ferrox-releases/releases/latest";
/// Instalačky se smí stahovat jen z GitHubu (pojistka proti podvržené adrese v odpovědi API).
const ALLOWED_PREFIX: &str = "https://github.com/OndraDuda/ferrox-releases/releases/download/";

/// Jak často se ptát na novou verzi, když Ferrox běží dlouho.
pub const CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// Název instalačky pro tenhle systém (stejné názvy jako v `release.yml`).
pub fn asset_name() -> &'static str {
    if cfg!(windows) {
        "Ferrox-Setup.exe"
    } else if cfg!(target_os = "macos") {
        "Ferrox-macOS.dmg"
    } else {
        "Ferrox-x86_64.AppImage"
    }
}

/// `"v0.3.10"` → `[0, 3, 10]` (nečíselné části = 0).
fn parse_version(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches(['v', 'V'])
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

/// Je `latest` novější než `current`?
pub fn is_newer(latest: &str, current: &str) -> bool {
    let (mut a, mut b) = (parse_version(latest), parse_version(current));
    a.resize(3, 0);
    b.resize(3, 0);
    a > b
}

fn get(url: &str) -> Option<ureq::http::Response<ureq::Body>> {
    match ureq::get(url)
        .header("User-Agent", concat!("Ferrox/", env!("CARGO_PKG_VERSION"), " (updater)"))
        .header("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("[aktualizace] {url}: {e}");
            None
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(hex(&h.finalize()))
}

/// Najde v SHA256SUMS.txt (`<hash>  <soubor>`) součet pro daný soubor.
fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (hash, file) = (it.next()?, it.next()?);
        (file.trim_start_matches('*') == name && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

fn update_dir() -> PathBuf {
    crate::shields::data_dir().join("update")
}

/// Zeptá se na poslední vydání; když je novější, stáhne a ověří instalačku.
/// Vrací `(verze, cesta k instalačce)`, nebo `None` (žádná novější verze / chyba).
pub fn check_and_download() -> Option<(String, PathBuf)> {
    let current = env!("CARGO_PKG_VERSION");
    let mut resp = get(LATEST)?;
    let body = resp.body_mut().read_to_string().ok()?;
    let release: Value = serde_json::from_str(&body).ok()?;
    let tag = release["tag_name"].as_str()?.to_string();
    let dir = update_dir();
    if !is_newer(&tag, current) {
        // aktualizace proběhla (nebo žádná není) → uklidit staré stažené instalačky
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let name = asset_name();
    let assets = release["assets"].as_array()?;
    let url_of = |n: &str| {
        assets
            .iter()
            .find(|a| a["name"].as_str() == Some(n))
            .and_then(|a| a["browser_download_url"].as_str())
            .filter(|u| u.starts_with(ALLOWED_PREFIX))
            .map(str::to_string)
    };
    let (Some(file_url), Some(sums_url)) = (url_of(name), url_of("SHA256SUMS.txt")) else {
        eprintln!("[aktualizace] vydání {tag} nemá {name} nebo SHA256SUMS.txt");
        return None;
    };
    let mut sums_resp = get(&sums_url)?;
    let sums = sums_resp.body_mut().read_to_string().ok()?;
    let Some(expected) = expected_hash(&sums, name) else {
        eprintln!("[aktualizace] SHA256SUMS.txt neobsahuje {name}");
        return None;
    };

    let target_dir = dir.join(&version);
    let path = target_dir.join(name);
    // už stažená a v pořádku (např. z minulého spuštění)
    if sha256_file(&path).as_deref() == Some(expected.as_str()) {
        return Some((version, path));
    }
    // jiné (starší) stažené verze pryč
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&target_dir).ok()?;

    let part = target_dir.join(format!("{name}.part"));
    let resp = get(&file_url)?;
    let mut reader = resp.into_body().into_with_config().limit(1024 * 1024 * 1024).reader();
    let mut file = std::fs::File::create(&part).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                eprintln!("[aktualizace] stahování {name}: {e}");
                let _ = std::fs::remove_file(&part);
                return None;
            }
        };
        hasher.update(&buf[..n]);
        if file.write_all(&buf[..n]).is_err() {
            let _ = std::fs::remove_file(&part);
            return None;
        }
    }
    drop(file);
    if hex(&hasher.finalize()) != expected {
        eprintln!("[aktualizace] {name}: nesedí kontrolní součet – zahazuji");
        let _ = std::fs::remove_file(&part);
        return None;
    }
    std::fs::rename(&part, &path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    eprintln!("[aktualizace] připravena verze {version}");
    Some((version, path))
}

/// Spustí instalaci stažené verze. `Ok(())` = Ferrox se má hned zavřít
/// (nová verze se po instalaci spustí sama), `Err` = text chyby pro uživatele.
pub fn install(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err("Stažená aktualizace chybí – zkusím ji stáhnout znovu".into());
    }
    install_impl(path)
}

#[cfg(windows)]
fn install_impl(path: &Path) -> Result<(), String> {
    // instalátor si složku najde sám (HKCU\Software\Ferrox\InstallDir) → nainstaluje tam, kde je
    Command::new(path)
        .args(["/S", "/relaunch"])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Instalátor se nepodařilo spustit: {e}"))
}

#[cfg(target_os = "linux")]
fn install_impl(path: &Path) -> Result<(), String> {
    // AppImage zná cestu k sobě samému z proměnné APPIMAGE
    let Some(current) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) else {
        return Err(format!("Ferrox neběží z AppImage – novou verzi najdeš v {}", path.display()));
    };
    let tmp = current.with_extension("AppImage.new");
    std::fs::copy(path, &tmp).map_err(|e| format!("Nepodařilo se zkopírovat aktualizaci: {e}"))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    // přejmenování je atomické – běžící stará verze dál používá svůj (už smazaný) soubor
    std::fs::rename(&tmp, &current).map_err(|e| format!("Nepodařilo se nahradit AppImage: {e}"))?;
    Command::new("sh")
        .args(["-c", "sleep 1; exec \"$0\"", &current.to_string_lossy()])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Novou verzi se nepodařilo spustit: {e}"))
}

#[cfg(target_os = "macos")]
fn install_impl(path: &Path) -> Result<(), String> {
    // …/Ferrox.app/Contents/MacOS/ferrox → …/Ferrox.app
    let bundle = std::env::current_exe()
        .ok()
        .and_then(|e| e.ancestors().nth(3).map(Path::to_path_buf))
        .filter(|b| b.extension().is_some_and(|x| x == "app"));
    let Some(bundle) = bundle else {
        // neběží z .app → aspoň otevřít DMG
        let _ = Command::new("open").arg(path).spawn();
        return Err("Otevřel jsem DMG s novou verzí – přetáhni Ferrox do Aplikací".into());
    };
    let mnt = update_dir().join("mnt");
    let _ = std::fs::create_dir_all(&mnt);
    let attached = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mnt)
        .arg(path)
        .status()
        .is_ok_and(|s| s.success());
    if !attached {
        let _ = Command::new("open").arg(path).spawn();
        return Err("DMG se nepodařilo připojit – otevřel jsem ho, přetáhni Ferrox do Aplikací".into());
    }
    let new_app = bundle.with_extension("app.new");
    let old_app = bundle.with_extension("app.old");
    let _ = std::fs::remove_dir_all(&new_app);
    let _ = std::fs::remove_dir_all(&old_app);
    let copied = Command::new("ditto")
        .arg(mnt.join("Ferrox.app"))
        .arg(&new_app)
        .status()
        .is_ok_and(|s| s.success());
    let _ = Command::new("hdiutil").arg("detach").arg(&mnt).arg("-quiet").status();
    if !copied {
        let _ = std::fs::remove_dir_all(&new_app);
        return Err("Novou verzi se nepodařilo zkopírovat z DMG".into());
    }
    std::fs::rename(&bundle, &old_app).map_err(|e| format!("Nepodařilo se nahradit Ferrox.app: {e}"))?;
    if let Err(e) = std::fs::rename(&new_app, &bundle) {
        let _ = std::fs::rename(&old_app, &bundle);
        return Err(format!("Nepodařilo se nahradit Ferrox.app: {e}"));
    }
    let _ = std::fs::remove_dir_all(&old_app);
    Command::new("sh")
        .args(["-c", "sleep 1; open -n \"$0\"", &bundle.to_string_lossy()])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Novou verzi se nepodařilo spustit: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.3.3", "0.3.2"));
        assert!(is_newer("v0.4.0", "0.3.9"));
        assert!(is_newer("v0.3.10", "0.3.9"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(!is_newer("v0.3.2", "0.3.2"));
        assert!(!is_newer("v0.3.1", "0.3.2"));
    }

    #[test]
    fn sums() {
        let s = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  Ferrox-Setup.exe\n\
                 BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB *Ferrox-macOS.dmg\n";
        assert_eq!(expected_hash(s, "Ferrox-Setup.exe").unwrap(), "a".repeat(64));
        assert_eq!(expected_hash(s, "Ferrox-macOS.dmg").unwrap(), "b".repeat(64));
        assert!(expected_hash(s, "Ferrox-x86_64.AppImage").is_none());
    }
}
