//! Štíty (adblock) – stejný blokovací engine jako v Brave (crate `adblock` = adblock-rust).
//!
//! * stahuje a cachuje filtrační seznamy (EasyList, EasyPrivacy, uBlock Origin vč. ročních
//!   seznamů, ochrany před malwarem a „unbreak“ oprav, CZ/SK list, Peter Lowe, volitelně cookie lišty)
//! * blokuje síťové požadavky (reklamy, trackery) – v Servu přes `servo_engine.rs`,
//!   ve WebView2 přes `win_block.rs`, ve WebKitu přes `cb_block.rs`
//! * kosmetické filtry (schovává prázdná místa po reklamách) – přes `content.js`

use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions},
    request::Request,
};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

/// Filtrační seznamy (stejné, jaké má Brave/uBlock Origin ve výchozím stavu + český seznam).
pub const FILTER_LISTS: &[(&str, &str)] = &[
    ("easylist", "https://easylist.to/easylist/easylist.txt"),
    ("easyprivacy", "https://easylist.to/easylist/easyprivacy.txt"),
    (
        "ublock-filters",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt",
    ),
    (
        "ublock-privacy",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/privacy.txt",
    ),
    // uBlock Origin rozděluje nová pravidla do ročních souborů – bez nich chybí velká část reklam
    ("ublock-2024", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2024.txt"),
    ("ublock-2025", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2025.txt"),
    ("ublock-2026", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2026.txt"),
    // podvodné a škodlivé weby (falešné výhry, malware, phishing)
    ("ublock-badware", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/badware.txt"),
    // těžba kryptoměn ve stránce (zbytečně vytěžuje procesor)
    ("ublock-resource-abuse", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/resource-abuse.txt"),
    // rychlé opravy a výjimky, které opravují weby rozbité blokováním
    ("ublock-quick-fixes", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/quick-fixes.txt"),
    ("ublock-unbreak", "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/unbreak.txt"),
    (
        "easylist-czech-slovak",
        "https://raw.githubusercontent.com/tomasko126/easylistczechandslovak/master/filters.txt",
    ),
    // volitelné (Štíty → Skrývat cookie lišty): souhlasy s cookies
    (COOKIE_LIST, "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/annoyances-cookies.txt"),
    (
        "peter-lowe",
        "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
    ),
];

/// Seznam lišt se souhlasem s cookies – použije se jen, když je to zapnuté.
pub const COOKIE_LIST: &str = "ublock-cookies";
static COOKIE_BANNERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Zapne / vypne skrývání lišt se souhlasem s cookies (po změně je potřeba `rebuild_engine`).
pub fn set_cookie_banners(on: bool) {
    COOKIE_BANNERS.store(on, Ordering::Relaxed);
}

fn list_enabled(name: &str) -> bool {
    name != COOKIE_LIST || COOKIE_BANNERS.load(Ordering::Relaxed)
}

/// Seznamy se znovu stahují, když jsou starší než 4 dny.
const MAX_AGE: Duration = Duration::from_secs(4 * 24 * 3600);

/// Malý vestavěný seznam, aby blokování fungovalo hned při úplně prvním spuštění,
/// než se stáhnou plné seznamy.
const BUILTIN_RULES: &str = r#"
||doubleclick.net^
||googlesyndication.com^
||googleadservices.com^
||google-analytics.com^
||googletagmanager.com^
||googletagservices.com^
||adservice.google.com^
||pagead2.googlesyndication.com^
||amazon-adsystem.com^
||adnxs.com^
||criteo.com^
||criteo.net^
||taboola.com^
||outbrain.com^
||scorecardresearch.com^
||quantserve.com^
||facebook.net/*/fbevents.js
||connect.facebook.net^$third-party
||hotjar.com^
||adform.net^
||rubiconproject.com^
||pubmatic.com^
||openx.net^
||casalemedia.com^
||smartadserver.com^
||ads.yahoo.com^
||advertising.com^
||moatads.com^
||2mdn.net^
||imasdk.googleapis.com^
||sklik.cz^$third-party
||ssp.seznam.cz^
||im.cz/ad/
||gemius.pl^
||hit.gemius.pl^
##.adsbygoogle
##[id^="google_ads_"]
##[id^="div-gpt-ad"]
"#;

pub fn data_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Ferrox");
    if !dir.exists() {
        // přechod ze staré verze (RustBrowser) – záložky, štíty, stažené seznamy zůstanou
        let old = base.join("RustBrowser");
        if old.is_dir() {
            let _ = fs::rename(&old, &dir);
        }
    }
    let _ = fs::create_dir_all(&dir);
    // profil (historie, hesla, cookies Serva) jen pro vlastníka
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(&dir).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
    }
    dir
}

fn lists_dir() -> PathBuf {
    let dir = data_dir().join("filtry");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Načte seznamy z disku (ty, které už jsou stažené).
pub fn load_cached_lists() -> Vec<String> {
    FILTER_LISTS
        .iter()
        .filter(|(name, _)| list_enabled(name))
        .filter_map(|(name, _)| fs::read_to_string(lists_dir().join(format!("{name}.txt"))).ok())
        .collect()
}

/// Jsou nějaké seznamy zastaralé nebo chybí?
pub fn lists_need_update() -> bool {
    FILTER_LISTS.iter().any(|(name, _)| {
        let path = lists_dir().join(format!("{name}.txt"));
        match fs::metadata(&path).and_then(|m| m.modified()) {
            Ok(modified) => SystemTime::now()
                .duration_since(modified)
                .map(|age| age > MAX_AGE)
                .unwrap_or(false),
            Err(_) => true,
        }
    })
}

/// Stáhne všechny seznamy (volá se z vedlejšího vlákna). Vrací počet úspěšně stažených.
pub fn download_lists() -> usize {
    let mut ok = 0;
    for (name, url) in FILTER_LISTS {
        let result = ureq::get(*url)
            .header("User-Agent", concat!("Ferrox/", env!("CARGO_PKG_VERSION"), " (adblock list updater)"))
            .call()
            .and_then(|mut resp| resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string());
        match result {
            Ok(text) if text.len() > 100 => {
                let _ = fs::write(lists_dir().join(format!("{name}.txt")), text);
                ok += 1;
            }
            Ok(_) => eprintln!("[štíty] seznam {name} je prázdný"),
            Err(e) => eprintln!("[štíty] nepodařilo se stáhnout {name}: {e}"),
        }
    }
    ok
}

/// Postaví blokovací engine ze seznamů (+ vestavěných pravidel).
pub fn build_engine(lists: &[String]) -> Engine {
    let mut set = FilterSet::new(false);
    set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
    for list in lists {
        set.add_filter_list(list.clone(), ParseOptions::default());
    }
    Engine::new_with_filter_set(set)
}

/// Zkompilovaný adblock engine na disku – načte se za pár milisekund místo parsování
/// statisíců pravidel (to trvá i sekundu a zdržovalo start).
fn engine_cache() -> PathBuf {
    data_dir().join(if COOKIE_BANNERS.load(Ordering::Relaxed) { "stity-engine-cookies.dat" } else { "stity-engine.dat" })
}

/// Je uložený engine novější než seznamy i než samotný Ferrox (vestavěná pravidla, verze crate)?
fn engine_cache_fresh(cache: &std::path::Path) -> bool {
    let Ok(cached) = fs::metadata(cache).and_then(|m| m.modified()) else {
        return false;
    };
    let exe = std::env::current_exe().ok().and_then(|e| fs::metadata(e).and_then(|m| m.modified()).ok());
    let lists = FILTER_LISTS
        .iter()
        .filter_map(|(name, _)| fs::metadata(lists_dir().join(format!("{name}.txt"))).and_then(|m| m.modified()).ok());
    exe.into_iter().chain(lists).all(|t| t <= cached)
}

/// Engine z mezipaměti, nebo (když je zastaralá) postavený ze seznamů a uložený pro příště.
pub fn load_engine() -> Engine {
    let cache = engine_cache();
    if engine_cache_fresh(&cache) {
        if let Ok(bytes) = fs::read(&cache) {
            let mut engine = Engine::default();
            if engine.deserialize(&bytes).is_ok() {
                return engine;
            }
        }
    }
    rebuild_engine()
}

/// Postaví engine ze stažených seznamů a uloží ho do mezipaměti.
pub fn rebuild_engine() -> Engine {
    let engine = build_engine(&load_cached_lists());
    let cache = engine_cache();
    let tmp = cache.with_extension("tmp");
    if fs::write(&tmp, engine.serialize()).is_ok() {
        let _ = fs::rename(&tmp, &cache);
    }
    engine
}

#[cfg_attr(not(windows), allow(dead_code))]
/// Linux/macOS: převede filtry na „content blocker“ pravidla pro WebKit (JSON formát Safari).
/// Brave na iOS to dělá stejně. Kosmetiku řeší `content.js`, sem jdou jen síťová pravidla.
#[cfg(not(windows))]
pub fn build_content_rules(lists: &[String]) -> Option<String> {
    use adblock::content_blocking::{CbRule, CbType};
    let mut set = FilterSet::new(true);
    set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
    for list in lists {
        set.add_filter_list(list.clone(), ParseOptions::default());
    }
    let (rules, _) = set.into_content_blocking().ok()?;
    let (exceptions, blocks): (Vec<CbRule>, Vec<CbRule>) = rules
        .into_iter()
        .filter(|r| matches!(r.action.typ, CbType::Block | CbType::IgnorePreviousRules))
        .partition(|r| matches!(r.action.typ, CbType::IgnorePreviousRules));
    // WebKit má limit 150 000 pravidel na seznam
    const MAX_RULES: usize = 140_000;
    let room = MAX_RULES.saturating_sub(exceptions.len());
    let mut out: Vec<CbRule> = blocks.into_iter().take(room).collect();
    out.extend(exceptions); // výjimky musí být až za blokujícími pravidly
    serde_json::to_string(&out).ok()
}

/// Sdílený stav štítů (žije na hlavním vlákně, proto Rc/RefCell).
pub struct Shields {
    engine: RefCell<Option<Engine>>,
    /// Engine, který se ještě načítá na vedlejším vlákně (při startu). Počká se na něj, až když je
    /// opravdu potřeba – u první webové stránky, ne u nové karty.
    loading: RefCell<Option<std::thread::JoinHandle<Engine>>>,
    /// Weby, kde má uživatel štíty vypnuté.
    pub disabled_hosts: RefCell<HashSet<String>>,
    /// Počet zablokovaných požadavků na kartě (od posledního načtení stránky).
    pub blocked_per_tab: RefCell<HashMap<u32, u32>>,
    /// Celkem zablokováno od spuštění (sdílené se stránkou Nová karta).
    pub total_blocked: Arc<AtomicU64>,
    /// Aktuální hlavní navigace karty (aby se neblokovala samotná stránka, kterou uživatel otevírá).
    pub main_nav: RefCell<HashMap<u32, String>>,
    /// Hostitel aktuální stránky v kartě.
    pub tab_host: RefCell<HashMap<u32, String>>,
    /// Výjimky z kosmetických filtrů pro aktuální stránku karty.
    pub cosmetic_exceptions: RefCell<HashMap<u32, (bool, HashSet<String>)>>,
    /// Kolik požadavků se zablokovalo z jednotlivých domén (statistiky).
    pub domains: RefCell<HashMap<String, u64>>,
    /// Něco se změnilo → překreslit lištu.
    pub dirty: Cell<bool>,
}

impl Shields {
    pub fn new(disabled_hosts: HashSet<String>, total_blocked: Arc<AtomicU64>) -> Self {
        Self {
            engine: RefCell::new(None),
            loading: RefCell::new(None),
            disabled_hosts: RefCell::new(disabled_hosts),
            blocked_per_tab: RefCell::new(HashMap::new()),
            total_blocked,
            main_nav: RefCell::new(HashMap::new()),
            tab_host: RefCell::new(HashMap::new()),
            cosmetic_exceptions: RefCell::new(HashMap::new()),
            domains: RefCell::new(HashMap::new()),
            dirty: Cell::new(false),
        }
    }

    /// Začne načítat engine na pozadí.
    pub fn load_in_background(&self) {
        match std::thread::Builder::new().name("stity".into()).spawn(load_engine) {
            Ok(thread) => *self.loading.borrow_mut() = Some(thread),
            Err(_) => self.set_engine(load_engine()),
        }
    }

    pub fn set_engine(&self, engine: Engine) {
        *self.loading.borrow_mut() = None;
        *self.engine.borrow_mut() = Some(engine);
    }

    fn engine(&self) -> std::cell::Ref<'_, Option<Engine>> {
        let loading = self.loading.borrow_mut().take();
        if let Some(thread) = loading {
            // (kdyby vlákno spadlo, postavit engine tady – bez blokování se jet nesmí)
            let engine = thread.join().unwrap_or_else(|_| rebuild_engine());
            *self.engine.borrow_mut() = Some(engine);
        }
        self.engine.borrow()
    }

    pub fn is_enabled_for_tab(&self, tab_id: u32) -> bool {
        match self.tab_host.borrow().get(&tab_id) {
            Some(host) => !self.disabled_hosts.borrow().contains(host),
            None => true,
        }
    }

    /// Má se požadavek zablokovat? (`request_type`: script, image, xmlhttprequest, …)
    pub fn should_block(&self, tab_id: u32, url: &str, source_url: &str, request_type: &str) -> bool {
        if !url.starts_with("http") || !self.is_enabled_for_tab(tab_id) {
            return false;
        }
        let engine = self.engine();
        let Some(engine) = engine.as_ref() else {
            return false;
        };
        let source = if source_url.starts_with("http") { source_url } else { url };
        let Ok(req) = Request::new(url, source, request_type, "get") else {
            return false;
        };
        let result = engine.check_network_request(&req);
        if result.should_block() {
            *self.blocked_per_tab.borrow_mut().entry(tab_id).or_insert(0) += 1;
            self.total_blocked.fetch_add(1, Ordering::Relaxed);
            *self.domains.borrow_mut().entry(host_of(url)).or_insert(0) += 1;
            self.dirty.set(true);
            true
        } else {
            false
        }
    }

    /// CSS pro skrytí reklamních prvků specifických pro danou stránku + pokročilá pravidla
    /// (procedurální filtry uBlock Origin: `:has-text()`, `:upward()`, `:style()`, `:remove()`…),
    /// která provede `content.js` (JSON z adblock-rust).
    pub fn cosmetic_css_for_url(&self, tab_id: u32, url: &str) -> Option<(String, Vec<String>)> {
        if !url.starts_with("http") || !self.is_enabled_for_tab(tab_id) {
            return None;
        }
        let engine = self.engine();
        let engine = engine.as_ref()?;
        let res = engine.url_cosmetic_resources(url);
        self.cosmetic_exceptions
            .borrow_mut()
            .insert(tab_id, (res.generichide, res.exceptions));
        let procedural: Vec<String> = res.procedural_actions.into_iter().take(500).collect();
        Some((selectors_to_css(res.hide_selectors.iter()), procedural))
    }

    /// CSS pro obecná pravidla podle tříd/id, které se na stránce objevily.
    pub fn cosmetic_css_for_classes(&self, tab_id: u32, classes: &[String], ids: &[String]) -> Option<String> {
        if !self.is_enabled_for_tab(tab_id) {
            return None;
        }
        let engine = self.engine();
        let engine = engine.as_ref()?;
        let exceptions = self.cosmetic_exceptions.borrow();
        let (generichide, exceptions) = exceptions.get(&tab_id)?;
        if *generichide {
            return None;
        }
        let selectors = engine.hidden_class_id_selectors(classes, ids, exceptions);
        if selectors.is_empty() {
            return None;
        }
        Some(selectors_to_css(selectors.iter()))
    }

    pub fn reset_tab(&self, tab_id: u32, url: &str) {
        self.blocked_per_tab.borrow_mut().insert(tab_id, 0);
        self.tab_host.borrow_mut().insert(tab_id, host_of(url));
        self.dirty.set(true);
    }

    pub fn remove_tab(&self, tab_id: u32) {
        self.blocked_per_tab.borrow_mut().remove(&tab_id);
        self.main_nav.borrow_mut().remove(&tab_id);
        self.tab_host.borrow_mut().remove(&tab_id);
        self.cosmetic_exceptions.borrow_mut().remove(&tab_id);
    }
}

/// Každý selektor jako samostatné pravidlo – jeden neplatný selektor tak nerozbije ostatní.
fn selectors_to_css<'a>(selectors: impl Iterator<Item = &'a String>) -> String {
    let mut css = String::new();
    for sel in selectors {
        if sel.contains('{') || sel.contains('}') {
            continue;
        }
        css.push_str(sel);
        css.push_str("{display:none!important}\n");
    }
    css
}

pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
    let host = if host.starts_with('[') {
        host
    } else {
        host.split(':').next().unwrap_or(host)
    };
    host.trim_start_matches("www.").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shields() -> Shields {
        let s = Shields::new(HashSet::new(), Arc::new(AtomicU64::new(0)));
        s.set_engine(build_engine(&[
            "example.com##.banner-reklama\n##.ad-slot".to_string(),
        ]));
        s.tab_host.borrow_mut().insert(1, "novinky.cz".into());
        s
    }

    #[test]
    fn blokuje_reklamy_a_trackery() {
        let s = shields();
        let src = "https://www.novinky.cz/";
        assert!(s.should_block(1, "https://securepubads.g.doubleclick.net/tag/js/gpt.js", src, "script"));
        assert!(s.should_block(1, "https://www.google-analytics.com/analytics.js", src, "script"));
        assert!(!s.should_block(1, "https://www.novinky.cz/static/app.js", src, "script"));
        assert!(!s.should_block(1, "https://cdn.jsdelivr.net/npm/vue", src, "script"));
        assert_eq!(s.blocked_per_tab.borrow()[&1], 2);
        assert_eq!(s.total_blocked.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn vypnute_stity_neblokuji() {
        let s = shields();
        s.disabled_hosts.borrow_mut().insert("novinky.cz".into());
        assert!(!s.should_block(1, "https://securepubads.g.doubleclick.net/x.js", "https://novinky.cz/", "script"));
    }

    #[test]
    fn kosmeticke_filtry() {
        let s = shields();
        let (css, _) = s.cosmetic_css_for_url(1, "https://example.com/clanek").unwrap();
        assert!(css.contains(".banner-reklama{display:none!important}"), "{css}");
        let css = s
            .cosmetic_css_for_classes(1, &["ad-slot".into(), "obsah".into()], &[])
            .unwrap();
        assert!(css.contains(".ad-slot"), "{css}");
        assert!(!css.contains("obsah"));
    }

    #[cfg(not(windows))]
    #[test]
    fn content_blocker_json() {
        let json = build_content_rules(&["@@||doubleclick.net/allowed/".into()]).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let rules = v.as_array().unwrap();
        assert!(rules.len() > 20);
        assert!(json.contains("doubleclick"));
        assert_eq!(rules.last().unwrap()["action"]["type"], "ignore-previous-rules");
    }

    #[test]
    fn hostitel() {
        assert_eq!(host_of("https://www.YouTube.com/watch?v=1"), "youtube.com");
        assert_eq!(host_of("http://localhost:3000/a"), "localhost");
    }
}
