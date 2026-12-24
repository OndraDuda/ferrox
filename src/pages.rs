//! Interní stránky (`ferrox://newtab`, `ferrox://historie`, …) a směrování mezi enginy.
//!
//! * v Servu se interní stránky servírují z adresy `https://ferrox.internal/<stránka>`
//!   (požadavek zachytí `servo_engine.rs`, na síť nikdy nejde)
//! * v systémovém enginu přes vlastní protokol `ferrox://localhost/<stránka>`
//!   (WebView2 na Windows ho vidí jako `http://ferrox.localhost/<stránka>`)
//!
//! Stránky posílají akce přes `window.ipc.postMessage({t:'api', token, …})`, stejně v obou enginech.
//! **Bezpečnost:** příkaz `api` se provede jen ze skutečné interní stránky (přesná adresa, kterou
//! zachytává Ferrox sám – nikdy `about:blank` ani prázdná adresa vyskakovacího okna) a jen s tajným
//! tokenem, který se generuje při každém spuštění a vkládá se jen do interních stránek.

use crate::shields::host_of;
use crate::store::{Data, EngineKind};
use serde_json::json;

pub const NEWTAB_HTML: &str = include_str!("newtab.html");
pub const PAGES_HTML: &str = include_str!("pages.html");
/// Písma vložená přímo do stránek (data: URI) – žádné Google Fonts, fungují offline.
pub const FONTS_CSS: &str = include_str!("fonts.css");

/// Doplní do HTML přibalená písma (značka `/*FONTS*/`).
pub fn with_fonts(html: &str) -> String {
    html.replacen("/*FONTS*/", FONTS_CSS, 1)
}

pub const SERVO_BASE: &str = "https://ferrox.internal/";
// `localhost` – na Windows z toho wry udělá `http://ferrox.localhost/`, což nikdy nevede na
// veřejnou doménu (dřív `ferrox.app` = skutečná doména, kterou mohl kdokoli koupit)
#[cfg(windows)]
pub const SYSTEM_BASE: &str = "http://ferrox.localhost/";
#[cfg(not(windows))]
pub const SYSTEM_BASE: &str = "ferrox://localhost/";

/// Tajný token pro příkazy `api` (32 náhodných bajtů, nový při každém spuštění).
pub fn api_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| crate::crypto::to_hex(&crate::crypto::random_bytes::<32>()))
}

/// Porovnání tokenu v konstantním čase.
pub fn api_token_ok(given: &str) -> bool {
    let want = api_token().as_bytes();
    let given = given.as_bytes();
    if given.len() != want.len() {
        return false;
    }
    given.iter().zip(want).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// Interní stránky, které existují.
pub const PAGES: &[&str] = &["newtab", "historie", "stazene", "hesla", "stity", "nastaveni", "zalozky"];

/// Weby, které Servo zatím nezvládá (video, videohovory, náročné webové aplikace).
/// Když je zapnutý „automatický režim“, otevřou se rovnou v systémovém enginu.
pub const COMPAT_SITES: &[&str] = &[
    "youtube.com", "youtu.be", "youtube-nocookie.com", "netflix.com", "twitch.tv", "kick.com",
    "discord.com", "spotify.com", "meet.google.com", "docs.google.com", "drive.google.com",
    "mail.google.com", "calendar.google.com", "teams.microsoft.com", "teams.live.com", "office.com",
    "outlook.live.com", "outlook.office.com", "zoom.us", "web.whatsapp.com", "messenger.com",
    "facebook.com", "instagram.com", "tiktok.com", "figma.com", "canva.com", "disneyplus.com",
    "max.com", "primevideo.com", "voyo.nova.cz", "ivysilani.cz", "ceskatelevize.cz", "stream.cz",
    "iprima.cz", "chatgpt.com", "accounts.google.com", "login.microsoftonline.com", "login.live.com",
    "appleid.apple.com", "claude.ai", "x.com", "twitter.com",
    // vyhledávače – Servo jejich výsledky zatím vykresluje rozházeně (překrývající se sloupce)
    "google.com", "google.cz", "bing.com", "duckduckgo.com", "search.seznam.cz",
];

/// Která interní stránka je na této adrese (bere všechny podoby adres).
pub fn internal_page(url: &str) -> Option<String> {
    let lower = url.trim().to_lowercase();
    // jen adresy, které Ferrox opravdu zachytí sám (na síť nikdy nejdou)
    #[cfg(windows)]
    const BASES: &[&str] = &[SERVO_BASE, "http://ferrox.localhost/", "ferrox://localhost/", "ferrox://"];
    #[cfg(not(windows))]
    const BASES: &[&str] = &[SERVO_BASE, "ferrox://localhost/", "ferrox://"];
    let rest = BASES.iter().find_map(|base| lower.strip_prefix(base))?;
    let page = rest.split(['/', '?', '#']).next().unwrap_or("");
    let page = if page.is_empty() { "newtab" } else { page };
    PAGES.contains(&page).then(|| page.to_string())
}

pub fn is_internal(url: &str) -> bool {
    url.is_empty() || url == "about:blank" || internal_page(url).is_some()
}

/// Smí stránka na této adrese volat příkazy `api`? Jen skutečně načtená interní stránka
/// v adrese, kterou servíruje Ferrox (ne prázdná adresa / about:blank – to umí vyrobit každý web
/// přes `window.open()`).
pub fn is_privileged(url: &str) -> bool {
    let lower = url.trim().to_lowercase();
    internal_page(url).is_some() && (lower.starts_with(SERVO_BASE) || lower.starts_with(SYSTEM_BASE))
}

pub fn is_newtab(url: &str) -> bool {
    url.is_empty() || url == "about:blank" || internal_page(url).as_deref() == Some("newtab")
}

/// Adresa interní stránky pro daný engine.
pub fn internal_url(page: &str, engine: EngineKind) -> String {
    match engine {
        EngineKind::Servo => format!("{SERVO_BASE}{page}"),
        EngineKind::System => format!("{SYSTEM_BASE}{page}"),
    }
}

/// Jak adresu ukázat v adresním řádku.
pub fn display_url(url: &str) -> String {
    match internal_page(url) {
        Some(p) if p == "newtab" => String::new(),
        Some(p) => format!("ferrox://{p}"),
        None => url.to_string(),
    }
}

fn host_matches(host: &str, site: &str) -> bool {
    host == site || host.ends_with(&format!(".{site}"))
}

/// Je web na seznamu, který se automaticky otevírá v systémovém enginu?
pub fn needs_compat(host: &str) -> bool {
    COMPAT_SITES.iter().any(|s| host_matches(host, s))
}

/// Který engine má vykreslit danou adresu.
pub fn engine_for(data: &Data, url: &str) -> EngineKind {
    if !data.servo_available {
        return EngineKind::System;
    }
    if is_internal(url) {
        return EngineKind::Servo;
    }
    let lower = url.to_lowercase();
    // vlastní schémata (mailto:, file:, view-source: …) nechá na systému
    if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:")) {
        return EngineKind::System;
    }
    let host = host_of(url);
    if let Some(kind) = data
        .settings
        .site_engine
        .iter()
        .find(|(site, _)| host_matches(&host, site))
        .map(|(_, k)| *k)
    {
        return kind;
    }
    if data.settings.auto_compat && needs_compat(&host) {
        return EngineKind::System;
    }
    data.settings.default_engine
}

/// Vypadá adresa jako soubor ke stažení? (Servo zatím neumí stahovat samo → stáhneme to my)
pub fn looks_like_download(url: &str) -> bool {
    const EXT: &[&str] = &[
        "exe", "msi", "zip", "rar", "7z", "gz", "tgz", "xz", "bz2", "dmg", "pkg", "deb", "rpm",
        "appimage", "iso", "img", "apk", "jar", "bin", "torrent", "mp3", "flac", "wav", "mp4", "mkv",
        "avi", "mov", "docx", "xlsx", "pptx", "odt", "ods", "csv",
    ];
    let path = url.split(['?', '#']).next().unwrap_or("");
    let file = path.rsplit('/').next().unwrap_or("");
    match file.rsplit_once('.') {
        Some((name, ext)) if !name.is_empty() => EXT.contains(&ext.to_lowercase().as_str()),
        _ => false,
    }
}

fn js(value: &serde_json::Value) -> String {
    // bezpečné vložení do <script> (nesmí se objevit </script>)
    value.to_string().replace("</", "<\\/").replace("<!--", "<\\!--")
}

/// Nejčastěji navštěvované weby za posledních 30 dní (pro Novou kartu) – bez těch, co už jsou
/// v záložkách. V anonymním okně a v okně přes Tor nic (nová karta tam historii neukazuje).
fn top_sites(data: &Data) -> Vec<serde_json::Value> {
    if crate::store::is_private() {
        return Vec::new();
    }
    let since = crate::store::now().saturating_sub(30 * 24 * 3600);
    let marked: std::collections::HashSet<String> = data.settings.bookmarks.iter().map(|b| host_of(&b.url)).collect();
    // host → (počet návštěv, poslední návštěva)
    let mut by_host: std::collections::HashMap<String, (u32, u64)> = std::collections::HashMap::new();
    for h in &data.history {
        if h.time < since || !(h.url.starts_with("https://") || h.url.starts_with("http://")) {
            continue;
        }
        let host = host_of(&h.url);
        if host.is_empty() || marked.contains(&host) {
            continue;
        }
        let e = by_host.entry(host).or_insert((0, 0));
        e.0 += 1;
        e.1 = e.1.max(h.time);
    }
    let mut list: Vec<_> = by_host.into_iter().filter(|(_, v)| v.0 >= 2).collect();
    list.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(b.1.1.cmp(&a.1.1)));
    list.into_iter()
        .take(8)
        // název stránky bývá dlouhý („Článek – Web“) → stačí doména
        .map(|(host, _)| json!({ "url": format!("https://{host}/"), "title": host }))
        .collect()
}

/// Vygeneruje HTML interní stránky.
pub fn render(page: &str, data: &Data, total_blocked: u64, engine: EngineKind) -> String {
    match page {
        "newtab" => NEWTAB_HTML
            .replace("/*BOOKMARKS*/[]", &js(&json!(data.settings.bookmarks.iter().filter(|b| b.folder.is_empty()).take(48).collect::<Vec<_>>())))
            .replace("/*MORE*/0", &data.settings.bookmarks.len().saturating_sub(data.settings.bookmarks.iter().filter(|b| b.folder.is_empty()).take(48).count()).to_string())
            .replace("/*TOP*/[]", &js(&json!(top_sites(data))))
            .replace("/*TOTAL*/0", &total_blocked.to_string())
            .replace("/*SEARCH*/\"https://www.google.com/search?q=\"", &js(&json!(data.search_url())))
            .replace("/*ENGINE*/\"servo\"", &js(&json!(engine)))
            .replace("/*TOKEN*/\"\"", &js(&json!(api_token())))
            .replace("/*PRIVATE*/false", if crate::store::is_private() { "true" } else { "false" })
            .replace("/*TOR*/false", if crate::tor::enabled() { "true" } else { "false" })
            .replacen("/*FONTS*/", FONTS_CSS, 1),
        _ => {
            let payload = page_data(page, data, total_blocked);
            PAGES_HTML
                .replace("/*PAGE*/\"historie\"", &js(&json!(page)))
                .replace("/*DATA*/{}", &js(&payload))
                .replace("/*ENGINE*/\"servo\"", &js(&json!(engine)))
                .replace("/*TOKEN*/\"\"", &js(&json!(api_token())))
                .replace("/*PRIVATE*/false", if crate::store::is_private() { "true" } else { "false" })
            .replace("/*TOR*/false", if crate::tor::enabled() { "true" } else { "false" })
                .replacen("/*FONTS*/", FONTS_CSS, 1)
        }
    }
}

fn page_data(page: &str, data: &Data, total_blocked: u64) -> serde_json::Value {
    let s = &data.settings;
    match page {
        "historie" => {
            // nejnovější nahoře, max. 1500 záznamů na stránce
            let items: Vec<_> = data.history.iter().rev().take(1500).collect();
            json!({ "history": items })
        }
        "stazene" => {
            let items: Vec<_> = data.downloads.iter().rev().collect();
            json!({ "downloads": items, "folder": dirs::download_dir().map(|p| p.display().to_string()) })
        }
        "zalozky" => json!({
            "bookmarks": s.bookmarks,
            "bar": s.bookmarks_bar,
            "sources": crate::bookmarks::sources().iter().map(|x| x.name.clone()).collect::<Vec<_>>(),
        }),
        "stity" => {
            let mut top: Vec<_> = s.blocked_domains.iter().collect();
            top.sort_by(|a, b| b.1.cmp(a.1));
            let top: Vec<_> = top.into_iter().take(25).map(|(d, n)| json!({"domain": d, "count": n})).collect();
            json!({
                "total": total_blocked,
                "top": top,
                "disabled": s.shields_disabled,
                "lists": crate::shields::FILTER_LISTS.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
                "cookieBanners": s.cookie_banners,
            })
        }
        "hesla" => {
            let (logins, locked, master) = match &data.vault {
                Some(v) => {
                    let mut l: Vec<_> = v.logins.iter().collect();
                    l.sort_by(|a, b| a.origin.cmp(&b.origin).then(a.username.cmp(&b.username)));
                    // bez hesel – stránka si heslo vyžádá až po kliknutí (zobrazit / zkopírovat)
                    let l: Vec<_> = l.iter().map(|x| json!({ "origin": x.origin, "username": x.username })).collect();
                    (json!(l), v.is_locked(), v.has_master())
                }
                None => (json!([]), false, false),
            };
            json!({
                "logins": logins, "locked": locked, "master": master,
                "osProtected": crate::crypto::profile_key().os_protected,
                "tempKey": crate::crypto::profile_key().temporary,
                "never": s.pw_never, "store": key_store_name(),
            })
        }
        "nastaveni" => {
            let mut sites: Vec<_> = s.site_engine.iter().map(|(h, k)| json!({"host": h, "engine": k})).collect();
            sites.sort_by(|a, b| a["host"].as_str().cmp(&b["host"].as_str()));
            json!({
                "defaultEngine": s.default_engine,
                "autoCompat": s.auto_compat,
                "search": s.search,
                "sites": sites,
                "compat": COMPAT_SITES,
                "servoAvailable": data.servo_available,
                "systemEngine": system_engine_name(),
                "version": env!("CARGO_PKG_VERSION"),
                "dataDir": crate::shields::data_dir().display().to_string(),
                "autoUpdate": s.auto_update,
                "webTheme": s.web_theme,
                "restoreTabs": s.restore_tabs,
                "sleepMinutes": s.sleep_minutes,
                "preconnect": s.preconnect,
                "bangs": crate::omni::BANGS.iter().map(|b| json!([b.0, b.1])).collect::<Vec<_>>(),
                "update": crate::updater::status(),
                "updateHistory": crate::updater::history().into_iter().rev().take(30).collect::<Vec<_>>(),
                "changelog": crate::updater::changelog().into_iter().take(12).collect::<Vec<_>>(),
            })
        }
        _ => json!({}),
    }
}

pub fn key_store_name() -> &'static str {
    if cfg!(windows) {
        "Správce přihlašovacích údajů Windows"
    } else if cfg!(target_os = "macos") {
        "Klíčenka macOS"
    } else {
        "Trezor systému (GNOME Keyring / KWallet)"
    }
}

pub fn system_engine_name() -> &'static str {
    if cfg!(windows) {
        "Chromium (WebView2)"
    } else if cfg!(target_os = "macos") {
        "WebKit"
    } else {
        "WebKitGTK"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interni_adresy() {
        assert_eq!(internal_page("https://ferrox.internal/historie").as_deref(), Some("historie"));
        assert_eq!(internal_page("ferrox://localhost/stazene?x=1").as_deref(), Some("stazene"));
        assert_eq!(internal_page("http://ferrox.app/"), None);
        assert!(!is_privileged(""));
        assert!(!is_privileged("about:blank"));
        assert!(!is_privileged("https://ferrox.internal.evil.cz/hesla"));
        assert!(is_privileged("https://ferrox.internal/hesla"));
        assert_eq!(internal_page("ferrox://nastaveni").as_deref(), Some("nastaveni"));
        assert_eq!(internal_page("https://ferrox.internal/neexistuje"), None);
        assert_eq!(internal_page("https://seznam.cz/"), None);
        assert_eq!(display_url("https://ferrox.internal/stity"), "ferrox://stity");
        assert_eq!(display_url("https://ferrox.internal/newtab"), "");
    }

    #[test]
    fn smerovani_enginu() {
        let mut data = Data { servo_available: true, ..Default::default() };
        assert_eq!(engine_for(&data, "https://seznam.cz/"), EngineKind::Servo);
        assert_eq!(engine_for(&data, "https://www.youtube.com/watch?v=x"), EngineKind::System);
        assert_eq!(engine_for(&data, "https://m.youtube.com/"), EngineKind::System);
        assert_eq!(engine_for(&data, "https://notyoutube.com/"), EngineKind::Servo);
        assert_eq!(engine_for(&data, "ferrox://historie"), EngineKind::Servo);
        data.settings.site_engine.insert("seznam.cz".into(), EngineKind::System);
        assert_eq!(engine_for(&data, "https://www.seznam.cz/"), EngineKind::System);
        data.settings.site_engine.insert("youtube.com".into(), EngineKind::Servo);
        assert_eq!(engine_for(&data, "https://youtube.com/"), EngineKind::Servo);
        data.servo_available = false;
        assert_eq!(engine_for(&data, "ferrox://historie"), EngineKind::System);
    }

    #[test]
    fn stahovani() {
        assert!(looks_like_download("https://x.cz/Ferrox-Setup.exe"));
        assert!(looks_like_download("https://x.cz/a/b.zip?token=1"));
        assert!(!looks_like_download("https://x.cz/clanek.html"));
        assert!(!looks_like_download("https://x.cz/"));
        assert!(!looks_like_download("https://x.cz/.zip"));
    }

    #[test]
    fn stranky_escapuji() {
        let mut data = Data::default();
        data.settings.bookmarks.push(crate::store::Bookmark { title: "</script><b>".into(), url: "https://x.cz".into(), folder: String::new() });
        let html = render("newtab", &data, 42, EngineKind::Servo);
        assert!(!html.contains("</script><b>"));
        assert!(html.contains("const TOTAL = 42;"));
        for p in PAGES {
            let html = render(p, &data, 1, EngineKind::System);
            assert!(html.len() > 1000, "{p}");
        }
    }
}
