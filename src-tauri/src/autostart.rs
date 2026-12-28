//! Inicio automático: con Windows, o al reiniciar el móvil en Android.

pub use platform::{is_enabled, reset, set};

#[cfg(windows)]
mod platform {
    use tauri::AppHandle;
    use tauri_plugin_autostart::ManagerExt as _;

    pub fn is_enabled(app: &AppHandle) -> bool {
        app.autolaunch().is_enabled().unwrap_or(false)
    }

    pub fn set(app: &AppHandle, enabled: bool) -> Result<(), String> {
        let autostart = app.autolaunch();
        let result = if enabled { autostart.enable() } else { autostart.disable() };
        result.map_err(|e| format!("no se pudo cambiar el inicio con Windows: {e}"))
    }

    /// Lo deja como recién instalada la app.
    pub fn reset(app: &AppHandle) -> Result<(), String> {
        if is_enabled(app) { set(app, false) } else { Ok(()) }
    }
}

#[cfg(target_os = "android")]
mod platform {
    use tauri::AppHandle;

    use crate::android;

    /// Activado de serie: los móviles se reinician solos al actualizarse.
    pub fn is_enabled(_app: &AppHandle) -> bool {
        android::autostart().unwrap_or(true)
    }

    pub fn set(_app: &AppHandle, enabled: bool) -> Result<(), String> {
        android::set_autostart(enabled).map_err(|e| format!("no se pudo cambiar el inicio con el móvil: {e}"))
    }

    pub fn reset(app: &AppHandle) -> Result<(), String> {
        set(app, true)
    }
}
