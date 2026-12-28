//! Notificaciones de Android. Las muestra `Alerts.kt`; aquí solo se le pasan los datos.

use async_trait::async_trait;

use super::{Notification, Notifier, NotifyError};
use crate::android;

pub struct AndroidNotifier;

#[async_trait]
impl Notifier for AndroidNotifier {
    fn name(&self) -> &'static str {
        "Android"
    }

    async fn send(&self, notification: &Notification) -> Result<(), NotifyError> {
        android::notify(notification).map_err(|message| NotifyError::Failed { channel: "Android", message })
    }
}
