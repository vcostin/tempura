//! The mini timer: a small window with the ring and the clock that stays on top
//! of other windows. Opt-in (`AppSettings::mini_timer`), off by default.

use crate::engine::EngineHandle;
use parking_lot::Mutex;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "mini";

/// Logical size of the window: the ring fills it.
const SIZE: f64 = 132.0;
/// Gap to the screen's edge when it first opens, in logical pixels.
const MARGIN: f64 = 24.0;

/// Held while the window is opened or closed, so quick toggles run one at a time.
static APPLYING: Mutex<()> = Mutex::new(());

/// Open or close the mini timer to match the setting.
pub fn apply(app: &AppHandle) {
    let app = app.clone();
    // Built off the IPC handler: building a webview inside a sync command can
    // deadlock on Windows.
    tauri::async_runtime::spawn(async move {
        let _turn = APPLYING.lock();
        // The setting as it is now, not when this was asked: after on-then-off in
        // quick succession, every turn ends with the window closed.
        let open = app.state::<EngineHandle>().mini_timer();
        match app.get_webview_window(LABEL) {
            Some(win) if !open => {
                let _ = win.destroy();
            }
            Some(win) => {
                let _ = win.show();
            }
            None if open => {
                if let Err(e) = build(&app) {
                    eprintln!("tempura: couldn't open the mini timer: {e}");
                }
            }
            None => {}
        }
    });
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::default())
        .title("Tempura")
        .inner_size(SIZE, SIZE)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .shadow(false)
        .focused(false)
        // macOS: a press on it counts while another app is in front, instead of
        // only bringing Tempura forward first.
        .accept_first_mouse(true);
    // Linux: pinned by min = max size, and left "resizable". GTK sizes a
    // non-resizable window to the webview's natural size (200 x 250 on Wayland,
    // 200 x 200 on X11), whether set at build or after. The cost: the few pixels
    // at the very edge, mostly the see-through corners, take a drag as a resize
    // that can't change anything.
    #[cfg(target_os = "linux")]
    let builder = builder.min_inner_size(SIZE, SIZE).max_inner_size(SIZE, SIZE);
    #[cfg(not(target_os = "linux"))]
    let builder = builder.resizable(false);
    // A round window where the platform allows a see-through one. macOS needs the
    // private API for that, so there the mini timer is a square.
    #[cfg(not(target_os = "macos"))]
    let builder = builder.transparent(true);
    let win = builder.build()?;
    #[cfg(target_os = "macos")]
    show_over_full_screen(&win);
    // Top right of the screen the main window is on.
    let monitor = app
        .get_webview_window("main")
        .and_then(|w| w.current_monitor().ok().flatten())
        .or_else(|| win.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let scale = monitor.scale_factor();
        let area = monitor.work_area();
        let x = area.position.x + area.size.width as i32 - ((SIZE + MARGIN) * scale) as i32;
        let y = area.position.y + (MARGIN * scale) as i32;
        let _ = win.set_position(PhysicalPosition::new(x, y));
    }
    Ok(())
}

/// Turn the mini timer on or off and remember it, from the tray, the window
/// menu or the mini timer's own close button.
pub fn set_enabled(app: &AppHandle, open: bool) {
    let state = app.state::<crate::AppState>();
    let engine = app.state::<EngineHandle>();
    let saved = {
        let db = state.db.lock();
        db.get_settings().ok().and_then(|mut settings| {
            settings.mini_timer = open;
            db.update_settings(&settings).ok().map(|_| settings)
        })
    };
    if let Some(settings) = saved {
        engine.load_settings(settings.clone());
        let _ = app.emit("settings-updated", &settings);
    }
    apply(app);
    engine.update_tray(app);
}

/// macOS: let it join every Space, the full-screen ones of other apps included.
#[cfg(target_os = "macos")]
fn show_over_full_screen(win: &tauri::WebviewWindow) {
    let w = win.clone();
    let _ = win.run_on_main_thread(move || {
        use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};
        let Ok(ptr) = w.ns_window() else { return };
        // SAFETY: Tauri's pointer to this window's NSWindow, used on the main thread.
        let ns = unsafe { &*(ptr as *const NSWindow) };
        ns.setCollectionBehavior(
            ns.collectionBehavior()
                | NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
    });
}
