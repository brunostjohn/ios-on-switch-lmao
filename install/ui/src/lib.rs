// SPDX-License-Identifier: GPL-3.0-or-later
mod disk_watch;
mod driver;
pub mod theme;
mod views;

use std::sync::Arc;

use gpui::{AppContext, Bounds, WindowBounds, px, size};
use gpui_kit::assets::Assets;
use gpui_kit::component::TitleBar;
use switch_ipc::{IpcClient, SessionInfo};
use switch_session::{InstallerController, SessionSnapshot};

pub use switch_session::disk_confirm_token;

use crate::disk_watch::WakeSignal;
use crate::driver::SessionDriver;
use crate::views::InstallerApp;

pub const WINDOW_MIN_WIDTH: f32 = 920.0;
pub const WINDOW_MIN_HEIGHT: f32 = 680.0;
pub const WINDOW_DEFAULT_WIDTH: f32 = 1040.0;
pub const WINDOW_DEFAULT_HEIGHT: f32 = 760.0;
pub const WINDOW_MAX_WIDTH: f32 = 1200.0;
pub const WINDOW_MAX_HEIGHT: f32 = 860.0;

pub fn run_gui(controller: Arc<InstallerController>, ipc_info: Option<SessionInfo>) {
    let (driver, wake) = SessionDriver::local(controller, ipc_info);
    run_with_driver(driver, wake);
}

pub fn run_gui_attached(client: IpcClient, initial_snapshot: SessionSnapshot) {
    let (driver, wake) = SessionDriver::remote(client, initial_snapshot);
    run_with_driver(driver, wake);
}

pub fn run_demo() {
    let version = option_env!("CARGO_PKG_VERSION").unwrap_or("0.1.0");

    #[cfg(feature = "mock")]
    {
        let backend = Arc::new(switch_session::MockBackend::new(switch_session::DemoScenario::Standard));
        let session_id = format!("dev-{}", std::process::id());
        let controller =
            InstallerController::new(backend, session_id, version, switch_session::LocalOverrides::default());
        let server = switch_ipc::IpcServer::bind(Arc::clone(&controller)).ok();
        let ipc_info = server.as_ref().map(|s| s.info().clone());
        run_gui(controller, ipc_info);
        drop(server);
    }

    #[cfg(not(feature = "mock"))]
    {
        let backend = Arc::new(disk_watch::PreviewBackend);
        let session_id = format!("preview-{}", std::process::id());
        let controller =
            InstallerController::new(backend, session_id, version, switch_session::LocalOverrides::default());
        run_gui(controller, None);
    }
}

fn run_with_driver(driver: SessionDriver, wake: WakeSignal) {
    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);
        let mut options = TitleBar::window_options();
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(WINDOW_DEFAULT_WIDTH), px(WINDOW_DEFAULT_HEIGHT)),
            cx,
        )));
        options.window_min_size = Some(size(px(WINDOW_MIN_WIDTH), px(WINDOW_MIN_HEIGHT)));

        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| InstallerApp::new(driver, wake, window, cx))
        })
        .expect("open installer window");
        apply_native_max_size(f64::from(WINDOW_MAX_WIDTH), f64::from(WINDOW_MAX_HEIGHT));
        cx.activate(true);
    });
}

#[cfg(target_os = "macos")]
fn apply_native_max_size(width: f64, height: f64) {
    use std::ffi::{c_char, c_void};
    use std::mem::transmute;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSSize {
        width: f64,
        height: f64,
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    const FULLSCREEN_PRIMARY: usize = 1 << 7;
    const FULLSCREEN_AUXILIARY: usize = 1 << 8;
    const FULLSCREEN_NONE: usize = 1 << 9;

    unsafe {
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            transmute(objc_msgSend as *const ());
        let msg_usize: unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize = transmute(objc_msgSend as *const ());
        let msg_at: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void =
            transmute(objc_msgSend as *const ());
        let msg_set_size: unsafe extern "C" fn(*mut c_void, *mut c_void, NSSize) = transmute(objc_msgSend as *const ());
        let msg_set_usize: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) = transmute(objc_msgSend as *const ());

        let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
        if ns_app_cls.is_null() {
            return;
        }
        let app = msg_ptr(ns_app_cls, sel_registerName(c"sharedApplication".as_ptr()));
        let windows = msg_ptr(app, sel_registerName(c"windows".as_ptr()));
        if windows.is_null() {
            return;
        }
        let count = msg_usize(windows, sel_registerName(c"count".as_ptr()));
        let sel_at = sel_registerName(c"objectAtIndex:".as_ptr());
        let sel_set_max = sel_registerName(c"setContentMaxSize:".as_ptr());
        let sel_behavior = sel_registerName(c"collectionBehavior".as_ptr());
        let sel_set_behavior = sel_registerName(c"setCollectionBehavior:".as_ptr());
        let max_size = NSSize { width, height };

        for i in 0..count {
            let win = msg_at(windows, sel_at, i);
            if !win.is_null() {
                msg_set_size(win, sel_set_max, max_size);
                let behavior = msg_usize(win, sel_behavior);
                let next = (behavior & !(FULLSCREEN_PRIMARY | FULLSCREEN_AUXILIARY)) | FULLSCREEN_NONE;
                msg_set_usize(win, sel_set_behavior, next);
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn apply_native_max_size(_width: f64, _height: f64) {}
