//! Adblock pro Linux a macOS.
//!
//! WebKit (WebKitGTK i Safari/WKWebView) neumí zachytávat jednotlivé požadavky jako WebView2,
//! ale umí „content blocker“ pravidla (stejný princip používá Brave na iOS). Pravidla vyrobí
//! `shields::build_content_rules` z filtračních seznamů, WebKit je jednou zkompiluje
//! a uloží, příště se už jen načtou.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

const RULES_ID: &str = "ferrox-shields";

struct TabState {
    ucm: platform::Ucm,
    attached: bool,
    wanted: bool,
}

pub struct ContentBlocker {
    store: platform::Store,
    rules: RefCell<Option<Rc<platform::RuleList>>>,
    tabs: RefCell<HashMap<u32, TabState>>,
}

impl ContentBlocker {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            store: platform::store(),
            rules: RefCell::new(None),
            tabs: RefCell::new(HashMap::new()),
        })
    }

    pub fn register(&self, tab_id: u32, webview: &wry::WebView, wanted: bool) {
        if let Some(ucm) = platform::ucm_of(webview) {
            let mut tab = TabState { ucm, attached: false, wanted };
            self.apply(&mut tab);
            self.tabs.borrow_mut().insert(tab_id, tab);
        }
    }

    pub fn unregister(&self, tab_id: u32) {
        self.tabs.borrow_mut().remove(&tab_id);
    }

    /// Zapnout/vypnout blokování pro kartu (štíty vypnuté na webu).
    pub fn set_wanted(&self, tab_id: u32, wanted: bool) {
        let rules = self.rules.borrow().clone();
        if let Some(tab) = self.tabs.borrow_mut().get_mut(&tab_id) {
            tab.wanted = wanted;
            Self::apply_with(&rules, tab);
        }
    }

    fn apply(&self, tab: &mut TabState) {
        let rules = self.rules.borrow().clone();
        Self::apply_with(&rules, tab);
    }

    fn apply_with(rules: &Option<Rc<platform::RuleList>>, tab: &mut TabState) {
        match (rules, tab.wanted, tab.attached) {
            (Some(r), true, false) => {
                platform::attach(&tab.ucm, r);
                tab.attached = true;
            }
            (_, false, true) => {
                platform::detach(&tab.ucm);
                tab.attached = false;
            }
            _ => {}
        }
    }

    fn set_rules(&self, rules: platform::RuleList) {
        let rules = Some(Rc::new(rules));
        *self.rules.borrow_mut() = rules.clone();
        for tab in self.tabs.borrow_mut().values_mut() {
            if tab.attached {
                platform::detach(&tab.ucm);
                tab.attached = false;
            }
            Self::apply_with(&rules, tab);
        }
    }

    /// Načte pravidla zkompilovaná minule. `done(true)` = načteno, `done(false)` = je potřeba kompilovat.
    pub fn load_cached(self: &Rc<Self>, done: impl FnOnce(bool) + 'static) {
        let me = self.clone();
        platform::load(
            &self.store,
            Box::new(move |res| match res {
                Some(rules) => {
                    eprintln!("[štíty] pravidla načtena z cache");
                    me.set_rules(rules);
                    done(true);
                }
                None => done(false),
            }),
        );
    }

    /// Zkompiluje nová pravidla (JSON) a nasadí je do všech karet.
    pub fn compile(self: &Rc<Self>, json: String) {
        let me = self.clone();
        platform::compile(
            &self.store,
            json,
            Box::new(move |res| match res {
                Some(rules) => {
                    eprintln!("[štíty] pravidla zkompilována");
                    me.set_rules(rules);
                }
                None => eprintln!("[štíty] kompilace pravidel selhala"),
            }),
        );
    }
}

type Done = Box<dyn FnOnce(Option<platform::RuleList>)>;

// =====================================================================  Linux (WebKitGTK)
#[cfg(target_os = "linux")]
mod platform {
    use super::{Done, RULES_ID};
    use gio_sys::GAsyncResult;
    use glib_sys::{GError, gpointer};
    use gobject_sys::GObject;
    use std::{
        ffi::{CStr, CString, c_void},
        ptr,
    };
    use webkit2gtk::{UserContentManagerExt, WebViewExt, glib::object::ObjectType};
    use webkit2gtk_sys as wk;

    pub struct RuleList(*mut wk::WebKitUserContentFilter);
    impl Drop for RuleList {
        fn drop(&mut self) {
            unsafe { wk::webkit_user_content_filter_unref(self.0) }
        }
    }

    pub struct Store(*mut wk::WebKitUserContentFilterStore);
    pub type Ucm = webkit2gtk::UserContentManager;

    pub fn store() -> Store {
        let dir = crate::shields::data_dir().join("content-filtry");
        let path = CString::new(dir.to_string_lossy().as_bytes()).unwrap_or_default();
        Store(unsafe { wk::webkit_user_content_filter_store_new(path.as_ptr()) })
    }

    pub fn ucm_of(webview: &wry::WebView) -> Option<Ucm> {
        use wry::WebViewExtUnix;
        webview.webview().user_content_manager()
    }

    pub fn attach(ucm: &Ucm, rules: &RuleList) {
        unsafe { wk::webkit_user_content_manager_add_filter(ucm.as_ptr(), rules.0) }
    }

    pub fn detach(ucm: &Ucm) {
        ucm.remove_all_filters();
    }

    unsafe fn finish(err: *mut GError, filter: *mut wk::WebKitUserContentFilter, done: Box<Done>) {
        unsafe {
            if !err.is_null() {
                let msg = CStr::from_ptr((*err).message).to_string_lossy();
                eprintln!("[štíty] WebKit: {msg}");
                glib_sys::g_error_free(err);
            }
            done(if filter.is_null() { None } else { Some(RuleList(filter)) });
        }
    }

    unsafe extern "C" fn load_cb(src: *mut GObject, res: *mut GAsyncResult, data: gpointer) {
        unsafe {
            let done = Box::from_raw(data as *mut Done);
            let mut err = ptr::null_mut();
            let f = wk::webkit_user_content_filter_store_load_finish(src as *mut _, res, &mut err);
            // chybějící pravidla nejsou chyba, jen je potřeba je zkompilovat
            if !err.is_null() {
                glib_sys::g_error_free(err);
                err = ptr::null_mut();
            }
            finish(err, f, done);
        }
    }

    unsafe extern "C" fn save_cb(src: *mut GObject, res: *mut GAsyncResult, data: gpointer) {
        unsafe {
            let done = Box::from_raw(data as *mut Done);
            let mut err = ptr::null_mut();
            let f = wk::webkit_user_content_filter_store_save_finish(src as *mut _, res, &mut err);
            finish(err, f, done);
        }
    }

    pub fn load(store: &Store, done: Done) {
        let id = CString::new(RULES_ID).unwrap();
        let data = Box::into_raw(Box::new(done)) as gpointer;
        unsafe {
            wk::webkit_user_content_filter_store_load(store.0, id.as_ptr(), ptr::null_mut(), Some(load_cb), data);
        }
    }

    pub fn compile(store: &Store, json: String, done: Done) {
        let id = CString::new(RULES_ID).unwrap();
        let data = Box::into_raw(Box::new(done)) as gpointer;
        unsafe {
            let bytes = glib_sys::g_bytes_new(json.as_ptr() as *const c_void, json.len());
            wk::webkit_user_content_filter_store_save(
                store.0,
                id.as_ptr(),
                bytes,
                ptr::null_mut(),
                Some(save_cb),
                data,
            );
            glib_sys::g_bytes_unref(bytes);
        }
    }
}

// =====================================================================  macOS (WKWebView)
#[cfg(target_os = "macos")]
mod platform {
    use super::{Done, RULES_ID};
    use block2::RcBlock;
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_foundation::{NSError, NSString};
    use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};
    use std::cell::RefCell;

    pub struct RuleList(Retained<WKContentRuleList>);
    pub struct Store(Option<Retained<WKContentRuleListStore>>);
    pub type Ucm = Retained<WKUserContentController>;

    pub fn store() -> Store {
        Store(MainThreadMarker::new().and_then(|mtm| unsafe { WKContentRuleListStore::defaultStore(mtm) }))
    }

    pub fn ucm_of(webview: &wry::WebView) -> Option<Ucm> {
        use wry::WebViewExtMacOS;
        let wk = webview.webview();
        Some(unsafe { wk.configuration().userContentController() })
    }

    pub fn attach(ucm: &Ucm, rules: &RuleList) {
        unsafe { ucm.addContentRuleList(&rules.0) }
    }

    pub fn detach(ucm: &Ucm) {
        unsafe { ucm.removeAllContentRuleLists() }
    }

    fn completion(done: Done, report_errors: bool) -> RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> {
        let done = RefCell::new(Some(done));
        RcBlock::new(move |list: *mut WKContentRuleList, err: *mut NSError| {
            if let Some(done) = done.borrow_mut().take() {
                let rules = unsafe { Retained::retain(list) }.map(RuleList);
                if rules.is_none() && report_errors {
                    if let Some(err) = unsafe { err.as_ref() } {
                        eprintln!("[štíty] WebKit: {}", err.localizedDescription());
                    }
                }
                done(rules);
            }
        })
    }

    pub fn load(store: &Store, done: Done) {
        let Some(store) = store.0.as_ref() else {
            return done(None);
        };
        let block = completion(done, false);
        let id = NSString::from_str(RULES_ID);
        unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&id), Some(&*block)) };
    }

    pub fn compile(store: &Store, json: String, done: Done) {
        let Some(store) = store.0.as_ref() else {
            return done(None);
        };
        let block = completion(done, true);
        let id = NSString::from_str(RULES_ID);
        let rules = NSString::from_str(&json);
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&id),
                Some(&rules),
                Some(&*block),
            )
        };
    }
}
