//! Linux: plays the notification chime where the desktop won't.
//!
//! KDE and GNOME play the sound a notification names. Xfce only does with "Enable
//! event sounds" ticked, which it ships unticked, and small notification servers may
//! have no sound at all. There we play the same themed sound through libcanberra, the
//! library the desktops use. It is loaded at run time; without it there's no chime.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::OnceLock;

use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use tauri::AppHandle;

/// The short chime from the freedesktop sound naming spec (`alarm-clock-elapsed`
/// rings for seconds).
pub const SOUND: &CStr = c"message-new-instant";

#[derive(Debug, PartialEq)]
enum Player {
    Desktop,
    /// Depends on Xfce's settings.
    XfceSettings,
    Tempura,
}

fn player(server: &str, capabilities: &[String]) -> Player {
    if !capabilities.iter().any(|c| c == "sound") {
        Player::Tempura
    } else if server == "Xfce Notify Daemon" {
        Player::XfceSettings
    } else {
        Player::Desktop
    }
}

/// Call after showing a notification that should chime.
pub fn play_if_desktop_wont(app: &AppHandle) {
    let (Ok(server), Ok(capabilities)) =
        (notify_rust::get_server_information(), notify_rust::get_capabilities())
    else {
        return;
    };
    let player = player(&server.name, &capabilities);
    if player == Player::Desktop || (player == Player::XfceSettings && xfce_muted()) {
        return;
    }
    // GTK settings can only be read on the main thread.
    let _ = app.run_on_main_thread(move || {
        let desktop_plays = player == Player::XfceSettings
            && gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_event_sounds());
        if !desktop_plays {
            // Connecting to the sound server can block.
            std::thread::spawn(|| {
                if let Err(e) = play() {
                    eprintln!("tempura: couldn't play the chime: {e}");
                }
            });
        }
    });
}

/// Do Not Disturb, "Mute sounds", or Tempura muted in Xfce's notification settings.
fn xfce_muted() -> bool {
    let on = |property| xfconf(property).and_then(|v| v.get::<bool>()).unwrap_or(false);
    on("/do-not-disturb")
        || on("/mute-sounds")
        || xfconf("/applications/muted_applications").is_some_and(|v| lists(&v, "Tempura"))
}

/// Xfconf arrays hold their items as variants.
fn lists(array: &glib::Variant, name: &str) -> bool {
    array.is_container()
        && array.iter().any(|item| item.as_variant().unwrap_or(item).str() == Some(name))
}

/// One of the notification server's settings; None when it was never changed.
fn xfconf(property: &str) -> Option<glib::Variant> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .ok()?
        .call_sync(
            Some("org.xfce.Xfconf"),
            "/org/xfce/Xfconf",
            "org.xfce.Xfconf",
            "GetProperty",
            Some(&("xfce4-notifyd", property).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            500,
            gio::Cancellable::NONE,
        )
        .ok()?
        .child_value(0)
        .as_variant()
}

struct Canberra {
    library: libloading::Library,
    /// A `ca_context*`, kept for the app's life: freeing it cuts the sound off.
    /// libcanberra is thread-safe.
    context: usize,
}

fn canberra() -> Result<&'static Canberra, String> {
    static CANBERRA: OnceLock<Result<Canberra, String>> = OnceLock::new();
    CANBERRA
        .get_or_init(|| {
            // SAFETY: the signature is ca_context_create's, from canberra.h.
            unsafe {
                let library = libloading::Library::new("libcanberra.so.0").map_err(|e| e.to_string())?;
                let mut context: *mut c_void = std::ptr::null_mut();
                let code = {
                    let create = library
                        .get::<unsafe extern "C" fn(*mut *mut c_void) -> c_int>(b"ca_context_create\0")
                        .map_err(|e| e.to_string())?;
                    create(&mut context)
                };
                if code != 0 {
                    return Err(format!("ca_context_create: {code}"));
                }
                Ok(Canberra { library, context: context as usize })
            }
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Start the chime; it plays in the background.
fn play() -> Result<(), String> {
    type Play = unsafe extern "C" fn(*mut c_void, u32, ...) -> c_int;
    let canberra = canberra()?;
    // SAFETY: the signature is ca_context_play's, from canberra.h: C string pairs, then NULL.
    let code = unsafe {
        let play = canberra.library.get::<Play>(b"ca_context_play\0").map_err(|e| e.to_string())?;
        play(
            canberra.context as *mut c_void,
            0,
            c"event.id".as_ptr(),
            SOUND.as_ptr(),
            c"application.name".as_ptr(),
            c"Tempura".as_ptr(),
            std::ptr::null::<c_char>(),
        )
    };
    if code == 0 {
        Ok(())
    } else {
        Err(format!("ca_context_play: {code}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tempura_plays_only_where_the_desktop_may_not() {
        let sound = ["body".to_string(), "sound".to_string()];
        assert_eq!(player("Plasma", &sound), Player::Desktop);
        assert_eq!(player("gnome-shell", &sound), Player::Desktop);
        assert_eq!(player("Xfce Notify Daemon", &sound), Player::XfceSettings);
        assert_eq!(player("mako", &sound[..1]), Player::Tempura);
    }

    #[test]
    fn finds_tempura_among_the_muted_apps() {
        let muted = vec!["Other".to_variant(), "Tempura".to_variant()].to_variant();
        assert!(lists(&muted, "Tempura"));
        assert!(lists(&vec!["Tempura"].to_variant(), "Tempura"));
        assert!(!lists(&vec!["Other".to_variant()].to_variant(), "Tempura"));
        assert!(!lists(&true.to_variant(), "Tempura"));
    }
}
