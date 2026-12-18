//! The Windows portable exe: a plain `tempura.exe` with no installer.

/// Its entry in the release's `latest.json` (see scripts/build-updater-json.ts).
pub const UPDATER_TARGET: &str = "windows-x86_64-portable";

fn old_copy(exe: &std::path::Path) -> std::path::PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".old");
    name.into()
}

/// Put `bytes` where the running exe is. The running file can be renamed but not
/// overwritten, so it moves aside first; if writing the new one fails, it moves back.
pub fn replace_exe(bytes: &[u8]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let old = old_copy(&exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(&exe, &old).map_err(|e| format!("can't move {}: {e}", exe.display()))?;
    if let Err(e) = std::fs::write(&exe, bytes) {
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&old, &exe);
        return Err(format!("can't write {}: {e}", exe.display()));
    }
    Ok(())
}

/// Remove the copy a previous update moved aside. It's in use until that copy exits,
/// so this runs at startup.
pub fn remove_old_copy() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_copy(&exe));
    }
}

/// Windows drops notifications from an app id it doesn't know. The installers put it
/// on their Start menu shortcut; with no installer, this per-user registry entry names
/// it instead. Runs before the first notification, or Windows shows the bare id.
#[cfg(windows)]
pub fn register_app_id(app_id: &str, data_dir: &std::path::Path) -> Result<(), String> {
    let icon = data_dir.join("notification-icon.png");
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    std::fs::write(&icon, include_bytes!("../icons/128x128.png")).map_err(|e| e.to_string())?;
    let key = windows_registry::CURRENT_USER
        .create(format!(r"Software\Classes\AppUserModelId\{app_id}"))
        .map_err(|e| e.to_string())?;
    key.set_string("DisplayName", "Tempura").map_err(|e| e.to_string())?;
    key.set_string("IconUri", icon.display().to_string()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_copy_sits_next_to_the_exe() {
        let exe = std::path::Path::new("C:/Apps/Tempura/tempura.exe");
        assert_eq!(old_copy(exe), std::path::Path::new("C:/Apps/Tempura/tempura.exe.old"));
    }

    #[cfg(windows)]
    #[test]
    fn registering_names_the_app_and_its_icon() {
        let id = format!("app.tempura.test-{}", std::process::id());
        let dir = std::env::temp_dir().join(&id);
        register_app_id(&id, &dir).unwrap();
        let path = format!(r"Software\Classes\AppUserModelId\{id}");
        let key = windows_registry::CURRENT_USER.open(&path).unwrap();
        let name = key.get_string("DisplayName").unwrap();
        let icon = key.get_string("IconUri").unwrap();
        let icon_exists = std::path::Path::new(&icon).exists();
        windows_registry::CURRENT_USER.remove_tree(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(name, "Tempura");
        assert!(icon_exists);
    }
}
