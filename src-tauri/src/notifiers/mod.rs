//! Canales de aviso.
//!
//! Cada canal implementa [`Notifier`]. El vigilante solo conoce [`NotifierHub`], que reparte
//! cada aviso a todos los canales activos. Para añadir un canal nuevo (p. ej. Telegram):
//! crear `notifiers/telegram.rs` con un tipo que implemente `Notifier`, añadir su apartado a la
//! configuración y registrarlo en el hub al arrancar (`lib.rs`). El worker no cambia.

use std::sync::Arc;

use async_trait::async_trait;

#[cfg(target_os = "android")]
pub mod android;
#[cfg(windows)]
pub mod windows;

/// Un aviso: título, texto y qué pasa con él.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
    /// Suena como una alarma hasta que se atiende.
    pub alarm: bool,
    /// Estación del hueco. En Android, pulsar un aviso con alarma abre su reserva.
    pub station: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum NotifyError {
    #[error("{channel}: {message}")]
    Failed { channel: &'static str, message: String },
    #[error("No hay ningún canal de aviso configurado")]
    NoChannels,
}

#[async_trait]
pub trait Notifier: Send + Sync {
    /// Nombre del canal para logs y mensajes ("Windows", "Android", "Telegram"…).
    fn name(&self) -> &'static str;
    async fn send(&self, notification: &Notification) -> Result<(), NotifyError>;
}

/// Reparte cada aviso a todos los canales.
#[derive(Clone, Default)]
pub struct NotifierHub {
    channels: Vec<Arc<dyn Notifier>>,
}

impl NotifierHub {
    pub fn new(channels: Vec<Arc<dyn Notifier>>) -> Self {
        Self { channels }
    }

    /// Envía por todos los canales. Es correcto si al menos uno lo entregó; los fallos se registran.
    pub async fn send(&self, notification: &Notification) -> Result<(), NotifyError> {
        if self.channels.is_empty() {
            return Err(NotifyError::NoChannels);
        }
        let mut last_error = None;
        let mut delivered = false;
        for channel in &self.channels {
            match channel.send(notification).await {
                Ok(()) => delivered = true,
                Err(e) => {
                    tracing::error!("No se pudo enviar el aviso por {}: {e}", channel.name());
                    last_error = Some(e);
                }
            }
        }
        match (delivered, last_error) {
            (true, _) | (false, None) => Ok(()),
            (false, Some(e)) => Err(e),
        }
    }
}

#[cfg(test)]
pub mod testing {
    //! Canal falso que guarda los avisos (para tests).
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct RecordingNotifier {
        pub sent: Mutex<Vec<Notification>>,
    }

    #[async_trait]
    impl Notifier for RecordingNotifier {
        fn name(&self) -> &'static str {
            "prueba"
        }

        async fn send(&self, notification: &Notification) -> Result<(), NotifyError> {
            if let Ok(mut sent) = self.sent.lock() {
                sent.push(notification.clone());
            }
            Ok(())
        }
    }
}
