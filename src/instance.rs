//! Jeden běžící Ferrox: odkaz otevřený z jiné aplikace (Ferrox jako výchozí prohlížeč) se
//! předá už běžícímu oknu a otevře se v něm jako nová karta – místo dalšího procesu.
//!
//! Běžící okno poslouchá na náhodném portu na 127.0.0.1 a port + náhodný klíč zapíše do složky
//! profilu (tu přečte jen stejný uživatel). Zpráva bez správného klíče se zahodí, takže webová
//! stránka ani jiný uživatel počítače kartu otevřít nemůže.
//! (macOS předává odkazy běžící aplikaci sám – `Event::Opened`.)

use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

const MAX: u64 = 32 * 1024;

/// Ferrox se zavírá → další odkazy už nebrat (otevře je nový proces)
static CLOSING: AtomicBool = AtomicBool::new(false);

fn file() -> PathBuf {
    crate::shields::data_dir().join("okno.json")
}

/// Předá adresu běžícímu Ferroxu (`None` = jen ukázat okno s novou kartou).
/// `true` = převzal ji, tenhle proces může skončit.
pub fn hand_over(url: Option<&str>) -> bool {
    hand_over_to(&file(), url)
}

fn hand_over_to(file: &Path, url: Option<&str>) -> bool {
    let Some(info) = fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return false;
    };
    let (Some(port), Some(key)) = (info["port"].as_u64().and_then(|p| u16::try_from(p).ok()), info["key"].as_str()) else {
        return false;
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
    // Windows: dovolit běžícímu oknu přijít do popředí (jinak by jen blikalo na liště)
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if s.write_all(format!("{}\n", json!({ "key": key, "url": url })).as_bytes()).is_err() {
        return false;
    }
    let mut ok = [0u8; 2];
    s.read_exact(&mut ok).is_ok() && &ok == b"ok"
}

/// Začne přijímat odkazy od dalších spuštění Ferroxu.
pub fn listen(on_open: impl Fn(Option<String>) + Send + 'static) {
    CLOSING.store(false, Ordering::Relaxed);
    if let Err(e) = listen_at(file(), on_open) {
        eprintln!("[okno] odkazy z jiných aplikací se otevřou v novém okně: {e}");
    }
}

fn listen_at(file: PathBuf, on_open: impl Fn(Option<String>) + Send + 'static) -> std::io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let key: String = crate::crypto::random_bytes::<24>().iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    fs::write(&tmp, json!({ "port": port, "key": key }).to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&tmp, &file)?;
    std::thread::Builder::new().name("okno".into()).spawn(move || {
        for s in listener.incoming().flatten() {
            if CLOSING.load(Ordering::Relaxed) {
                break;
            }
            if let Some(url) = receive(s, &key) {
                on_open(url);
            }
        }
    })?;
    Ok(())
}

/// Přečte jednu zprávu. `None` = neplatná (špatný klíč, něco jiného než Ferrox).
fn receive(mut s: TcpStream, key: &str) -> Option<Option<String>> {
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let mut line = Vec::new();
    let mut byte = [0u8; 512];
    while !line.contains(&b'\n') && (line.len() as u64) < MAX {
        match s.read(&mut byte) {
            Ok(0) | Err(_) => break,
            Ok(n) => line.extend_from_slice(&byte[..n]),
        }
    }
    let msg: Value = serde_json::from_slice(&line).ok()?;
    if msg["key"].as_str() != Some(key) {
        return None;
    }
    let _ = s.write_all(b"ok");
    Some(msg["url"].as_str().filter(|u| !u.is_empty()).map(String::from))
}

/// Ferrox končí: další spuštění už ať otevře vlastní okno.
pub fn close() {
    CLOSING.store(true, Ordering::Relaxed);
    let _ = fs::remove_file(file());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn predani_odkazu() {
        let dir = std::env::temp_dir().join(format!("ferrox-okno-{}", std::process::id()));
        let file = dir.join("okno.json");
        assert!(!hand_over_to(&file, Some("https://seznam.cz/"))); // nic neběží
        let (tx, rx) = mpsc::channel();
        listen_at(file.clone(), move |u| tx.send(u).unwrap()).unwrap();
        assert!(hand_over_to(&file, Some("https://seznam.cz/?q=ěšč")));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap().as_deref(), Some("https://seznam.cz/?q=ěšč"));
        assert!(hand_over_to(&file, None));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), None);
        // špatný klíč nebo HTTP požadavek ze stránky → nic
        let info: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", info["port"].as_u64().unwrap() as u16)).unwrap();
        s.write_all(b"POST / HTTP/1.1\r\nHost: x\r\n\r\n{\"key\":\"\",\"url\":\"https://zlo.cz\"}\n").unwrap();
        let mut bad = info.clone();
        bad["key"] = json!("spatny");
        let other = dir.join("jiny.json");
        fs::write(&other, bad.to_string()).unwrap();
        assert!(!hand_over_to(&other, Some("https://zlo.cz/")));
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        let _ = fs::remove_dir_all(dir);
    }
}
