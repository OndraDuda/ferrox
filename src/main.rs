// V release buildu na Windows nezobrazovat černé okno konzole.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! **Ferrox** – prohlížeč v Rustu s vlastním enginem.
//!
//! * okno: `tao`; lišta (karty, adresa, tlačítka) je malý webview nahoře (`ui.html`)
//! * **hlavní engine: Servo** – webový engine napsaný v Rustu, je přímo v aplikaci
//!   (`servo_engine.rs`, kreslí přes OpenGL do plochy pod lištou – `surface.rs`)
//! * **záložní engine: systémový** (WebView2 / WebKit přes `wry`) pro weby, které Servo
//!   zatím nezvládá – přepíná se automaticky nebo jedním kliknutím
//! * **Štíty** = adblock postavený na `adblock` crate (stejný engine jako Brave)
//! * historie, záložky, stahování, statistiky – interní stránky `ferrox://…` (`pages.rs`)

mod bookmarks;
#[cfg(not(windows))]
mod cb_block;
mod crypto;
mod instance;
mod omni;
mod pages;
mod passwords;
mod servo_engine;
mod shields;
mod store;
mod suggest;
mod surface;
mod tor;
mod updater;
#[cfg(windows)]
mod win_block;

use pages::{display_url, engine_for, internal_page, internal_url, is_internal, is_newtab, is_privileged};
use serde_json::{Value, json};
use servo_engine::{PendingControl, Pointer, SEvent, ServoEngine};
use shields::{Shields, host_of};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use store::{DlState, Download, EngineKind, Store, lock};
use surface::LRect;
use tao::{
    dpi::{LogicalSize, PhysicalSize},
    event::{ElementState, Event, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    keyboard::ModifiersState,
    window::{Fullscreen, Icon, ResizeDirection, Theme, Window, WindowBuilder},
};
use wry::{
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
    dpi::{LogicalPosition, LogicalSize as WryLogicalSize},
    http::{Request, Response},
};

const UI_HTML: &str = include_str!("ui.html");
const CONTENT_JS: &str = include_str!("content.js");
/// Stahování odkazů dopředu (jen Chromium ve WebView2, viz soubor).
#[cfg(windows)]
const PREFETCH_JS: &str = include_str!("prefetch.js");
const MENU_JS: &str = include_str!("menu.js");

/// Jak dlouho po startu / použití připravené stránky systémového enginu vyrobit další.
const SPARE_DELAY: Duration = Duration::from_millis(1200);
/// Má připravená stránka smysl? Na Windows trvá vytvoření stránky WebView2 stovky ms a okno na ni
/// čeká. WebKit (Linux, macOS) ji vyrobí hned a svůj proces spouští až s první adresou → jen by
/// zabírala paměť. (V ladicím sestavení zapnutá všude, ať jde vyzkoušet i na Linuxu.)
const SPARE: bool = cfg!(any(windows, debug_assertions));
/// Číslo „karty“ připravené stránky, dokud ji žádná karta nepoužívá.
const NO_TAB: u32 = u32::MAX;

/// Jak dlouho nejvýš nechat na obrazovce předchozí stránku, než má nová co ukázat.
const HOLD_MAX: Duration = Duration::from_millis(500);

/// Totéž pro systémový engine (čeká se na odpověď serveru) a pro start Ferroxu.
const HOLD_SYSTEM: Duration = Duration::from_millis(1200);

/// Výška horní lišty (karty + adresní řádek) v logických pixelech.
const UI_HEIGHT: f64 = 90.0;
/// Výška lišty záložek (když je zapnutá), přidá se pod adresní řádek.
const BOOKMARKS_HEIGHT: f64 = 36.0;

// ---------------------------------------------------------------- události

#[derive(Debug)]
pub enum UserEvent {
    /// zpráva z horní lišty
    Ui(String),
    /// zpráva ze stránky v kartě (content.js / interní stránky)
    Content(u32, String),
    /// systémový engine: začátek (true) / konec (false) načítání
    PageLoad(u32, bool, String),
    Title(u32, String),
    /// stránka chce otevřít nové okno (target=_blank, window.open)
    OpenTab(String),
    /// na pozadí se stáhly nové filtrační seznamy
    FiltersDownloaded(NewEngine),
    /// Linux/macOS: hotová content-blocker pravidla (JSON) ke zkompilování ve WebKitu
    #[cfg_attr(windows, allow(dead_code))]
    ContentRules(String),
    /// Linux/macOS: pravidla načtena (nebo vypršel čas) → můžeme otevřít první kartu
    #[cfg_attr(windows, allow(dead_code))]
    BlockerReady,
    /// Servo chce, abychom zpracovali jeho práci (`spin_event_loop`)
    ServoWake,
    /// stránka v systémovém enginu chce / už nechce celou obrazovku (video)
    HtmlFullscreen(u32, bool),
    /// zprávy ze stránky v Servu (JSON pole)
    ServoIpc(u32, String),
    /// systémový engine začal / dokončil stahování
    SysDownloadStarted(String, String),
    SysDownloadDone(String, Option<String>, bool),
    /// naše stahování (pro Servo): průběh a konec
    DlProgress(u64, u64, u64),
    DlDone(u64, bool),
    /// na pozadí se stáhla a ověřila nová verze: (verze, cesta k instalačce)
    UpdateReady(String, PathBuf),
    /// okno přes Tor: průběh připojování k síti Tor
    TorStatus(tor::Status),
    /// odkaz od dalšího spuštění Ferroxu (výchozí prohlížeč); `None` = jen ukázat okno
    External(Option<String>),
    /// karta v systémovém enginu začala / přestala hrát zvuk
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Audio(u32, bool),
}

/// Nově postavený blokovací engine (staví se na vedlejším vlákně, trvá i sekundu).
pub struct NewEngine(adblock::Engine);

impl std::fmt::Debug for NewEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NewEngine")
    }
}

/// Číslo karty, které patří stránce v systémovém enginu. Připravená stránka ho dostane, až když
/// ji nějaká karta začne používat – proto se dá změnit.
type Slot = Rc<std::cell::Cell<u32>>;

// ---------------------------------------------------------------- karty

enum View {
    Servo(servo::WebView),
    System(WebView),
    /// uspaná karta: žádná stránka v paměti, načte se až po kliknutí (engine, ve kterém byla)
    Asleep(EngineKind),
}

struct Tab {
    id: u32,
    view: View,
    title: String,
    url: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    /// kdy se naposledy načítala stránka (Servo: jak často se ptát na zprávy ze stránky)
    active_until: Instant,
    /// připnutá karta: adresa, pod kterou je uložená v nastavení
    pinned: Option<String>,
    /// kdy byla karta naposledy vidět (podle toho se uspává)
    last_used: Instant,
    /// rozepsaný formulář nebo hrající médium → neuspávat
    busy: bool,
    audio: bool,
    muted: bool,
    /// kam byla stránka odrolovaná; po probuzení se tam vrátí
    scroll_y: f64,
    restore_scroll: bool,
    /// přiblížení stránky (1.0 = 100 %)
    zoom: f64,
    /// Servo: dokument už má tělo (je co kreslit) / karta už byla někdy vidět
    parsed: bool,
    shown: bool,
    /// Servo: na cestě je nová stránka → hlídat, aby se místo staré neukázala prázdná plocha
    navigating: bool,
}

impl Tab {
    fn new(id: u32, view: View, url: &str, title: String) -> Self {
        let loading = !matches!(view, View::Asleep(_));
        Self {
            id,
            view,
            title,
            url: url.into(),
            loading,
            can_back: false,
            can_forward: false,
            active_until: Instant::now() + Duration::from_secs(20),
            pinned: None,
            last_used: Instant::now(),
            busy: false,
            audio: false,
            muted: false,
            scroll_y: 0.0,
            restore_scroll: false,
            zoom: 1.0,
            parsed: false,
            shown: false,
            navigating: false,
        }
    }

    fn asleep(&self) -> bool {
        matches!(self.view, View::Asleep(_))
    }

    fn kind(&self) -> EngineKind {
        match self.view {
            View::Servo(_) => EngineKind::Servo,
            View::System(_) => EngineKind::System,
            View::Asleep(kind) => kind,
        }
    }
}

/// Nová stránka se připravuje: na obrazovce zatím zůstává to, co tam bylo (předchozí stránka),
/// místo aby probliklo prázdné bílé okno. Pustí se, jakmile má co ukázat, nejpozději v `until`.
struct Hold {
    tab: u32,
    until: Instant,
    /// přišel nový snímek (událost od Serva)
    frame: bool,
    /// systémový engine: až se stránka ukáže, dostane klávesnici
    focus: bool,
}

struct Browser {
    window: Window,
    /// Společná datová složka systémového enginu (cookies, přihlášení, cache)
    web_context: WebContext,
    ui: WebView,
    tabs: Vec<Tab>,
    active: u32,
    next_id: u32,
    fullscreen: bool,
    /// karta, jejíž stránka si vyžádala celou obrazovku (video) – `None` = F11 nebo nic
    page_fullscreen: Option<u32>,
    shields: Rc<Shields>,
    store: Store,
    total_blocked: Arc<AtomicU64>,
    proxy: EventLoopProxy<UserEvent>,
    servo: Option<ServoEngine>,
    /// Servo: myš, klávesnice, překreslení
    mouse: (f64, f64),
    mods: ModifiersState,
    content_focused: bool,
    needs_paint: bool,
    hold: Option<Hold>,
    /// je plocha Serva vidět
    surface_shown: bool,
    /// kolikrát za sebou se obsah stránky nepodařilo rozpoznat (viz `paint`)
    blind: u8,
    pointer_queue: Rc<RefCell<Vec<Pointer>>>,
    pending: HashMap<u64, (u32, PendingControl)>,
    next_token: u64,
    last_poll: Instant,
    /// kolik dotazů na zprávy ze stránky (Servo) proběhlo od poslední aktivity – podle toho
    /// se dotazuje méně často (nečinná stránka nebudí procesor 4× za sekundu)
    idle_polls: u32,
    /// okno je aktivní (v popředí) / minimalizované – na pozadí šetříme procesor
    focused: bool,
    minimized: bool,
    /// jak často tikat animace v Servu – podle obnovovací frekvence monitoru (60 / 120 / 144 Hz…)
    frame_interval: Duration,
    /// monitor, pro který je `frame_interval` spočítaný (při přesunu okna se nepočítá znovu zbytečně)
    frame_monitor: Option<String>,
    /// heslo čekající na potvrzení uložení: (id dotazu, původ, jméno, heslo)
    pw_pending: Option<(u64, String, String, String)>,
    /// tajné číslo pro každou kartu – dostane ho jen hlavní rám stránky; `login_save` bez něj
    /// (např. z reklamního iframe) se zahodí
    login_nonce: HashMap<u32, String>,
    /// ochrana proti zahlcení dialogy (`for(;;) alert(1)`): karta → (začátek okna, počet)
    dialog_guard: HashMap<u32, (Instant, u32)>,
    /// předchozí tajné číslo karty + kdy se vyměnilo (formulář odeslaný těsně při odchodu)
    prev_nonce: HashMap<u32, (String, Instant)>,
    /// ochrana proti zahlcení zkratkami ze stránky (max. 5 za sekundu)
    key_guard: HashMap<u32, (Instant, u32)>,
    /// schránka žije po celou dobu běhu (na Linuxu bez správce schránky by se obsah po zavření ztratil)
    clipboard: RefCell<Option<arboard::Clipboard>>,
    /// poslední práce s trezorem hesel (automatické zamknutí po nečinnosti)
    vault_used: Instant,
    /// kdy jsme naposledy připomněli zamčený trezor
    vault_nag: Option<Instant>,
    /// Linux/macOS adblock pro systémový engine (WebKit content blocker)
    #[cfg(not(windows))]
    blocker: Rc<cb_block::ContentBlocker>,
    /// první stránka čeká, než se načtou pravidla adblocku
    pending_start: Option<String>,
    /// stažená a ověřená nová verze čekající na kliknutí na Aktualizovat: (verze, instalačka)
    update: Option<(String, PathBuf)>,
    /// naposledy zavřené karty (adresy) pro Ctrl+Shift+T – nejnovější na konci
    closed: Vec<String>,
    /// kdy se naposledy otevíralo anonymní okno (ochrana proti zahlcení okny)
    last_private: Option<Instant>,
    /// okno přes Tor: port místní SOCKS5 proxy a stav připojení k síti Tor
    tor_port: Option<u16>,
    tor_status: tor::Status,
    /// karty otevřené na pozadí: (ze které karty, naposledy otevřená) – kam zařadit další
    bg_after: Option<(u32, u32)>,
    /// lišta čeká na překreslení / co se do ní naposledy poslalo
    state_dirty: std::cell::Cell<bool>,
    state_sent: RefCell<String>,
    /// připravená prázdná stránka systémového enginu: (číslo karty, na kterou reaguje, stránka)
    spare: Option<(Slot, WebView)>,
    /// kdy ji (znovu) připravit
    spare_at: Option<Instant>,
    /// kdy uživatel naposledy něco dělal (myš, klávesnice)
    last_input: Instant,
    /// další okno (karta vytažená z lišty, Ctrl+N): neukládá otevřené karty, ty patří hlavnímu
    secondary: bool,
    /// lišta záložek je zapnutá (Ctrl+Shift+B)
    bookmarks_bar: bool,
    /// kdy se naposledy hledaly karty k uspání
    sleep_check: Instant,
    /// plynulé posouvání kolečkem v Servu: zbývající posun (px), kde a kdy byl poslední krok
    scroll_rem: (f64, f64),
    scroll_at: (f32, f32),
    scroll_tick: Instant,
    scroll_tab: u32,
    /// obnovení karet: naposledy uložený seznam kart a kdy se kontroloval
    session_saved: (Vec<String>, usize),
    session_check: Instant,
    /// karty k obnovení, než budou připravená pravidla adblocku (Linux/macOS)
    pending_restore: Vec<String>,
    pending_restore_active: usize,
    /// dorovnání rozvržení chvíli po změně velikosti okna (animace maximalizace / celé obrazovky
    /// mohou poslat poslední velikost dřív, než okno doopravdy doběhne)
    relayout_at: Vec<Instant>,
    /// macOS: okno je v nativní celé obrazovce (zelené tlačítko / F11)
    #[cfg(target_os = "macos")]
    native_fs: bool,
    /// macOS: první klik na prázdné místo lišty (dvojklik pozná Ferrox sám – tažení okna
    /// spolkne událost, takže stránka lišty dvojklik nevidí)
    #[cfg(target_os = "macos")]
    last_title_click: Option<Instant>,
    /// Linux: GTK kontejner, do kterého se skládají webview
    #[cfg(target_os = "linux")]
    fixed: gtk::Fixed,
    /// Linux: skutečně držené Ctrl/Shift/Alt při poslední klávese. (tao hlásí jen naposledy
    /// stisknutou z nich, takže zkratky jako Ctrl+Shift+T by ve stránce v Servu nefungovaly.)
    #[cfg(target_os = "linux")]
    key_mods: Rc<std::cell::Cell<ModifiersState>>,
    /// macOS: menu (bez něj nefunguje Cmd+C / Cmd+V)
    #[cfg(target_os = "macos")]
    _menu: muda::Menu,
}

impl Browser {
    fn top(&self) -> f64 {
        if self.fullscreen { 0.0 } else { self.ui_height() + self.frame_inset() }
    }

    /// Výška lišty prohlížeče podle toho, jestli je zapnutá lišta záložek.
    fn ui_height(&self) -> f64 {
        UI_HEIGHT + if self.bookmarks_bar { BOOKMARKS_HEIGHT } else { 0.0 }
    }

    /// Okno je bez systémového rámu. Na Linuxu necháme kolem obsahu 5px okraj, za který jde okno
    /// roztáhnout (tao ho obslouží samo; webview by jinak myš u okraje „spolkly“). Na Windows se
    /// roztahuje za neviditelný stín okna, na macOS zůstal nativní rám → bez okraje.
    fn frame_inset(&self) -> f64 {
        if cfg!(target_os = "linux") && !self.fullscreen && !self.window.is_maximized() {
            5.0
        } else {
            0.0
        }
    }

    fn scale(&self) -> f64 {
        self.window.scale_factor()
    }

    fn window_size(&self) -> (f64, f64) {
        let size = self.window.inner_size().to_logical::<f64>(self.scale());
        (size.width, size.height)
    }

    fn ui_bounds(&self) -> Rect {
        let (w, _) = self.window_size();
        let i = self.frame_inset();
        Rect {
            position: LogicalPosition::new(i, i).into(),
            size: WryLogicalSize::new((w - 2.0 * i).max(1.0), self.ui_height()).into(),
        }
    }

    fn content_rect(&self) -> LRect {
        let (w, h) = self.window_size();
        let i = if self.fullscreen { 0.0 } else { self.frame_inset() };
        let top = self.top();
        LRect { x: i, y: top, w: (w - 2.0 * i).max(1.0), h: (h - top - i).max(1.0) }
    }

    fn content_bounds(&self) -> Rect {
        let r = self.content_rect();
        Rect {
            position: LogicalPosition::new(r.x, r.y).into(),
            size: WryLogicalSize::new(r.w, r.h).into(),
        }
    }

    fn content_physical(&self) -> PhysicalSize<u32> {
        let r = self.content_rect();
        let s = self.scale();
        PhysicalSize::new((r.w * s).round().max(1.0) as u32, (r.h * s).round().max(1.0) as u32)
    }

    fn layout(&mut self) {
        let _ = self.ui.set_bounds(self.ui_bounds());
        let _ = self.ui.set_visible(!self.fullscreen);
        let bounds = self.content_bounds();
        for tab in &self.tabs {
            if let View::System(wv) = &tab.view {
                let _ = wv.set_bounds(bounds);
            }
        }
        let rect = self.content_rect();
        let size = self.content_physical();
        let scale = self.scale();
        if let Some(servo) = &self.servo {
            servo.surface.set_rect(rect, scale);
            // Velikost měnit přes WebView::resize – Servo pak zvětší plochu I přepočítá stránku.
            // (Dřív se plocha zvětšila napřed sama a Servo přepočet stránky přeskočilo, protože
            // „velikost už sedí“ → po maximalizaci / F11 zůstala stránka v původní velikosti.)
            let target = wry::dpi::PhysicalSize::new(size.width.max(1), size.height.max(1));
            let mut resized = false;
            for tab in &self.tabs {
                if let View::Servo(wv) = &tab.view {
                    wv.resize(target);
                    resized = true;
                }
            }
            if !resized {
                servo.resize(size);
            }
        }
        self.needs_paint = true;
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == self.active)
    }

    fn tab(&self, id: u32) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    fn tab_mut(&mut self, id: u32) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    /// Najde kartu podle webview Serva (pro okna otevřená stránkou).
    fn route(&self, url: &str) -> EngineKind {
        engine_for(&lock(&self.store), url)
    }

    /// Interní adresa (`ferrox://historie`) → skutečná adresa pro daný engine.
    fn real_url(url: &str, kind: EngineKind) -> String {
        match internal_page(url) {
            Some(page) => internal_url(&page, kind),
            None if url.is_empty() => internal_url("newtab", kind),
            None => url.to_string(),
        }
    }

    // ------------------------------------------------------------ vytvoření webview

    /// Stránka v systémovém enginu pro kartu `id`. Když je jedna připravená, použije se ta
    /// (vytvoření nové trvá i stovky ms), jinak se vyrobí.
    fn make_system_view(&mut self, id: u32, url: &str) -> Option<WebView> {
        // další připravit, až bude po načítání klid
        self.spare_at = Some(Instant::now() + SPARE_DELAY);
        if let Some((slot, webview)) = self.spare.take() {
            slot.set(id);
            let _ = webview.set_bounds(self.content_bounds());
            #[cfg(windows)]
            {
                use wry::WebViewExtWindows;
                let _ = webview.set_theme(self.system_theme());
            }
            #[cfg(not(windows))]
            {
                let wanted = !self.shields.disabled_hosts.borrow().contains(&host_of(url));
                self.blocker.register(id, &webview, wanted);
            }
            if webview.load_url(url).is_ok() {
                return Some(webview);
            }
            #[cfg(not(windows))]
            self.blocker.unregister(id);
        }
        let slot: Slot = Rc::new(std::cell::Cell::new(id));
        let webview = self.build_system_view(&slot, Some(url))?;
        #[cfg(not(windows))]
        {
            let wanted = !self.shields.disabled_hosts.borrow().contains(&host_of(url));
            self.blocker.register(id, &webview, wanted);
        }
        Some(webview)
    }

    /// Připraví prázdnou stránku systémového enginu do zásoby – jen když se zrovna nic neděje.
    /// Otevření YouTube, vyhledávání apod. pak začne načítat hned.
    fn prepare_spare(&mut self) {
        if self.spare_at.is_none_or(|at| Instant::now() < at) {
            return;
        }
        if !SPARE || self.spare.is_some() || self.tor_port.is_some() {
            self.spare_at = None;
            return;
        }
        // výroba na chvíli zdrží okno → ne během načítání, psaní ani posouvání stránky
        let busy = self.minimized
            || self.last_input.elapsed() < SPARE_DELAY
            || self.active_tab().is_some_and(|t| t.loading);
        if busy {
            self.spare_at = Some(Instant::now() + SPARE_DELAY);
            return;
        }
        self.spare_at = None;
        let slot: Slot = Rc::new(std::cell::Cell::new(NO_TAB));
        if let Some(webview) = self.build_system_view(&slot, None) {
            #[cfg(windows)]
            {
                use wry::{MemoryUsageLevel, WebViewExtWindows};
                let _ = webview.set_memory_usage_level(MemoryUsageLevel::Low);
            }
            self.spare = Some((slot, webview));
            startup_mark("připravená stránka systémového enginu");
        }
    }

    /// Vyrobí stránku v systémovém enginu. Bez adresy zůstane prázdná (do zásoby).
    fn build_system_view(&mut self, slot: &Slot, url: Option<&str>) -> Option<WebView> {
        let (s_ipc, s_load, s_title) = (slot.clone(), slot.clone(), slot.clone());
        let proxy = self.proxy.clone();
        let p_ipc = proxy.clone();
        let p_load = proxy.clone();
        let p_title = proxy.clone();
        let p_new = proxy.clone();
        let p_dl = proxy.clone();
        let p_dl_done = proxy.clone();
        let store = self.store.clone();
        let total = self.total_blocked.clone();
        let bounds = self.content_bounds();

        let tor_port = self.tor_port;
        #[cfg(target_os = "linux")]
        let protocol_registered = {
            self.web_context.is_custom_protocol_registered("ferrox")
        };
        let builder = WebViewBuilder::new_with_web_context(&mut self.web_context)
            .with_bounds(bounds)
            .with_visible(false)
            // klávesnici si nebere sama (karta na pozadí a stránka v zásobě by ji sebraly adresnímu
            // řádku) – dostane ji v `switch_tab` / `switch_engine`
            .with_focused(false)
            .with_devtools(true)
            // bez `with_clipboard(true)` – jinak by každá stránka mohla bez ptaní číst schránku
            // (např. heslo zkopírované z trezoru); Ctrl+C / Ctrl+V fungují i tak
            .with_hotkeys_zoom(true)
            .with_back_forward_navigation_gestures(true)
            // anonymní okno: cookies, cache a úložiště stránek jen v paměti (Windows: InPrivate,
            // macOS: nonPersistent). Linux: incognito by dal každé kartě zvlášť úložiště, takže
            // tam anonymní okno používá vlastní dočasnou složku, která se při zavření smaže.
            .with_incognito(store::is_private() && !cfg!(target_os = "linux"))
            .with_initialization_script(CONTENT_JS)
            .with_ipc_handler(move |req: Request<String>| {
                let _ = p_ipc.send_event(UserEvent::Content(s_ipc.get(), req.into_body()));
            })
            .with_on_page_load_handler(move |ev, url| {
                let started = matches!(ev, PageLoadEvent::Started);
                let _ = p_load.send_event(UserEvent::PageLoad(s_load.get(), started, url));
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::Title(s_title.get(), title));
            })
            .with_new_window_req_handler(move |url, features| {
                // Windows: vyskakovací okna s rozměry (přihlášení přes Google, Microsoft, Apple…)
                // nechat otevřít jako skutečné okno, ať funguje `window.opener`
                if cfg!(windows) && features.size.is_some() {
                    return NewWindowResponse::Allow;
                }
                let _ = p_new.send_event(UserEvent::OpenTab(url));
                NewWindowResponse::Deny
            })
            .with_download_started_handler(move |url, path| {
                // stahovat rovnou do složky Stažené soubory
                if let (Some(dir), Some(name)) = (dirs::download_dir(), path.file_name()) {
                    *path = unique_path(&dir, &name.to_string_lossy());
                }
                let _ = p_dl.send_event(UserEvent::SysDownloadStarted(url, path.display().to_string()));
                true
            })
            .with_download_completed_handler(move |url, path, ok| {
                let path = path.map(|p| p.display().to_string());
                let _ = p_dl_done.send_event(UserEvent::SysDownloadDone(url, path, ok));
            });
        let protocol = move |_id: wry::WebViewId, req: Request<Vec<u8>>| {
            // jen skutečné interní stránky a jen jako dokument (ne <img>/fetch z cizího webu –
            // na Windows jde sem vše na http://ferrox.*)
            let dest_ok = req
                .headers()
                .get("sec-fetch-dest")
                .and_then(|v| v.to_str().ok())
                .is_none_or(|d| d.eq_ignore_ascii_case("document"));
            let page = match internal_page(&req.uri().to_string()) {
                Some(p) if dest_ok => p,
                _ => {
                    return Response::builder()
                        .status(404)
                        .header("Content-Type", "text/plain; charset=utf-8")
                        .body(Cow::Borrowed(&b"Not found"[..]))
                        .unwrap();
                }
            };
            let html = pages::render(&page, &lock(&store), total.load(Ordering::Relaxed), EngineKind::System);
            Response::builder()
                .header("Content-Type", "text/html; charset=utf-8")
                .header("Cache-Control", "no-store")
                .header("X-Frame-Options", "DENY")
                .header("Content-Security-Policy", "frame-ancestors 'none'")
                .header("X-Content-Type-Options", "nosniff")
                .body(Cow::Owned(html.into_bytes()))
                .unwrap()
        };
        #[cfg(windows)]
        let builder = if lock(&self.store).settings.preconnect && !store::is_private() {
            builder.with_initialization_script_for_main_only(PREFETCH_JS, true)
        } else {
            builder
        };
        // Linux: protokol patří společnému kontextu, ne kartě – podruhé by se karta nevytvořila
        #[cfg(target_os = "linux")]
        let registered = protocol_registered;
        #[cfg(not(target_os = "linux"))]
        let registered = false;
        let builder = if registered { builder } else { builder.with_custom_protocol("ferrox".into(), protocol) };

        // macOS: WKWebView se jinak nepředstavuje jako Safari a Google pak odmítne přihlášení
        #[cfg(target_os = "macos")]
        let builder = builder.with_user_agent(
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.2 Safari/605.1.15",
        );

        // Linux/macOS: zapnout/vypnout content blocker podle toho, kam karta naviguje
        #[cfg(not(windows))]
        let builder = {
            let blocker = self.blocker.clone();
            let shields = self.shields.clone();
            let slot = slot.clone();
            builder.with_navigation_handler(move |url| {
                let host = host_of(&url);
                blocker.set_wanted(slot.get(), !shields.disabled_hosts.borrow().contains(&host));
                true
            })
        };

        // okno přes Tor: veškerý provoz karty jde přes místní SOCKS5 proxy s Torem (tor.rs).
        // macOS nastavuje proxy až na hotové kartě (viz níže), proto tam adresu načte až potom.
        let defer_url = cfg!(target_os = "macos") && tor_port.is_some();
        let builder = match url {
            Some(url) if !defer_url => builder.with_url(url),
            _ => builder,
        };
        #[cfg(windows)]
        let builder = match tor_port {
            Some(port) => {
                use wry::WebViewBuilderExtWindows;
                builder.with_additional_browser_args(tor_browser_args(port))
            }
            None => builder,
        };
        #[cfg(target_os = "linux")]
        let builder = match tor_port {
            Some(port) => builder.with_proxy_config(wry::ProxyConfig::Socks5(wry::ProxyEndpoint {
                host: "127.0.0.1".into(),
                port: port.to_string(),
            })),
            None => builder,
        };

        #[cfg(target_os = "linux")]
        let built = {
            use wry::WebViewBuilderExtUnix;
            builder.build_gtk(&self.fixed)
        };
        #[cfg(not(target_os = "linux"))]
        let built = builder.build_as_child(&self.window);

        let webview = match built {
            Ok(wv) => wv,
            Err(e) => {
                eprintln!("Nepodařilo se vytvořit kartu: {e}");
                return None;
            }
        };
        #[cfg(target_os = "macos")]
        mac_autoresize(&webview, true);
        #[cfg(target_os = "macos")]
        if let Some(port) = tor_port {
            // bez proxy by karta šla mimo Tor → takovou kartu raději vůbec neotevřít
            if !mac_tor::apply(&webview, port) {
                eprintln!("[tor] proxy pro kartu se nepodařilo nastavit");
                return None;
            }
            if let Some(url) = url {
                let _ = webview.load_url(url);
            }
        }

        // tmavý / světlý vzhled webů podle Nastavení (stejně jako v Servu)
        #[cfg(windows)]
        {
            use wry::WebViewExtWindows;
            let _ = webview.set_theme(self.system_theme());
        }
        #[cfg(windows)]
        if let Err(e) = win_block::install(&webview, self.shields.clone(), slot.clone()) {
            eprintln!("[štíty] nepodařilo se zapnout blokování: {e}");
        }
        #[cfg(windows)]
        {
            let (p, slot_audio, slot_full) = (self.proxy.clone(), slot.clone(), slot.clone());
            if let Err(e) = win_block::on_audio(&webview, move |on| {
                let _ = p.send_event(UserEvent::Audio(slot_audio.get(), on));
            }) {
                eprintln!("[zvuk] ikona zvuku nepůjde: {e}");
            }
            let p = self.proxy.clone();
            if let Err(e) = win_block::on_fullscreen(&webview, move |on| {
                let _ = p.send_event(UserEvent::HtmlFullscreen(slot_full.get(), on));
            }) {
                eprintln!("[video] celá obrazovka nepůjde: {e}");
            }
        }
        // Linux: WebKitGTK – celá obrazovka pro video řešíme sami (jinak by se zvětšilo okno,
        // ale stránka by zůstala pod lištou)
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::WebViewExt;
            use wry::WebViewExtUnix;
            let wk = webview.webview();
            let (p, s) = (self.proxy.clone(), slot.clone());
            wk.connect_enter_fullscreen(move |_| {
                let _ = p.send_event(UserEvent::HtmlFullscreen(s.get(), true));
                true
            });
            let (p, s) = (self.proxy.clone(), slot.clone());
            wk.connect_leave_fullscreen(move |_| {
                let _ = p.send_event(UserEvent::HtmlFullscreen(s.get(), false));
                true
            });
            let (p, s) = (self.proxy.clone(), slot.clone());
            wk.connect_is_playing_audio_notify(move |wk| {
                let _ = p.send_event(UserEvent::Audio(s.get(), wk.is_playing_audio()));
            });
        }
        Some(webview)
    }

    fn make_view(&mut self, id: u32, url: &str, kind: EngineKind) -> Option<View> {
        let url = Self::real_url(url, kind);
        match (kind, &self.servo) {
            (EngineKind::Servo, Some(servo)) => {
                let wv = servo.create(id, &url);
                let size = servo.size();
                wv.resize(wry::dpi::PhysicalSize::new(size.width, size.height));
                Some(View::Servo(wv))
            }
            _ => {
                let url = Self::real_url(&url, EngineKind::System);
                self.make_system_view(id, &url).map(View::System)
            }
        }
    }

    // ------------------------------------------------------------ karty

    fn new_tab(&mut self, url: &str, activate: bool) {
        let id = self.next_id;
        self.next_id += 1;
        let kind = self.route(url);
        let Some(view) = self.make_view(id, url, kind) else { return };
        self.add_tab(id, view, url, activate);
    }

    fn add_tab(&mut self, id: u32, view: View, url: &str, activate: bool) {
        self.shields.tab_host.borrow_mut().insert(id, host_of(url));
        // karta na pozadí (prostřední tlačítko / Ctrl+klik na odkaz) jde hned za aktuální kartu
        // a další za ni – v pořadí, v jakém se otevíraly (jako v Chrome)
        let at = if activate {
            self.tabs.len()
        } else {
            let after = match self.bg_after {
                Some((opener, last)) if opener == self.active => self.tabs.iter().position(|t| t.id == last),
                _ => None,
            }
            .or_else(|| self.tabs.iter().position(|t| t.id == self.active));
            self.bg_after = Some((self.active, id));
            after.map_or(self.tabs.len(), |i| i + 1)
        };
        // připnuté karty jsou vždycky první
        let at = at.max(self.pinned_count());
        let title = if is_newtab(url) { "Nová karta".into() } else { url.into() };
        self.tabs.insert(at, Tab::new(id, view, url, title));
        if activate || self.active_tab().is_none() {
            self.switch_tab(id);
            if is_newtab(url) {
                self.focus_url_bar();
            }
        } else {
            self.push_state();
        }
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned.is_some()).count()
    }

    /// Přidá uspanou kartu na konec (obnovení po spuštění): je hned vidět v liště, stránka se
    /// načte až po kliknutí. Start s 30 kartami je tak stejně rychlý jako s jednou.
    fn add_asleep(&mut self, url: &str, title: &str) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let title = match internal_page(url) {
            Some(page) => page_title(&page).to_string(),
            None if title.trim().is_empty() => host_of(url),
            None => title.to_string(),
        };
        let kind = self.route(url);
        self.shields.tab_host.borrow_mut().insert(id, host_of(url));
        self.tabs.push(Tab::new(id, View::Asleep(kind), url, title));
        id
    }

    /// Probudí uspanou kartu (načte její stránku).
    fn wake_tab(&mut self, id: u32) {
        let Some(url) = self.tab(id).filter(|t| t.asleep()).map(|t| t.url.clone()) else { return };
        let kind = self.route(&url);
        let Some(view) = self.make_view(id, &url, kind) else { return };
        if let Some(tab) = self.tab_mut(id) {
            tab.view = view;
            tab.zoom = 1.0;
            tab.loading = true;
            tab.restore_scroll = tab.scroll_y > 0.0;
            tab.shown = false;
            tab.parsed = false;
            tab.active_until = Instant::now() + Duration::from_secs(20);
        }
        let muted = self.tab(id).is_some_and(|t| t.muted);
        if muted {
            self.set_muted(id, true);
        }
    }

    /// Uspí kartu: zavře její stránku a uvolní paměť. V liště zůstane, po kliknutí se načte znovu.
    fn sleep_tab(&mut self, id: u32) -> bool {
        if id == self.active || self.tab(id).is_none_or(|t| t.asleep()) {
            return false;
        }
        self.pending.retain(|_, (tab, _)| *tab != id);
        self.login_nonce.remove(&id);
        self.prev_nonce.remove(&id);
        #[cfg(not(windows))]
        self.blocker.unregister(id);
        if let Some(tab) = self.tab_mut(id) {
            tab.view = View::Asleep(tab.kind());
            tab.loading = false;
            tab.busy = false;
            tab.audio = false;
            tab.can_back = false;
            tab.can_forward = false;
        }
        true
    }

    /// Jednou za chvíli uspí karty, které dlouho nikdo neotevřel (Nastavení → Paměť).
    fn sleep_idle_tabs(&mut self) {
        if self.sleep_check.elapsed() < Duration::from_secs(30) {
            return;
        }
        self.sleep_check = Instant::now();
        let limit = {
            let d = lock(&self.store);
            // běžící stahování patří ke kartě, zavřením stránky by se přerušilo
            if d.settings.sleep_minutes == 0 || d.active_downloads() > 0 {
                return;
            }
            Duration::from_secs(u64::from(d.settings.sleep_minutes) * 60)
        };
        let idle: Vec<u32> = self
            .tabs
            .iter()
            .filter(|t| {
                t.id != self.active
                    && !t.asleep()
                    && t.pinned.is_none()
                    && !t.loading
                    && !t.busy
                    && !t.audio
                    && t.last_used.elapsed() >= limit
            })
            .map(|t| t.id)
            .collect();
        let mut any = false;
        for id in idle {
            any |= self.sleep_tab(id);
        }
        if any {
            self.push_state();
        }
    }

    /// Ztlumí / zapne zvuk karty. Umí to systémový engine na Windows a Linuxu.
    fn set_muted(&mut self, id: u32, muted: bool) {
        let done = match self.tab(id).map(|t| &t.view) {
            #[cfg(windows)]
            Some(View::System(wv)) => win_block::set_muted(wv, muted).is_ok(),
            #[cfg(target_os = "linux")]
            Some(View::System(wv)) => {
                use webkit2gtk::WebViewExt;
                use wry::WebViewExtUnix;
                wv.webview().set_is_muted(muted);
                true
            }
            _ => false,
        };
        if let (true, Some(tab)) = (done, self.tab_mut(id)) {
            tab.muted = muted;
        }
    }

    /// Připne / odepne kartu. Připnuté jsou vlevo jako ikona a otevřou se při každém spuštění.
    fn toggle_pin(&mut self, id: u32) {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else { return };
        let count = self.pinned_count();
        let mut tab = self.tabs.remove(from);
        match tab.pinned.take() {
            Some(url) => {
                self.tabs.insert(count - 1, tab);
                if !store::is_private() {
                    lock(&self.store).settings.pinned.retain(|p| p.url != url);
                }
            }
            None => {
                let url = match internal_page(&tab.url) {
                    Some(page) => format!("ferrox://{page}"),
                    None => tab.url.clone(),
                };
                if is_newtab(&url) {
                    self.tabs.insert(from, tab);
                    self.toast("Novou kartu připnout nejde – nejdřív v ní otevři nějaký web");
                    return;
                }
                tab.pinned = Some(url.clone());
                let mut d = lock(&self.store);
                d.settings.pinned.retain(|p| p.url != url);
                d.settings.pinned.push(store::Bookmark { title: tab.title.clone(), url, folder: String::new() });
                drop(d);
                self.tabs.insert(count, tab);
            }
        }
        self.save_settings();
        self.push_state();
    }

    /// Pořadí připnutých karet v nastavení podle lišty.
    fn save_pinned_order(&mut self) {
        let order: Vec<String> = self.tabs.iter().filter_map(|t| t.pinned.clone()).collect();
        lock(&self.store)
            .settings
            .pinned
            .sort_by_key(|p| order.iter().position(|u| *u == p.url).unwrap_or(usize::MAX));
        self.save_settings();
    }

    /// Zavření karty uživatelem. Připnutou kartu omylem zavřít nejde. `false` = konec aplikace.
    fn user_close(&mut self, id: u32) -> bool {
        if self.tab(id).is_some_and(|t| t.pinned.is_some()) {
            self.toast("Karta je připnutá – odepneš ji pravým tlačítkem");
            return true;
        }
        self.close_tab(id)
    }

    /// Akce z nabídky karty (pravé tlačítko na kartě v liště).
    fn tab_action(&mut self, id: u32, action: &str) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else { return true };
        match action {
            "pin" => self.toggle_pin(id),
            "mute" => {
                let muted = self.tabs[idx].muted;
                self.set_muted(id, !muted);
                self.push_state();
            }
            "reload" => {
                if self.tabs[idx].asleep() {
                    self.wake_tab(id);
                    self.push_state();
                } else {
                    self.reload_tab(id);
                }
            }
            "sleep" => {
                if self.sleep_tab(id) {
                    self.push_state();
                }
            }
            "duplicate" => {
                self.switch_tab(id);
                return self.command("duplicate");
            }
            "window" => return self.detach_tab(id),
            "qr" => self.show_qr(id),
            "copylink" => self.copy_link(id),
            "translate" => {
                if let Some(url) = self.tab(id).filter(|t| !is_internal(&t.url)).map(|t| t.url.clone()) {
                    self.switch_tab(id);
                    let url = format!("https://translate.google.com/translate?sl=auto&tl=cs&u={}", url_encode(&url));
                    self.new_tab(&url, true);
                }
            }
            "close" => return self.user_close(id),
            "others" | "right" => {
                let ids: Vec<u32> = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(i, t)| t.id != id && t.pinned.is_none() && (action == "others" || *i > idx))
                    .map(|(_, t)| t.id)
                    .collect();
                if ids.is_empty() {
                    return true;
                }
                // nejdřív přejít na kartu, která zůstane (jinak by se při zavírání probouzely ostatní)
                if ids.contains(&self.active) {
                    self.switch_tab(id);
                }
                let n = ids.len();
                for id in ids {
                    self.close_tab(id);
                }
                self.toast(&match n {
                    1 => "Zavřena 1 karta – Ctrl+Shift+T ji vrátí".to_string(),
                    2..=4 => format!("Zavřeny {n} karty – Ctrl+Shift+T je vrátí"),
                    _ => format!("Zavřeno {n} karet – Ctrl+Shift+T je vrátí"),
                });
            }
            _ => {}
        }
        true
    }

    /// Otevře kartu ve vlastním okně (nový proces Ferroxu se stejnou adresou).
    fn detach_tab(&mut self, id: u32) -> bool {
        if self.tabs.len() < 2 {
            return true;
        }
        let Some(tab) = self.tab(id) else { return true };
        let (url, pinned) = (tab.url.clone(), tab.pinned.is_some());
        // interní stránky jako `ferrox://historie` (ne adresa konkrétního enginu)
        let url = if is_newtab(&url) {
            None
        } else if let Some(page) = internal_page(&url) {
            Some(format!("ferrox://{page}"))
        } else {
            Some(url)
        };
        match spawn_window(self.window_mode(), url.as_deref()) {
            Ok(()) if pinned => true,
            Ok(()) => self.close_tab(id),
            Err(e) => {
                eprintln!("[okno] {e}");
                self.toast("Nové okno se nepodařilo otevřít");
                true
            }
        }
    }

    /// Přepínač pro nové okno stejného typu, jako je tohle.
    fn window_mode(&self) -> &'static str {
        if self.tor_port.is_some() {
            "--tor"
        } else if store::is_private() {
            "--private"
        } else {
            "--window"
        }
    }

    /// Zobrazí aktivní kartu, ostatní schová.
    fn apply_visibility(&mut self) {
        let active = self.active;
        // stránka, která ještě nic neukázala → počkat na její první obsah
        let waiting = self.active_tab().is_some_and(|t| !t.shown && !t.asleep());
        let mut servo_active = false;
        for tab in &self.tabs {
            let visible = tab.id == active;
            match &tab.view {
                View::System(wv) => {
                    let _ = wv.set_visible(visible && !waiting);
                    // karty na pozadí: WebView2 uvolní část paměti (cache, nepotřebné bloky)
                    #[cfg(windows)]
                    {
                        use wry::{MemoryUsageLevel, WebViewExtWindows};
                        let _ = wv.set_memory_usage_level(if visible { MemoryUsageLevel::Normal } else { MemoryUsageLevel::Low });
                    }
                }
                View::Servo(wv) => {
                    if visible {
                        servo_active = true;
                        wv.show();
                        wv.set_focused(true);
                    } else {
                        wv.hide();
                        wv.set_focused(false);
                    }
                }
                View::Asleep(_) => {}
            }
        }
        self.hold = waiting.then(|| Hold {
            tab: active,
            // (když není co nechat vidět, je tmavé okno lepší než bílé – počkat o něco déle)
            until: Instant::now() + if servo_active && self.surface_shown { HOLD_MAX } else { HOLD_SYSTEM },
            frame: false,
            focus: false,
        });
        self.show_surface(if waiting && !servo_active {
            // než začne chodit stránka v systémovém enginu, zůstane vidět poslední obrázek ze Serva
            self.surface_shown
        } else {
            // (když byla plocha schovaná, je na ní něco starého → ukázat ji až s novým obsahem)
            servo_active && (self.surface_shown || !waiting)
        });
        self.needs_paint = true;
    }

    /// Stránka v systémovém enginu začala chodit (nebo to trvá moc dlouho) → ukázat ji.
    fn reveal_system(&mut self) {
        let Some(hold) = self.hold.take() else { return };
        if let Some(tab) = self.tab_mut(hold.tab) {
            tab.shown = true;
        }
        if hold.tab != self.active {
            return;
        }
        self.apply_visibility();
        if hold.focus {
            if let Some(Tab { view: View::System(wv), .. }) = self.active_tab() {
                let _ = wv.focus();
            }
        }
    }

    /// Klávesnice pro stránku v systémovém enginu – hned, nebo až se ukáže.
    fn focus_system(&mut self) {
        self.content_focused = false;
        if let Some(Tab { view: View::System(wv), .. }) = self.active_tab() {
            let _ = wv.focus();
        }
        if let Some(hold) = &mut self.hold {
            hold.focus = true;
        }
    }

    fn show_surface(&mut self, visible: bool) {
        if let Some(servo) = &self.servo {
            if self.surface_shown != visible {
                servo.surface.set_visible(visible);
                self.surface_shown = visible;
                if visible {
                    // velikost okna se mohla změnit, když byla plocha schovaná (celá obrazovka)
                    self.relayout_at.insert(0, Instant::now() + Duration::from_millis(40));
                }
            }
        }
    }

    fn switch_tab(&mut self, id: u32) {
        if !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        // video na celou obrazovku v jiné kartě → ukončit
        if self.page_fullscreen.is_some_and(|f| f != id) && self.fullscreen {
            self.toggle_fullscreen();
        }
        let previous = self.active;
        if let Some(tab) = self.tab_mut(previous) {
            tab.last_used = Instant::now();
            // Servo: ještě chvíli vyzvedávat zprávy (stránka při schování pošle, kam je odrolovaná)
            tab.active_until = tab.active_until.max(Instant::now() + Duration::from_secs(2));
        }
        self.active = id;
        self.wake_tab(id);
        self.dismiss_controls();
        self.apply_visibility();
        match self.active_tab().map(|t| t.kind()) {
            Some(EngineKind::System) => self.focus_system(),
            Some(EngineKind::Servo) => self.focus_content(),
            None => {}
        }
        self.push_state();
    }

    /// Přepne kartu na jiný engine (stejná adresa).
    fn switch_engine(&mut self, id: u32, url: &str, kind: EngineKind) {
        let Some(view) = self.make_view(id, url, kind) else { return };
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else { return };
        let old = std::mem::replace(&mut self.tabs[idx].view, view);
        #[cfg(not(windows))]
        if matches!(old, View::System(_)) {
            self.blocker.unregister(id);
            if matches!(self.tabs[idx].view, View::System(_)) {
                if let View::System(wv) = &self.tabs[idx].view {
                    let wanted = !self.shields.disabled_hosts.borrow().contains(&host_of(url));
                    self.blocker.register(id, wv, wanted);
                }
            }
        }
        drop(old);
        self.tabs[idx].url = url.to_string();
        self.tabs[idx].zoom = 1.0;
        self.tabs[idx].loading = true;
        self.tabs[idx].shown = false;
        self.tabs[idx].parsed = false;
        self.tabs[idx].can_back = false;
        self.tabs[idx].can_forward = false;
        self.pending.retain(|_, (tab, _)| *tab != id);
        if id == self.active {
            self.apply_visibility();
            match kind {
                EngineKind::System => self.focus_system(),
                EngineKind::Servo => self.focus_content(),
            }
        }
        self.push_state();
    }

    /// Vrací `false`, když byla zavřena poslední karta (→ konec aplikace).
    fn close_tab(&mut self, id: u32) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == id) else {
            return true;
        };
        self.pending.retain(|_, (tab, _)| *tab != id);
        self.login_nonce.remove(&id);
        self.dialog_guard.remove(&id);
        self.prev_nonce.remove(&id);
        self.key_guard.remove(&id);
        let url = self.tabs[idx].url.clone();
        if !url.is_empty() && !is_newtab(&url) {
            self.closed.retain(|u| u != &url);
            self.closed.push(url);
            if self.closed.len() > 25 {
                self.closed.remove(0);
            }
        }
        if self.tabs.len() == 1 {
            // poslední karta → okno se zavře; ať se obnoví to, co bylo otevřené
            self.save_settings();
        }
        self.tabs.remove(idx); // drop WebView = zavření
        self.shields.remove_tab(id);
        #[cfg(not(windows))]
        self.blocker.unregister(id);
        if self.tabs.is_empty() {
            return false;
        }
        if self.active == id {
            let next = self.tabs[idx.min(self.tabs.len() - 1)].id;
            self.switch_tab(next);
        } else {
            self.push_state();
        }
        true
    }

    fn cycle_tab(&mut self, dir: i32) {
        let Some(idx) = self.tabs.iter().position(|t| t.id == self.active) else {
            return;
        };
        let len = self.tabs.len() as i32;
        let next = ((idx as i32 + dir).rem_euclid(len)) as usize;
        let id = self.tabs[next].id;
        self.switch_tab(id);
    }

    /// Ctrl+1 … Ctrl+8 = karta podle pořadí, Ctrl+9 = poslední karta.
    fn select_tab_number(&mut self, n: usize) {
        if self.tabs.is_empty() || n == 0 {
            return;
        }
        let idx = if n >= 9 { self.tabs.len() - 1 } else { n - 1 };
        if let Some(id) = self.tabs.get(idx).map(|t| t.id) {
            self.switch_tab(id);
        }
    }

    /// Ctrl+Shift+T – znovu otevře naposledy zavřenou kartu.
    fn reopen_closed_tab(&mut self) {
        match self.closed.pop() {
            Some(url) => self.new_tab(&url, true),
            None => self.toast("Žádná zavřená karta k obnovení"),
        }
    }

    /// Nové anonymní okno = další proces Ferroxu s `--private` (vlastní okno, data jen v paměti).
    /// `tor` = okno přes Tor (`--tor`, viz `tor.rs`).
    fn open_private_window(&mut self, tor: bool) {
        if self.last_private.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        if tor && !tor_supported() {
            self.toast("Okno přes Tor potřebuje macOS 14 nebo novější");
            return;
        }
        self.last_private = Some(Instant::now());
        match spawn_private_window(tor) {
            Ok(()) => {
                if tor {
                    self.toast("Otevírám okno přes Tor…");
                }
            }
            Err(e) => {
                eprintln!("[anonymní okno] {e}");
                self.toast(if tor { "Okno přes Tor se nepodařilo otevřít" } else { "Anonymní okno se nepodařilo otevřít" });
            }
        }
    }

    fn focus_url_bar(&mut self) {
        self.content_focused = false;
        if let Some(hold) = &mut self.hold {
            hold.focus = false;
        }
        let _ = self.ui.focus();
        let _ = self.ui.evaluate_script("window.rb && rb.focusUrl()");
    }

    /// Klávesnice patří stránce v Servu.
    fn focus_content(&mut self) {
        self.content_focused = true;
        let _ = self.ui.focus_parent();
        #[cfg(target_os = "linux")]
        if let Some(servo) = &self.servo {
            use gtk::prelude::*;
            servo.surface.area.grab_focus();
        }
    }

    fn toast(&self, msg: &str) {
        let arg = serde_json::to_string(msg).unwrap_or_default();
        let _ = self.ui.evaluate_script(&format!("window.rb && rb.toast({arg})"));
    }

    // ------------------------------------------------------------ stav lišty

    /// Lištu je potřeba překreslit. (Jedno načtení stránky změní stav i dvacetkrát – pošle se
    /// jednou na konci průchodu smyčkou, viz `render_state`.)
    fn push_state(&self) {
        self.state_dirty.set(true);
    }

    fn render_state(&self) {
        if !self.state_dirty.replace(false) {
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let host = host_of(&tab.url);
        let internal = is_internal(&tab.url);
        let shields_on = !self.shields.disabled_hosts.borrow().contains(&host);
        let blocked = self.shields.blocked_per_tab.borrow().get(&tab.id).copied().unwrap_or(0);
        let (bookmarked, downloads, servo_available) = {
            let d = lock(&self.store);
            (d.is_bookmarked(&tab.url), d.active_downloads(), d.servo_available)
        };
        // počet zablokovaných zná Servo všude, systémový engine jen na Windows
        let count_known = tab.kind() == EngineKind::Servo || cfg!(windows);

        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                json!({
                    "id": t.id,
                    "title": t.title,
                    "host": if is_internal(&t.url) { String::new() } else { host_of(&t.url) },
                    "loading": t.loading,
                    "active": t.id == self.active,
                    "engine": t.kind(),
                    "pinned": t.pinned.is_some(),
                    "asleep": t.asleep(),
                    "audio": t.audio,
                    "muted": t.muted,
                    "canMute": cfg!(not(target_os = "macos")) && matches!(t.view, View::System(_)),
                })
            })
            .collect();

        let (can_back, can_forward) = match &tab.view {
            View::System(wv) => (wv.can_go_back().unwrap_or(false), wv.can_go_forward().unwrap_or(false)),
            View::Servo(_) | View::Asleep(_) => (tab.can_back, tab.can_forward),
        };

        let state = json!({
            "tabs": tabs,
            "url": display_url(&tab.url),
            "internal": internal,
            "title": tab.title,
            "secure": tab.url.starts_with("https://") && !internal,
            "canBack": can_back,
            "canForward": can_forward,
            "shieldsOn": shields_on,
            "blocked": if count_known { json!(blocked) } else { Value::Null },
            "bookmarked": bookmarked,
            "zoom": (tab.zoom * 100.0).round(),
            "engine": tab.kind(),
            "systemEngine": pages::system_engine_name(),
            "platform": if cfg!(target_os = "macos") { "mac" } else if cfg!(windows) { "windows" } else { "linux" },
            "maximized": self.window.is_maximized(),
            "canSwitch": servo_available && !internal,
            "downloads": downloads,
            "update": self.update.as_ref().map(|(v, _)| v.clone()),
            "private": store::is_private(),
            "tor": self.tor_port.map(|_| json!({
                "percent": self.tor_status.percent,
                "ready": self.tor_status.ready,
                "problem": self.tor_status.problem,
            })),
        });
        let script = format!("window.rb && rb.render({state})");
        if *self.state_sent.borrow() == script {
            return;
        }
        let _ = self.ui.evaluate_script(&script);
        *self.state_sent.borrow_mut() = script;
        let suffix = if self.tor_port.is_some() {
            "Ferrox (Tor)"
        } else if store::is_private() {
            "Ferrox (anonymní okno)"
        } else {
            "Ferrox"
        };
        self.window.set_title(&format!("{} – {suffix}", tab.title));
    }

    /// Uloží nastavení (stav štítů se drží v `Shields`, zbytek ve `store`).
    fn save_settings(&self) {
        let session = self.session_snapshot();
        let mut d = lock(&self.store);
        // (po zavření poslední karty zůstane seznam z doby před zavřením)
        if !session.0.is_empty() && !self.secondary {
            d.settings.last_active = session.1;
            d.settings.last_tabs = session.0;
            d.settings.last_titles = self.session_tabs().map(|t| t.title.clone()).collect();
        }
        d.settings.shields_disabled = self.shields.disabled_hosts.borrow().iter().cloned().collect();
        d.settings.total_blocked = self.total_blocked.load(Ordering::Relaxed);
        d.settings.blocked_domains = self.shields.domains.borrow().clone();
        d.save_settings();
    }

    /// Karty, které se ukládají pro obnovení (připnuté mají vlastní seznam v nastavení).
    fn session_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().filter(|t| !t.url.is_empty() && t.pinned.is_none())
    }

    /// Jiné okno Ferroxu mezitím něco uložilo → převzít to (historie, záložky, hesla, štíty).
    fn sync_data(&mut self) {
        let (total, disabled) = {
            let mut d = lock(&self.store);
            if !d.sync() {
                return;
            }
            (d.settings.total_blocked, d.settings.shields_disabled.clone())
        };
        self.total_blocked.fetch_max(total, Ordering::Relaxed);
        *self.shields.disabled_hosts.borrow_mut() = disabled.into_iter().collect();
        let bar = lock(&self.store).settings.bookmarks_bar;
        if self.bookmarks_bar != bar {
            self.bookmarks_bar = bar;
            self.layout();
        }
        self.push_bookmarks();
        self.push_state();
    }

    /// Karty pro obnovení po spuštění: adresy v pořadí + pořadí aktivní karty.
    fn session_snapshot(&self) -> (Vec<String>, usize) {
        let mut urls = Vec::new();
        let mut active = 0;
        for t in self.session_tabs() {
            if t.id == self.active {
                active = urls.len();
            }
            urls.push(t.url.clone());
        }
        (urls, active)
    }

    /// Průběžné ukládání otevřených karet (každých pár sekund, jen když se něco změnilo).
    fn autosave_session(&mut self) {
        if store::is_private() || self.secondary || self.session_check.elapsed() < Duration::from_secs(4) {
            return;
        }
        self.session_check = Instant::now();
        // (při zavření okna se karty uloží vždy; průběžně jen se zapnutým obnovením)
        if !lock(&self.store).settings.restore_tabs {
            return;
        }
        let snap = self.session_snapshot();
        if snap.0.is_empty() || snap == self.session_saved {
            return;
        }
        self.session_saved = snap;
        self.sync_data();
        self.save_settings();
    }

    /// Otevře karty z minula (Nastavení → Při spuštění). Načte se jen ta, která byla aktivní,
    /// ostatní čekají uspané. Vrací false, když nebylo co obnovit.
    fn restore_session(&mut self, urls: Vec<String>, active: usize) -> bool {
        if urls.is_empty() {
            return false;
        }
        let titles = lock(&self.store).settings.last_titles.clone();
        let mut ids = Vec::new();
        for (i, url) in urls.iter().enumerate().take(200) {
            ids.push(self.add_asleep(url, titles.get(i).map_or("", String::as_str)));
        }
        if let Some(&id) = ids.get(active).or(ids.last()) {
            self.switch_tab(id);
        }
        true
    }

    /// Připnuté karty z nastavení (uspané, vlevo).
    fn open_pinned(&mut self) {
        let list = lock(&self.store).settings.pinned.clone();
        for p in list {
            let id = self.add_asleep(&p.url, &p.title);
            if let Some(tab) = self.tab_mut(id) {
                tab.pinned = Some(p.url);
            }
        }
    }

    // ------------------------------------------------------------ akce

    fn navigate(&mut self, input: &str) {
        let url = match omni::bang(input, url_encode) {
            Some(url) => url,
            None => resolve_input(input, lock(&self.store).search_url()),
        };
        self.load_in_active(&url);
    }

    /// Načte adresu v aktivní kartě – případně přepne engine.
    fn load_in_active(&mut self, url: &str) {
        let Some(tab) = self.active_tab() else { return };
        let (id, current) = (tab.id, tab.kind());
        let wanted = self.route(url);
        if wanted != current {
            self.switch_engine(id, url, wanted);
            return;
        }
        let real = Self::real_url(url, current);
        if let Some(tab) = self.active_tab() {
            match &tab.view {
                View::System(wv) => {
                    let _ = wv.load_url(&real);
                    let _ = wv.focus();
                }
                View::Servo(wv) => {
                    if let Ok(u) = url::Url::parse(&real) {
                        wv.load(u);
                    }
                }
                View::Asleep(_) => {}
            }
        }
        if current == EngineKind::Servo {
            self.focus_content();
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        if is_internal(&tab.url) {
            return;
        }
        let (url, title) = (tab.url.clone(), tab.title.clone());
        {
            let mut d = lock(&self.store);
            let b = &mut d.settings.bookmarks;
            if let Some(pos) = b.iter().position(|b| b.url == url) {
                b.remove(pos);
            } else {
                b.push(store::Bookmark { title, url, folder: String::new() });
            }
        }
        self.save_settings();
        self.push_state();
        self.push_bookmarks();
    }

    /// Pošle záložky liště záložek (jen když je zapnutá).
    fn push_bookmarks(&self) {
        let data = if self.bookmarks_bar { json!(lock(&self.store).settings.bookmarks) } else { Value::Null };
        let _ = self.ui.evaluate_script(&format!("window.rb && rb.bookmarks({data})"));
    }

    fn show_bookmarks_bar(&mut self, on: bool) {
        if self.bookmarks_bar != on {
            self.bookmarks_bar = on;
            lock(&self.store).settings.bookmarks_bar = on;
            self.save_settings();
            self.layout();
        }
        self.push_bookmarks();
    }

    /// Převezme záložky z jiného prohlížeče nebo souboru a ukáže výsledek.
    fn import_bookmarks(&mut self, list: Option<Vec<store::Bookmark>>) {
        let Some(list) = list else {
            self.toast("Záložky se nepodařilo načíst");
            return;
        };
        let total = list.len();
        let added = bookmarks::merge(&mut lock(&self.store).settings.bookmarks, list);
        self.save_settings();
        self.toast(&match (total, added) {
            (0, _) => "V souboru nejsou žádné záložky".to_string(),
            (_, 0) => "Všechny tyhle záložky už tu máš".to_string(),
            _ => format!("Přidáno záložek: {added}"),
        });
        if added > 0 {
            self.show_bookmarks_bar(true);
        }
        self.reload_active();
    }

    fn reload_active(&self) {
        self.reload_tab(self.active);
    }

    fn reload_tab(&self, id: u32) {
        if let Some(tab) = self.tab(id) {
            match &tab.view {
                View::System(wv) => {
                    let _ = wv.reload();
                }
                View::Servo(wv) => wv.reload(),
                View::Asleep(_) => {}
            }
        }
    }

    fn toggle_shields(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let host = host_of(&tab.url);
        if host.is_empty() || is_internal(&tab.url) {
            return;
        }
        let enabled = {
            let mut disabled = self.shields.disabled_hosts.borrow_mut();
            if !disabled.remove(&host) {
                disabled.insert(host);
                false
            } else {
                true
            }
        };
        #[cfg(not(windows))]
        self.blocker.set_wanted(tab.id, enabled);
        #[cfg(windows)]
        let _ = enabled;
        self.save_settings();
        self.reload_active();
        self.push_state();
    }

    /// Přepne engine pro aktuální web (a zapamatuje si to).
    fn toggle_engine(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        if is_internal(&tab.url) || !lock(&self.store).servo_available {
            return;
        }
        let (id, url, current) = (tab.id, tab.url.clone(), tab.kind());
        let host = host_of(&url);
        let new = match current {
            EngineKind::Servo => EngineKind::System,
            EngineKind::System => EngineKind::Servo,
        };
        if !host.is_empty() {
            lock(&self.store).settings.site_engine.insert(host.clone(), new);
            self.save_settings();
        }
        self.switch_engine(id, &url, new);
        self.toast(&match new {
            EngineKind::Servo => format!("{host} teď běží ve vlastním enginu Servo"),
            EngineKind::System => format!("{host} teď běží v systémovém enginu ({})", pages::system_engine_name()),
        });
    }

    fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        self.window
            .set_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        // uživatel celou obrazovku zrušil (F11 / tlačítko) → ať o tom ví i video ve stránce
        if !self.fullscreen {
            if let Some(id) = self.page_fullscreen.take() {
                self.eval_in_tab(id, "document.fullscreenElement && document.exitFullscreen().catch(()=>{})");
            }
        }
        self.layout();
    }

    /// Stránka (video) chce celou obrazovku / ukončila ji.
    fn page_fullscreen(&mut self, id: u32, on: bool) {
        if on {
            if id != self.active {
                self.eval_in_tab(id, "document.fullscreenElement && document.exitFullscreen().catch(()=>{})");
                return;
            }
            if !self.fullscreen {
                self.toggle_fullscreen();
            }
            self.page_fullscreen = Some(id);
            // fokus do stránky, ať funguje mezerník / Esc / šipky přehrávače
            if let Some(Tab { view: View::System(wv), .. }) = self.active_tab() {
                let _ = wv.focus();
            }
        } else if self.page_fullscreen == Some(id) {
            self.page_fullscreen = None;
            if self.fullscreen {
                self.toggle_fullscreen();
            }
        }
    }

    fn open_page(&mut self, page: &str) {
        let url = format!("ferrox://{page}");
        // už otevřená? → přepnout na ni
        if let Some(id) = self
            .tabs
            .iter()
            .find(|t| internal_page(&t.url).as_deref() == Some(page))
            .map(|t| t.id)
        {
            self.switch_tab(id);
            self.reload_active();
            return;
        }
        match self.active_tab() {
            Some(t) if is_newtab(&t.url) => self.load_in_active(&url),
            _ => self.new_tab(&url, true),
        }
    }

    /// Přiblíží / oddálí aktivní stránku (`None` = zpět na 100 %) a zapamatuje si to pro její web.
    fn zoom(&mut self, up: Option<bool>) {
        let Some(tab) = self.active_tab() else { return };
        let (id, host) = (tab.id, if is_internal(&tab.url) { String::new() } else { host_of(&tab.url) });
        let z = up.map_or(1.0, |up| omni::zoom_step(tab.zoom, up));
        self.set_zoom(id, z);
        if !host.is_empty() {
            {
                let zooms = &mut lock(&self.store).settings.zoom;
                if z == 1.0 {
                    zooms.remove(&host);
                } else {
                    zooms.insert(host.clone(), z);
                }
            }
            self.save_settings();
            // ostatní karty stejného webu hned taky
            let same: Vec<u32> = self.tabs.iter().filter(|t| t.id != id && host_of(&t.url) == host).map(|t| t.id).collect();
            for id in same {
                self.set_zoom(id, z);
            }
        }
        self.push_state();
    }

    fn set_zoom(&mut self, id: u32, z: f64) {
        let Some(tab) = self.tab_mut(id) else { return };
        match &tab.view {
            View::System(wv) => {
                let _ = wv.zoom(z);
            }
            View::Servo(wv) => wv.set_page_zoom(z as f32),
            // použije se po probuzení
            View::Asleep(_) => return,
        }
        tab.zoom = z;
        self.needs_paint = true;
    }

    /// Karta přešla na jiný web → použít přiblížení zapamatované pro něj.
    fn apply_site_zoom(&mut self, id: u32) {
        let Some(tab) = self.tab(id) else { return };
        let want = if is_internal(&tab.url) {
            1.0
        } else {
            lock(&self.store).settings.zoom.get(&host_of(&tab.url)).copied().unwrap_or(1.0)
        };
        if (tab.zoom - want).abs() > 0.001 {
            self.set_zoom(id, want);
        }
    }

    /// Zkopíruje adresu stránky bez sledovacích parametrů (utm_…, fbclid, si…).
    fn copy_link(&mut self, id: u32) {
        let Some(url) = self.tab(id).filter(|t| !is_internal(&t.url)).map(|t| t.url.clone()) else { return };
        let clean = omni::clean_url(&url);
        let ok = {
            let mut cb = self.clipboard.borrow_mut();
            if cb.is_none() {
                *cb = arboard::Clipboard::new().ok();
            }
            cb.as_mut().is_some_and(|c| c.set_text(clean.clone()).is_ok())
        };
        self.toast(match (ok, clean == url) {
            (false, _) => "Odkaz se nepodařilo zkopírovat",
            (true, true) => "Odkaz zkopírován",
            (true, false) => "Odkaz zkopírován bez sledovacích parametrů",
        });
    }

    /// Ukáže přes stránku QR kód s její adresou (namířit mobil → otevře se v něm).
    fn show_qr(&mut self, id: u32) {
        self.switch_tab(id);
        let Some(url) = self.tab(id).filter(|t| !is_internal(&t.url)).map(|t| omni::clean_url(&t.url)) else { return };
        let Some((size, path)) = omni::qr_path(&url) else {
            self.toast("Adresa je na QR kód moc dlouhá");
            return;
        };
        self.focus_content();
        let arg = json!({ "size": size, "path": path, "url": url });
        self.eval_in_tab(id, &format!("window.__ferroxQr && window.__ferroxQr({arg})"));
    }

    /// Společné příkazy (tlačítka i klávesové zkratky). Vrací `false` = ukončit aplikaci.
    fn command(&mut self, cmd: &str) -> bool {
        match cmd {
            "newtab" => self.new_tab("ferrox://newtab", true),
            "closetab" => return self.user_close(self.active),
            "window" => {
                if self.last_private.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                    return true;
                }
                self.last_private = Some(Instant::now());
                if let Err(e) = spawn_window(self.window_mode(), None) {
                    eprintln!("[okno] {e}");
                    self.toast("Nové okno se nepodařilo otevřít");
                }
            }
            "nexttab" => self.cycle_tab(1),
            "prevtab" => self.cycle_tab(-1),
            "reopentab" => self.reopen_closed_tab(),
            "private" => self.open_private_window(false),
            "tor" => self.open_private_window(true),
            // hledání na stránce – lišta žije ve stránce (content.js), tady ji jen otevřeme
            "find" | "findnext" | "findprev" => {
                let f = match cmd {
                    "find" => "open",
                    "findnext" => "next",
                    _ => "prev",
                };
                self.focus_content();
                if let Some(Tab { view: View::System(wv), .. }) = self.active_tab() {
                    let _ = wv.focus();
                }
                self.eval_in_tab(self.active, &format!("window.__ferroxFind && window.__ferroxFind.{f}()"));
            }
            c if c.len() == 4 && c.starts_with("tab") && c.as_bytes()[3].is_ascii_digit() => {
                self.select_tab_number((c.as_bytes()[3] - b'0') as usize)
            }
            "focusurl" => self.focus_url_bar(),
            "uifocus" => {
                self.content_focused = false;
                if let Some(hold) = &mut self.hold {
                    hold.focus = false;
                }
            }
            "back" => {
                if let Some(t) = self.active_tab() {
                    match &t.view {
                        View::System(wv) => {
                            let _ = wv.go_back();
                        }
                        View::Servo(wv) => {
                            wv.go_back(1);
                        }
                        View::Asleep(_) => {}
                    }
                }
            }
            "forward" => {
                if let Some(t) = self.active_tab() {
                    match &t.view {
                        View::System(wv) => {
                            let _ = wv.go_forward();
                        }
                        View::Servo(wv) => {
                            wv.go_forward(1);
                        }
                        View::Asleep(_) => {}
                    }
                }
            }
            "reload" => self.reload_active(),
            "home" => self.load_in_active("ferrox://newtab"),
            "bookmark" => self.toggle_bookmark(),
            "shields" => self.toggle_shields(),
            "engine" => self.toggle_engine(),
            "fullscreen" => self.toggle_fullscreen(),
            "history" => self.open_page("historie"),
            "downloads" => self.open_page("stazene"),
            "settings" => self.open_page("nastaveni"),
            "passwords" => self.open_page("hesla"),
            "bookmarks" => self.open_page("zalozky"),
            "bookmarksbar" => self.show_bookmarks_bar(!self.bookmarks_bar),
            "stats" => self.open_page("stity"),
            "zoomin" => self.zoom(Some(true)),
            "zoomout" => self.zoom(Some(false)),
            "zoomreset" => self.zoom(None),
            "copylink" => self.copy_link(self.active),
            // čtečka – žije ve stránce (content.js), tady ji jen přepneme
            "reader" => {
                self.focus_content();
                if let Some(Tab { view: View::System(wv), .. }) = self.active_tab() {
                    let _ = wv.focus();
                }
                self.eval_in_tab(self.active, "window.__ferroxReader && window.__ferroxReader.toggle()");
            }
            // zdvojit kartu (prostřední tlačítko na Obnovit) – nová karta hned vedle
            "duplicate" => {
                let url = self.active_tab().map(|t| t.url.clone()).unwrap_or_default();
                if !url.is_empty() && !is_newtab(&url) {
                    let url = internal_page(&url).map_or(url, |p| format!("ferrox://{p}"));
                    let id = self.next_id;
                    self.new_tab(&url, false);
                    if self.tab(id).is_some() {
                        self.switch_tab(id);
                    }
                }
            }
            "print" => match self.active_tab().map(|t| &t.view) {
                Some(View::System(wv)) => {
                    let _ = wv.print();
                }
                Some(View::Servo(_)) => self.toast("Tisk zatím umí jen systémový engine – přepni kartu na něj (ikona vedle adresy)"),
                Some(View::Asleep(_)) | None => {}
            },
            "devtools" => match self.active_tab() {
                Some(Tab { view: View::System(wv), .. }) => wv.open_devtools(),
                _ => self.toast("Vývojářské nástroje jsou dostupné v systémovém enginu (tlačítko enginu vedle adresy)"),
            },
            _ => {}
        }
        true
    }

    // ------------------------------------------------------------ zprávy ze stránek

    /// Zpráva ze stránky v kartě (stejná pro oba enginy). Vrací `false` = ukončit aplikaci.
    fn content_message(&mut self, id: u32, body: &str) -> bool {
        let Ok(msg) = serde_json::from_str::<Value>(body) else {
            return true;
        };
        let Some(tab) = self.tab(id) else { return true };
        let tab_url = tab.url.clone();
        match msg["t"].as_str().unwrap_or("") {
            "key" => {
                // zkratky ze stránky beru jen z aktivní karty a jen ty, které posílá content.js
                // (stránka si tak nemůže sama zapnout celou obrazovku, vypnout štíty apod.)
                const PAGE_KEYS: &[&str] = &[
                    "newtab", "closetab", "back", "forward", "focusurl", "reload", "prevtab", "nexttab",
                    "home", "fullscreen", "devtools", "reopentab", "private", "tor", "window", "print", "reader",
                    "bookmark", "history", "downloads", "zoomin", "zoomout", "zoomreset", "copylink", "bookmarksbar",
                    "tab1", "tab2", "tab3", "tab4", "tab5", "tab6", "tab7", "tab8", "tab9",
                ];
                let k = msg["k"].as_str().unwrap_or("");
                if id != self.active || !PAGE_KEYS.contains(&k) {
                    return true;
                }
                // max. 5 zkratek za sekundu (stránka by jinak mohla otevírat karty ve smyčce)
                let now = Instant::now();
                let g = self.key_guard.entry(id).or_insert((now, 0));
                if g.0.elapsed() > Duration::from_secs(1) {
                    *g = (now, 0);
                }
                g.1 += 1;
                if g.1 > 5 {
                    return true;
                }
                return self.command(k);
            }
            // prostřední tlačítko / Ctrl+klik na odkaz → nová karta na pozadí
            "opentab" => {
                let url = msg["url"].as_str().unwrap_or("");
                let web = url.starts_with("https://") || url.starts_with("http://");
                if id != self.active || !web || url.len() > 8192 {
                    return true;
                }
                // stejný limit jako zkratky: max. 5 za sekundu
                let now = Instant::now();
                let g = self.key_guard.entry(id).or_insert((now, 0));
                if g.0.elapsed() > Duration::from_secs(1) {
                    *g = (now, 0);
                }
                g.1 += 1;
                if g.1 <= 5 {
                    let url = url.to_string();
                    self.new_tab(&url, msg["bg"].as_bool() == Some(false));
                }
                return true;
            }
            // rozepsaný formulář / hrající médium → kartu neuspávat
            "busy" => {
                let on = msg["on"].as_bool().unwrap_or(false);
                if let Some(tab) = self.tab_mut(id) {
                    tab.busy = on;
                }
            }
            // stránka se schovala: kam je odrolovaná (po probuzení se tam karta vrátí)
            "scroll" => {
                let y = msg["y"].as_f64().filter(|y| y.is_finite() && *y >= 0.0).unwrap_or(0.0);
                if let Some(tab) = self.tab_mut(id) {
                    tab.scroll_y = y;
                }
            }
            // stránka v Servu nefunguje (chybí jí funkce prohlížeče / zůstala prázdná) → systémový engine
            "servo_broken" => {
                let Some(tab) = self.tab(id) else { return true };
                if tab.kind() != EngineKind::Servo || is_internal(&tab.url) {
                    return true;
                }
                let url = tab.url.clone();
                let host = host_of(&url);
                if host.is_empty() {
                    return true;
                }
                {
                    let mut d = lock(&self.store);
                    // uživatel engine pro tenhle web vybral sám → nepřepisovat
                    if !d.settings.auto_compat || d.settings.site_engine.contains_key(&host) {
                        return true;
                    }
                    d.settings.site_engine.insert(host.clone(), EngineKind::System);
                }
                self.save_settings();
                eprintln!("[servo] {host}: {} → systémový engine", msg["reason"].as_str().unwrap_or(""));
                self.switch_engine(id, &url, EngineKind::System);
                if id == self.active {
                    self.toast(&format!("{host} v Servu nefungoval – otevřel jsem ho v systémovém enginu"));
                }
            }
            "cosmetic" => {
                let url = msg["url"].as_str().unwrap_or("");
                // Some(..) = štíty jsou na tomto webu zapnuté
                if let Some((css, procedural)) = self.shields.cosmetic_css_for_url(id, url) {
                    let arg = serde_json::to_string(&css).unwrap_or_default();
                    self.eval_in_tab(id, &format!("window.__rbEnable && __rbEnable({arg})"));
                    if !procedural.is_empty() {
                        let arg = serde_json::to_string(&procedural).unwrap_or_default();
                        self.eval_in_tab(id, &format!("window.__rbProcedural && __rbProcedural({arg})"));
                    }
                }
            }
            "classes" => {
                let list = |v: &Value| -> Vec<String> {
                    v.as_array()
                        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect())
                        .unwrap_or_default()
                };
                let (classes, ids) = (list(&msg["c"]), list(&msg["i"]));
                if let Some(css) = self.shields.cosmetic_css_for_classes(id, &classes, &ids) {
                    let arg = serde_json::to_string(&css).unwrap_or_default();
                    self.eval_in_tab(id, &format!("window.__rbCss && __rbCss({arg})"));
                }
            }
            "menu" => {
                let token = msg["token"].as_str().and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
                self.resolve_menu(token, msg["value"].as_str());
            }
            "login_save" => {
                if self.nonce_ok(id, msg["n"].as_str().unwrap_or("")) {
                    self.offer_save_password(&tab_url, &msg);
                }
            }
            "login_query" => {
                // jen z content.js hlavního rámu (zná tajné číslo, skript stránky ani iframe ne)
                if !self.nonce_ok(id, msg["n"].as_str().unwrap_or("")) {
                    return true;
                }
                // vyplňujeme jen na přesně stejném původu jako je stránka v kartě
                let origin = passwords::origin_of(&tab_url);
                // na nešifrovaném http:// nevyplňovat nikdy (útočník v síti by si podstrčil formulář)
                if origin.as_deref().is_some_and(|o| o.starts_with("https://")) && origin.as_deref() == msg["origin"].as_str() {
                    let origin = origin.unwrap_or_default();
                    if lock(&self.store).vault.as_ref().is_some_and(|v| v.is_locked()) {
                        self.nag_locked_vault();
                        return true;
                    }
                    self.vault_used = Instant::now();
                    let list: Vec<Value> = lock(&self.store)
                        .vault
                        .as_ref()
                        .map(|v| {
                            v.for_origin(&origin)
                                .iter()
                                .map(|l| json!({ "username": l.username, "password": l.password }))
                                .collect()
                        })
                        .unwrap_or_default();
                    if !list.is_empty() {
                        let arg = Value::Array(list).to_string();
                        let o = serde_json::to_string(&origin).unwrap_or_default();
                        // vyplnit jen pokud je v kartě pořád stejný původ (mezitím mohla odejít jinam)
                        self.eval_in_tab(id, &format!("location.origin === {o} && window.__ferroxFill && __ferroxFill({arg})"));
                    }
                }
            }
            // akce z interních stránek – jen z nich, ne z cizích webů
            "api" if is_privileged(&tab_url) && pages::api_token_ok(msg["token"].as_str().unwrap_or("")) => self.api(id, &msg),
            _ => {}
        }
        true
    }

    /// Stránka odeslala přihlašovací formulář → nabídnout uložení hesla.
    fn offer_save_password(&mut self, tab_url: &str, msg: &Value) {
        // anonymní okno hesla neukládá (trezor tu jde jen číst)
        if store::is_private() {
            return;
        }
        let Some(origin) = passwords::origin_of(tab_url) else { return };
        if msg["origin"].as_str() != Some(origin.as_str()) {
            return;
        }
        let username = msg["username"].as_str().unwrap_or("").trim().to_string();
        let password = msg["password"].as_str().unwrap_or("").to_string();
        if password.is_empty() || password.len() > 1000 {
            return;
        }
        let kind = {
            let mut d = lock(&self.store);
            if d.settings.pw_never.contains(&origin) {
                return;
            }
            let Some(vault) = d.vault.as_mut() else { return };
            if vault.is_locked() {
                drop(d);
                // heslo si podržíme v paměti, po odemčení se nabídne uložení
                self.pw_pending = Some((0, origin, username, password));
                self.nag_locked_vault();
                return;
            }
            let kind = vault.check(&origin, &username, &password);
            if kind == passwords::SaveKind::Same {
                vault.touch(&origin, &username, store::now());
                return;
            }
            kind
        };
        self.next_token = self.next_token.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let id = self.next_token;
        let host = host_of(tab_url);
        let who = if username.is_empty() { String::new() } else { format!(" ({username})") };
        let text = match kind {
            passwords::SaveKind::Update => format!("Aktualizovat uložené heslo pro {host}{who}?"),
            _ => format!("Uložit heslo pro {host}{who}?"),
        };
        let ask = json!({
            "id": id.to_string(),
            "text": text,
            "actions": [["save", if kind == passwords::SaveKind::Update { "Aktualizovat" } else { "Uložit" }], ["never", "Nikdy pro tento web"], ["no", "Teď ne"]],
        });
        self.pw_pending = Some((id, origin, username, password));
        let _ = self.ui.evaluate_script(&format!("window.rb && rb.ask({ask})"));
    }

    /// Trezor je zamčený hlavním heslem → nabídnout odemčení (max. jednou za 5 minut).
    fn nag_locked_vault(&mut self) {
        if self.vault_nag.is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
            return;
        }
        self.vault_nag = Some(Instant::now());
        let ask = json!({
            "id": "vault",
            "text": "Trezor hesel je zamčený hlavním heslem",
            "actions": [["unlock", "Odemknout"], ["no", "Teď ne"]],
        });
        let _ = self.ui.evaluate_script(&format!("window.rb && rb.ask({ask})"));
    }

    /// Po odemčení / nastavení hlavního hesla obnovit stránku Hesla a dokončit čekající uložení.
    fn after_vault_change(&mut self) {
        if let Some(id) = self.tabs.iter().find(|t| internal_page(&t.url).as_deref() == Some("hesla")).map(|t| t.id) {
            if let Some(tab) = self.tab(id) {
                match &tab.view {
                    View::Asleep(_) => {}
                    View::System(wv) => {
                        let _ = wv.reload();
                    }
                    View::Servo(wv) => wv.reload(),
                }
            }
        }
        if let Some((0, origin, username, password)) = self.pw_pending.take() {
            let url = format!("{origin}/");
            let msg = json!({ "origin": origin, "username": username, "password": password });
            self.offer_save_password(&url, &msg);
        }
    }

    /// Vzhled webů pro systémový engine (WebView2) podle Nastavení.
    #[cfg(windows)]
    fn system_theme(&self) -> wry::Theme {
        if lock(&self.store).settings.web_theme == "light" { wry::Theme::Light } else { wry::Theme::Dark }
    }

    /// Pošle liště data pro našeptávání (weby, stránky a dřívější hledání z historie a záložek).
    fn send_suggestions(&self) {
        let data = {
            let d = lock(&self.store);
            suggest::build(
                d.history
                    .iter()
                    .filter(|h| !is_internal(&h.url))
                    .map(|h| suggest::Visit { url: &h.url, title: &h.title, time: h.time }),
                d.settings.bookmarks.iter().map(|b| (b.url.as_str(), b.title.as_str())),
                store::now(),
            )
        };
        let mut data = data;
        data["b"] = omni::BANGS.iter().map(|b| json!([b.0, b.1])).collect();
        let _ = self.ui.evaluate_script(&format!("window.rb && rb.suggestData({data})"));
    }

    /// Nainstaluje staženou aktualizaci. Vrací `false` = zavřít Ferrox (nová verze se spustí sama).
    fn apply_update(&mut self) -> bool {
        let Some((version, path)) = self.update.clone() else {
            self.toast("Žádná aktualizace není připravená");
            return true;
        };
        // nová verze se může spustit dřív, než tahle skončí – nesmí jí předat svoje okno
        let listening = !store::is_private() && !self.secondary && !cfg!(target_os = "macos");
        if listening {
            instance::close();
        }
        store::flush();
        match updater::install(&path) {
            Ok(()) => {
                eprintln!("[aktualizace] instaluji verzi {version}");
                false
            }
            Err(e) => {
                if listening {
                    listen_external(&self.proxy);
                }
                self.update = None;
                self.push_state();
                self.toast(&e);
                true
            }
        }
    }

    fn answer_ask(&mut self, id: &str, action: &str) {
        if id == "vault" {
            if action == "unlock" {
                self.open_page("hesla");
            }
            return;
        }
        let Some((pid, origin, username, password)) = self.pw_pending.take() else { return };
        if pid.to_string() != id {
            self.pw_pending = Some((pid, origin, username, password));
            return;
        }
        let mut d = lock(&self.store);
        match action {
            "save" => {
                if let Some(v) = d.vault.as_mut() {
                    v.upsert(&origin, &username, &password, store::now());
                }
                drop(d);
                self.toast("Heslo uloženo do šifrovaného trezoru");
            }
            "never" => {
                d.settings.pw_never.push(origin);
                d.save_settings();
            }
            _ => {}
        }
    }

    /// Zkopíruje text (heslo) do schránky a po 30 s ho smaže, pokud tam pořád je.
    fn copy_secret(&self, text: zeroize::Zeroizing<String>) {
        let mut cb = self.clipboard.borrow_mut();
        if cb.is_none() {
            *cb = arboard::Clipboard::new().ok();
        }
        let result = match cb.as_mut() {
            Some(c) => c.set_text(text.as_str()),
            None => Err(arboard::Error::ClipboardNotSupported),
        };
        drop(cb);
        match result {
            Ok(()) => {
                self.toast("Zkopírováno do schránky – za 30 s se smaže");
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(30));
                    if let Ok(mut c) = arboard::Clipboard::new() {
                        if c.get_text().ok().as_deref() == Some(text.as_str()) {
                            let _ = c.set_text(String::new());
                        }
                    }
                });
            }
            Err(e) => eprintln!("[schránka] {e}"),
        }
    }

    /// Nová stránka v kartě → nové tajné číslo pro `login_save` (staré přestane platit).
    fn rotate_login_nonce(&mut self, id: u32) {
        let n = crypto::to_hex(&crypto::random_bytes::<16>());
        if let Some(old) = self.login_nonce.insert(id, n) {
            self.prev_nonce.insert(id, (old, Instant::now()));
        }
    }

    /// Platné tajné číslo karty (nebo to předchozí do 5 s po výměně).
    fn nonce_ok(&self, id: u32, given: &str) -> bool {
        if given.is_empty() {
            return false;
        }
        let eq = |a: &str| a.len() == given.len() && a.bytes().zip(given.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0;
        self.login_nonce.get(&id).is_some_and(|n| eq(n))
            || self.prev_nonce.get(&id).is_some_and(|(n, t)| t.elapsed() < Duration::from_secs(5) && eq(n))
    }

    /// Předá tajné číslo hlavnímu rámu stránky (iframe ho nevidí).
    fn push_login_nonce(&self, id: u32) {
        if let Some(n) = self.login_nonce.get(&id) {
            let n = serde_json::to_string(n).unwrap_or_default();
            // content.js si číslo schová ve svém uzávěru – skript stránky ho nepřečte
            self.eval_in_tab(id, &format!("window.__ferroxSetN && __ferroxSetN({n})"));
        }
    }

    fn eval_in_tab(&self, id: u32, js: &str) {
        if let Some(tab) = self.tab(id) {
            match &tab.view {
                View::System(wv) => {
                    let _ = wv.evaluate_script(js);
                }
                View::Servo(wv) => wv.evaluate_javascript(js, |_| {}),
                View::Asleep(_) => {}
            }
        }
    }

    fn api(&mut self, tab_id: u32, msg: &Value) {
        let s = |k: &str| msg[k].as_str().unwrap_or("").to_string();
        match msg["cmd"].as_str().unwrap_or("") {
            "tor_window" => self.open_private_window(true),
            "private_window" => self.open_private_window(false),
            "go" => {
                if tab_id == self.active {
                    self.navigate(&s("input"));
                }
                return;
            }
            "unbookmark" => {
                let url = s("url");
                lock(&self.store).settings.bookmarks.retain(|b| b.url != url);
                self.save_settings();
                self.push_bookmarks();
            }
            "edit_bookmark" => {
                let (url, title, folder) = (s("url"), s("title"), s("folder"));
                {
                    let mut d = lock(&self.store);
                    if let Some(b) = d.settings.bookmarks.iter_mut().find(|b| b.url == url) {
                        if !title.trim().is_empty() {
                            b.title = title.trim().chars().take(200).collect();
                        }
                        b.folder = folder.trim().chars().take(100).collect();
                    }
                }
                self.save_settings();
                self.push_bookmarks();
            }
            // posun záložky před jinou (šipka na stránce Záložky)
            "move_bookmark" => {
                let (url, before) = (s("url"), s("before"));
                {
                    let list = &mut lock(&self.store).settings.bookmarks;
                    if let Some(from) = list.iter().position(|b| b.url == url).filter(|_| url != before) {
                        let mut item = list.remove(from);
                        let to = list.iter().position(|b| b.url == before);
                        if let Some(to) = to {
                            item.folder = list[to].folder.clone();
                        }
                        list.insert(to.unwrap_or(list.len()), item);
                    }
                }
                self.save_settings();
                self.push_bookmarks();
            }
            "set_bookmarks_bar" => self.show_bookmarks_bar(msg["on"].as_bool().unwrap_or(false)),
            "import_bookmarks" | "import_bookmarks_file" | "export_bookmarks" if store::is_private() => {
                self.toast("Záložky se spravují v běžném okně Ferroxu");
            }
            "import_bookmarks" => {
                let name = s("source");
                let list = bookmarks::sources().iter().find(|x| x.name == name).and_then(|x| x.load());
                self.import_bookmarks(list);
            }
            "import_bookmarks_file" => {
                let file = rfd::FileDialog::new()
                    .set_title("Soubor se záložkami")
                    .add_filter("Záložky (HTML)", &["html", "htm"])
                    .pick_file();
                if let Some(file) = file {
                    let list = std::fs::read(file).ok().map(|b| bookmarks::from_html(&String::from_utf8_lossy(&b)));
                    self.import_bookmarks(list);
                }
            }
            "export_bookmarks" => {
                let html = bookmarks::to_html(&lock(&self.store).settings.bookmarks);
                let mut dialog = rfd::FileDialog::new().set_title("Uložit záložky").set_file_name("ferrox-zalozky.html");
                if let Some(dir) = dirs::download_dir() {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(file) = dialog.save_file() {
                    self.toast(if std::fs::write(file, html).is_ok() { "Záložky uloženy do souboru" } else { "Soubor se nepodařilo uložit" });
                }
            }
            "clear_history" => {
                {
                    let mut d = lock(&self.store);
                    d.history.clear();
                    d.save_history();
                }
                // i mezipaměť na disku prozrazuje navštívené weby
                if let Some(servo) = &self.servo {
                    servo.clear_cache();
                }
            }
            "delete_history" => {
                let (url, time) = (s("url"), msg["time"].as_u64().unwrap_or(0));
                let mut d = lock(&self.store);
                d.history.retain(|h| !(h.url == url && h.time == time));
                d.save_history();
            }
            "clear_downloads" => {
                let mut d = lock(&self.store);
                d.downloads.retain(|x| x.state == DlState::Running);
                d.save_downloads();
            }
            "open_downloads" => {
                if let Some(dir) = dirs::download_dir() {
                    open_path(&dir, false);
                }
            }
            "open_file" | "show_file" => {
                let id = msg["id"].as_u64().unwrap_or(0);
                let reveal = msg["cmd"] == "show_file";
                let path = lock(&self.store)
                    .downloads
                    .iter()
                    .find(|d| d.id == id && (reveal || d.state == DlState::Done))
                    .map(|d| d.path.clone());
                if let Some(path) = path {
                    let path = Path::new(&path);
                    // spustitelné soubory otevřít jen po potvrzení uživatelem
                    if !reveal && is_executable_file(path) {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let yes = rfd::MessageDialog::new()
                            .set_title("Ferrox")
                            .set_level(rfd::MessageLevel::Warning)
                            .set_description(format!("Spustit program „{name}“?\n\nSpouštěj jen soubory ze zdrojů, kterým věříš."))
                            .set_buttons(rfd::MessageButtons::YesNo)
                            .show();
                        if !matches!(yes, rfd::MessageDialogResult::Yes) {
                            return;
                        }
                    }
                    open_path(path, reveal);
                }
            }
            "open_data_dir" => open_path(&shields::data_dir(), false),
            "enable_shields" => {
                self.shields.disabled_hosts.borrow_mut().remove(&s("host"));
                self.save_settings();
            }
            "update_lists" => {
                let p = self.proxy.clone();
                std::thread::spawn(move || {
                    if shields::download_lists() > 0 {
                        let _ = p.send_event(UserEvent::FiltersDownloaded(NewEngine(shields::rebuild_engine())));
                    }
                });
                self.toast("Aktualizuji filtrační seznamy…");
            }
            "set_default_engine" => {
                let kind = if s("engine") == "system" { EngineKind::System } else { EngineKind::Servo };
                lock(&self.store).settings.default_engine = kind;
                self.save_settings();
            }
            "set_auto_compat" => {
                lock(&self.store).settings.auto_compat = msg["on"].as_bool().unwrap_or(true);
                self.save_settings();
            }
            "set_cookie_banners" => {
                let on = msg["on"].as_bool().unwrap_or(false);
                lock(&self.store).settings.cookie_banners = on;
                self.save_settings();
                shields::set_cookie_banners(on);
                let p = self.proxy.clone();
                std::thread::spawn(move || {
                    let _ = p.send_event(UserEvent::FiltersDownloaded(NewEngine(shields::rebuild_engine())));
                });
                self.toast(if on { "Lišty se souhlasem s cookies se budou skrývat (po obnovení stránky)" } else { "Lišty s cookies se už skrývat nebudou" });
            }
            "set_web_theme" => {
                let theme = if s("theme") == "light" { "light" } else { "dark" };
                lock(&self.store).settings.web_theme = theme.into();
                self.save_settings();
                // hned i otevřeným kartám v Servu
                if let Some(servo) = &self.servo {
                    let t = servo.theme();
                    for tab in &self.tabs {
                        if let View::Servo(wv) = &tab.view {
                            wv.notify_theme_change(t);
                        }
                    }
                }
                #[cfg(windows)]
                {
                    use wry::WebViewExtWindows;
                    let t = self.system_theme();
                    for tab in &self.tabs {
                        if let View::System(wv) = &tab.view {
                            let _ = wv.set_theme(t);
                        }
                    }
                }
            }
            // ---- Nastavení → Aktualizace
            "set_auto_update" | "check_update" | "install_update" if store::is_private() => {
                self.toast("Aktualizace se řeší v běžném okně Ferroxu");
            }
            "set_sleep" => {
                lock(&self.store).settings.sleep_minutes = msg["minutes"].as_u64().unwrap_or(60).min(24 * 60) as u32;
                self.save_settings();
            }
            "set_preconnect" => {
                lock(&self.store).settings.preconnect = msg["on"].as_bool().unwrap_or(true);
                self.save_settings();
            }
            "clear_cache" => {
                if let Some(servo) = &self.servo {
                    servo.clear_cache();
                }
                self.toast("Mezipaměť stránek je smazaná");
            }
            "set_restore_tabs" => {
                lock(&self.store).settings.restore_tabs = msg["on"].as_bool().unwrap_or(false);
                self.save_settings();
            }
            "set_auto_update" => {
                let on = msg["on"].as_bool().unwrap_or(true);
                lock(&self.store).settings.auto_update = on;
                updater::set_auto(on);
                self.save_settings();
            }
            "check_update" => {
                let p = self.proxy.clone();
                std::thread::spawn(move || {
                    if let Some((version, path)) = updater::check_and_download() {
                        let _ = p.send_event(UserEvent::UpdateReady(version, path));
                    }
                });
            }
            "install_update" => {
                // stejně jako tlačítko Aktualizovat v liště (to umí zavřít Ferrox)
                let _ = self.proxy.send_event(UserEvent::Ui(r#"{"cmd":"update"}"#.into()));
            }
            "set_search" => {
                lock(&self.store).settings.search = s("search");
                self.save_settings();
            }
            "vault_unlock" => {
                let password = zeroize::Zeroizing::new(s("password"));
                let ok = lock(&self.store).vault.as_mut().is_some_and(|v| v.unlock(&password));
                if ok {
                    self.vault_used = Instant::now();
                    self.toast("Trezor hesel odemčen");
                    self.after_vault_change();
                } else {
                    self.toast("Špatné hlavní heslo");
                }
            }
            "vault_lock" => {
                if let Some(v) = lock(&self.store).vault.as_mut() {
                    v.lock();
                }
                self.after_vault_change();
            }
            "vault_set_master" => {
                let password = zeroize::Zeroizing::new(s("password"));
                let current = zeroize::Zeroizing::new(s("current"));
                // změna existujícího hlavního hesla jen se současným heslem
                let (allowed, locked) = lock(&self.store)
                    .vault
                    .as_ref()
                    .map(|v| (!v.has_master() || v.verify_master(&current), v.is_locked()))
                    .unwrap_or((false, false));
                if locked {
                    self.toast("Trezor je zamčený – nejdřív ho odemkni");
                    return;
                }
                if !allowed {
                    self.toast("Špatné současné hlavní heslo");
                    return;
                }
                let ok = lock(&self.store).vault.as_mut().is_some_and(|v| v.set_master(&password));
                self.toast(if ok { "Hlavní heslo nastaveno – trezor je chráněný Argon2id" } else { "Hlavní heslo se nepodařilo nastavit (aspoň 8 znaků)" });
                self.after_vault_change();
            }
            "reveal_password" | "copy_password" => {
                let pw = lock(&self.store).vault.as_ref().and_then(|v| v.password_of(&s("origin"), &s("username")));
                let Some(pw) = pw else {
                    self.toast("Trezor je zamčený");
                    return;
                };
                self.vault_used = Instant::now();
                if msg["cmd"] == "copy_password" {
                    self.copy_secret(pw);
                } else {
                    let arg = zeroize::Zeroizing::new(serde_json::to_string(pw.as_str()).unwrap_or_default());
                    let js = zeroize::Zeroizing::new(format!("window.__ferroxReveal && __ferroxReveal({})", arg.as_str()));
                    self.eval_in_tab(tab_id, &js);
                }
            }
            "vault_remove_master" => {
                let password = zeroize::Zeroizing::new(s("password"));
                let ok = lock(&self.store).vault.as_mut().is_some_and(|v| v.remove_master(&password));
                self.toast(if ok { "Hlavní heslo zrušeno" } else { "Špatné hlavní heslo" });
                self.after_vault_change();
            }
            "delete_login" => {
                let mut d = lock(&self.store);
                if let Some(v) = d.vault.as_mut() {
                    v.remove(&s("origin"), &s("username"));
                }
            }
            "copy" => self.copy_secret(zeroize::Zeroizing::new(s("text"))),
            "remove_pw_never" => {
                let origin = s("origin");
                let mut d = lock(&self.store);
                d.settings.pw_never.retain(|o| o != &origin);
                d.save_settings();
            }
            "remove_site_engine" => {
                lock(&self.store).settings.site_engine.remove(&s("host"));
                self.save_settings();
            }
            _ => {}
        }
        self.push_state();
    }

    // ------------------------------------------------------------ Servo

    /// Zpracuje události od Serva.
    fn servo_events(&mut self) -> bool {
        let Some(servo) = &self.servo else { return true };
        servo.spin();
        let events: Vec<SEvent> = std::mem::take(&mut *servo.queue.borrow_mut());
        for ev in events {
            if !self.servo_event(ev) {
                return false;
            }
        }
        true
    }

    fn servo_event(&mut self, ev: SEvent) -> bool {
        match ev {
            SEvent::Frame => {
                self.needs_paint = true;
                if let Some(hold) = &mut self.hold {
                    hold.frame = true;
                }
            }
            SEvent::Navigating(id) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.navigating = true;
                }
            }
            SEvent::Url(id, url) => {
                self.shields.tab_host.borrow_mut().insert(id, host_of(&url));
                if let Some(tab) = self.tab_mut(id) {
                    tab.url = url;
                }
                self.apply_site_zoom(id);
                self.push_state();
            }
            SEvent::Title(id, title) => {
                let mut hist = None;
                if let Some(tab) = self.tab_mut(id) {
                    if !is_internal(&tab.url) && !title.trim().is_empty() {
                        tab.title = title.clone();
                        hist = Some(tab.url.clone());
                    } else if let Some(page) = internal_page(&tab.url) {
                        tab.title = page_title(&page).into();
                    }
                }
                if let Some(url) = hist {
                    lock(&self.store).update_history_title(&url, &title);
                }
                self.push_state();
            }
            SEvent::Load(id, status) => {
                // načítá se stránka → zprávy (štíty, hesla) vyzvedávat hned
                self.idle_polls = 0;
                let started = matches!(status, servo::LoadStatus::Started);
                let done = matches!(status, servo::LoadStatus::Complete | servo::LoadStatus::Stopped);
                if started && id == self.active && self.surface_shown && self.hold.is_none() {
                    self.hold = Some(Hold { tab: id, until: Instant::now() + HOLD_MAX, frame: false, focus: false });
                } else if !started && self.tab(id).is_some_and(|t| !t.parsed) {
                    // snímky z doby před načtením těla jsou ještě prázdné
                    if let Some(hold) = self.hold.as_mut().filter(|h| h.tab == id) {
                        hold.frame = false;
                    }
                }
                if let Some(tab) = self.tab_mut(id) {
                    tab.parsed = !started;
                    if done {
                        tab.navigating = false;
                    }
                    if started {
                        tab.loading = true;
                        tab.active_until = Instant::now() + Duration::from_secs(20);
                    } else if done {
                        tab.loading = false;
                        tab.active_until = Instant::now() + Duration::from_secs(10);
                    }
                }
                if started {
                    self.rotate_login_nonce(id);
                }
                if matches!(status, servo::LoadStatus::HeadParsed | servo::LoadStatus::Complete | servo::LoadStatus::Stopped) {
                    self.push_login_nonce(id);
                }
                if started {
                    self.page_changed(id);
                }
                if matches!(status, servo::LoadStatus::Complete) {
                    startup_mark(&format!("stránka načtená (karta {id})"));
                    self.record_history(id);
                    self.restore_scroll(id);
                }
                self.push_state();
            }
            SEvent::History(id, back, forward) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.can_back = back;
                    tab.can_forward = forward;
                }
                self.push_state();
            }
            SEvent::Cursor(cursor) => match servo_engine::cursor_icon(cursor) {
                Some(icon) => {
                    self.window.set_cursor_visible(true);
                    self.window.set_cursor_icon(icon);
                }
                None => self.window.set_cursor_visible(false),
            },
            SEvent::NewWebView(_parent, request) => {
                let id = self.next_id;
                self.next_id += 1;
                if let Some(servo) = &self.servo {
                    let wv = servo.create_for_request(id, request);
                    let size = servo.size();
                    wv.resize(wry::dpi::PhysicalSize::new(size.width, size.height));
                    self.add_tab(id, View::Servo(wv), "", true);
                }
            }
            SEvent::Switch(id, url) => {
                let host = host_of(&url);
                self.switch_engine(id, &url, EngineKind::System);
                if id == self.active {
                    self.toast(&format!("{host} se otevřel v systémovém enginu (lepší podpora videa a aplikací)"));
                }
            }
            SEvent::Download(url) => self.start_download(&url),
            SEvent::Crashed(id, reason) => {
                eprintln!("[servo] karta {id} spadla: {reason}");
                let url = self.tab(id).map(|t| t.url.clone()).unwrap_or_default();
                if !url.is_empty() && !is_internal(&url) {
                    self.switch_engine(id, &url, EngineKind::System);
                    self.toast("Stránka v Servu spadla – otevřel jsem ji v systémovém enginu");
                }
            }
            SEvent::Control(id, control) => self.show_control(id, control),
            SEvent::HideControl(_, _) => self.dismiss_controls(),
            SEvent::Fullscreen(on) => {
                let id = self.active;
                self.page_fullscreen(id, on);
            }
            SEvent::Closed(id) => return self.close_tab(id),
            SEvent::Ipc(id, msg) => return self.content_message(id, &msg),
        }
        true
    }

    /// V kartě začíná nová stránka: rozepsaný formulář i hrající médium patřily té minulé.
    fn page_changed(&mut self, id: u32) {
        if let Some(tab) = self.tab_mut(id) {
            tab.busy = false;
            if !tab.restore_scroll {
                tab.scroll_y = 0.0;
            }
        }
    }

    /// Probuzená karta se vrátí tam, kam byla odrolovaná.
    fn restore_scroll(&mut self, id: u32) {
        let Some(tab) = self.tab_mut(id) else { return };
        if !std::mem::take(&mut tab.restore_scroll) {
            return;
        }
        let y = tab.scroll_y;
        // (podruhé po chvíli – stránka se mohla protáhnout až po načtení obrázků)
        self.eval_in_tab(id, &format!("(()=>{{const y={y};scrollTo(0,y);setTimeout(()=>{{if(scrollY<y-60)scrollTo(0,y)}},700)}})()"));
    }

    fn record_history(&mut self, id: u32) {
        let Some(tab) = self.tab(id) else { return };
        if is_internal(&tab.url) || !(tab.url.starts_with("http://") || tab.url.starts_with("https://")) {
            return;
        }
        let (url, title) = (tab.url.clone(), tab.title.clone());
        self.sync_data();
        let mut d = lock(&self.store);
        d.add_history(&url, if title == url { "" } else { &title });
        d.save_history();
    }

    /// Ovládací prvky stránky: <select>, kontextové menu, dialogy, výběr souboru.
    fn show_control(&mut self, id: u32, control: servo::EmbedderControl) {
        use servo::{EmbedderControl as C, SimpleDialog};
        let host = self.tab(id).map(|t| host_of(&t.url)).unwrap_or_default();
        match control {
            C::SelectElement(select) => {
                // Servo pustíme hned (jinak nepřekreslí stránku) a menu vyřeší výběr samo
                self.dismiss_controls();
                self.next_token = self.next_token.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let token = self.next_token;
                if let Some(Tab { view: View::Servo(wv), .. }) = self.tab(id) {
                    let spec = servo_engine::select_spec(token, &select, wv.device_pixels_per_css_pixel().get());
                    select.submit();
                    // až po dokončení kliknutí na <select> (jinak ho Servo hned překreslí zpátky)
                    wv.evaluate_javascript(format!("setTimeout(() => ({MENU_JS})({spec}), 30)"), |_| {});
                    self.pending.insert(token, (id, PendingControl::Select));
                    self.last_poll = Instant::now() - Duration::from_secs(1);
                }
            }
            C::ContextMenu(menu) => {
                let actions = servo_engine::context_actions(&menu);
                self.open_menu(id, PendingControl::Context(menu, actions));
            }
            C::FilePicker(mut picker) => {
                let dialog = rfd::FileDialog::new().set_title("Vybrat soubor");
                let paths = if picker.select_directory() {
                    dialog.pick_folder().map(|p| vec![p])
                } else if picker.allow_select_multiple() {
                    dialog.pick_files()
                } else {
                    dialog.pick_file().map(|p| vec![p])
                };
                match paths {
                    Some(paths) => {
                        picker.select(&paths);
                        picker.submit();
                    }
                    None => picker.dismiss(),
                }
            }
            C::SimpleDialog(dialog) => {
                use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
                // víc než 3 dialogy za 15 s z jedné karty → další tiše zavřít (jinak by stránka
                // nekonečnou smyčkou alert() zablokovala celý prohlížeč)
                let now = Instant::now();
                let guard = self.dialog_guard.entry(id).or_insert((now, 0));
                if guard.0.elapsed() > Duration::from_secs(15) {
                    *guard = (now, 0);
                }
                guard.1 += 1;
                if guard.1 > 3 {
                    let first_block = guard.1 == 4;
                    match dialog {
                        SimpleDialog::Alert(a) => a.confirm(),
                        SimpleDialog::Confirm(c) => c.dismiss(),
                        SimpleDialog::Prompt(p) => p.dismiss(),
                    }
                    if first_block {
                        self.toast("Stránka otevírá příliš mnoho dialogů – další jsem zablokoval");
                    }
                    return;
                }
                let title = if host.is_empty() { "Stránka říká".to_string() } else { format!("{host} říká") };
                match dialog {
                    SimpleDialog::Alert(a) => {
                        MessageDialog::new()
                            .set_level(MessageLevel::Info)
                            .set_title(&title)
                            .set_description(a.message())
                            .set_buttons(MessageButtons::Ok)
                            .show();
                        a.confirm();
                    }
                    SimpleDialog::Confirm(c) => {
                        let r = MessageDialog::new()
                            .set_level(MessageLevel::Info)
                            .set_title(&title)
                            .set_description(c.message())
                            .set_buttons(MessageButtons::OkCancel)
                            .show();
                        if matches!(r, MessageDialogResult::Ok | MessageDialogResult::Yes) {
                            c.confirm();
                        } else {
                            c.dismiss();
                        }
                    }
                    // vstup textu neumí nativní dialog → zrušit (stránka dostane null)
                    SimpleDialog::Prompt(p) => p.dismiss(),
                }
            }
            // barvy, nápovědy, IME: výchozí chování Serva
            _ => {}
        }
    }

    fn open_menu(&mut self, id: u32, control: PendingControl) {
        self.dismiss_controls();
        self.next_token = self.next_token.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let token = self.next_token;
        let Some(Tab { view: View::Servo(wv), .. }) = self.tab(id) else { return };
        let css_scale = wv.device_pixels_per_css_pixel().get();
        let spec = servo_engine::menu_spec(token, &control, css_scale);
        wv.evaluate_javascript(format!("({MENU_JS})({spec})"), |_| {});
        self.pending.insert(token, (id, control));
        self.last_poll = Instant::now() - Duration::from_secs(1);
    }

    fn resolve_menu(&mut self, token: u64, value: Option<&str>) {
        let Some((tab, control)) = self.pending.remove(&token) else { return };
        match control {
            PendingControl::Select => {}
            PendingControl::Context(menu, actions) => match value {
                Some(v) if v.starts_with("a:") => {
                    match v[2..].parse::<usize>().ok().and_then(|i| actions.get(i)) {
                        Some(action) => menu.select(*action),
                        None => menu.dismiss(),
                    }
                }
                Some("x:system") => {
                    menu.dismiss();
                    let url = self.tab(tab).map(|t| t.url.clone()).unwrap_or_default();
                    if !url.is_empty() && !is_internal(&url) {
                        self.switch_engine(tab, &url, EngineKind::System);
                    }
                }
                Some("x:copyurl") => {
                    menu.dismiss();
                    let url = self.tab(tab).map(|t| display_url(&t.url)).unwrap_or_default();
                    let arg = serde_json::to_string(&url).unwrap_or_default();
                    let _ = self.ui.evaluate_script(&format!("navigator.clipboard && navigator.clipboard.writeText({arg})"));
                    self.toast("Adresa zkopírována");
                }
                _ => menu.dismiss(),
            },
        }
    }

    fn dismiss_controls(&mut self) {
        let tabs: HashSet<u32> = self.pending.values().map(|(t, _)| *t).collect();
        for (_, (_, control)) in self.pending.drain() {
            match control {
                PendingControl::Select => {}
                PendingControl::Context(menu, _) => menu.dismiss(),
            }
        }
        for id in tabs {
            self.eval_in_tab(id, "(document.getElementById('__ferrox_menu')||{remove(){}}).remove()");
        }
    }

    /// Vyzvedne zprávy ze stránek v Servu (window.ipc.postMessage).
    /// Jak často se ptát stránek v Servu na zprávy: rychle při otevřeném menu, pomaleji, když
    /// se nic neděje, a ještě pomaleji, když je okno na pozadí nebo minimalizované.
    fn poll_interval(&self) -> Duration {
        let ms = if !self.pending.is_empty() {
            60
        } else if self.minimized {
            2000
        } else if !self.focused {
            1000
        } else if self.idle_polls > 12 {
            600
        } else {
            250
        };
        Duration::from_millis(ms)
    }

    /// Uživatel nebo stránka něco dělá → zase se ptát často.
    fn wake_polling(&mut self) {
        self.idle_polls = 0;
        self.last_input = Instant::now();
    }

    fn poll_servo(&mut self) {
        let now = Instant::now();
        if now.duration_since(self.last_poll) < self.poll_interval() {
            return;
        }
        self.last_poll = now;
        self.idle_polls = self.idle_polls.saturating_add(1);
        for tab in &self.tabs {
            let View::Servo(wv) = &tab.view else { continue };
            // aktivní karta pořád, ostatní jen chvíli po načtení
            if tab.id != self.active && now > tab.active_until {
                continue;
            }
            let (id, proxy) = (tab.id, self.proxy.clone());
            wv.evaluate_javascript(servo_engine::POLL_JS, move |res| {
                if let Ok(servo::JSValue::String(s)) = res {
                    if !s.is_empty() {
                        let _ = proxy.send_event(UserEvent::ServoIpc(id, s));
                    }
                }
            });
        }
    }

    /// Obnovovací frekvence monitoru, na kterém je okno (nejvyšší pro jeho rozlišení), 60–240 Hz.
    /// Linux ji nehlásí → 60 Hz.
    fn update_frame_interval(&mut self) {
        let monitor = self.window.current_monitor();
        let name = monitor.as_ref().and_then(|m| m.name());
        if name.is_some() && name == self.frame_monitor {
            return;
        }
        self.frame_monitor = name;
        let hz = monitor
            .and_then(|m| {
                let size = m.size();
                m.video_modes().filter(|v| v.size() == size).map(|v| v.refresh_rate()).max()
            })
            .filter(|hz| *hz >= 30)
            .unwrap_or(60)
            .clamp(60, 240);
        self.frame_interval = Duration::from_micros(1_000_000 / u64::from(hz));
    }

    /// Má aktivní karta v Servu animaci (CSS animace, přechod, `requestAnimationFrame`)?
    /// Servo pak potřebuje pravidelně „tikat“ – jinak se animace posune jen při pohybu myší
    /// nebo dotazu na zprávy (sekání, prvky zaseknuté napůl rozmazané / průhledné).
    fn servo_animating(&self) -> bool {
        !self.minimized && self.servo_tab_active().is_some_and(|wv| wv.animating())
    }

    fn next_poll(&self) -> Option<Instant> {
        let any = self.tabs.iter().any(|t| matches!(t.view, View::Servo(_)));
        let mut poll = any.then(|| self.last_poll + self.poll_interval());
        if let Some(r) = self.relayout_at.first() {
            poll = Some(poll.map_or(*r, |p| p.min(*r)));
        }
        if let Some(hold) = &self.hold {
            poll = Some(poll.map_or(hold.until, |p| p.min(hold.until)));
        }
        if let Some(at) = self.spare_at {
            poll = Some(poll.map_or(at, |p| p.min(at)));
        }
        // uspávání: stačí se podívat jednou za minutu, a jen když je co uspat
        if self.tabs.iter().any(|t| t.id != self.active && !t.asleep() && t.pinned.is_none()) {
            let next = self.sleep_check + Duration::from_secs(60);
            poll = Some(poll.map_or(next, |p| p.min(next)));
        }
        if self.servo_animating() || self.scroll_rem != (0.0, 0.0) {
            // snímek za snímkem podle monitoru (144 Hz monitor = 144 snímků za sekundu), dokud animace běží
            let frame = Instant::now() + self.frame_interval;
            return Some(poll.map_or(frame, |p| p.min(frame)));
        }
        poll
    }

    fn paint(&mut self) {
        // minimalizované okno nekreslit (needs_paint zůstane → vykreslí se po obnovení)
        if self.minimized {
            return;
        }
        let late = self.hold.as_ref().is_some_and(|h| h.tab != self.active || Instant::now() >= h.until);
        if !self.needs_paint && !late {
            return;
        }
        self.needs_paint = false;
        let (Some(servo), Some(Tab { view: View::Servo(wv), parsed, navigating, .. })) = (&self.servo, self.active_tab()) else {
            return;
        };
        // (u schované plochy obsah číst nejde → stačí snímek po načtení těla stránky)
        let check = self.surface_shown && self.blind < 2;
        let (shown, blind) = match &self.hold {
            Some(hold) if !late => {
                let ready = *parsed && hold.frame;
                (servo.paint_if(wv, |servo| ready && (!check || servo.has_content())), if check { 0 } else { self.blind })
            }
            // čas vypršel, i když snímek přišel: stránka je opravdu prázdná, nebo ovladač grafiky
            // neumí obsah přečíst – podruhé za sebou už se na čtení nespoléhat
            Some(hold) => {
                servo.paint(wv);
                (true, if check && *parsed && hold.frame { self.blind + 1 } else { self.blind })
            }
            // Servo vymění stránku za prázdnou plochu někdy dřív, než o tom dá vědět
            None if *navigating && check => (servo.paint_if(wv, ServoEngine::has_content), self.blind),
            None => {
                servo.paint(wv);
                (true, self.blind)
            }
        };
        if !shown {
            if self.hold.is_none() {
                self.hold = Some(Hold { tab: self.active, until: Instant::now() + HOLD_MAX, frame: false, focus: false });
            }
            return;
        }
        self.blind = blind;
        let held = self.hold.take().is_some();
        if held {
            static FIRST: std::sync::Once = std::sync::Once::new();
            FIRST.call_once(|| startup_mark("první obsah stránky"));
        }
        if !self.surface_shown {
            // plocha se právě objevila → překreslit ještě jednou, až ji systém opravdu zobrazí
            self.show_surface(true);
            self.needs_paint = true;
        }
        let active = self.active;
        if let Some(tab) = self.tab_mut(active) {
            tab.shown = true;
            if held {
                tab.navigating = false;
            }
        }
    }

    fn servo_tab_active(&self) -> Option<&servo::WebView> {
        match self.active_tab() {
            Some(Tab { view: View::Servo(wv), .. }) => Some(wv),
            _ => None,
        }
    }

    /// Myš nad plochou Serva (souřadnice v pixelech plochy).
    fn pointer(&mut self, p: Pointer) {
        if let Pointer::Button { down: true, .. } = p {
            if !self.pending.is_empty() {
                // klik mimo vyskakovací menu ho zavře (menu si to hlídá samo, tohle je pojistka)
            }
            self.focus_content();
        }
        let mods = servo_engine::modifiers(self.mods);
        // zub kolečka: Ctrl = zoom, jinak plynulý posun
        if let Pointer::WheelLine { dx, dy, x, y } = p {
            if mods.contains(servo::Modifiers::CONTROL) {
                if dy != 0.0 {
                    self.zoom(Some(dy > 0.0));
                }
            } else {
                self.smooth_wheel(dx, dy, x, y);
            }
            return;
        }
        // Ctrl + kolečko = zoom
        if let Pointer::Wheel { dy, .. } = p {
            if mods.contains(servo::Modifiers::CONTROL) {
                self.zoom(Some(dy > 0.0));
                return;
            }
        }
        // tlačítka myši Zpět/Vpřed
        if let Pointer::Button { down: true, button: 3, .. } = p {
            self.command("back");
            return;
        }
        if let Pointer::Button { down: true, button: 4, .. } = p {
            self.command("forward");
            return;
        }
        if let (Some(wv), Some(ev)) = (self.servo_tab_active(), servo_engine::pointer_event(p, mods)) {
            wv.notify_input_event(ev);
        }
    }

    /// Zub kolečka → plynulý posun: místo skoku o celý kus se stránka během ~180 ms dorolí
    /// (ease-out), jako v Chrome/Firefoxu. Do stránky jde posun po malých dílech jako z touchpadu,
    /// takže weby s vlastním posouváním (mapy, slidery) dál dostávají události kolečka.
    fn smooth_wheel(&mut self, dx: f64, dy: f64, x: f32, y: f32) {
        // 40 px na řádek: Windows posílá na zub 3 řádky (nastavení systému) → ~120 px na zub,
        // macOS posílá řádky i se zrychlením (rychlé točení posune dál)
        let line = 40.0 * self.scale();
        let now = Instant::now();
        let idle = self.scroll_rem == (0.0, 0.0) || self.scroll_tab != self.active;
        if idle {
            self.scroll_rem = (0.0, 0.0);
            // první krok hned (ať posun reaguje bez zpoždění)
            self.scroll_tick = now - Duration::from_millis(16);
        }
        // změna směru zahodí zbytek původního pohybu
        let add = |rem: f64, d: f64| if rem != 0.0 && rem.signum() != d.signum() && d != 0.0 { d } else { rem + d };
        self.scroll_rem = (add(self.scroll_rem.0, dx * line), add(self.scroll_rem.1, dy * line));
        self.scroll_at = (x, y);
        self.scroll_tab = self.active;
        self.scroll_step();
    }

    /// Jeden krok plynulého posunu (volá se každý snímek, dokud něco zbývá).
    fn scroll_step(&mut self) {
        if self.scroll_rem == (0.0, 0.0) {
            return;
        }
        if self.scroll_tab != self.active || self.servo_tab_active().is_none() {
            self.scroll_rem = (0.0, 0.0);
            return;
        }
        let now = Instant::now();
        let dt = now.duration_since(self.scroll_tick).as_secs_f64().min(0.1);
        if dt <= 0.0 {
            return;
        }
        self.scroll_tick = now;
        // exponenciální doběh: τ = 55 ms → 95 % dráhy za ~165 ms
        let f = 1.0 - (-dt / 0.055).exp();
        let step = |rem: f64| {
            let s = rem * f;
            // zbytek pod 1 px dojet naráz
            if (rem - s).abs() < 1.0 { rem } else { s }
        };
        let (sx, sy) = (step(self.scroll_rem.0), step(self.scroll_rem.1));
        self.scroll_rem = (self.scroll_rem.0 - sx, self.scroll_rem.1 - sy);
        if sx == 0.0 && sy == 0.0 {
            return;
        }
        let (x, y) = self.scroll_at;
        let mods = servo_engine::modifiers(self.mods);
        if let (Some(wv), Some(ev)) =
            (self.servo_tab_active(), servo_engine::pointer_event(Pointer::Wheel { dx: sx, dy: sy, x, y }, mods))
        {
            wv.notify_input_event(ev);
        }
    }

    /// Myš z okna (tao) → do Serva, pokud je nad obsahem a aktivní karta je v Servu.
    fn window_pointer(&mut self, kind: &str, button: u16, delta: (f64, f64)) {
        if self.servo_tab_active().is_none() || cfg!(target_os = "linux") {
            return; // na Linuxu chodí myš přímo z GTK plochy (viz main)
        }
        let s = self.scale();
        let (x, y) = (self.mouse.0, self.mouse.1 - self.top() * s);
        if y < 0.0 {
            return;
        }
        let (x, y) = (x as f32, y as f32);
        let p = match kind {
            "move" => Pointer::Move(x, y),
            "down" => Pointer::Button { down: true, button, x, y },
            "up" => Pointer::Button { down: false, button, x, y },
            "wheel_line" => Pointer::WheelLine { dx: delta.0, dy: delta.1, x, y },
            _ => Pointer::Wheel { dx: delta.0, dy: delta.1, x, y },
        };
        self.pointer(p);
    }

    fn key(&mut self, ev: &tao::event::KeyEvent) -> bool {
        if self.servo_tab_active().is_none() || !self.content_focused {
            return true;
        }
        #[cfg(target_os = "linux")]
        if ev.state == ElementState::Pressed {
            self.mods = self.key_mods.get();
        }
        if ev.state == ElementState::Pressed {
            if let Some(cmd) = shortcut(ev, self.mods) {
                return self.command(cmd);
            }
        }
        let mods = servo_engine::modifiers(self.mods);
        let input = servo_engine::key_event(ev, mods);
        if let Some(wv) = self.servo_tab_active() {
            wv.notify_input_event(input);
        }
        true
    }

    // ------------------------------------------------------------ stahování

    fn start_download(&mut self, url: &str) {
        let Some(dir) = dirs::download_dir().or_else(|| dirs::home_dir().map(|h| h.join("Downloads"))) else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let name = file_name_from_url(url);
        // soubor vytvořit hned (create_new) – dvě stahování se stejným názvem si ho nepřepíšou
        let mut created = None;
        for _ in 0..20 {
            let p = unique_path(&dir, &name);
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(f) => {
                    created = Some((p, f));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    eprintln!("[stahování] {}: {e}", p.display());
                    break;
                }
            }
        }
        let Some((path, file)) = created else {
            self.toast("Soubor se nepodařilo uložit do složky Stažené soubory");
            return;
        };
        let id = {
            let mut d = lock(&self.store);
            let id = d.next_download;
            d.next_download += 1;
            d.downloads.push(Download {
                id,
                url: url.into(),
                file: path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(name),
                path: path.display().to_string(),
                state: DlState::Running,
                received: 0,
                total: 0,
                time: store::now(),
            });
            d.save_downloads();
            id
        };
        self.toast(&format!("Stahuji {}", path.file_name().map(|f| f.to_string_lossy()).unwrap_or_default()));
        let (url, proxy) = (url.to_string(), self.proxy.clone());
        std::thread::spawn(move || {
            let ok = download_to(&url, &path, file, |got, total| {
                let _ = proxy.send_event(UserEvent::DlProgress(id, got, total));
            });
            if !ok {
                let _ = std::fs::remove_file(&path);
            }
            let _ = proxy.send_event(UserEvent::DlDone(id, ok));
        });
        self.push_state();
    }

    // ------------------------------------------------------------ hlavní zpracování událostí

    /// Zpracuje událost. Vrací `false` = ukončit aplikaci.
    fn handle(&mut self, event: UserEvent) -> bool {
        match event {
            UserEvent::Ui(body) => {
                self.last_input = Instant::now();
                let Ok(msg) = serde_json::from_str::<Value>(&body) else {
                    return true;
                };
                let cmd = msg["cmd"].as_str().unwrap_or("");
                match cmd {
                    "ready" => {
                        startup_mark("lišta je připravená");
                        self.state_sent.borrow_mut().clear();
                        self.push_state();
                        self.push_bookmarks();
                    }
                    // prostřední tlačítko na záložce v liště
                    "openbg" => {
                        if let Some(url) = msg["url"].as_str() {
                            self.new_tab(url, false);
                        }
                    }
                    "navigate" => {
                        if let Some(input) = msg["input"].as_str() {
                            self.navigate(input);
                        }
                    }
                    "switch" => {
                        if let Some(id) = msg["id"].as_u64() {
                            self.switch_tab(id as u32);
                        }
                    }
                    "closetab" => {
                        let id = msg["id"].as_u64().map(|i| i as u32).unwrap_or(self.active);
                        return self.user_close(id);
                    }
                    // karta vytažená z lišty → vlastní okno
                    "detachtab" => return self.detach_tab(msg["id"].as_u64().unwrap_or(0) as u32),
                    // nabídka karty (pravé tlačítko)
                    "tabact" => {
                        let id = msg["id"].as_u64().unwrap_or(0) as u32;
                        return self.tab_action(id, msg["a"].as_str().unwrap_or(""));
                    }
                    // přetažení karty na jiné místo v liště
                    "movetab" => {
                        let (id, to) = (msg["id"].as_u64().unwrap_or(0) as u32, msg["to"].as_u64().unwrap_or(0) as usize);
                        if let Some(from) = self.tabs.iter().position(|t| t.id == id) {
                            // připnuté karty zůstávají vlevo, ostatní za nimi
                            let count = self.pinned_count();
                            let pinned = self.tabs[from].pinned.is_some();
                            let to = if pinned { to.min(count - 1) } else { to.clamp(count, self.tabs.len() - 1) };
                            if from != to {
                                let tab = self.tabs.remove(from);
                                self.tabs.insert(to, tab);
                                if pinned {
                                    self.save_pinned_order();
                                }
                            }
                            self.push_state();
                        }
                    }
                    "key" => return self.command(msg["k"].as_str().unwrap_or("")),
                    "ask" => {
                        let (id, action) = (msg["id"].as_str().unwrap_or(""), msg["action"].as_str().unwrap_or(""));
                        if id == "update" {
                            return if action == "update" { self.apply_update() } else { true };
                        }
                        self.answer_ask(id, action);
                    }
                    "update" => return self.apply_update(),
                    // klik do adresního řádku: nejspíš se bude hledat nebo psát známá adresa
                    "suggest_data" => {
                        self.send_suggestions();
                        let search = lock(&self.store).search_url();
                        warm_up(&self.store, search);
                    }
                    // rozepsaná adresa odpovídá známému webu
                    "hint" => warm_up(&self.store, msg["url"].as_str().unwrap_or("")),
                    // výsledek výpočtu z adresního řádku
                    "copy_result" => {
                        let text = msg["text"].as_str().unwrap_or("").chars().take(64).collect::<String>();
                        let ok = {
                            let mut cb = self.clipboard.borrow_mut();
                            if cb.is_none() {
                                *cb = arboard::Clipboard::new().ok();
                            }
                            cb.as_mut().is_some_and(|c| c.set_text(text.clone()).is_ok())
                        };
                        if ok {
                            self.toast(&format!("Výsledek {text} je ve schránce"));
                        }
                    }
                    // vlastní záhlaví okna (systémový pruh okna je skrytý)
                    "win_drag" => {
                        #[cfg(target_os = "macos")]
                        {
                            let interval = Duration::from_secs_f64(mac_double_click_interval());
                            if self.last_title_click.take().is_some_and(|t| t.elapsed() < interval) {
                                mac_titlebar_double_click(&self.window);
                                return true;
                            }
                            self.last_title_click = Some(Instant::now());
                        }
                        let _ = self.window.drag_window();
                    }
                    "win_min" => self.window.set_minimized(true),
                    "win_max" => {
                        if self.fullscreen {
                            self.toggle_fullscreen();
                        } else {
                            let max = self.window.is_maximized();
                            self.window.set_maximized(!max);
                        }
                    }
                    "win_close" => return false,
                    "win_resize" => {
                        let dir = match msg["dir"].as_str().unwrap_or("") {
                            "n" => Some(ResizeDirection::North),
                            "ne" => Some(ResizeDirection::NorthEast),
                            "nw" => Some(ResizeDirection::NorthWest),
                            "e" => Some(ResizeDirection::East),
                            "w" => Some(ResizeDirection::West),
                            _ => None,
                        };
                        if let Some(dir) = dir {
                            if !self.window.is_maximized() && !self.fullscreen {
                                let _ = self.window.drag_resize_window(dir);
                            }
                        }
                    }
                    other => return self.command(other),
                }
            }

            UserEvent::Content(id, body) => return self.content_message(id, &body),

            UserEvent::ServoIpc(id, body) => {
                self.wake_polling();
                let msgs: Vec<String> = serde_json::from_str(&body).unwrap_or_default();
                for m in msgs {
                    if !self.content_message(id, &m) {
                        return false;
                    }
                }
            }

            UserEvent::PageLoad(id, started, url) => {
                let host = host_of(&url);
                self.shields.tab_host.borrow_mut().insert(id, host);
                if let Some(tab) = self.tab_mut(id) {
                    tab.loading = started;
                    tab.url = url.clone();
                    if let Some(page) = internal_page(&url) {
                        tab.title = page_title(&page).into();
                    } else if started && tab.title.is_empty() {
                        tab.title = url;
                    }
                }
                if let Some(tab) = self.tab_mut(id) {
                    tab.shown = true;
                }
                if self.hold.as_ref().is_some_and(|h| h.tab == id) {
                    self.reveal_system();
                }
                // Started = nový dokument je už potvrzený (commit) → číslo hned, při dokončení znovu
                if started {
                    self.rotate_login_nonce(id);
                    self.push_login_nonce(id);
                    self.page_changed(id);
                    self.apply_site_zoom(id);
                } else {
                    self.push_login_nonce(id);
                    self.record_history(id);
                    self.restore_scroll(id);
                }
                self.push_state();
            }

            UserEvent::Title(id, title) => {
                let mut hist = None;
                if let Some(tab) = self.tab_mut(id) {
                    if !is_internal(&tab.url) && !title.trim().is_empty() {
                        tab.title = title.clone();
                        hist = Some(tab.url.clone());
                    }
                }
                if let Some(url) = hist {
                    lock(&self.store).update_history_title(&url, &title);
                }
                self.push_state();
            }

            UserEvent::OpenTab(url) => self.new_tab(&url, true),
            UserEvent::External(url) => {
                self.new_tab(url.as_deref().unwrap_or("ferrox://newtab"), true);
                self.window.set_minimized(false);
                self.window.set_focus();
            }
            UserEvent::Audio(id, on) => {
                if let Some(tab) = self.tab_mut(id) {
                    tab.audio = on;
                }
                self.push_state();
            }

            UserEvent::FiltersDownloaded(engine) => {
                self.shields.set_engine(engine.0);
                eprintln!("[štíty] seznamy aktualizovány");
                #[cfg(not(windows))]
                spawn_content_rules(self.proxy.clone());
            }

            UserEvent::BlockerReady => {
                let restore = std::mem::take(&mut self.pending_restore);
                let start = self.pending_start.take();
                if !restore.is_empty() {
                    self.restore_session(restore, self.pending_restore_active);
                    // odkaz otevřený z jiné aplikace mezitím (macOS) → navíc
                    if let Some(url) = start.filter(|u| !is_newtab(u)) {
                        self.new_tab(&url, true);
                    }
                } else if let Some(url) = start {
                    self.new_tab(&url, true);
                }
            }

            UserEvent::ContentRules(_json) => {
                #[cfg(not(windows))]
                self.blocker.compile(_json);
            }

            // (zprávy Serva zpracuje konec smyčky; macOS ji při tažení okraje okna pozastaví)
            UserEvent::ServoWake => return !cfg!(target_os = "macos") || self.servo_events(),
            UserEvent::HtmlFullscreen(id, on) => self.page_fullscreen(id, on),

            UserEvent::SysDownloadStarted(url, path) => {
                let mut d = lock(&self.store);
                let id = d.next_download;
                d.next_download += 1;
                let file = Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                d.downloads.push(Download {
                    id,
                    url,
                    file: file.clone(),
                    path,
                    state: DlState::Running,
                    received: 0,
                    total: 0,
                    time: store::now(),
                });
                d.save_downloads();
                drop(d);
                self.toast(&format!("Stahuji {file}"));
                self.push_state();
            }

            UserEvent::SysDownloadDone(url, path, ok) => {
                let mut d = lock(&self.store);
                if let Some(dl) = d.downloads.iter_mut().rev().find(|x| x.url == url && x.state == DlState::Running) {
                    dl.state = if ok { DlState::Done } else { DlState::Failed };
                    if let Some(p) = path {
                        dl.path = p;
                    }
                    dl.received = std::fs::metadata(&dl.path).map(|m| m.len()).unwrap_or(0);
                    dl.total = dl.received;
                }
                d.save_downloads();
                drop(d);
                self.toast(if ok { "Stahování dokončeno" } else { "Stahování se nepovedlo" });
                self.push_state();
            }

            UserEvent::TorStatus(st) => {
                let was_ready = self.tor_status.ready;
                let new_problem = st.problem.is_some() && st.problem != self.tor_status.problem;
                if st.ready && !was_ready {
                    self.toast("Připojeno k síti Tor");
                } else if new_problem {
                    if let Some(p) = &st.problem {
                        self.toast(p);
                    }
                }
                self.tor_status = st;
                self.push_state();
            }
            UserEvent::UpdateReady(version, path) => {
                let first = self.update.as_ref().map(|(v, _)| v != &version).unwrap_or(true);
                self.update = Some((version.clone(), path));
                self.push_state();
                if first {
                    let ask = json!({
                        "id": "update",
                        "text": format!("Je připravená nová verze Ferrox {version}"),
                        "actions": [["update", "Aktualizovat"], ["later", "Později"]],
                    });
                    let _ = self.ui.evaluate_script(&format!("window.rb && rb.ask({ask})"));
                }
            }
            UserEvent::DlProgress(id, got, total) => {
                if let Some(dl) = lock(&self.store).downloads.iter_mut().find(|d| d.id == id) {
                    dl.received = got;
                    dl.total = total;
                }
            }

            UserEvent::DlDone(id, ok) => {
                let file = {
                    let mut d = lock(&self.store);
                    let file = d.downloads.iter_mut().find(|x| x.id == id).map(|dl| {
                        dl.state = if ok { DlState::Done } else { DlState::Failed };
                        if ok {
                            dl.total = dl.received.max(dl.total);
                        }
                        dl.file.clone()
                    });
                    d.save_downloads();
                    file.unwrap_or_default()
                };
                self.toast(&if ok { format!("Staženo: {file}") } else { format!("Stažení selhalo: {file}") });
                self.push_state();
            }
        }
        true
    }
}

// ---------------------------------------------------------------- pomocné funkce

/// Připojí se k serveru dané adresy dopředu (DNS + TCP + šifrování), ať se stránka po Enteru nebo
/// kliknutí začne stahovat hned. Nic se neposílá. V anonymním okně a přes Tor nikdy.
pub fn warm_up(store: &Store, url: &str) {
    if store::is_private() || !(url.starts_with("https://") || url.starts_with("http://")) || is_internal(url) {
        return;
    }
    let kind = {
        let d = lock(store);
        if !d.settings.preconnect {
            return;
        }
        engine_for(&d, url)
    };
    match kind {
        EngineKind::Servo => net::connector::preconnect(url),
        // systémový engine má vlastní spojení – pomůže aspoň adresa serveru v mezipaměti systému
        EngineKind::System => net::connector::warm_dns(url),
    }
}

/// Měření startu: `FERROX_TIMING=1` vypíše, kolik ms od spuštění co trvalo.
pub fn startup_mark(what: &str) {
    static START: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    if let Some(start) = START.get_or_init(|| std::env::var_os("FERROX_TIMING").map(|_| Instant::now())) {
        eprintln!("[start] {:>5} ms  {what}", start.elapsed().as_millis());
    }
}

fn page_title(page: &str) -> &'static str {
    match page {
        "historie" => "Historie",
        "stazene" => "Stažené soubory",
        "stity" => "Štíty",
        "nastaveni" => "Nastavení",
        "hesla" => "Hesla",
        "zalozky" => "Záložky",
        _ => "Nová karta",
    }
}

/// Spustí nový proces Ferroxu jako anonymní okno (`tor` = okno přes Tor).
fn spawn_private_window(tor: bool) -> std::io::Result<()> {
    spawn_window(if tor { "--tor" } else { "--private" }, None)
}

/// Spustí nové okno Ferroxu (`mode` = `--window` / `--private` / `--tor`), volitelně rovnou s adresou.
fn spawn_window(mode: &str, url: Option<&str>) -> std::io::Result<()> {
    // Linux AppImage: spustit znovu samotný AppImage (vnitřní soubory zmizí, až se tohle okno zavře)
    let exe = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .map_or_else(std::env::current_exe, Ok)?;
    // nové okno si čte stejný profil → musí být celý na disku
    store::flush();
    let mut cmd = std::process::Command::new(exe);
    cmd.arg(mode);
    if let Some(url) = url {
        cmd.arg(url);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // bez okna konzole
        cmd.creation_flags(0x0800_0000);
    }
    cmd.spawn().map(|_| ())
}

/// Umí tenhle systém okno přes Tor? (macOS: proxy pro WebKit až od macOS 14)
fn tor_supported() -> bool {
    #[cfg(target_os = "macos")]
    return mac_tor::supported();
    #[cfg(not(target_os = "macos"))]
    true
}

/// Windows: parametry WebView2 pro okno přes Tor. Proxy SOCKS5 (adresy překládá až Tor),
/// zákaz vlastního DNS (žádný únik dotazů mimo Tor) a WebRTC jen přes proxy (neprozradí IP).
#[cfg(windows)]
fn tor_browser_args(port: u16) -> String {
    format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
         --proxy-server=socks5://127.0.0.1:{port} \
         --host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE 127.0.0.1\" \
         --force-webrtc-ip-handling-policy=disable_non_proxied_udp \
         --webrtc-ip-handling-policy=disable_non_proxied_udp"
    )
}

/// macOS 14+: proxy pro WebKit (`WKWebsiteDataStore.proxyConfigurations`). Funkce frameworku
/// Network se hledají až za běhu, aby Ferrox dál startoval i na starších macOS.
#[cfg(target_os = "macos")]
mod mac_tor {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, sel};
    use std::ffi::{CString, c_char, c_void};

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    type CreateHost = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut AnyObject;
    type CreateSocks = unsafe extern "C" fn(*mut AnyObject) -> *mut AnyObject;

    fn syms() -> Option<(CreateHost, CreateSocks)> {
        unsafe {
            let h = dlopen(c"/System/Library/Frameworks/Network.framework/Network".as_ptr(), 1);
            if h.is_null() {
                return None;
            }
            let host = dlsym(h, c"nw_endpoint_create_host".as_ptr());
            let socks = dlsym(h, c"nw_proxy_config_create_socksv5".as_ptr());
            if host.is_null() || socks.is_null() {
                return None;
            }
            Some((std::mem::transmute::<*mut c_void, CreateHost>(host), std::mem::transmute::<*mut c_void, CreateSocks>(socks)))
        }
    }

    pub fn supported() -> bool {
        syms().is_some()
            && unsafe { msg_send![class!(WKWebsiteDataStore), instancesRespondToSelector: sel!(setProxyConfigurations:)] }
    }

    /// Nastaví kartě proxy. `false` = nepovedlo se (karta se pak nesmí použít).
    pub fn apply(webview: &wry::WebView, port: u16) -> bool {
        use wry::WebViewExtMacOS;
        if !supported() {
            return false;
        }
        let Some((create_host, create_socks)) = syms() else { return false };
        let Ok(port) = CString::new(port.to_string()) else { return false };
        unsafe {
            let endpoint = create_host(c"127.0.0.1".as_ptr(), port.as_ptr());
            let Some(endpoint) = Retained::from_raw(endpoint) else { return false };
            let Some(config) = Retained::from_raw(create_socks(Retained::as_ptr(&endpoint) as *mut AnyObject)) else {
                return false;
            };
            let wk = webview.webview();
            let store: Option<Retained<AnyObject>> = msg_send![&*wk.configuration(), websiteDataStore];
            let Some(store) = store else { return false };
            let list: Retained<AnyObject> = msg_send![class!(NSArray), arrayWithObject: &*config];
            let _: () = msg_send![&*store, setProxyConfigurations: &*list];
            true
        }
    }
}

/// Složka systémového enginu pro anonymní okno (smaže se při zavření, případně při dalším startu).
fn private_web_dir() -> PathBuf {
    shields::data_dir().join(format!("anonymni-{}", std::process::id()))
}

/// Uklidí složky po anonymních oknech: Linux – po spadlých oknech; Windows – složky z verze 0.5.0
/// (od 0.5.3 jede anonymní okno ve sdílené složce v režimu InPrivate). Složku běžícího okna nemaže.
fn clean_private_dirs() {
    #[cfg(target_os = "linux")]
    {
        let Ok(entries) = std::fs::read_dir(shields::data_dir()) else { return };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(pid) = name.strip_prefix("anonymni-").and_then(|p| p.parse::<u32>().ok()) else { continue };
            if pid != std::process::id() && !Path::new(&format!("/proc/{pid}")).exists() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    #[cfg(windows)]
    {
        let Ok(entries) = std::fs::read_dir(shields::data_dir()) else { return };
        for e in entries.flatten() {
            let path = e.path();
            if !path.is_dir() || !e.file_name().to_string_lossy().starts_with("anonymni-") || path == private_web_dir() {
                continue;
            }
            let lock = path.with_extension("lock");
            // zámek jde otevřít (nebo chybí) → okno už neběží
            let alive = lock.exists() && std::fs::OpenOptions::new().write(true).open(&lock).is_err();
            if !alive && std::fs::remove_dir_all(&path).is_ok() {
                let _ = std::fs::remove_file(&lock);
            }
        }
    }
}

const TAB_CMDS: [&str; 9] = ["tab1", "tab2", "tab3", "tab4", "tab5", "tab6", "tab7", "tab8", "tab9"];

/// Ctrl+číslo → pořadí karty. Česká klávesnice má na číslech „+ěščřžýáí“ – ty se berou taky
/// (kromě „+“, to zůstává přiblížení), takže stačí Ctrl+ě, Ctrl+š… bez Shiftu.
fn tab_number_key(ch: &str) -> Option<usize> {
    let mut it = ch.chars();
    let (Some(c), None) = (it.next(), it.next()) else { return None };
    match c {
        '1'..='9' => Some(c as usize - '0' as usize),
        _ => "ěščřžýáí".chars().position(|x| x == c).map(|i| i + 2),
    }
}

/// Klávesové zkratky prohlížeče, když je fokus ve stránce v Servu.
fn shortcut(ev: &tao::event::KeyEvent, mods: ModifiersState) -> Option<&'static str> {
    use tao::keyboard::Key;
    let ctrl = mods.control_key() || mods.super_key();
    let alt = mods.alt_key();
    let ch = match &ev.logical_key {
        Key::Character(c) => c.to_lowercase(),
        _ => String::new(),
    };
    let shift = mods.shift_key();
    if alt && shift && !ctrl && ev.physical_key == tao::keyboard::KeyCode::KeyN {
        return Some("tor");
    }
    if ctrl && !alt {
        use tao::keyboard::KeyCode as C;
        if shift && ev.physical_key == C::KeyT {
            return Some("reopentab");
        }
        if shift && ev.physical_key == C::KeyN {
            return Some("private");
        }
        if shift && ev.physical_key == C::KeyB {
            return Some("bookmarksbar");
        }
        if shift && ev.physical_key == C::KeyC {
            return Some("copylink");
        }
        if !shift && ev.physical_key == C::KeyN {
            return Some("window");
        }
        if let Some(n) = tab_number_key(&ch) {
            return Some(TAB_CMDS[n - 1]);
        }
    }
    Some(match (&ev.logical_key, ctrl, alt) {
        (_, true, false) if ch == "t" => "newtab",
        (_, true, false) if ch == "w" => "closetab",
        (_, true, false) if ch == "l" => "focusurl",
        (_, true, false) if ch == "r" => "reload",
        (_, true, false) if ch == "d" => "bookmark",
        (_, true, false) if ch == "h" => "history",
        (_, true, false) if ch == "j" => "downloads",
        (_, true, false) if ch == "f" => "find",
        (_, true, false) if ch == "p" => "print",
        (_, true, false) if ch == "+" || ch == "=" => "zoomin",
        (_, true, false) if ch == "-" => "zoomout",
        (_, true, false) if ch == "0" => "zoomreset",
        (Key::Tab, true, false) => {
            if mods.shift_key() { "prevtab" } else { "nexttab" }
        }
        (Key::PageUp, true, false) => "prevtab",
        (Key::PageDown, true, false) => "nexttab",
        (Key::ArrowLeft, false, true) => "back",
        (Key::ArrowRight, false, true) => "forward",
        (Key::Home, false, true) => "home",
        (Key::F5, false, false) => "reload",
        (Key::F3, false, false) => {
            if mods.shift_key() { "findprev" } else { "findnext" }
        }
        (Key::F9, false, false) => "reader",
        (Key::F11, false, false) => "fullscreen",
        (Key::F12, false, false) => "devtools",
        (Key::BrowserBack, _, _) => "back",
        (Key::BrowserForward, _, _) => "forward",
        _ => return None,
    })
}

/// Odkazy z dalších spuštění Ferroxu (výchozí prohlížeč) otevírat v tomhle okně.
fn listen_external(proxy: &EventLoopProxy<UserEvent>) {
    let p = Mutex::new(proxy.clone());
    instance::listen(move |url| {
        if let Ok(p) = p.lock() {
            let _ = p.send_event(UserEvent::External(url));
        }
    });
}

/// Adresa z příkazové řádky (např. `ferrox.exe https://seznam.cz`). Když je Ferrox výchozí
/// prohlížeč, systém sem pošle odkaz nebo cestu k .html souboru.
fn start_url(search: &str) -> Option<String> {
    std::env::args().skip(1).find(|a| !a.starts_with("--")).map(|a| {
        let path = Path::new(&a);
        if path.is_file() {
            let abs = path.canonicalize().unwrap_or(path.to_path_buf());
            let s = abs.to_string_lossy().replace('\\', "/");
            format!("file:///{}", s.trim_start_matches("//?/").trim_start_matches('/'))
        } else {
            resolve_input(&a, search)
        }
    })
}

/// Z textu v adresním řádku udělá URL (adresa → https://…, jinak hledání).
fn resolve_input(input: &str, search: &str) -> String {
    let s = input.trim();
    let lower = s.to_lowercase();
    let schemes = ["http://", "https://", "file://", "about:", "view-source:", "data:", "ferrox:"];
    if schemes.iter().any(|p| lower.starts_with(p)) {
        return s.to_string();
    }
    if lower.starts_with("localhost") || lower.starts_with("127.0.0.1") {
        return format!("http://{s}");
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or("");
    let tld = host.rsplit('.').next().unwrap_or("");
    let looks_like_domain = !s.contains(' ')
        && host.contains('.')
        && !host.starts_with('.')
        && tld.len() >= 2
        && tld.chars().any(|c| c.is_ascii_alphabetic())
        && tld.chars().all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '-');
    if looks_like_domain {
        format!("https://{s}")
    } else {
        format!("{search}{}", url_encode(s))
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(b) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn file_name_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let raw = path.rsplit('/').next().unwrap_or("");
    let name: String = percent_decode(raw)
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() || is_bidi_or_invisible(c) { '_' } else { c })
        .collect();
    let mut name = name.trim().trim_matches('.').trim().to_string();
    // rezervované názvy Windows (CON, NUL, COM1.txt …)
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        name.insert(0, '_');
    }
    // max. ~200 bajtů (Linux/macOS mají limit 255 bajtů, čeština má víc bajtů na znak)
    if name.len() > 200 {
        let ext: String = name.rsplit_once('.').map(|(_, e)| e.chars().take(16).collect()).unwrap_or_default();
        let mut head = String::new();
        for c in name.chars() {
            if head.len() + c.len_utf8() > 180 {
                break;
            }
            head.push(c);
        }
        name = if ext.is_empty() { head } else { format!("{head}.{ext}") };
    }
    if name.is_empty() { "stazeny-soubor".into() } else { name }
}

/// Znaky, kterými jde zamaskovat příponu (`faktura\u{202E}fdp.exe` se ukáže jako `fakturaexe.pdf`).
fn is_bidi_or_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | '\u{061C}')
}

/// Spustitelný soubor (otevření = spuštění programu) → před otevřením se ptát.
fn is_executable_file(path: &Path) -> bool {
    const EXEC: &[&str] = &[
        "exe", "msi", "msix", "appx", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse",
        "wsf", "wsh", "hta", "cpl", "lnk", "jar", "reg", "dll", "app", "pkg", "command", "sh", "run",
        "appimage", "deb", "rpm", "desktop", "bin", "py", "pl", "url", "website", "application",
        "appref-ms", "msc", "chm", "iso", "img", "vhd", "vhdx", "xll", "library-ms", "settingcontent-ms",
        "wsc", "sct", "inf", "scf", "mht", "mhtml", "dmg", "terminal", "tool", "workflow", "scpt",
        "fileloc", "inetloc", "msp", "gadget", "ps1xml", "psm1", "jnlp",
    ];
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| EXEC.contains(&e.as_str()))
}

/// `soubor.zip` → `soubor (1).zip`, pokud už existuje.
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (1..10_000)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Stáhne soubor (vedlejší vlákno). `progress(staženo, celkem)` se volá max. 4× za sekundu.
#[cfg_attr(not(windows), allow(unused_variables))]
fn download_to(url: &str, path: &Path, mut file: std::fs::File, progress: impl Fn(u64, u64)) -> bool {
    use std::io::{Read, Write};
    // okno přes Tor: nic nestahovat mimo Tor (stahuje jen systémový engine přes proxy)
    if tor::enabled() {
        return false;
    }
    let resp = match ureq::get(url).header("User-Agent", concat!("Mozilla/5.0 Ferrox/", env!("CARGO_PKG_VERSION"))).call() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[stahování] {url}: {e}");
            return false;
        }
    };
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    // Windows: „Mark of the Web“ – soubor z internetu, SmartScreen se před spuštěním zeptá
    #[cfg(windows)]
    {
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        // bez jména/hesla v adrese a bez parametrů (tokeny) – jako Chrome
        let host_url = url::Url::parse(url)
            .map(|mut u| {
                let _ = u.set_username("");
                let _ = u.set_password(None);
                u.set_query(None);
                u.set_fragment(None);
                u.to_string()
            })
            .unwrap_or_default();
        let _ = std::fs::write(PathBuf::from(ads), format!("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl={host_url}\r\n"));
    }
    let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut got = 0u64;
    let mut last = Instant::now();
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if file.write_all(&buf[..n]).is_err() {
                    return false;
                }
                got += n as u64;
                if last.elapsed() > Duration::from_millis(250) {
                    progress(got, total);
                    last = Instant::now();
                }
            }
            Err(e) => {
                eprintln!("[stahování] {url}: {e}");
                return false;
            }
        }
    }
    progress(got, total.max(got));
    true
}

/// Otevře soubor/složku v systému (`reveal` = ukázat soubor ve složce).
fn open_path(path: &Path, reveal: bool) {
    use std::process::Command;
    let result = if cfg!(windows) {
        // plná cesta – jinak by Windows hledal explorer.exe nejdřív ve složce aplikace
        let explorer = std::env::var_os("WINDIR")
            .map(|w| PathBuf::from(w).join("explorer.exe"))
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\explorer.exe"));
        if reveal {
            Command::new(explorer).arg(format!("/select,{}", path.display())).spawn()
        } else {
            Command::new(explorer).arg(path).spawn()
        }
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        if reveal {
            c.arg("-R");
        }
        c.arg(path).spawn()
    } else {
        let target = if reveal { path.parent().unwrap_or(path) } else { path };
        Command::new("xdg-open").arg(target).spawn()
    };
    if let Err(e) = result {
        eprintln!("Nepodařilo se otevřít {}: {e}", path.display());
    }
}

/// Linux/macOS: převod seznamů na content-blocker pravidla trvá chvilku → vedlejší vlákno.
#[cfg(not(windows))]
fn spawn_content_rules(proxy: EventLoopProxy<UserEvent>) {
    std::thread::spawn(move || {
        if let Some(json) = shields::build_content_rules(&shields::load_cached_lists()) {
            let _ = proxy.send_event(UserEvent::ContentRules(json));
        }
    });
}

#[cfg(target_os = "macos")]
fn mac_menu() -> muda::Menu {
    use muda::{Menu, PredefinedMenuItem as P, Submenu};
    let menu = Menu::new();
    let app = Submenu::new("Ferrox", true);
    let _ = app.append_items(&[
        &P::about(None, None),
        &P::separator(),
        &P::hide(None),
        &P::hide_others(None),
        &P::show_all(None),
        &P::separator(),
        &P::quit(None),
    ]);
    let edit = Submenu::new("Úpravy", true);
    let _ = edit.append_items(&[
        &P::undo(None),
        &P::redo(None),
        &P::separator(),
        &P::cut(None),
        &P::copy(None),
        &P::paste(None),
        &P::select_all(None),
    ]);
    let window = Submenu::new("Okno", true);
    let _ = window.append_items(&[&P::minimize(None), &P::fullscreen(None)]);
    let _ = menu.append_items(&[&app, &edit, &window]);
    menu.init_for_nsapp();
    menu
}

/// macOS: ať webview při tažení za okraj okna rostou s oknem hned (horní okraj zůstane na místě),
/// ne až po přepočtu rozvržení – jinak lišta a stránka během tažení poskakují.
/// `fill` = obsah karty (šířka i výška), jinak lišta (jen šířka).
#[cfg(target_os = "macos")]
fn mac_autoresize(webview: &WebView, fill: bool) {
    use objc2_app_kit::NSAutoresizingMaskOptions as M;
    use wry::WebViewExtMacOS;
    let mask = if fill { M::ViewWidthSizable | M::ViewHeightSizable } else { M::ViewWidthSizable | M::ViewMinYMargin };
    #[allow(unused_unsafe)]
    unsafe {
        webview.webview().setAutoresizingMask(mask)
    };
}

/// macOS: jak dlouho smí trvat dvojklik (Nastavení systému → Myš).
#[cfg(target_os = "macos")]
fn mac_double_click_interval() -> f64 {
    use objc2::{class, msg_send};
    let iv: f64 = unsafe { msg_send![class!(NSEvent), doubleClickInterval] };
    if iv > 0.05 && iv < 5.0 { iv } else { 0.5 }
}

/// macOS: dvojklik na záhlaví okna podle nastavení systému („Při dvojkliku na záhlaví okna“):
/// zvětšit (výchozí), minimalizovat, nebo nic.
#[cfg(target_os = "macos")]
fn mac_titlebar_double_click(window: &tao::window::Window) {
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSString;
    use tao::platform::macos::WindowExtMacOS;
    let ns_window = window.ns_window() as *mut AnyObject;
    if ns_window.is_null() {
        return;
    }
    let action: Option<Retained<NSString>> = unsafe {
        let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let key = NSString::from_str("AppleActionOnDoubleClick");
        msg_send![&*defaults, stringForKey: &*key]
    };
    let action = action.map(|a| a.to_string()).unwrap_or_default();
    unsafe {
        match action.as_str() {
            "None" => {}
            "Minimize" => {
                let _: () = msg_send![ns_window, miniaturize: None::<&AnyObject>];
            }
            // "Maximize" / "Fill" / nenastaveno
            _ => {
                let _: () = msg_send![ns_window, zoom: None::<&AnyObject>];
            }
        }
    }
}

/// Linux: myš nad plochou Serva chodí přímo z GTK (souřadnice v logických px plochy).
#[cfg(target_os = "linux")]
fn connect_linux_pointer(area: &gtk::DrawingArea, queue: Rc<RefCell<Vec<Pointer>>>, proxy: EventLoopProxy<UserEvent>) {
    use gtk::{gdk, glib::Propagation, prelude::*};
    area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::SMOOTH_SCROLL_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK,
    );
    let push = {
        let queue = queue.clone();
        move |p: Pointer| {
            queue.borrow_mut().push(p);
            let _ = proxy.send_event(UserEvent::ServoWake);
        }
    };
    let scale = |w: &gtk::DrawingArea| w.scale_factor() as f64;
    let p = push.clone();
    area.connect_motion_notify_event(move |w, e| {
        let (x, y) = e.position();
        let s = scale(w);
        p(Pointer::Move((x * s) as f32, (y * s) as f32));
        Propagation::Stop
    });
    let p = push.clone();
    area.connect_button_press_event(move |w, e| {
        if e.event_type() != gdk::EventType::ButtonPress {
            return Propagation::Stop; // dvojklik si Servo pozná samo
        }
        let (x, y) = e.position();
        let s = scale(w);
        let button = match e.button() {
            1 => 0,
            2 => 1,
            3 => 2,
            8 => 3,
            9 => 4,
            n => n as u16,
        };
        p(Pointer::Button { down: true, button, x: (x * s) as f32, y: (y * s) as f32 });
        Propagation::Stop
    });
    let p = push.clone();
    area.connect_button_release_event(move |w, e| {
        let (x, y) = e.position();
        let s = scale(w);
        let button = match e.button() {
            1 => 0,
            2 => 1,
            3 => 2,
            8 => 3,
            9 => 4,
            n => n as u16,
        };
        p(Pointer::Button { down: false, button, x: (x * s) as f32, y: (y * s) as f32 });
        Propagation::Stop
    });
    let p = push.clone();
    area.connect_scroll_event(move |w, e| {
        let (x, y) = e.position();
        let s = scale(w);
        const LINE: f64 = 60.0;
        let (x, y) = ((x * s) as f32, (y * s) as f32);
        // zuby kolečka → plynulý posun v okně; touchpad (Smooth) už plynulý je
        let line = |dx: f64, dy: f64| Pointer::WheelLine { dx, dy, x, y };
        p(match e.direction() {
            // zub = 3 řádky (jako výchozí nastavení na Windows)
            gdk::ScrollDirection::Up => line(0.0, 3.0),
            gdk::ScrollDirection::Down => line(0.0, -3.0),
            gdk::ScrollDirection::Left => line(3.0, 0.0),
            gdk::ScrollDirection::Right => line(-3.0, 0.0),
            _ => {
                let (dx, dy) = e.delta();
                Pointer::Wheel { dx: -dx * LINE, dy: -dy * LINE, x, y }
            }
        });
        Propagation::Stop
    });
    let p = push;
    area.connect_leave_notify_event(move |_, _| {
        p(Pointer::Leave);
        Propagation::Proceed
    });
}

// ---------------------------------------------------------------- main

fn main() -> wry::Result<()> {
    // Linux: Servo kreslí do X11 okna → i na Waylandu poběžíme přes XWayland
    #[cfg(target_os = "linux")]
    if std::env::var_os("GDK_BACKEND").is_none() {
        // SAFETY: ještě neběží žádná další vlákna
        unsafe { std::env::set_var("GDK_BACKEND", "x11") };
    }
    startup_mark("spuštěno");
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    // anonymní okno: `ferrox --private` (Ctrl+Shift+N)
    // okno přes Tor: `ferrox --tor` (Alt+Shift+N) – vždy zároveň anonymní, bez Serva
    let tor_mode = std::env::args().skip(1).any(|a| a == "--tor");
    if tor_mode && !tor_supported() {
        eprintln!("[tor] okno přes Tor potřebuje macOS 14 nebo novější");
        return Ok(());
    }
    let private = tor_mode || std::env::args().skip(1).any(|a| a == "--private" || a == "--incognito");
    if private {
        store::set_private();
    }
    clean_private_dirs();
    // další okno (karta vytažená z lišty, Ctrl+N) – běží samostatně vedle hlavního
    let secondary = std::env::args().skip(1).any(|a| a == "--window");

    let data = store::load();
    startup_mark("profil načtený");
    let start = start_url(data.search_url());
    // Ferrox už běží → odkaz převezme jeho okno (macOS tohle řeší systém)
    if !private && !secondary && !cfg!(target_os = "macos") && instance::hand_over(start.as_deref()) {
        return Ok(());
    }
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // okno přes Tor: Tor se připojuje na pozadí, port proxy je známý hned
    let tor_port = if tor_mode {
        // (Mutex: proxy okna nemusí být na všech systémech Sync, zpětné volání Toru ano)
        let p = Mutex::new(proxy.clone());
        match tor::start(&shields::data_dir().join("tor"), move |st| {
            if let Ok(p) = p.lock() {
                let _ = p.send_event(UserEvent::TorStatus(st));
            }
        }) {
            Ok(port) => Some(port),
            Err(e) => {
                // bez proxy by okno šlo mimo Tor → raději vůbec neotevřít
                eprintln!("[tor] nepodařilo se spustit: {e}");
                return Ok(());
            }
        }
    } else {
        None
    };

    let builder = WindowBuilder::new()
        .with_title(if tor_mode {
            "Ferrox (Tor)"
        } else if private {
            "Ferrox (anonymní okno)"
        } else {
            "Ferrox"
        })
        .with_theme(Some(Theme::Dark))
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(480.0, 320.0))
        .with_window_icon(Icon::from_rgba(include_bytes!("../assets/icon64.rgba").to_vec(), 64, 64).ok());
    // Bez systémového pruhu okna – karty jsou až úplně nahoře (jako v Chrome).
    // Windows: bez rámu, ale se stínem (za něj jde okno roztáhnout); tlačítka okna kreslí lišta.
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_decorations(false).with_undecorated_shadow(true)
    };
    // macOS: nativní „semafor“ zůstane, jen pruh s názvem zprůhlední a obsah sahá až nahoru.
    #[cfg(target_os = "macos")]
    let builder = {
        use tao::platform::macos::WindowBuilderExtMacOS;
        builder.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
    };
    #[cfg(target_os = "linux")]
    let builder = builder.with_decorations(false);
    let window = builder.build(&event_loop).expect("nepodařilo se vytvořit okno");
    startup_mark("okno");

    if !private && !secondary && !cfg!(target_os = "macos") {
        listen_external(&proxy);
    }

    // --- štíty: engine z uložených seznamů, aktualizace na pozadí
    let total_blocked = Arc::new(AtomicU64::new(data.settings.total_blocked));
    let disabled: HashSet<String> = data.settings.shields_disabled.iter().cloned().collect();
    let shields = Rc::new(Shields::new(disabled, total_blocked.clone()));
    *shields.domains.borrow_mut() = data.settings.blocked_domains.clone();
    shields::set_cookie_banners(data.settings.cookie_banners);
    shields.load_in_background();
    let store: Store = Arc::new(Mutex::new(data));

    // --- automatické aktualizace: kontrola chvíli po startu a pak každých 6 hodin
    // (jde vypnout v Nastavení → Aktualizace; ruční kontrola funguje vždy)
    // (anonymní okno aktualizace neřeší – stará se o ně běžné okno)
    if !private {
        updater::record_running_version();
    }
    updater::set_auto(lock(&store).settings.auto_update && !private);
    if !private {
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            loop {
                if updater::auto_enabled() {
                    if let Some((version, path)) = updater::check_and_download() {
                        let _ = p.send_event(UserEvent::UpdateReady(version, path));
                    }
                }
                std::thread::sleep(updater::CHECK_EVERY);
            }
        });
    }

    if !private && shields::lists_need_update() {
        let p = proxy.clone();
        std::thread::spawn(move || {
            if shields::download_lists() > 0 {
                let _ = p.send_event(UserEvent::FiltersDownloaded(NewEngine(shields::rebuild_engine())));
            }
        });
    }

    startup_mark("štíty");
    // --- horní lišta
    let scale = window.scale_factor();
    let size = window.inner_size().to_logical::<f64>(scale);
    // Windows: anonymní okno používá stejnou složku WebView2 jako běžné okno, karty ale běží
    // v režimu InPrivate (jako v Edge) – data se neukládají a nemusí se zakládat nový profil,
    // takže okno naskočí skoro hned (prohlížečový proces WebView2 už běží z běžného okna).
    // Linux: vlastní dočasná složka (incognito by dal každé kartě zvlášť cookies).
    // Windows + Tor: vlastní složka WebView2 (jiné parametry prohlížeče = jiný proces WebView2).
    let web_dir = if private && !cfg!(windows) {
        private_web_dir()
    } else if tor_mode {
        shields::data_dir().join("WebView2-tor")
    } else {
        shields::data_dir().join("WebView2")
    };
    let mut web_context = WebContext::new(Some(web_dir));
    let p_ui = proxy.clone();
    let p_ui_nav = proxy.clone();
    let ui = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_bounds(Rect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: WryLogicalSize::new(size.width, UI_HEIGHT).into(),
        })
        .with_html(pages::with_fonts(UI_HTML))
        // lišta je privilegovaná stránka – nikdy ji nenahradit webem (např. přetažený odkaz);
        // odkaz se místo toho otevře v nové kartě
        .with_navigation_handler(move |url| {
            let lower = url.to_ascii_lowercase();
            let web = lower.starts_with("http:") || lower.starts_with("https:");
            if web || lower.starts_with("file:") || lower.starts_with("ftp:") {
                if web {
                    let _ = p_ui_nav.send_event(UserEvent::OpenTab(url));
                }
                return false;
            }
            true
        })
        .with_background_color((11, 11, 12, 255))
        .with_devtools(cfg!(debug_assertions))
        .with_hotkeys_zoom(false)
        .with_ipc_handler(move |req: Request<String>| {
            let _ = p_ui.send_event(UserEvent::Ui(req.into_body()));
        });
    // Windows: všechna webview v jednom procesu musí mít stejné parametry prohlížeče
    #[cfg(windows)]
    let ui = match tor_port {
        Some(port) => {
            use wry::WebViewBuilderExtWindows;
            ui.with_additional_browser_args(tor_browser_args(port))
        }
        None => ui,
    };

    #[cfg(target_os = "linux")]
    let fixed = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        let fixed = gtk::Fixed::new();
        let vbox = window.default_vbox().expect("GTK okno");
        vbox.pack_start(&fixed, true, true, 0);
        // tmavé pozadí okna – je vidět v 5px okraji pro roztahování (jinak bílý rámeček)
        let css = gtk::CssProvider::new();
        if css.load_from_data(b"window, window * { background-color: #0b0b0c; }").is_ok() {
            if let Some(screen) = gtk::prelude::GtkWindowExt::screen(window.gtk_window()) {
                gtk::StyleContext::add_provider_for_screen(&screen, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
        }
        fixed.show_all();
        fixed
    };
    #[cfg(target_os = "linux")]
    let key_mods = {
        use gtk::{gdk::ModifierType, prelude::*};
        use tao::platform::unix::WindowExtUnix;
        let mods = Rc::new(std::cell::Cell::new(ModifiersState::empty()));
        let shared = mods.clone();
        window.gtk_window().connect_key_press_event(move |_, ev| {
            let state = ev.state();
            let mut m = ModifiersState::empty();
            for (gdk, tao) in [
                (ModifierType::CONTROL_MASK, ModifiersState::CONTROL),
                (ModifierType::SHIFT_MASK, ModifiersState::SHIFT),
                (ModifierType::MOD1_MASK, ModifiersState::ALT),
                (ModifierType::SUPER_MASK, ModifiersState::SUPER),
            ] {
                if state.contains(gdk) {
                    m |= tao;
                }
            }
            shared.set(m);
            gtk::glib::Propagation::Proceed
        });
        mods
    };
    // Pořadí lišty a Serva podle systému, ať se jejich start překrývá:
    // * Linux, macOS: WebKit rozjíždí svůj proces na pozadí → lišta první, Servo se staví mezitím
    // * Windows: vytvoření lišty čeká na proces WebView2 (stovky ms) → až po Servu, které se zatím
    //   rozjíždí na svých vláknech
    #[cfg(not(windows))]
    let ui = {
        #[cfg(target_os = "linux")]
        let ui = {
            use wry::WebViewBuilderExtUnix;
            ui.build_gtk(&fixed)?
        };
        #[cfg(target_os = "macos")]
        let ui = {
            let ui = ui.build_as_child(&window)?;
            mac_autoresize(&ui, false);
            ui
        };
        startup_mark("lišta vytvořená");
        ui
    };

    // --- vlastní engine Servo
    let content = LRect { x: 0.0, y: UI_HEIGHT, w: size.width, h: (size.height - UI_HEIGHT).max(1.0) };
    let content_px = PhysicalSize::new((content.w * scale) as u32, (content.h * scale) as u32);
    let pointer_queue: Rc<RefCell<Vec<Pointer>>> = Rc::new(RefCell::new(Vec::new()));
    // Servo neumí proxy → v okně přes Tor jede vše v systémovém enginu
    let servo_disabled = tor_mode || std::env::var_os("FERROX_NO_SERVO").is_some();

    #[cfg(target_os = "linux")]
    let surface = if servo_disabled { None } else { surface::create_in(&fixed, content) };
    #[cfg(not(target_os = "linux"))]
    let surface = if servo_disabled { None } else { surface::create(&window, content, scale) };

    let servo = surface.and_then(|s| {
        #[cfg(target_os = "linux")]
        connect_linux_pointer(&s.area, pointer_queue.clone(), proxy.clone());
        ServoEngine::new(s, content_px, scale, proxy.clone(), shields.clone(), store.clone(), CONTENT_JS)
    });
    if let Some(servo) = &servo {
        startup_mark("skript stránek");
        servo.surface.set_visible(false);
        lock(&store).servo_available = true;
        eprintln!("[servo] engine Servo běží");
    } else {
        eprintln!("[servo] Servo není k dispozici – vše poběží v systémovém enginu");
    }
    startup_mark("Servo");
    #[cfg(windows)]
    let ui = {
        let ui = ui.build_as_child(&window)?;
        startup_mark("lišta vytvořená");
        ui
    };

    #[cfg(not(windows))]
    let blocker = {
        let blocker = cb_block::ContentBlocker::new();
        let p = proxy.clone();
        let ready = proxy.clone();
        blocker.load_cached(move |found| {
            if !found {
                spawn_content_rules(p);
            }
            let _ = ready.send_event(UserEvent::BlockerReady);
        });
        // pojistka: nejpozději za 1,5 s se první stránka otevře i tak
        let p = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            let _ = p.send_event(UserEvent::BlockerReady);
        });
        blocker
    };

    let bookmarks_bar = lock(&store).settings.bookmarks_bar;
    let mut browser = Browser {
        window,
        web_context,
        ui,
        tabs: Vec::new(),
        active: 0,
        next_id: 1,
        fullscreen: false,
        page_fullscreen: None,
        shields,
        store,
        total_blocked,
        proxy,
        servo,
        mouse: (0.0, 0.0),
        mods: ModifiersState::empty(),
        content_focused: false,
        needs_paint: false,
        hold: None,
        surface_shown: false,
        blind: 0,
        pointer_queue,
        pending: HashMap::new(),
        login_nonce: HashMap::new(),
        dialog_guard: HashMap::new(),
        prev_nonce: HashMap::new(),
        key_guard: HashMap::new(),
        clipboard: RefCell::new(None),
        next_token: 0x1234_5678_9abc_def0 ^ store::now(),
        last_poll: Instant::now(),
        idle_polls: 0,
        focused: true,
        minimized: false,
        frame_interval: Duration::from_millis(16),
        frame_monitor: None,
        pw_pending: None,
        vault_used: Instant::now(),
        vault_nag: None,
        #[cfg(not(windows))]
        blocker,
        pending_start: None,
        update: None,
        closed: Vec::new(),
        last_private: None,
        tor_port,
        tor_status: tor::Status::default(),
        bg_after: None,
        state_dirty: std::cell::Cell::new(false),
        state_sent: RefCell::new(String::new()),
        spare: None,
        spare_at: None,
        last_input: Instant::now(),
        secondary,
        bookmarks_bar,
        sleep_check: Instant::now(),
        relayout_at: Vec::new(),
        session_saved: (Vec::new(), 0),
        session_check: Instant::now(),
        pending_restore: Vec::new(),
        pending_restore_active: 0,
        scroll_rem: (0.0, 0.0),
        scroll_at: (0.0, 0.0),
        scroll_tick: Instant::now(),
        scroll_tab: 0,
        #[cfg(target_os = "macos")]
        native_fs: false,
        #[cfg(target_os = "macos")]
        last_title_click: None,
        #[cfg(target_os = "linux")]
        fixed,
        #[cfg(target_os = "linux")]
        key_mods,
        #[cfg(target_os = "macos")]
        _menu: mac_menu(),
    };

    startup_mark("prohlížeč");
    browser.update_frame_interval();

    // první rozvržení (okraj okna bez rámu, plocha Serva)
    browser.layout();
    // Nastavení → Při spuštění: karty z minula (ne v anonymním okně, ne když přišel odkaz)
    let restore = {
        let d = lock(&browser.store);
        if start.is_none() && !private && !secondary && d.settings.restore_tabs {
            (d.settings.last_tabs.clone(), d.settings.last_active)
        } else {
            (Vec::new(), 0)
        }
    };
    browser.session_saved = restore.clone();
    if !private && !secondary {
        browser.open_pinned();
    }
    let start = start.unwrap_or_else(|| "ferrox://newtab".to_string());
    if !restore.0.is_empty() {
        if cfg!(windows) {
            browser.restore_session(restore.0, restore.1);
        } else {
            // systémový engine na Linuxu/macOS čeká na pravidla adblocku (BlockerReady)
            browser.pending_restore = restore.0;
            browser.pending_restore_active = restore.1;
            browser.pending_start = Some(start);
        }
    } else if cfg!(windows) || browser.route(&start) == EngineKind::Servo {
        // systémový engine na Linuxu/macOS čeká na pravidla adblocku; Servo blokuje samo
        browser.new_tab(&start, true);
    } else {
        browser.pending_start = Some(start);
    }
    browser.spare_at = Some(Instant::now() + SPARE_DELAY);
    startup_mark("první karta");

    event_loop.run(move |event, _target, control_flow| {
        let mut keep = true;
        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => keep = false,
                WindowEvent::Focused(f) => {
                    browser.focused = f;
                    if f {
                        browser.sync_data();
                    }
                    browser.wake_polling();
                }
                // přesun na jiný monitor (jiná obnovovací frekvence)
                WindowEvent::Moved(_) => browser.update_frame_interval(),
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    // Windows hlásí minimalizaci jako velikost 0×0
                    let inner = browser.window.inner_size();
                    browser.minimized = inner.width == 0 || inner.height == 0;
                    // okno mohlo přejít na jiný monitor (např. 60 Hz → 144 Hz)
                    browser.update_frame_interval();
                    let scale = browser.scale();
                    if let Some(servo) = &mut browser.servo {
                        if (servo.scale as f64 - scale).abs() > f64::EPSILON {
                            let views: Vec<&servo::WebView> = browser
                                .tabs
                                .iter()
                                .filter_map(|t| match &t.view {
                                    View::Servo(wv) => Some(wv),
                                    _ => None,
                                })
                                .collect();
                            servo.set_scale(scale, &views);
                        }
                    }
                    #[cfg(target_os = "macos")]
                    {
                        // celá obrazovka skončila zeleným tlačítkem / menu (ne přes F11) → vrátit lištu
                        let native = browser.window.fullscreen().is_some();
                        if browser.native_fs && !native && browser.fullscreen {
                            browser.toggle_fullscreen();
                        }
                        browser.native_fs = native;
                    }
                    browser.layout();
                    // ikona maximalizovat / obnovit v liště
                    browser.push_state();
                    let now = Instant::now();
                    browser.relayout_at = vec![now + Duration::from_millis(150), now + Duration::from_millis(600)];
                    // macOS: při tažení za okraj neběží hlavní smyčka (MainEventsCleared) →
                    // Servo přepočítat a vykreslit hned, jinak se stránka natahuje a poskakuje
                    #[cfg(target_os = "macos")]
                    if browser.servo.is_some() {
                        keep = browser.servo_events();
                        browser.paint();
                    }
                }
                WindowEvent::ModifiersChanged(m) => browser.mods = m,
                WindowEvent::CursorMoved { position, .. } => {
                    browser.mouse = (position.x, position.y);
                    browser.window_pointer("move", 0, (0.0, 0.0));
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    browser.wake_polling();
                    let b = match button {
                        MouseButton::Left => 0,
                        MouseButton::Middle => 1,
                        MouseButton::Right => 2,
                        MouseButton::Other(n) => n,
                        _ => 0,
                    };
                    let kind = if state == ElementState::Pressed { "down" } else { "up" };
                    browser.window_pointer(kind, b, (0.0, 0.0));
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    browser.wake_polling();
                    match delta {
                        // kolečko myši (zuby) → plynulý posun
                        MouseScrollDelta::LineDelta(x, y) => browser.window_pointer("wheel_line", 0, (x as f64, y as f64)),
                        // touchpad / Magic Mouse – už plynulé od systému
                        MouseScrollDelta::PixelDelta(p) => browser.window_pointer("wheel", 0, (p.x, p.y)),
                        _ => {}
                    }
                }
                WindowEvent::KeyboardInput { event, .. } => {
                    browser.wake_polling();
                    keep = browser.key(&event);
                }
                _ => {}
            },
            // macOS: odkazy/soubory otevřené z jiných aplikací (výchozí prohlížeč)
            Event::Opened { urls } => {
                for url in urls {
                    if browser.pending_start.is_some() {
                        browser.pending_start = Some(url.to_string());
                    } else {
                        browser.new_tab(url.as_str(), true);
                    }
                }
            }
            Event::UserEvent(ev) => keep = browser.handle(ev),
            Event::MainEventsCleared => {
                browser.autosave_session();
                browser.sleep_idle_tabs();
                // dorovnání rozvržení po změně velikosti okna
                if browser.relayout_at.first().is_some_and(|t| Instant::now() >= *t) {
                    let now = Instant::now();
                    browser.relayout_at.retain(|t| *t > now);
                    browser.layout();
                    browser.push_state();
                }
                // Linux: myš z GTK plochy
                let pointers: Vec<Pointer> = std::mem::take(&mut *browser.pointer_queue.borrow_mut());
                if pointers.iter().any(|p| !matches!(p, Pointer::Move(..) | Pointer::Leave)) {
                    browser.wake_polling();
                }
                for p in pointers {
                    browser.pointer(p);
                }
                if browser.servo.is_some() {
                    browser.scroll_step();
                    keep = browser.servo_events();
                    browser.poll_servo();
                    browser.paint();
                }
                // trezor s hlavním heslem se po 15 minutách nečinnosti sám zamkne
                if browser.vault_used.elapsed() > Duration::from_secs(15 * 60) {
                    browser.vault_used = Instant::now();
                    if let Some(v) = lock(&browser.store).vault.as_mut() {
                        if v.has_master() && !v.is_locked() {
                            v.lock();
                            eprintln!("[hesla] trezor zamčen po nečinnosti");
                        }
                    }
                }
                // počítadlo zablokovaných se mění z handleru požadavků → překreslit lištu
                if browser.shields.dirty.replace(false) {
                    browser.push_state();
                }
                let late = browser.hold.as_ref().is_some_and(|h| Instant::now() >= h.until);
                if late && browser.active_tab().is_some_and(|t| t.kind() == EngineKind::System) {
                    browser.reveal_system();
                }
                browser.render_state();
                browser.prepare_spare();
            }
            _ => {}
        }
        if !keep {
            if !private && !secondary {
                instance::close();
            }
            browser.sync_data();
            browser.save_settings();
            store::flush();
            if store::is_private() {
                // zavřít stránky (uvolní složku) a smazat data anonymního okna
                browser.tabs.clear();
                if !cfg!(windows) {
                    let _ = std::fs::remove_dir_all(private_web_dir());
                }
            }
            *control_flow = ControlFlow::Exit;
            return;
        }
        *control_flow = match browser.next_poll() {
            Some(t) => ControlFlow::WaitUntil(t.max(Instant::now() + Duration::from_millis(5))),
            None => ControlFlow::Wait,
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "https://www.google.com/search?q=";

    #[test]
    fn adresni_radek() {
        assert_eq!(resolve_input("seznam.cz", G), "https://seznam.cz");
        assert_eq!(resolve_input("dudaondrej.eu/maturita", G), "https://dudaondrej.eu/maturita");
        assert_eq!(resolve_input("https://qrstv.eu", G), "https://qrstv.eu");
        assert_eq!(resolve_input("localhost:5173", G), "http://localhost:5173");
        assert_eq!(resolve_input("rust borrow checker", G), "https://www.google.com/search?q=rust+borrow+checker");
        assert_eq!(resolve_input("3.14", G), "https://www.google.com/search?q=3.14");
        assert_eq!(resolve_input("čeština", G), "https://www.google.com/search?q=%C4%8De%C5%A1tina");
        assert_eq!(resolve_input("ferrox://historie", G), "ferrox://historie");
        assert_eq!(resolve_input("hledej", "https://search.seznam.cz/?q="), "https://search.seznam.cz/?q=hledej");
    }

    #[test]
    fn cisla_karet() {
        assert_eq!(tab_number_key("1"), Some(1));
        assert_eq!(tab_number_key("9"), Some(9));
        assert_eq!(tab_number_key("ě"), Some(2));
        assert_eq!(tab_number_key("í"), Some(9));
        assert_eq!(tab_number_key("+"), None);
        assert_eq!(tab_number_key("0"), None);
        assert_eq!(tab_number_key("ab"), None);
    }

    #[test]
    fn jmena_souboru() {
        assert_eq!(file_name_from_url("https://x.cz/a/Ferrox%20Setup.exe?x=1"), "Ferrox Setup.exe");
        assert_eq!(file_name_from_url("https://x.cz/"), "stazeny-soubor");
        assert_eq!(file_name_from_url("https://x.cz/a%2Fb.zip"), "a_b.zip");
    }

    #[test]
    fn interni_adresy_pro_engine() {
        assert_eq!(Browser::real_url("ferrox://historie", EngineKind::Servo), "https://ferrox.internal/historie");
        assert!(Browser::real_url("ferrox://historie", EngineKind::System).ends_with("historie"));
        assert_eq!(Browser::real_url("https://seznam.cz", EngineKind::Servo), "https://seznam.cz");
    }
}
