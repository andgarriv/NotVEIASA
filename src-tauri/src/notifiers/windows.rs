//! Notificaciones "toast" de Windows mediante las APIs WinRT.
//!
//! ¿Por qué no `tauri-plugin-notification`? Su versión 2.8 avisa del clic en escritorio
//! (`on_action`), pero en Windows solo mientras el toast está en pantalla: si el aviso ya pasó al
//! Centro de actividades (lo normal si no estabas delante del PC), el clic no llega. Por eso se
//! usa WinRT directamente con `activationType="protocol"`: al pulsar el aviso, en pantalla o en
//! el Centro de actividades, es Windows quien abre la URL en el navegador predeterminado, sin
//! depender de que la app reciba el clic.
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

#[cfg(windows)]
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

#[cfg(not(windows))]
fn register_app_id(_app_id: &str, _display_name: &str, _icon: Option<&Path>) -> Result<(), String> {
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

/// XML del toast. Con URL: clic en el aviso o en el botón = abrir la URL.
pub fn toast_xml(notification: &Notification) -> String {
    let title = escape_xml(&notification.title);
    let lines: String = notification
        .body
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(2)
        .map(|l| format!("<text>{}</text>", escape_xml(l)))
        .collect();
    match &notification.url {
        Some(url) => {
            let url = escape_xml(url);
            format!(
                r#"<toast activationType="protocol" launch="{url}"><visual><binding template="ToastGeneric"><text>{title}</text>{lines}</binding></visual><actions><action content="Abrir web de citas" activationType="protocol" arguments="{url}"/></actions></toast>"#
            )
        }
        None => format!(r#"<toast><visual><binding template="ToastGeneric"><text>{title}</text>{lines}</binding></visual></toast>"#),
    }
}

#[cfg(windows)]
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

#[cfg(not(windows))]
fn show_toast(_app_id: &str, _xml: &str) -> Result<(), String> {
    Err("las notificaciones solo están disponibles en Windows".into())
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
    fn xml_is_escaped_and_clickable() {
        let xml = toast_xml(&Notification {
            title: "Hueco <ITV> & más".into(),
            body: "ITV \"SEVILLA\"\nmar 19/01/2027 a las 07:59\nlínea extra".into(),
            url: Some("https://x.test/a?b=1&c=2".into()),
        });
        assert!(xml.contains(r#"launch="https://x.test/a?b=1&amp;c=2""#));
        assert!(xml.contains("<text>Hueco &lt;ITV&gt; &amp; más</text>"));
        assert!(xml.contains("<text>ITV &quot;SEVILLA&quot;</text><text>mar 19/01/2027 a las 07:59</text></binding>"));
        assert!(!xml.contains("línea extra"));
    }

    #[test]
    fn without_url_there_is_no_action() {
        let xml = toast_xml(&Notification { title: "a".into(), body: "b".into(), url: None });
        assert!(!xml.contains("activationType"));
    }
}
