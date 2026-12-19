//! Nativní plocha, do které kreslí engine Servo (OpenGL).
//!
//! Lišta i záložní (systémový) engine jsou webview od `wry`. Servo potřebuje vlastní
//! „okno“, do kterého kreslí – proto pod lištou vytvoříme malé podřízené okno/view:
//!
//! * **Windows:** podřízené HWND, které je pro myš „průhledné“ (`HTTRANSPARENT`), takže
//!   klikání a kolečko dostane hlavní okno (`tao`) a my to přepošleme do Servo.
//! * **macOS:** podřízené `NSView` pod webview; myš projde přes responder chain do `tao`.
//! * **Linux:** `GtkDrawingArea` s vlastním X11 oknem v kontejneru `GtkFixed`.
//!
//! Plocha zabírá jen oblast obsahu (pod lištou), takže souřadnice pro Servo jsou jednoduché.

use raw_window_handle::{DisplayHandle, RawDisplayHandle, RawWindowHandle, WindowHandle};
#[cfg(not(target_os = "linux"))]
use tao::window::Window;

/// Obdélník v logických pixelech (jako `wry::Rect`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub struct ServoSurface {
    raw_display: RawDisplayHandle,
    raw_window: RawWindowHandle,
    #[cfg(windows)]
    hwnd: windows::Win32::Foundation::HWND,
    #[cfg(target_os = "macos")]
    view: objc2::rc::Retained<objc2_app_kit::NSView>,
    #[cfg(target_os = "macos")]
    parent: objc2::rc::Retained<objc2_app_kit::NSView>,
    #[cfg(target_os = "linux")]
    pub area: gtk::DrawingArea,
    #[cfg(target_os = "linux")]
    fixed: gtk::Fixed,
}

impl ServoSurface {
    pub fn display_handle(&self) -> DisplayHandle<'_> {
        // SAFETY: handle patří oknu, které žije stejně dlouho jako `ServoSurface`.
        unsafe { DisplayHandle::borrow_raw(self.raw_display) }
    }

    pub fn window_handle(&self) -> WindowHandle<'_> {
        // SAFETY: viz výše.
        unsafe { WindowHandle::borrow_raw(self.raw_window) }
    }
}

// ============================================================================ Windows
#[cfg(windows)]
mod imp {
    use super::*;
    use raw_window_handle::{Win32WindowHandle, WindowsDisplayHandle};
    use std::num::NonZeroIsize;
    use tao::platform::windows::WindowExtWindows;
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::*,
        },
        core::w,
    };

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            // Myš propadne do rodičovského okna → události dostane tao.
            WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
            // Pozadí nemazat – kreslí ho OpenGL (jinak bliká).
            WM_ERASEBKGND => LRESULT(1),
            _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        }
    }

    pub fn create(window: &Window, rect: LRect, scale: f64) -> Option<ServoSurface> {
        unsafe {
            let hinstance = GetModuleHandleW(None).ok()?;
            let class = w!("FerroxServoSurface");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance.into(),
                lpszClassName: class,
                style: CS_OWNDC,
                ..Default::default()
            };
            RegisterClassW(&wc); // 0 = už registrováno, to nevadí

            let parent = HWND(window.hwnd() as _);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                (rect.x * scale) as i32,
                (rect.y * scale) as i32,
                ((rect.w * scale) as i32).max(1),
                ((rect.h * scale) as i32).max(1),
                Some(parent),
                None,
                Some(hinstance.into()),
                None,
            )
            .ok()?;
            // úplně dospod, aby webview (lišta, vyskakovací okna) byly nad ním
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);

            let mut wh = Win32WindowHandle::new(NonZeroIsize::new(hwnd.0 as isize)?);
            wh.hinstance = NonZeroIsize::new(hinstance.0 as isize);
            Some(ServoSurface {
                raw_display: RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
                raw_window: RawWindowHandle::Win32(wh),
                hwnd,
            })
        }
    }

    impl ServoSurface {
        pub fn set_rect(&self, rect: LRect, scale: f64) {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_BOTTOM),
                    (rect.x * scale).round() as i32,
                    (rect.y * scale).round() as i32,
                    ((rect.w * scale).round() as i32).max(1),
                    ((rect.h * scale).round() as i32).max(1),
                    SWP_NOACTIVATE,
                );
            }
        }

        pub fn set_visible(&self, visible: bool) {
            unsafe {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }

    impl Drop for ServoSurface {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

// ============================================================================ macOS
#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use objc2::{MainThreadMarker, rc::Retained};
    use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSWindowOrderingMode};
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    use raw_window_handle::{AppKitDisplayHandle, AppKitWindowHandle};
    use std::ptr::NonNull;
    use tao::platform::macos::WindowExtMacOS;

    fn frame_for(parent: &NSView, rect: LRect) -> NSRect {
        let bounds = parent.bounds();
        // NSView má počátek vlevo dole (pokud není „flipped“)
        let y = if parent.isFlipped() { rect.y } else { bounds.size.height - rect.y - rect.h };
        NSRect::new(NSPoint::new(rect.x, y), NSSize::new(rect.w.max(1.0), rect.h.max(1.0)))
    }

    pub fn create(window: &Window, rect: LRect, _scale: f64) -> Option<ServoSurface> {
        let mtm = MainThreadMarker::new()?;
        let parent_ptr = window.ns_view() as *mut NSView;
        // SAFETY: tao vrací platný NSView obsahu okna.
        let parent: Retained<NSView> = unsafe { Retained::retain(parent_ptr)? };
        #[allow(unused_unsafe)]
        let view = unsafe { NSView::initWithFrame(mtm.alloc(), frame_for(&parent, rect)) };
        view.setWantsLayer(true);
        // Při tažení za okraj okna ať plocha roste s oknem hned (horní okraj pod lištou zůstane
        // na místě); přesnou velikost pak nastaví `set_rect`. Bez toho plocha zůstala přilepená
        // k levému dolnímu rohu a stránka poskakovala / byla posunutá, než doběhlo rozvržení.
        #[allow(unused_unsafe)]
        unsafe {
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
            )
        };
        // pod všechny ostatní podřízené view (lišta a webview systémového enginu)
        #[allow(unused_unsafe)]
        unsafe {
            parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, None)
        };

        let ptr = NonNull::new(Retained::as_ptr(&view) as *mut std::ffi::c_void)?;
        Some(ServoSurface {
            raw_display: RawDisplayHandle::AppKit(AppKitDisplayHandle::new()),
            raw_window: RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr)),
            view,
            parent,
        })
    }

    impl ServoSurface {
        pub fn set_rect(&self, rect: LRect, _scale: f64) {
            self.view.setFrame(frame_for(&self.parent, rect));
        }

        pub fn set_visible(&self, visible: bool) {
            self.view.setHidden(!visible);
        }
    }

    impl Drop for ServoSurface {
        fn drop(&mut self) {
            self.view.removeFromSuperview();
        }
    }
}

// ============================================================================ Linux
#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use gdkx11::{X11Display, X11Window};
    use gtk::{glib::translate::ToGlibPtr, prelude::*};
    use raw_window_handle::{XlibDisplayHandle, XlibWindowHandle};
    use std::ptr::NonNull;

    pub fn create_in(fixed: &gtk::Fixed, rect: LRect) -> Option<ServoSurface> {
        let area = gtk::DrawingArea::new();
        area.set_size_request(rect.w.max(1.0) as i32, rect.h.max(1.0) as i32);
        // GTK do plochy nekreslí, kreslí do ní OpenGL Serva
        area.set_app_paintable(true);
        // SAFETY: platný widget; vypne GTK dvojité bufferování, jinak by GTK přemazávalo OpenGL
        unsafe {
            let widget: &gtk::Widget = area.upcast_ref();
            gtk::ffi::gtk_widget_set_double_buffered(widget.to_glib_none().0, gtk::glib::ffi::GFALSE);
        }
        area.set_can_focus(true);
        fixed.put(&area, rect.x as i32, rect.y as i32);
        area.show();
        area.realize();

        let gdk_window = area.window()?;
        if !gdk_window.ensure_native() {
            eprintln!("[servo] GTK nevytvořilo nativní okno (běží X11?)");
            return None;
        }
        let x11_window = gdk_window.downcast_ref::<X11Window>()?;
        let xid = x11_window.xid();
        let display = gdk_window.display();
        let x11_display = display.downcast_ref::<X11Display>()?;
        // SAFETY: ukazatel na Xlib Display spravuje GDK a žije po celou dobu běhu aplikace.
        let xdisplay = unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(x11_display.as_ptr()) };
        let screen = 0; // GTK3 má vždy jedinou obrazovku na display

        let wh = XlibWindowHandle::new(xid as _);
        let dh = XlibDisplayHandle::new(NonNull::new(xdisplay as *mut std::ffi::c_void), screen);
        Some(ServoSurface {
            raw_display: RawDisplayHandle::Xlib(dh),
            raw_window: RawWindowHandle::Xlib(wh),
            area,
            fixed: fixed.clone(),
        })
    }

    impl ServoSurface {
        pub fn set_rect(&self, rect: LRect, _scale: f64) {
            self.fixed.move_(&self.area, rect.x as i32, rect.y as i32);
            self.area.set_size_request(rect.w.max(1.0) as i32, rect.h.max(1.0) as i32);
        }

        pub fn set_visible(&self, visible: bool) {
            self.area.set_visible(visible);
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub use imp::create;
#[cfg(target_os = "linux")]
pub use imp::create_in;
