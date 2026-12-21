//! Okno přes Tor: vestavěný klient Tor (Arti, napsaný v Rustu) a místní SOCKS5 proxy,
//! přes kterou jde veškerý provoz systémového enginu v okně s Torem.
//!
//! - proxy poslouchá jen na 127.0.0.1 na náhodném portu, port je známý hned (ještě před
//!   připojením k síti Tor), takže okno se může otevřít okamžitě a stránky počkají
//! - Arti se připojuje na pozadí (napoprvé desítky sekund, pak díky mezipaměti pár sekund)
//! - adresy (i .onion) se překládají až v síti Tor – prohlížeč DNS sám nedělá
//! - každá karta (spojení z jiného zdroje) nemusí jít stejným okruhem; o izolaci se stará Arti

use std::{
    net::{Ipv4Addr, Ipv6Addr, TcpListener as StdListener},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use arti_client::{BootstrapBehavior, TorClient, TorClientConfig, config::TorClientConfigBuilder};
use futures::StreamExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Běží tenhle proces jako okno s Torem?
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Stav připojení k síti Tor (pro lištu a novou kartu).
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// 0–100
    pub percent: u8,
    pub ready: bool,
    /// chyba / zaseknutí (např. síť blokuje Tor)
    pub problem: Option<String>,
}

/// Spustí Tor na pozadí a vrátí port místní SOCKS5 proxy. `on_status` se volá z vlákna Toru.
pub fn start(dir: &Path, on_status: impl Fn(Status) + Send + Sync + 'static) -> std::io::Result<u16> {
    ENABLED.store(true, Ordering::Relaxed);
    let listener = StdListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let (state, cache) = (dir.join("state"), dir.join("cache"));
    let _ = std::fs::create_dir_all(&state);
    let _ = std::fs::create_dir_all(&cache);
    let on_status = Arc::new(on_status);

    std::thread::Builder::new().name("tor".into()).spawn(move || {
        let rt = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                on_status(Status { problem: Some(format!("Tor se nepodařilo spustit: {e}")), ..Default::default() });
                return;
            }
        };
        rt.block_on(async move {
            let client = match client(&state, &cache) {
                Ok(c) => c,
                Err(e) => {
                    on_status(Status { problem: Some(format!("Tor se nepodařilo spustit: {e}")), ..Default::default() });
                    return;
                }
            };

            // průběh připojování → lišta
            let events = client.bootstrap_events();
            let report = on_status.clone();
            tokio::spawn(async move {
                let mut events = events;
                let mut last = (u8::MAX, false, false);
                while let Some(st) = events.next().await {
                    let s = Status {
                        percent: (st.as_frac() * 100.0).round().clamp(0.0, 100.0) as u8,
                        ready: st.ready_for_traffic(),
                        problem: st.blocked().map(|b| format!("Připojení k Toru se zaseklo: {b}")),
                    };
                    let key = (s.percent, s.ready, s.problem.is_some());
                    if key != last {
                        last = key;
                        report(s);
                    }
                }
            });
            // připojit hned (ne až s první stránkou)
            let boot = client.clone();
            let report = on_status.clone();
            tokio::spawn(async move {
                if let Err(e) = boot.bootstrap().await {
                    report(Status { problem: Some(format!("K síti Tor se nepodařilo připojit: {e}")), ..Default::default() });
                }
            });

            let listener = match TcpListener::from_std(listener) {
                Ok(l) => l,
                Err(e) => {
                    on_status(Status { problem: Some(format!("Tor proxy: {e}")), ..Default::default() });
                    return;
                }
            };
            loop {
                let Ok((stream, peer)) = listener.accept().await else { continue };
                // jen z tohohle počítače (poslouchá se stejně jen na 127.0.0.1)
                if !peer.ip().is_loopback() {
                    continue;
                }
                let client = client.clone();
                tokio::spawn(async move {
                    let _ = socks5(stream, &client).await;
                });
            }
        });
    })?;
    Ok(port)
}

fn client(state: &Path, cache: &Path) -> Result<Arc<TorClient<tor_rtcompat::PreferredRuntime>>, String> {
    let mut cfg = TorClientConfigBuilder::from_directories(state, cache);
    // Arti jinak odmítne složky, které mají „volnější“ oprávnění (běžné na Windows a macOS)
    cfg.storage().permissions().dangerously_trust_everyone();
    let cfg: TorClientConfig = cfg.build().map_err(|e| e.to_string())?;
    TorClient::builder()
        .config(cfg)
        .bootstrap_behavior(BootstrapBehavior::OnDemand)
        .create_unbootstrapped()
        .map_err(|e| e.to_string())
}

/// Jedno spojení SOCKS5 (RFC 1928): bez hesla, jen CONNECT; cíl se připojí přes Tor.
async fn socks5(mut s: TcpStream, tor: &TorClient<tor_rtcompat::PreferredRuntime>) -> std::io::Result<()> {
    let bad = || std::io::Error::other("socks");
    // pozdrav: verze, počet metod, metody
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(bad());
    }
    let mut methods = vec![0u8; head[1] as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Err(bad());
    }
    s.write_all(&[5, 0]).await?;

    // požadavek: verze, příkaz, 0, typ adresy
    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    let reply = |code: u8| [5, code, 0, 1, 0, 0, 0, 0, 0, 0];
    if req[0] != 5 || req[1] != 1 {
        s.write_all(&reply(7)).await?; // jen CONNECT
        return Err(bad());
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            s.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            s.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| bad())?
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            Ipv6Addr::from(a).to_string()
        }
        _ => {
            s.write_all(&reply(8)).await?;
            return Err(bad());
        }
    };
    let mut port = [0u8; 2];
    s.read_exact(&mut port).await?;
    let port = u16::from_be_bytes(port);

    match tor.connect((host.as_str(), port)).await {
        Ok(mut remote) => {
            s.write_all(&reply(0)).await?;
            let _ = tokio::io::copy_bidirectional(&mut s, &mut remote).await;
            Ok(())
        }
        Err(_) => {
            s.write_all(&reply(4)).await?; // cíl nedostupný
            Err(bad())
        }
    }
}
