//! Napojení vlastního enginu **Servo** (napsaný v Rustu) do Ferroxu.
//!
//! * Servo kreslí přes OpenGL do nativní plochy pod lištou (`surface.rs`)
//! * každá karta = jeden `servo::WebView`, všechny sdílí jeden `WindowRenderingContext`
//! * delegát karty posílá události do fronty, kterou zpracuje hlavní smyčka
//! * **štíty**: každý síťový požadavek projde `Shields::should_block` (`load_web_resource`)
//! * interní stránky (`https://ferrox.internal/…`) se servírují přímo z Rustu, na síť nejdou
//! * stránka → Rust: `window.ipc.postMessage` ukládá zprávy do fronty, Rust si je vyzvedává

use crate::{
    UserEvent,
    pages::{self, engine_for, looks_like_download},
    shields::{Shields, data_dir},
    store::{EngineKind, Store, lock},
    surface::ServoSurface,
};
use embedder_traits::user_contents::UserStyleSheet;
use euclid::Scale;
use servo::{
    Code, ContextMenu, CreateNewWebViewRequest, Cursor, EmbedderControl, EmbedderControlId,
    EventLoopWaker, InputEvent, Key, KeyState, KeyboardEvent, LoadStatus, Location, Modifiers,
    MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent, NamedKey, Opts, Preferences,
    RenderingContext, SelectElement, Servo, ServoBuilder, UserContentManager, UserScript, WebResourceLoad,
    WebResourceResponse, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent,
    WheelMode, WindowRenderingContext,
};
use std::{
    cell::RefCell,
    rc::Rc,
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tao::{dpi::PhysicalSize, event_loop::EventLoopProxy};
use url::Url;

/// Doplněk pro stránky v Servu: `window.ipc.postMessage` (jako ve wry) – zprávy čekají ve frontě.
const IPC_SHIM: &str = r#"
(() => {
  if (window.ipc) return;
  const q = [];
  Object.defineProperty(window, '__ferroxQ', { value: q });
  Object.defineProperty(window, 'ipc', { value: Object.freeze({ postMessage: (m) => { q.push(String(m)); } }) });
})();
"#;

/// Weby, které si o tmavý vzhled neřeknou, mají mít výchozí barvy světlé (tak to dělají všechny
/// prohlížeče). Servo se v tmavém režimu řídí jen nastavením, takže prosté stránky měly světlý text
/// na bílém pozadí. Vlastní `color-scheme` stránky má přednost.
const BASE_CSS: &str = ":root { color-scheme: light; }";

/// Vyzvednutí zpráv ze stránky (vrací JSON pole řetězců nebo prázdný řetězec).
pub const POLL_JS: &str =
    "(() => { const q = window.__ferroxQ; if (!q || !q.length) return ''; return JSON.stringify(q.splice(0)); })()";

/// Události od Serva pro hlavní smyčku.
pub enum SEvent {
    Url(u32, String),
    /// karta si vyžádala novou stránku (ještě před odpovědí serveru)
    Navigating(u32),
    Title(u32, String),
    Load(u32, LoadStatus),
    Frame,
    History(u32, bool, bool),
    Cursor(Cursor),
    NewWebView(u32, CreateNewWebViewRequest),
    /// stránka patří do systémového enginu → přepnout kartu
    Switch(u32, String),
    Download(String),
    Crashed(u32, String),
    Control(u32, EmbedderControl),
    #[allow(dead_code)]
    HideControl(u32, EmbedderControlId),
    Fullscreen(bool),
    Closed(u32),
    /// zpráva ze stránky (window.ipc přes požadavek)
    Ipc(u32, String),
}

pub type Queue = Rc<RefCell<Vec<SEvent>>>;

/// Budí hlavní smyčku. Servo volá `wake()` i tisíckrát za načtení stránky; dokud předchozí
/// probuzení čeká ve frontě, další nemá smysl posílat.
struct Waker(EventLoopProxy<UserEvent>, Arc<AtomicBool>);

impl EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(Waker(self.0.clone(), self.1.clone()))
    }
    fn wake(&self) {
        if !self.1.swap(true, Ordering::AcqRel) {
            let _ = self.0.send_event(UserEvent::ServoWake);
        }
    }
}

pub struct ServoEngine {
    pub servo: Servo,
    pub ctx: Rc<WindowRenderingContext>,
    pub surface: ServoSurface,
    ucm: Rc<UserContentManager>,
    pub queue: Queue,
    shields: Rc<Shields>,
    store: Store,
    pub scale: f32,
    waking: Arc<AtomicBool>,
}

impl ServoEngine {
    pub fn new(
        surface: ServoSurface,
        size: PhysicalSize<u32>,
        scale: f64,
        proxy: EventLoopProxy<UserEvent>,
        shields: Rc<Shields>,
        store: Store,
        content_js: &str,
    ) -> Option<Self> {
        let size = servo_size(size);
        let ctx = match WindowRenderingContext::new(surface.display_handle(), surface.window_handle(), size) {
            Ok(ctx) => Rc::new(ctx),
            Err(e) => {
                eprintln!("[servo] nepodařilo se vytvořit OpenGL kontext: {e:?}");
                return None;
            }
        };
        if let Err(e) = ctx.make_current() {
            eprintln!("[servo] OpenGL kontext nejde aktivovat: {e:?}");
            return None;
        }

        crate::startup_mark("OpenGL");
        let mut opts = Opts::default();
        // cookies, localStorage a cache Serva – anonymní okno bez složky = všechno jen v paměti
        if !crate::store::is_private() {
            let dir = data_dir().join("servo");
            let _ = std::fs::create_dir_all(&dir);
            opts.config_dir = Some(dir);
        }

        let waking = Arc::new(AtomicBool::new(false));
        let servo = ServoBuilder::default()
            .opts(opts)
            .preferences(web_preferences())
            .event_loop_waker(Box::new(Waker(proxy, waking.clone())))
            .build();

        crate::startup_mark("Servo sestavené");
        let ucm = Rc::new(UserContentManager::new(&servo));
        ucm.add_script(Rc::new(UserScript::new(format!("{IPC_SHIM}\n{content_js}"), None)));
        if let Ok(url) = Url::parse("https://ferrox.internal/zaklad.css") {
            ucm.add_stylesheet(Rc::new(UserStyleSheet::new(BASE_CSS.to_string(), url)));
        }

        Some(Self {
            servo,
            ctx,
            surface,
            ucm,
            queue: Rc::new(RefCell::new(Vec::new())),
            shields,
            store,
            scale: scale as f32,
            waking,
        })
    }

    /// Nechá Servo zpracovat jeho zprávy.
    pub fn spin(&self) {
        // (nulovat před zpracováním – co přijde během něj, vyvolá další probuzení)
        self.waking.store(false, Ordering::Release);
        self.servo.spin_event_loop();
    }

    /// Smaže stažené soubory stránek z paměti i z disku (cookies a přihlášení zůstanou).
    pub fn clear_cache(&self) {
        self.servo.network_manager().clear_cache();
    }

    fn delegate(&self, tab: u32) -> Rc<TabDelegate> {
        Rc::new(TabDelegate {
            tab,
            queue: self.queue.clone(),
            shields: self.shields.clone(),
            store: self.store.clone(),
        })
    }

    pub fn create(&self, tab: u32, url: &str) -> WebView {
        let url = Url::parse(url).unwrap_or_else(|_| Url::parse("about:blank").unwrap());
        let webview = WebViewBuilder::new(&self.servo, self.ctx.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(self.scale))
            .user_content_manager(self.ucm.clone())
            .delegate(self.delegate(tab))
            .build();
        webview.notify_theme_change(self.theme());
        webview.hide();
        webview
    }

    /// Tmavý / světlý vzhled webů (CSS `prefers-color-scheme`) podle Nastavení – bez toho
    /// Servo hlásí stránkám vždy světlý režim, i když systémový engine má tmavý.
    pub fn theme(&self) -> servo::Theme {
        if lock(&self.store).settings.web_theme == "light" { servo::Theme::Light } else { servo::Theme::Dark }
    }

    /// Nové okno, které otevřela stránka (`target=_blank`, `window.open`).
    pub fn create_for_request(&self, tab: u32, request: CreateNewWebViewRequest) -> WebView {
        let rc: Rc<dyn RenderingContext> = self.ctx.clone();
        let webview = request
            .builder(rc)
            .hidpi_scale_factor(Scale::new(self.scale))
            .user_content_manager(self.ucm.clone())
            .delegate(self.delegate(tab))
            .build();
        webview.notify_theme_change(self.theme());
        webview.hide();
        webview
    }

    pub fn paint(&self, webview: &WebView) {
        if self.ctx.make_current().is_ok() {
            webview.paint();
            self.ctx.present();
        }
    }

    /// Vykreslí stránku, ale na obrazovku ji pustí, jen když `show` řekne ano (viz `Browser::hold`).
    /// Vrací, jestli se ukázala.
    pub fn paint_if(&self, webview: &WebView, show: impl FnOnce(&Self) -> bool) -> bool {
        if self.ctx.make_current().is_err() {
            return false;
        }
        webview.paint();
        let show = show(self);
        if show {
            self.ctx.present();
        }
        show
    }

    /// Je v právě vykresleném snímku něco jiného než jednobarevná plocha? Porovnají se tenké
    /// vodorovné řádky s rozestupem menším, než je výška běžného textu.
    pub fn has_content(&self) -> bool {
        let size = self.ctx.size();
        let (w, h) = (size.width as i32, size.height as i32);
        let step = ((13.0 * self.scale) as i32).max(8);
        let mut first: Option<[u8; 4]> = None;
        (0..h).step_by(step as usize).any(|y| {
            let line = servo::DeviceIntRect::new(servo::DeviceIntPoint::new(0, y), servo::DeviceIntPoint::new(w, y + 1));
            let Some(image) = self.ctx.read_to_image(line) else { return true };
            let (pixels, _) = image.as_raw().as_chunks::<4>();
            let color = *first.get_or_insert_with(|| pixels.first().copied().unwrap_or_default());
            pixels.iter().any(|p| *p != color)
        })
    }

    pub fn resize(&self, size: PhysicalSize<u32>) {
        let size = servo_size(size);
        if self.ctx.size() != size {
            self.ctx.resize(size);
        }
    }

    pub fn size(&self) -> PhysicalSize<u32> {
        let s = self.ctx.size();
        PhysicalSize::new(s.width, s.height)
    }

    pub fn set_scale(&mut self, scale: f64, webviews: &[&WebView]) {
        self.scale = scale as f32;
        for wv in webviews {
            wv.set_hidpi_scale_factor(Scale::new(self.scale));
        }
    }
}

/// Servo používá `dpi::PhysicalSize` (stejný crate jako wry), tao má vlastní typ.
/// Servo má spoustu běžných webových funkcí ve výchozím stavu vypnutých („experimentální“).
/// Bez nich moderní weby vypadají rozbitě: animace při posouvání nic nezobrazí
/// (IntersectionObserver), chybí „sklo“ (backdrop-filter), přechodový text, aspect-ratio,
/// container queries, Web Animations (Framer Motion, GSAP)… Zapneme je.
fn web_preferences() -> Preferences {
    let mut p = Preferences::default();
    // ---- CSS a layout
    p.layout_css_aspect_ratio_enabled = true;
    p.layout_css_backdrop_filter_enabled = true;
    p.layout_css_columns_enabled = true;
    p.layout_css_container_queries_enabled = true;
    p.layout_css_ellipse_corners_enabled = true;
    p.layout_css_font_variations_enabled = true;
    p.layout_css_webkit_text_fill_color_enabled = true;
    p.layout_css_writing_mode_enabled = true;
    // ---- DOM API, které weby běžně čekají
    p.dom_intersection_observer_enabled = true;
    p.dom_web_animations_enabled = true;
    p.dom_fontface_enabled = true;
    p.dom_adoptedstylesheet_enabled = true;
    p.dom_indexeddb_enabled = true;
    p.dom_visual_viewport_enabled = true;
    p.dom_composition_event_enabled = true;
    p.dom_exec_command_enabled = true;
    p.dom_offscreen_canvas_enabled = true;
    p.dom_webgl2_enabled = true;
    p.dom_permissions_enabled = true;
    p.dom_storage_manager_api_enabled = true;
    p.dom_cookiestore_enabled = true;
    // (schránku, notifikace a polohu necháváme vypnuté – soukromí)

    // ---- výkon a paměť
    // layout využije víc jader (výchozí jsou 3 vlákna), ale nechá jádro pro okno a JavaScript
    let cores = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(4);
    p.layout_threads = cores.saturating_sub(2).clamp(3, 6);
    // stažené soubory stránek (obrázky, styly, skripty, písma) si pamatovat i na disku – při další
    // návštěvě se nestahují znovu. V anonymním okně jen v paměti.
    if !crate::store::is_private() {
        p.network_http_disk_cache = data_dir().join("servo").join("cache.sqlite3").display().to_string();
        p.network_http_disk_cache_size = 400 * 1024 * 1024;
        // co je na disku, nemusí všechno ležet i v paměti
        p.network_http_cache_size = 1500;
    }
    // víc souběžné práce při načítání (výchozí hodnoty počítají s malými zařízeními)
    p.thread_pool_workers_max = cores.clamp(4, 8);
    p.thread_pool_async_runtime_workers_max = cores.clamp(4, 8);
    p.thread_pool_webrender_workers_max = cores.clamp(2, 6);
    // gamepady nepotřebujeme – vlákno, které je pořád dokola zjišťuje, by jen pálilo procesor
    p.dom_gamepad_enabled = false;
    // historie Zpět/Vpřed drží celé stránky v paměti – 10 kroků stačí (výchozí 20)
    p.session_history_max_length = 10;

    // ---- kompatibilita s weby
    // Servo má JavaScript (SpiderMonkey) i CSS (Stylo) z Firefoxu → představí se jako Firefox.
    // Se slovem „Servo“ v identifikaci posílají některé weby zjednodušenou / „nepodporovaný
    // prohlížeč“ verzi.
    p.user_agent = firefox_user_agent();
    // matematické vzorce (Wikipedie apod.)
    p.mathml_core_enabled = true;
    // rychlejší načítání moderních webů – závislé JS moduly se stahují dopředu
    p.dom_allow_preloading_module_descendants = true;
    p
}

/// Identifikace prohlížeče jako u Firefoxu (stejná verze, jakou hlásí Servo).
fn firefox_user_agent() -> String {
    let rv = "153.0";
    let platform = if cfg!(windows) {
        "Windows NT 10.0; Win64; x64"
    } else if cfg!(target_os = "macos") {
        "Macintosh; Intel Mac OS X 10.15"
    } else {
        "X11; Linux x86_64"
    };
    format!("Mozilla/5.0 ({platform}; rv:{rv}) Gecko/20100101 Firefox/{rv}")
}

fn servo_size(size: PhysicalSize<u32>) -> wry::dpi::PhysicalSize<u32> {
    wry::dpi::PhysicalSize::new(size.width.max(1), size.height.max(1))
}

// ---------------------------------------------------------------- delegát karty

struct TabDelegate {
    tab: u32,
    queue: Queue,
    shields: Rc<Shields>,
    store: Store,
}

impl TabDelegate {
    fn push(&self, ev: SEvent) {
        self.queue.borrow_mut().push(ev);
    }
}

/// Typ požadavku pro adblock (stejné názvy jako v uBlock/Brave).
fn request_type(destination: &str) -> &'static str {
    match destination {
        "Document" | "IFrame" | "Frame" => "subdocument",
        "Script" | "ServiceWorker" | "SharedWorker" | "Worker" | "AudioWorklet" | "PaintWorklet" => "script",
        "Style" | "Xslt" => "stylesheet",
        "Image" => "image",
        "Font" => "font",
        "Audio" | "Video" | "Track" => "media",
        "Object" | "Embed" => "object",
        "Report" => "ping",
        "None" | "Json" | "WebIdentity" => "xmlhttprequest",
        _ => "other",
    }
}

impl WebViewDelegate for TabDelegate {
    fn notify_url_changed(&self, _: WebView, url: Url) {
        self.push(SEvent::Url(self.tab, url.to_string()));
    }

    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        self.push(SEvent::Title(self.tab, title.unwrap_or_default()));
    }

    /// Myš je nad odkazem → připojit se k jeho serveru dřív, než uživatel klikne.
    fn notify_status_text_changed(&self, _: WebView, status: Option<String>) {
        if let Some(url) = status {
            crate::warm_up(&self.store, &url);
        }
    }

    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        self.push(SEvent::Load(self.tab, status));
    }

    fn notify_new_frame_ready(&self, _: WebView) {
        self.push(SEvent::Frame);
    }

    fn notify_history_changed(&self, _: WebView, entries: Vec<Url>, current: usize) {
        self.push(SEvent::History(self.tab, current > 0, current + 1 < entries.len()));
    }

    fn notify_cursor_changed(&self, _: WebView, cursor: Cursor) {
        self.push(SEvent::Cursor(cursor));
    }

    fn notify_crashed(&self, _: WebView, reason: String, _backtrace: Option<String>) {
        self.push(SEvent::Crashed(self.tab, reason));
    }

    fn notify_fullscreen_state_changed(&self, _: WebView, fullscreen: bool) {
        self.push(SEvent::Fullscreen(fullscreen));
    }

    fn notify_closed(&self, _: WebView) {
        self.push(SEvent::Closed(self.tab));
    }

    fn request_create_new(&self, _: WebView, request: CreateNewWebViewRequest) {
        self.push(SEvent::NewWebView(self.tab, request));
    }

    fn show_embedder_control(&self, _: WebView, control: EmbedderControl) {
        eprintln!("[servo] ovládací prvek: {}", match &control {
            EmbedderControl::SelectElement(_) => "select",
            EmbedderControl::ContextMenu(_) => "kontextové menu",
            EmbedderControl::FilePicker(_) => "výběr souboru",
            EmbedderControl::SimpleDialog(_) => "dialog",
            _ => "jiný",
        });
        self.push(SEvent::Control(self.tab, control));
    }

    fn hide_embedder_control(&self, _: WebView, id: EmbedderControlId) {
        self.push(SEvent::HideControl(self.tab, id));
    }

    fn load_web_resource(&self, _: WebView, load: WebResourceLoad) {
        let request = load.request();
        let url = request.url.as_str().to_string();
        let raw_url = request.url.as_url().clone();

        // ostatní požadavky na interní adresu (favicon apod.) nikam neposílat;
        // `ipc?m=…` = zpráva ze stránky, která musí dorazit i když stránka hned odchází (odeslání formuláře)
        if !request.is_for_main_frame && url.starts_with(pages::SERVO_BASE) {
            if url.starts_with(&format!("{}ipc?", pages::SERVO_BASE)) {
                // touto cestou smí přijít jen `login_save` (z content.js při odeslání formuláře);
                // cokoli jiného (hlavně `api`) se zahodí – posílat ji umí každý rám i cizí web
                if let Some((_, m)) = raw_url.query_pairs().find(|(k, _)| k == "m") {
                    let is_login_save = serde_json::from_str::<serde_json::Value>(&m)
                        .ok()
                        .is_some_and(|v| v["t"].as_str() == Some("login_save"));
                    if is_login_save {
                        self.push(SEvent::Ipc(self.tab, m.into_owned()));
                    }
                }
            }
            load.intercept(WebResourceResponse::new(raw_url)).cancel();
            return;
        }

        if request.is_for_main_frame {
            // interní stránky Ferroxu
            if let Some(page) = pages::internal_page(&url) {
                self.push(SEvent::Navigating(self.tab));
                let html = {
                    let data = lock(&self.store);
                    pages::render(&page, &data, self.shields.total_blocked.load(Ordering::Relaxed), EngineKind::Servo)
                };
                self.shields.reset_tab(self.tab, &url);
                let mut headers = http::HeaderMap::new();
                headers.insert(http::header::CONTENT_TYPE, http::HeaderValue::from_static("text/html; charset=utf-8"));
                headers.insert(http::header::CACHE_CONTROL, http::HeaderValue::from_static("no-store"));
                headers.insert(http::header::X_FRAME_OPTIONS, http::HeaderValue::from_static("DENY"));
                headers.insert(http::header::CONTENT_SECURITY_POLICY, http::HeaderValue::from_static("frame-ancestors 'none'"));
                headers.insert(http::header::X_CONTENT_TYPE_OPTIONS, http::HeaderValue::from_static("nosniff"));
                let mut response = load.intercept(WebResourceResponse::new(raw_url).headers(headers));
                response.send_body_data(html.into_bytes());
                response.finish();
                return;
            }
            // je to dokument (ne obrázek otevřený v hlavním rámu)?
            let is_document = format!("{:?}", request.destination) == "Document";
            if is_document {
                let kind = engine_for(&lock(&self.store), &url);
                if kind == EngineKind::System {
                    self.push(SEvent::Switch(self.tab, url));
                    load.intercept(WebResourceResponse::new(raw_url)).cancel();
                    return;
                }
                if looks_like_download(&url) {
                    self.push(SEvent::Download(url));
                    load.intercept(WebResourceResponse::new(raw_url)).cancel();
                    return;
                }
                if !request.is_redirect {
                    self.shields.reset_tab(self.tab, &url);
                }
                self.shields.main_nav.borrow_mut().insert(self.tab, url);
                self.push(SEvent::Navigating(self.tab));
            }
            return;
        }

        // ---- štíty: reklamy a trackery se vůbec nestáhnou
        let source = request
            .referrer_url
            .as_ref()
            .map(|u| u.as_str().to_string())
            .or_else(|| self.shields.main_nav.borrow().get(&self.tab).cloned())
            .unwrap_or_default();
        let rtype = request_type(&format!("{:?}", request.destination));
        if self.shields.should_block(self.tab, &url, &source, rtype) {
            load.intercept(WebResourceResponse::new(raw_url)).cancel();
        }
    }
}

// ---------------------------------------------------------------- vstup (myš, klávesnice)

/// Událost myši v souřadnicích plochy Serva (fyzické pixely).
#[derive(Clone, Copy, Debug)]
pub enum Pointer {
    Move(f32, f32),
    Button { down: bool, button: u16, x: f32, y: f32 },
    /// posun v pixelech (kladné y = nahoru), jako WheelDelta v Servu
    Wheel { dx: f64, dy: f64, x: f32, y: f32 },
    /// zub kolečka myši (v řádcích) – okno ho rozloží do plynulého posunu (viz `Browser::smooth_wheel`)
    WheelLine { dx: f64, dy: f64, x: f32, y: f32 },
    Leave,
}

pub fn pointer_event(p: Pointer, mods: Modifiers) -> Option<InputEvent> {
    let point = |x: f32, y: f32| WebViewPoint::Device(servo::DevicePoint::new(x, y));
    Some(match p {
        Pointer::Move(x, y) => InputEvent::MouseMove(MouseMoveEvent::new(point(x, y))),
        Pointer::Button { down, button, x, y } => {
            let button = match button {
                0 => MouseButton::Primary,
                1 => MouseButton::Auxiliary,
                2 => MouseButton::Secondary,
                3 => MouseButton::Back,
                4 => MouseButton::Forward,
                n => MouseButton::Other(n),
            };
            let action = if down { MouseButtonAction::Down } else { MouseButtonAction::Up };
            InputEvent::MouseButton(MouseButtonEvent::new(action, button, point(x, y)))
        }
        Pointer::Wheel { dx, dy, x, y } => InputEvent::Wheel(WheelEvent::new(
            WheelDelta { x: dx, y: dy, z: 0.0, mode: WheelMode::DeltaPixel },
            point(x, y),
            mods,
        )),
        // (normálně ho zpracuje okno plynule; kdyby sem došel, posune skokem)
        Pointer::WheelLine { dx, dy, x, y } => InputEvent::Wheel(WheelEvent::new(
            WheelDelta { x: dx * 60.0, y: dy * 60.0, z: 0.0, mode: WheelMode::DeltaPixel },
            point(x, y),
            mods,
        )),
        Pointer::Leave => return None,
    })
}

pub fn modifiers(m: tao::keyboard::ModifiersState) -> Modifiers {
    let mut out = Modifiers::empty();
    if m.shift_key() {
        out |= Modifiers::SHIFT;
    }
    if m.control_key() {
        out |= Modifiers::CONTROL;
    }
    if m.alt_key() {
        out |= Modifiers::ALT;
    }
    if m.super_key() {
        out |= Modifiers::META;
    }
    out
}

fn map_key(key: &tao::keyboard::Key<'_>) -> Key {
    use tao::keyboard::Key as T;
    match key {
        T::Character(s) => Key::Character(s.to_string()),
        T::Space => Key::Character(" ".into()),
        T::Super => Key::Named(NamedKey::Meta),
        T::Unidentified(_) | T::Dead(_) => Key::Named(NamedKey::Unidentified),
        other => {
            let name = format!("{other:?}");
            NamedKey::from_str(&name).map(Key::Named).unwrap_or(Key::Named(NamedKey::Unidentified))
        }
    }
}

fn map_code(code: &tao::keyboard::KeyCode) -> Code {
    let name = code.to_string();
    let name = match name.as_str() {
        "SuperLeft" => "MetaLeft".to_string(),
        "SuperRight" => "MetaRight".to_string(),
        _ => name,
    };
    Code::from_str(&name).unwrap_or(Code::Unidentified)
}

pub fn key_event(ev: &tao::event::KeyEvent, mods: Modifiers) -> InputEvent {
    use tao::{event::ElementState, keyboard::KeyLocation};
    let state = if ev.state == ElementState::Pressed { KeyState::Down } else { KeyState::Up };
    let location = match ev.location {
        KeyLocation::Left => Location::Left,
        KeyLocation::Right => Location::Right,
        KeyLocation::Numpad => Location::Numpad,
        _ => Location::Standard,
    };
    InputEvent::Keyboard(KeyboardEvent::new_without_event(
        state,
        map_key(&ev.logical_key),
        map_code(&ev.physical_key),
        location,
        mods,
        ev.repeat,
        false,
    ))
}

/// Kurzor podle Serva → kurzor okna.
pub fn cursor_icon(cursor: Cursor) -> Option<tao::window::CursorIcon> {
    use tao::window::CursorIcon as C;
    Some(match cursor {
        Cursor::None => return None,
        Cursor::Pointer => C::Hand,
        Cursor::Text | Cursor::VerticalText => C::Text,
        Cursor::Wait => C::Wait,
        Cursor::Progress => C::Progress,
        Cursor::Help => C::Help,
        Cursor::Crosshair => C::Crosshair,
        Cursor::Move | Cursor::AllScroll => C::Move,
        Cursor::NotAllowed | Cursor::NoDrop => C::NotAllowed,
        Cursor::Grab => C::Grab,
        Cursor::Grabbing => C::Grabbing,
        Cursor::EResize => C::EResize,
        Cursor::WResize => C::WResize,
        Cursor::NResize => C::NResize,
        Cursor::SResize => C::SResize,
        Cursor::NeResize => C::NeResize,
        Cursor::NwResize => C::NwResize,
        Cursor::SeResize => C::SeResize,
        Cursor::SwResize => C::SwResize,
        Cursor::EwResize | Cursor::ColResize => C::EwResize,
        Cursor::NsResize | Cursor::RowResize => C::NsResize,
        Cursor::NeswResize => C::NeswResize,
        Cursor::NwseResize => C::NwseResize,
        Cursor::ZoomIn => C::ZoomIn,
        Cursor::ZoomOut => C::ZoomOut,
        Cursor::Copy => C::Copy,
        Cursor::Alias => C::Alias,
        Cursor::Cell => C::Cell,
        Cursor::ContextMenu => C::ContextMenu,
        _ => C::Default,
    })
}

// ---------------------------------------------------------------- vyskakovací menu (select, kontextové menu)

/// Čekající ovládací prvek, na který uživatel ještě neodpověděl.
pub enum PendingControl {
    /// <select> – hodnotu nastaví přímo `menu.js`, Servo už na nic nečeká
    Select,
    Context(ContextMenu, Vec<servo::ContextMenuAction>),
}

/// JSON popis menu pro `menu.js` (souřadnice v CSS pixelech).
pub fn select_spec(token: u64, select: &SelectElement, css_scale: f32) -> serde_json::Value {
    use serde_json::json;
    {
        {
            let rect = select.position();
            let selected = select.selected_options();
            let mut items = Vec::new();
            let opt = |o: &servo::SelectElementOption, items: &mut Vec<serde_json::Value>| {
                items.push(json!({
                    "label": o.label, "value": o.id.to_string(), "disabled": o.is_disabled,
                    "selected": selected.contains(&o.id),
                }));
            };
            for entry in select.options() {
                match entry {
                    servo::SelectElementOptionOrOptgroup::Option(o) => opt(o, &mut items),
                    servo::SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                        items.push(json!({ "group": label }));
                        for o in options {
                            opt(o, &mut items);
                        }
                    }
                }
            }
            json!({
                "token": token.to_string(), "kind": "select", "items": items,
                "x": rect.min.x as f32 / css_scale, "y": rect.max.y as f32 / css_scale,
                "top": rect.min.y as f32 / css_scale,
                "minWidth": rect.width() as f32 / css_scale,
            })
        }
    }
}

pub fn menu_spec(token: u64, control: &PendingControl, css_scale: f32) -> serde_json::Value {
    use serde_json::json;
    match control {
        PendingControl::Select => json!({}),
        PendingControl::Context(menu, actions) => {
            let rect = menu.position();
            let mut items = Vec::new();
            let mut index = 0usize;
            for item in menu.items() {
                match item {
                    servo::ContextMenuItem::Item { label, enabled, .. } => {
                        items.push(json!({ "label": label, "value": format!("a:{index}"), "disabled": !enabled }));
                        index += 1;
                    }
                    servo::ContextMenuItem::Separator => items.push(json!({ "sep": true })),
                }
            }
            let _ = actions;
            items.push(json!({ "sep": true }));
            items.push(json!({ "label": "Otevřít v systémovém enginu", "value": "x:system" }));
            items.push(json!({ "label": "Zkopírovat adresu stránky", "value": "x:copyurl" }));
            json!({
                "token": token.to_string(), "kind": "context", "items": items,
                "x": rect.min.x as f32 / css_scale, "y": rect.min.y as f32 / css_scale,
                "top": rect.min.y as f32 / css_scale, "minWidth": 220,
            })
        }
    }
}

pub fn context_actions(menu: &ContextMenu) -> Vec<servo::ContextMenuAction> {
    menu.items()
        .iter()
        .filter_map(|i| match i {
            servo::ContextMenuItem::Item { action, .. } => Some(*action),
            servo::ContextMenuItem::Separator => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typy_pozadavku() {
        assert_eq!(request_type("Script"), "script");
        assert_eq!(request_type("IFrame"), "subdocument");
        assert_eq!(request_type("None"), "xmlhttprequest");
        assert_eq!(request_type("Něco"), "other");
    }

    #[test]
    fn klavesy() {
        use tao::keyboard::Key as T;
        assert!(matches!(map_key(&T::Enter), Key::Named(NamedKey::Enter)));
        assert!(matches!(map_key(&T::ArrowLeft), Key::Named(NamedKey::ArrowLeft)));
        assert!(matches!(map_key(&T::Character("ě")), Key::Character(ref s) if s == "ě"));
        assert!(matches!(map_key(&T::Space), Key::Character(ref s) if s == " "));
        assert_eq!(map_code(&tao::keyboard::KeyCode::KeyA), Code::KeyA);
        assert_eq!(map_code(&tao::keyboard::KeyCode::SuperLeft), Code::MetaLeft);
    }
}
