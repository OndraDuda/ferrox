//! Napojení adblocku na WebView2 (Windows): každý síťový požadavek stránky projde
//! přes `Shields::should_block` a reklamy/trackery dostanou místo odpovědi 403.

use crate::shields::Shields;
use std::{cell::Cell, rc::Rc};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::*, NavigationStartingEventHandler, WebResourceRequestedEventHandler,
    take_pwstr,
};
use windows::{
    Win32::System::Com::IStream,
    core::{HSTRING, Interface, PWSTR},
};
use wry::WebViewExtWindows;

pub fn install(webview: &wry::WebView, shields: Rc<Shields>, slot: Rc<Cell<u32>>) -> windows::core::Result<()> {
    let core = webview.webview();
    let env = webview.environment();

    unsafe {
        // Každý zachycený požadavek musí tam a zpátky mezi procesem WebView2 a oknem Ferroxu a stránka
        // na to čeká. Styly a písma proto necháme být: reklamy v nich nejsou (dotahují si je až reklamní
        // skripty a rámy, které se zablokují) a přitom na nich závisí, kdy se stránka vůbec ukáže.
        for context in [
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER,
        ] {
            core.AddWebResourceRequestedFilter(&HSTRING::from("*"), context)?;
        }

        // Zapamatovat si hlavní navigaci, aby se nezablokovala stránka, kterou uživatel sám otevírá.
        let (nav_shields, nav_slot) = (shields.clone(), slot.clone());
        let mut nav_token = 0i64;
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    let tab_id = nav_slot.get();
                    nav_shields.reset_tab(tab_id, &uri); // nová stránka → počítadlo od nuly
                    nav_shields.main_nav.borrow_mut().insert(tab_id, uri);
                }
                Ok(())
            })),
            &mut nav_token,
        )?;

        let mut token = 0i64;
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let tab_id = slot.get();
                let request = args.Request()?;

                let mut uri = PWSTR::null();
                request.Uri(&mut uri)?;
                let uri = take_pwstr(uri);

                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;

                // Hlavní dokument nikdy neblokujeme (iframy ano).
                let is_main_doc = ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                    && shields.main_nav.borrow().get(&tab_id).is_some_and(|nav| nav == &uri);
                if is_main_doc {
                    return Ok(());
                }

                // Adresa stránky, ze které požadavek přišel (kvůli pravidlům $third-party, $domain=…).
                let source = sender
                    .and_then(|s| {
                        let mut p = PWSTR::null();
                        s.Source(&mut p).ok()?;
                        Some(take_pwstr(p))
                    })
                    .unwrap_or_default();

                let request_type = match ctx {
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "subdocument",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => "xmlhttprequest",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "xmlhttprequest",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
                    c if c == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
                    _ => "other",
                };

                if shields.should_block(tab_id, &uri, &source, request_type) {
                    let response = env.CreateWebResourceResponse(
                        None::<&IStream>,
                        403,
                        &HSTRING::from("Blocked by Ferrox Shields"),
                        &HSTRING::from(""),
                    )?;
                    args.SetResponse(&response)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// Hlásí, kdy karta začne / přestane hrát zvuk (ikona reproduktoru na kartě).
pub fn on_audio(webview: &wry::WebView, f: impl Fn(bool) + 'static) -> windows::core::Result<()> {
    let core: ICoreWebView2_8 = webview.webview().cast()?;
    let mut token = 0i64;
    unsafe {
        core.add_IsDocumentPlayingAudioChanged(
            &webview2_com::IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(sender) = sender {
                    let mut on = windows::core::BOOL::default();
                    sender.cast::<ICoreWebView2_8>()?.IsDocumentPlayingAudio(&mut on)?;
                    f(on.as_bool());
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// Ztlumí / zapne zvuk celé karty (i vložených rámů).
pub fn set_muted(webview: &wry::WebView, muted: bool) -> windows::core::Result<()> {
    let core: ICoreWebView2_8 = webview.webview().cast()?;
    unsafe { core.SetIsMuted(muted) }
}

/// Video / stránka chce celou obrazovku (`element.requestFullscreen()`).
/// WebView2 to jen oznámí – okno a rozložení musí přepnout prohlížeč sám.
pub fn on_fullscreen(webview: &wry::WebView, f: impl Fn(bool) + 'static) -> windows::core::Result<()> {
    let core = webview.webview();
    let mut token = 0i64;
    unsafe {
        core.add_ContainsFullScreenElementChanged(
            &webview2_com::ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(sender) = sender {
                    let mut full = windows::core::BOOL::default();
                    sender.ContainsFullScreenElement(&mut full)?;
                    f(full.as_bool());
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}
