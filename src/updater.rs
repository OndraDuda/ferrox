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
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::{Deserialize, Serialize};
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

// ---------------------------------------------------------------- stav (pro Nastavení)

/// Stav aktualizací – ukazuje ho Nastavení → Aktualizace.
#[derive(Clone, Default, Serialize)]
pub struct Status {
    /// "idle" | "checking" | "downloading" | "ready" | "latest" | "error"
    pub state: &'static str,
    /// nejnovější vydaná verze (když ji známe)
    pub latest: Option<String>,
    /// popis vydání („co je nového“)
    pub notes: String,
    /// kdy proběhla poslední kontrola (unix čas)
    pub checked: Option<u64>,
    /// stažená část instalačky v procentech
    pub progress: u8,
    pub error: String,
}

static STATUS: LazyLock<Mutex<Status>> = LazyLock::new(|| Mutex::new(Status { state: "idle", ..Default::default() }));
/// běží kontrola? (automatická a ruční se nesmí potkat)
static RUNNING: AtomicBool = AtomicBool::new(false);
/// automatické kontroly zapnuté (Nastavení → Aktualizace)
static AUTO: AtomicBool = AtomicBool::new(true);

pub fn status() -> Status {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

fn set_status(f: impl FnOnce(&mut Status)) {
    if let Ok(mut s) = STATUS.lock() {
        f(&mut s);
    }
}

pub fn set_auto(on: bool) {
    AUTO.store(on, Ordering::Relaxed);
}

pub fn auto_enabled() -> bool {
    AUTO.load(Ordering::Relaxed)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Zeptá se na poslední vydání; když je novější, stáhne a ověří instalačku.
/// Vrací `(verze, cesta k instalačce)`, nebo `None` (žádná novější verze / chyba / už se kontroluje).
pub fn check_and_download() -> Option<(String, PathBuf)> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return None;
    }
    set_status(|s| {
        s.state = "checking";
        s.error.clear();
        s.progress = 0;
    });
    let result = check_inner();
    set_status(|s| {
        s.checked = Some(now());
        match &result {
            Ok(Some(_)) => s.state = "ready",
            Ok(None) => s.state = "latest",
            Err(e) => {
                eprintln!("[aktualizace] {e}");
                s.state = "error";
                s.error = e.clone();
            }
        }
    });
    RUNNING.store(false, Ordering::SeqCst);
    result.ok().flatten()
}

fn check_inner() -> Result<Option<(String, PathBuf)>, String> {
    let current = env!("CARGO_PKG_VERSION");
    let mut resp = get(LATEST).ok_or("Nepodařilo se spojit s GitHubem – jsi připojený k internetu?")?;
    let body = resp.body_mut().read_to_string().map_err(|e| format!("Chyba při čtení odpovědi: {e}"))?;
    let release: Value = serde_json::from_str(&body).map_err(|_| "GitHub vrátil neplatnou odpověď".to_string())?;
    let tag = release["tag_name"].as_str().ok_or("Na GitHubu zatím není žádné vydání")?.to_string();
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let notes = release["body"].as_str().unwrap_or("").trim().to_string();
    set_status(|s| {
        s.latest = Some(version.clone());
        s.notes = notes;
    });
    let dir = update_dir();
    if !is_newer(&tag, current) {
        // aktualizace proběhla (nebo žádná není) → uklidit staré stažené instalačky
        let _ = std::fs::remove_dir_all(&dir);
        return Ok(None);
    }
    let name = asset_name();
    let assets = release["assets"].as_array().ok_or("Vydání nemá žádné soubory")?;
    let url_of = |n: &str| {
        assets
            .iter()
            .find(|a| a["name"].as_str() == Some(n))
            .and_then(|a| a["browser_download_url"].as_str())
            .filter(|u| u.starts_with(ALLOWED_PREFIX))
            .map(str::to_string)
    };
    let (Some(file_url), Some(sums_url)) = (url_of(name), url_of("SHA256SUMS.txt")) else {
        return Err(format!("Vydání {version} nemá instalačku pro tento systém ({name})"));
    };
    let mut sums_resp = get(&sums_url).ok_or("Nepodařilo se stáhnout kontrolní součty")?;
    let sums = sums_resp.body_mut().read_to_string().map_err(|e| format!("Kontrolní součty: {e}"))?;
    let expected = expected_hash(&sums, name).ok_or_else(|| format!("Kontrolní součty neobsahují {name}"))?;

    let target_dir = dir.join(&version);
    let path = target_dir.join(name);
    // už stažená a v pořádku (např. z minulého spuštění)
    if sha256_file(&path).as_deref() == Some(expected.as_str()) {
        return Ok(Some((version, path)));
    }
    // jiné (starší) stažené verze pryč
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&target_dir).map_err(|e| format!("Nejde vytvořit složku pro aktualizaci: {e}"))?;

    set_status(|s| s.state = "downloading");
    let part = target_dir.join(format!("{name}.part"));
    let resp = get(&file_url).ok_or("Nepodařilo se stáhnout aktualizaci")?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let mut reader = resp.into_body().into_with_config().limit(1024 * 1024 * 1024).reader();
    let mut file = std::fs::File::create(&part).map_err(|e| format!("Nejde uložit aktualizaci: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("Stahování se přerušilo: {e}"));
            }
        };
        hasher.update(&buf[..n]);
        if let Err(e) = file.write_all(&buf[..n]) {
            let _ = std::fs::remove_file(&part);
            return Err(format!("Nejde zapisovat na disk: {e}"));
        }
        got += n as u64;
        if let Some(pct) = (got * 100).checked_div(total) {
            set_status(|s| s.progress = pct.min(100) as u8);
        }
    }
    drop(file);
    if hex(&hasher.finalize()) != expected {
        let _ = std::fs::remove_file(&part);
        return Err("Stažená aktualizace je poškozená (nesedí kontrolní součet) – zkusím to příště znovu".into());
    }
    std::fs::rename(&part, &path).map_err(|e| format!("Nejde uložit aktualizaci: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    eprintln!("[aktualizace] připravena verze {version}");
    Ok(Some((version, path)))
}

// ---------------------------------------------------------------- historie a „co je nového“

/// Jedna nainstalovaná verze (Nastavení → Historie aktualizací).
#[derive(Serialize, Deserialize, Clone)]
pub struct Installed {
    pub version: String,
    /// unix čas prvního spuštění této verze
    pub time: u64,
    /// předchozí verze (žádná = první instalace)
    #[serde(default)]
    pub from: Option<String>,
}

fn history_path() -> PathBuf {
    crate::shields::data_dir().join("aktualizace.json")
}

pub fn history() -> Vec<Installed> {
    std::fs::read(history_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Při startu: když běží jiná verze než minule, zapíše ji do historie aktualizací.
pub fn record_running_version() {
    let current = env!("CARGO_PKG_VERSION");
    let mut list = history();
    if list.last().is_some_and(|l| l.version == current) {
        return;
    }
    let from = list.last().map(|l| l.version.clone());
    list.push(Installed { version: current.to_string(), time: now(), from });
    if list.len() > 200 {
        let extra = list.len() - 200;
        list.drain(..extra);
    }
    if let Ok(json) = serde_json::to_vec_pretty(&list) {
        let _ = std::fs::write(history_path(), json);
    }
}

/// Seznam změn z `CHANGELOG.md` (je přímo v aplikaci): `[(verze, [změny])]`, nejnovější první.
pub fn changelog() -> Vec<(String, Vec<String>)> {
    parse_changelog(include_str!("../CHANGELOG.md"))
}

fn parse_changelog(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("## ") {
            out.push((v.trim().to_string(), Vec::new()));
        } else if let (Some(item), Some(last)) = (line.strip_prefix("- "), out.last_mut()) {
            last.1.push(item.trim().to_string());
        }
    }
    out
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
    let running = std::env::current_exe()
        .ok()
        .and_then(|e| e.ancestors().nth(3).map(Path::to_path_buf))
        .filter(|b| b.extension().is_some_and(|x| x == "app"));
    // Kam instalovat: na místo běžící aplikace, jen když se tam dá zapisovat
    // (ne z otevřeného DMG ani z kopie, kterou Gatekeeper přesunul jinam);
    // jinak do /Applications, případně do ~/Applications.
    let mut targets: Vec<PathBuf> = Vec::new();
    if let Some(b) = running.filter(|b| {
        let s = b.to_string_lossy();
        !s.starts_with("/Volumes/")
            && !s.contains("/AppTranslocation/")
            && b.parent().is_some_and(writable_dir)
    }) {
        targets.push(b);
    }
    targets.push(PathBuf::from("/Applications/Ferrox.app"));
    if let Some(home) = std::env::var_os("HOME") {
        targets.push(PathBuf::from(home).join("Applications/Ferrox.app"));
    }
    targets.dedup();

    let mnt = update_dir().join("mnt");
    let _ = Command::new("hdiutil")
        .arg("detach")
        .arg(&mnt)
        .arg("-force")
        .arg("-quiet")
        .status();
    let _ = std::fs::create_dir_all(&mnt);
    let attach = Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noverify",
            "-mountpoint",
        ])
        .arg(&mnt)
        .arg(path)
        .output();
    let attached = attach.as_ref().is_ok_and(|o| o.status.success());
    if !attached {
        let why = attach
            .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
            .unwrap_or_else(|e| e.to_string());
        let _ = Command::new("open").arg(path).spawn();
        return Err(format!(
            "DMG se nepodařilo připojit ({why}) – otevřel jsem ho, přetáhni Ferrox do Aplikací"
        ));
    }
    let src = mnt.join("Ferrox.app");
    let mut installed = None;
    let mut last_err = String::new();
    for target in targets {
        if let Some(dir) = target.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match replace_bundle(&src, &target) {
            Ok(()) => {
                installed = Some(target);
                break;
            }
            Err(e) => last_err = e,
        }
    }
    let _ = Command::new("hdiutil")
        .arg("detach")
        .arg(&mnt)
        .arg("-quiet")
        .status();
    let Some(app) = installed else {
        let _ = Command::new("open").arg(path).spawn();
        return Err(format!(
            "Aktualizaci se nepodařilo nainstalovat ({last_err}) – otevřel jsem DMG, přetáhni Ferrox do složky Aplikace"
        ));
    };
    // ať macOS novou verzi neblokuje jako „staženou z internetu“
    let _ = Command::new("xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&app)
        .status();
    Command::new("sh")
        .args(["-c", "sleep 1; open -n \"$0\"", &app.to_string_lossy()])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Novou verzi se nepodařilo spustit: {e}"))
}

/// Zkopíruje `src` (.app z DMG) vedle `target` a atomicky ho prohodí.
#[cfg(target_os = "macos")]
fn replace_bundle(src: &Path, target: &Path) -> Result<(), String> {
    let new_app = target.with_extension("app.new");
    let old_app = target.with_extension("app.old");
    let _ = std::fs::remove_dir_all(&new_app);
    let _ = std::fs::remove_dir_all(&old_app);
    let out = Command::new("ditto")
        .arg(src)
        .arg(&new_app)
        .output()
        .map_err(|e| format!("ditto: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&new_app);
        return Err(format!(
            "{}: {}",
            target.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if target.exists() {
        if let Err(e) = std::fs::rename(target, &old_app) {
            let _ = std::fs::remove_dir_all(&new_app);
            return Err(format!("{}: {e}", target.display()));
        }
        if let Err(e) = std::fs::rename(&new_app, target) {
            let _ = std::fs::rename(&old_app, target);
            let _ = std::fs::remove_dir_all(&new_app);
            return Err(format!("{}: {e}", target.display()));
        }
        let _ = std::fs::remove_dir_all(&old_app);
    } else {
        std::fs::rename(&new_app, target).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn writable_dir(dir: &Path) -> bool {
    let probe = dir.join(".ferrox-zapis-test");
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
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
    fn changelog_parses() {
        let c = parse_changelog("# Titulek\n\ntext\n\n## 0.3.5\n- a\n- b\n\n## 0.3.4\n- c\n");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].0, "0.3.5");
        assert_eq!(c[0].1, vec!["a", "b"]);
        assert_eq!(c[1].1, vec!["c"]);
        assert!(!changelog().is_empty());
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
