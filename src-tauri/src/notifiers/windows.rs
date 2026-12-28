//! Notificaciones "toast" de Windows mediante las APIs WinRT.
//!
//! Los avisos solo informan: cuando hay algo que hacer, es la propia app la que se pone delante.
//!
//! La app es un `.exe` portable (sin instalador), así que no hay acceso directo en el menú Inicio
//! que identifique a la app ante Windows. En su lugar, al arrancar se registra su
//! AppUserModelID (el identificador de `tauri.conf.json`) en
//! `HKCU\Software\Classes\AppUserModelId\<id>` con el nombre y el icono que Windows muestra en el
//! aviso. Es el mismo mecanismo que usa el Windows App SDK para las apps sin paquete. Se reescribe
//! en cada arranque, así sigue valiendo aunque el `.exe` se mueva de carpeta.

use std::path::Path;

use async_trait::async_trait;

use super::{Notification, Notifier, NotifyError};

/// Icono que muestra Windows junto al nombre de la app en cada aviso.
const TOAST_ICON: &[u8] = include_bytes!("../../icons/128x128.png");
const TOAST_ICON_FILE: &str = "icono-avisos.png";

pub struct WindowsToastNotifier {
    app_id: String,
}

impl WindowsToastNotifier {
    /// Registra la app ante Windows para poder mostrar avisos. `app_id` es el identificador de
    /// `tauri.conf.json`; el icono se guarda en `data_dir`. Si el registro falla se sigue
    /// adelante: el error aparecerá al enviar un aviso (y en «Probar notificación»).
    pub fn new(app_id: &str, display_name: &str, data_dir: &Path) -> Self {
        let icon = data_dir.join(TOAST_ICON_FILE);
        let icon = match std::fs::write(&icon, TOAST_ICON) {
            Ok(()) => Some(icon),
            Err(e) => {
                tracing::warn!("No se pudo guardar el icono de los avisos: {e}");
                None
            }
        };
        if let Err(e) = register_app_id(app_id, display_name, icon.as_deref()) {
            tracing::warn!("No se pudo registrar la app para las notificaciones: {e}");
        }
        Self { app_id: app_id.to_string() }
    }
}

fn register_app_id(app_id: &str, display_name: &str, icon: Option<&Path>) -> Result<(), String> {
    let key = windows_registry::CURRENT_USER
        .create(format!("Software\\Classes\\AppUserModelId\\{app_id}"))
        .map_err(|e| e.to_string())?;
    key.set_string("DisplayName", display_name).map_err(|e| e.to_string())?;
    if let Some(icon) = icon {
        // Windows solo carga el icono con una ruta de separadores `\`.
        let icon = icon.to_string_lossy().replace('/', "\\");
        key.set_string("IconUri", icon).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// XML del toast.
pub fn toast_xml(notification: &Notification) -> String {
    let title = escape_xml(&notification.title);
    let lines: String = notification
        .body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(2)
        .map(|l| format!("<text>{}</text>", escape_xml(l)))
        .collect();
    if notification.alarm {
        // «alarm» repite el sonido y mantiene el aviso en pantalla hasta pulsar el botón.
        return format!(
            r#"<toast scenario="alarm"><visual><binding template="ToastGeneric"><text>{title}</text>{lines}</binding></visual><audio src="ms-winsoundevent:Notification.Looping.Alarm" loop="true"/><actions><action content="Silenciar" activationType="system" arguments="dismiss"/></actions></toast>"#
        );
    }
    format!(r#"<toast><visual><binding template="ToastGeneric"><text>{title}</text>{lines}</binding></visual></toast>"#)
}

fn show_toast(app_id: &str, xml: &str) -> Result<(), String> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    let doc = XmlDocument::new().map_err(|e| e.to_string())?;
    doc.LoadXml(&HSTRING::from(xml)).map_err(|e| format!("XML del aviso no válido: {e}"))?;
    let toast = ToastNotification::CreateToastNotification(&doc).map_err(|e| e.to_string())?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id)).map_err(|e| e.to_string())?;
    notifier.Show(&toast).map_err(|e| e.to_string())
}

#[async_trait]
impl Notifier for WindowsToastNotifier {
    fn name(&self) -> &'static str {
        "Windows"
    }

    async fn send(&self, notification: &Notification) -> Result<(), NotifyError> {
        let xml = toast_xml(notification);
        let app_id = self.app_id.clone();
        tokio::task::spawn_blocking(move || show_toast(&app_id, &xml))
            .await
            .map_err(|e| NotifyError::Failed { channel: "Windows", message: e.to_string() })?
            .map_err(|message| NotifyError::Failed { channel: "Windows", message })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_is_escaped() {
        let xml = toast_xml(&Notification {
            title: "Hueco <ITV> & más".into(),
            body: "ITV \"SEVILLA\"\nmar 19/01/2027 a las 07:59\nlínea extra".into(),
            alarm: false,
            station: None,
        });
        assert!(xml.contains("<text>Hueco &lt;ITV&gt; &amp; más</text>"));
        assert!(xml.contains("<text>ITV &quot;SEVILLA&quot;</text><text>mar 19/01/2027 a las 07:59</text></binding>"));
        assert!(!xml.contains("línea extra"));
    }

    #[test]
    fn alarm_loops_until_dismissed() {
        let xml = toast_xml(&Notification { title: "a".into(), body: "b".into(), alarm: true, station: Some(1) });
        assert!(xml.contains(r#"scenario="alarm""#) && xml.contains(r#"loop="true""#) && xml.contains("Silenciar"));
    }
}
