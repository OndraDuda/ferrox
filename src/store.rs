//! Uložená data prohlížeče: nastavení, záložky, historie, stahování.
//!
//! Všechno je v jednom `Arc<Mutex<Data>>`, protože k datům sahají i handlery `wry`
//! (vlastní protokol pro interní stránky) a vlákna, která stahují soubory.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use crate::shields::data_dir;

/// Který engine vykresluje stránku.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    /// Vlastní engine napsaný v Rustu
    Servo,
    /// Engine operačního systému (WebView2 / WebKit)
    System,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
    /// složka („Škola / Maturita“); prázdná = lišta záložek a nová karta
    #[serde(default)]
    pub folder: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// unix čas v sekundách
    pub time: u64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum DlState {
    Running,
    Done,
    Failed,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Download {
    pub id: u64,
    pub url: String,
    pub file: String,
    pub path: String,
    pub state: DlState,
    pub received: u64,
    pub total: u64,
    pub time: u64,
}

fn default_engine() -> EngineKind {
    EngineKind::Servo
}
fn default_search() -> String {
    "google".into()
}

#[derive(Serialize, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub shields_disabled: Vec<String>,
    #[serde(default)]
    pub total_blocked: u64,
    /// Kolik bylo zablokováno z jednotlivých domén (statistiky štítů).
    #[serde(default)]
    pub blocked_domains: HashMap<String, u64>,
    #[serde(default = "default_engine")]
    pub default_engine: EngineKind,
    /// Ruční volba enginu pro konkrétní weby (host → engine).
    #[serde(default)]
    pub site_engine: HashMap<String, EngineKind>,
    #[serde(default = "default_search")]
    pub search: String,
    /// Weby, které Servo zatím nezvládá, se automaticky otevřou v systémovém enginu.
    #[serde(default = "yes")]
    pub auto_compat: bool,
    /// Weby, kde se nemá nabízet uložení hesla.
    #[serde(default)]
    pub pw_never: Vec<String>,
    /// Automaticky kontrolovat a stahovat aktualizace Ferroxu.
    #[serde(default = "yes")]
    pub auto_update: bool,
    /// Štíty: skrývat lišty se souhlasem s cookies (seznam uBlock Origin „cookie notices“).
    #[serde(default)]
    pub cookie_banners: bool,
    /// Vzhled webů (`prefers-color-scheme`): "dark" nebo "light".
    #[serde(default = "default_web_theme")]
    pub web_theme: String,
    /// Při spuštění znovu otevřít karty z minula.
    #[serde(default)]
    pub restore_tabs: bool,
    /// Karty z posledního běhu (adresy v pořadí) a pořadí aktivní karty – ukládá se průběžně,
    /// takže přežije i pád nebo vypnutí počítače.
    #[serde(default)]
    pub last_tabs: Vec<String>,
    #[serde(default)]
    pub last_active: usize,
    /// Názvy karet z posledního běhu (stejné pořadí jako `last_tabs`) – karta se jménem se ukáže
    /// hned, i když se její stránka načte až po kliknutí.
    #[serde(default)]
    pub last_titles: Vec<String>,
    /// Připnuté karty (v pořadí zleva). Otevřou se při každém spuštění.
    #[serde(default)]
    pub pinned: Vec<Bookmark>,
    /// Lišta záložek pod adresním řádkem.
    #[serde(default)]
    pub bookmarks_bar: bool,
    /// Přiblížení stránek podle webu (host → násobek; 100 % se neukládá).
    #[serde(default)]
    pub zoom: HashMap<String, f64>,
    /// Po kolika minutách bez použití se karta uspí (uvolní paměť). 0 = nikdy.
    #[serde(default = "default_sleep")]
    pub sleep_minutes: u32,
    /// Připojovat se k serverům dopředu (při psaní známé adresy a najetí na odkaz).
    #[serde(default = "yes")]
    pub preconnect: bool,
}

fn default_sleep() -> u32 {
    60
}

fn default_web_theme() -> String {
    "dark".into()
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bookmarks: Vec::new(),
            shields_disabled: Vec::new(),
            total_blocked: 0,
            blocked_domains: HashMap::new(),
            default_engine: EngineKind::Servo,
            site_engine: HashMap::new(),
            search: default_search(),
            auto_compat: true,
            pw_never: Vec::new(),
            auto_update: true,
            web_theme: default_web_theme(),
            cookie_banners: false,
            restore_tabs: false,
            last_tabs: Vec::new(),
            last_active: 0,
            last_titles: Vec::new(),
            pinned: Vec::new(),
            bookmarks_bar: false,
            zoom: HashMap::new(),
            sleep_minutes: default_sleep(),
            preconnect: true,
        }
    }
}

#[derive(Default)]
pub struct Data {
    pub settings: Settings,
    pub history: Vec<HistoryEntry>,
    pub downloads: Vec<Download>,
    pub next_download: u64,
    /// Je k dispozici engine Servo? (když se nepodaří vytvořit OpenGL, jede vše přes systémový)
    pub servo_available: bool,
    /// Šifrovaný trezor hesel
    pub vault: Option<crate::passwords::Vault>,
}

pub type Store = Arc<Mutex<Data>>;

/// Anonymní okno (`--private`): nic z profilu se neukládá na disk – historie se nezapisuje,
/// nastavení, záložky, stažené a hesla zůstanou jen v paměti a po zavření okna zmizí.
static PRIVATE: AtomicBool = AtomicBool::new(false);

pub fn set_private() {
    PRIVATE.store(true, Ordering::Relaxed);
}

pub fn is_private() -> bool {
    PRIVATE.load(Ordering::Relaxed)
}

pub fn lock(store: &Store) -> MutexGuard<'_, Data> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn settings_path() -> PathBuf {
    data_dir().join("nastaveni.json")
}
fn history_path() -> PathBuf {
    data_dir().join("historie.json")
}
fn downloads_path() -> PathBuf {
    data_dir().join("stazene.json")
}

/// Kdy naposledy tenhle proces soubor četl nebo zapsal. Když se čas změní, zapsalo ho mezitím
/// jiné okno Ferroxu (karta vytažená do vlastního okna běží jako samostatný proces).
static SEEN: Mutex<Option<HashMap<PathBuf, SystemTime>>> = Mutex::new(None);

fn modified(path: &std::path::Path) -> Option<SystemTime> {
    fs::metadata(path.with_extension("bin")).and_then(|m| m.modified()).ok()
}

/// Dokončí uložení (`tmp` → `bin`) a zapamatuje si čas – najednou, ať si mezi tím hlavní vlákno
/// nemyslí, že soubor změnilo jiné okno.
fn replace_file(tmp: &std::path::Path, path: &std::path::Path) -> bool {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if fs::rename(tmp, path.with_extension("bin")).is_err() {
        return false;
    }
    if let Some(t) = modified(path) {
        seen.get_or_insert_default().insert(path.to_path_buf(), t);
    }
    true
}

fn mark_seen(path: &std::path::Path) {
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = modified(path) {
        seen.get_or_insert_default().insert(path.to_path_buf(), t);
    }
}

/// Změnilo soubor od posledního čtení / zápisu jiné okno?
fn changed_elsewhere(path: &std::path::Path) -> bool {
    let Some(now) = modified(path) else { return false };
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.as_ref().and_then(|s| s.get(path)).is_none_or(|t| *t != now)
}

/// Načte zašifrovaný soubor profilu (`*.bin`). Starý nešifrovaný `*.json` se převezme a při
/// příštím uložení smaže.
fn read_json<T: for<'de> Deserialize<'de> + Default>(path: PathBuf) -> T {
    let enc = path.with_extension("bin");
    mark_seen(&path);
    if let Ok(bytes) = fs::read(&enc) {
        match crate::crypto::open(&bytes) {
            Some(plain) => return serde_json::from_slice(&plain).unwrap_or_default(),
            None if crate::crypto::profile_key().temporary => return T::default(),
            None => {
                // klíč se ztratil (např. reset trezoru systému) – soubor odložit, nepřepsat
                eprintln!("[šifrování] {} nejde rozšifrovat, odkládám ho", enc.display());
                let _ = fs::rename(&enc, enc.with_extension("nelze-rozsifrovat"));
                return T::default();
            }
        }
    }
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Úloha pro vlákno, které zapisuje profil na disk.
enum Job {
    Write(PathBuf, zeroize::Zeroizing<Vec<u8>>),
    Flush(std::sync::mpsc::Sender<()>),
}

static WRITER: Mutex<Option<std::sync::mpsc::Sender<Job>>> = Mutex::new(None);

fn enqueue(job: Job) -> Result<(), Job> {
    let mut writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    if writer.is_none() {
        let (tx, rx) = std::sync::mpsc::channel::<Job>();
        let thread = std::thread::Builder::new().name("ukladani".into()).spawn(move || {
            while let Ok(first) = rx.recv() {
                // víc uložení stejného souboru za sebou → stačí to poslední
                let mut jobs = vec![first];
                jobs.extend(rx.try_iter());
                let mut last: Vec<(PathBuf, zeroize::Zeroizing<Vec<u8>>)> = Vec::new();
                let mut done = Vec::new();
                for job in jobs {
                    match job {
                        Job::Write(path, json) => {
                            last.retain(|(p, _)| *p != path);
                            last.push((path, json));
                        }
                        Job::Flush(tx) => done.push(tx),
                    }
                }
                for (path, json) in last {
                    write_now(&path, &json);
                }
                for tx in done {
                    let _ = tx.send(());
                }
            }
        });
        if thread.is_err() {
            return Err(job);
        }
        *writer = Some(tx);
    }
    match writer.as_ref() {
        Some(tx) => tx.send(job).map_err(|e| e.0),
        None => Err(job),
    }
}

/// Počká, až bude všechno uložené (před zavřením, otevřením dalšího okna a aktualizací).
pub fn flush() {
    if WRITER.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    if enqueue(Job::Flush(tx)).is_ok() {
        let _ = rx.recv_timeout(std::time::Duration::from_secs(10));
    }
}

/// Uloží soubor profilu zašifrovaný. Šifrování a zápis běží na vedlejším vlákně – historie se
/// ukládá po každé načtené stránce a pomalý disk (antivirus) by jinak zasekl celé okno.
fn write_json<T: Serialize>(path: PathBuf, value: &T) {
    if is_private() {
        return;
    }
    let Ok(json) = serde_json::to_vec(value) else { return };
    if let Err(Job::Write(path, json)) = enqueue(Job::Write(path, zeroize::Zeroizing::new(json))) {
        write_now(&path, &json);
    }
}

/// Zašifruje (ChaCha20-Poly1305, klíč v trezoru systému) a zapíše.
fn write_now(path: &std::path::Path, json: &[u8]) {
    let Some(data) = crate::crypto::seal(json) else { return };
    // nejdřív do dočasného souboru, ať se při pádu nerozbije původní
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, data).is_ok() && replace_file(&tmp, path) {
        // starý nešifrovaný soubor pryč
        let _ = fs::remove_file(path);
    }
}

pub fn load() -> Data {
    let mut downloads: Vec<Download> = read_json(downloads_path());
    // stahování, které běželo při zavření, se nedokončilo
    for d in &mut downloads {
        if d.state == DlState::Running {
            d.state = DlState::Failed;
        }
    }
    let next_download = downloads.iter().map(|d| d.id).max().unwrap_or(0) + 1;
    Data {
        settings: read_json(settings_path()),
        history: read_json(history_path()),
        downloads,
        next_download,
        servo_available: false,
        vault: Some(crate::passwords::Vault::open()),
    }
}

impl Data {
    pub fn save_settings(&self) {
        write_json(settings_path(), &self.settings);
    }
    pub fn save_history(&self) {
        write_json(history_path(), &self.history);
    }
    pub fn save_downloads(&self) {
        write_json(downloads_path(), &self.downloads);
    }

    /// Převezme změny, které mezitím uložilo jiné okno Ferroxu – jinak by je další uložení
    /// z tohohle okna přepsalo. Vrací `true`, když se změnilo nastavení (štíty, záložky…).
    pub fn sync(&mut self) -> bool {
        if is_private() {
            return false;
        }
        if changed_elsewhere(&history_path()) {
            self.history = read_json(history_path());
        }
        if changed_elsewhere(&downloads_path()) {
            let mut list: Vec<Download> = read_json(downloads_path());
            // průběh stahování, které běží v tomhle okně, máme čerstvější
            for d in &mut list {
                if let Some(own) = self.downloads.iter().find(|o| o.id == d.id && o.url == d.url && o.received > d.received) {
                    *d = own.clone();
                }
            }
            self.downloads = list;
            self.next_download = self.next_download.max(self.downloads.iter().map(|d| d.id).max().unwrap_or(0) + 1);
        }
        if let Some(v) = self.vault.as_mut() {
            v.sync();
        }
        if changed_elsewhere(&settings_path()) {
            self.settings = read_json(settings_path());
            return true;
        }
        false
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.settings.bookmarks.iter().any(|b| b.url == url)
    }

    /// Přidá stránku do historie (stejnou adresu za sebou neopakuje, jen aktualizuje).
    pub fn add_history(&mut self, url: &str, title: &str) {
        if is_private() {
            return;
        }
        if let Some(last) = self.history.last_mut() {
            if last.url == url {
                if !title.is_empty() {
                    last.title = title.to_string();
                }
                last.time = now();
                return;
            }
        }
        self.history.push(HistoryEntry { url: url.into(), title: title.into(), time: now() });
        const MAX: usize = 5000;
        if self.history.len() > MAX {
            let extra = self.history.len() - MAX;
            self.history.drain(..extra);
        }
    }

    /// Aktualizuje titulek posledního záznamu dané adresy (titulek často přijde až po načtení).
    pub fn update_history_title(&mut self, url: &str, title: &str) {
        if let Some(e) = self.history.iter_mut().rev().take(20).find(|e| e.url == url) {
            e.title = title.into();
        }
    }

    pub fn active_downloads(&self) -> usize {
        self.downloads.iter().filter(|d| d.state == DlState::Running).count()
    }

    /// Vyhledávání pro adresní řádek.
    pub fn search_url(&self) -> &'static str {
        match self.settings.search.as_str() {
            "duckduckgo" => "https://duckduckgo.com/?q=",
            "seznam" => "https://search.seznam.cz/?q=",
            "bing" => "https://www.bing.com/search?q=",
            _ => "https://www.google.com/search?q=",
        }
    }
}
