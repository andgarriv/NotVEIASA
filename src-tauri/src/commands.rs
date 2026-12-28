//! Comandos que invoca la interfaz (`invoke("nombre", {...})`) y estado compartido de la app.
//!
//! Los errores llegan a la UI como `{ kind: "validation", errors: [...] }` (errores por campo)
//! o `{ kind: "failed", message: "..." }` (mensaje listo para mostrar).

use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::mpsc;

use crate::appointment::{self, Appointment};
use crate::booking::{BookingContact, BookingDesk};
use crate::autostart;
use crate::client::{SessionRequest, SiteClient, SiteError};
use crate::config::{self, Config, FieldError, InspectionChoice, Trailer, Vehicle};
use crate::logging;
use crate::notifiers::{Notification, NotifierHub};
use crate::parser::{InspectionOptions, StationEntry};
use crate::paths::AppPaths;
use crate::store::{AlertRecord, StationResult, Store, keys};
use crate::worker::{WatcherStatus, WorkerCommand};

/// Estado compartido entre comandos, bandeja y vigilante.
pub struct AppState {
    pub paths: AppPaths,
    /// Última configuración guardada (puede no ser válida si se cargó con errores).
    pub config: RwLock<Option<Config>>,
    /// Problema al cargar la configuración (p. ej. fichero dañado).
    pub config_problem: RwLock<Option<String>>,
    pub store: Arc<Store>,
    pub worker: mpsc::Sender<WorkerCommand>,
    pub status: Arc<RwLock<WatcherStatus>>,
    pub client: Arc<dyn SiteClient>,
    pub notifier: NotifierHub,
    pub booking: BookingDesk,
    /// Datos para la reserva asistida (`None` = solo avisar).
    pub contact: RwLock<Option<BookingContact>>,
    /// Evita dos cargas de estaciones a la vez.
    pub catalog_lock: tokio::sync::Mutex<()>,
}

impl AppState {
    /// La configuración guardada, solo si es válida hoy.
    pub fn valid_config(&self) -> Option<Config> {
        let config = self.config.read().ok()?.clone()?;
        config.validate(Local::now().date_naive()).is_empty().then_some(config)
    }

    pub fn current_status(&self) -> WatcherStatus {
        self.status.read().map(|s| s.clone()).unwrap_or_else(|_| WatcherStatus::initial())
    }

    pub fn contact(&self) -> Option<BookingContact> {
        self.contact.read().ok()?.clone()
    }

    /// Valida y guarda los datos de contacto (`None` los olvida).
    fn set_contact(&self, contact: Option<BookingContact>) -> Result<(), CommandError> {
        let contact = contact.map(|mut c| {
            c.normalize();
            c
        });
        let errors = contact.as_ref().map(BookingContact::validate).unwrap_or_default();
        if !errors.is_empty() {
            return Err(CommandError::Validation { errors });
        }
        // Si no se pueden guardar, siguen valiendo hasta salir de la app.
        if let Err(e) = crate::contact::save(&self.paths.contact_file, contact.as_ref()) {
            tracing::error!("No se pudieron guardar los datos de contacto: {e}");
        }
        if let Ok(mut guard) = self.contact.write() {
            *guard = contact;
        }
        self.register_secrets(&[]);
        Ok(())
    }

    /// Datos personales a enmascarar en logs: los guardados más los que se estén probando.
    fn register_secrets(&self, extra: &[String]) {
        let mut secrets: Vec<String> = extra.to_vec();
        secrets.extend(self.contact().iter().flat_map(BookingContact::secrets));
        if let Ok(guard) = self.config.read() {
            if let Some(config) = guard.as_ref() {
                secrets.extend(config.secrets());
            }
        }
        logging::set_secrets(&secrets);
    }
}

#[derive(Debug, Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CommandError {
    #[error("Hay campos con errores")]
    Validation { errors: Vec<FieldError> },
    #[error("{message}")]
    Failed { message: String },
}

pub(crate) fn failed(message: impl Into<String>) -> CommandError {
    CommandError::Failed { message: message.into() }
}

/// Estaciones de una provincia.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvinceStations {
    pub id: String,
    pub name: String,
    pub stations: Vec<StationEntry>,
}

/// Datos leídos de la web: tipos de inspección y estaciones por provincia.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteCatalog {
    pub loaded_at: DateTime<Local>,
    pub inspection: InspectionOptions,
    pub provinces: Vec<ProvinceStations>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub version: &'static str,
    pub config: Option<Config>,
    /// Errores de la configuración guardada (p. ej. la fecha límite ya pasó).
    pub config_errors: Vec<FieldError>,
    pub config_problem: Option<String>,
    pub status: WatcherStatus,
    pub stations: Vec<StationResult>,
    pub alerts: Vec<AlertRecord>,
    pub catalog: Option<SiteCatalog>,
    /// Cita ya reservada.
    pub appointment: Option<Appointment>,
    pub autostart: bool,
    /// Datos de contacto guardados.
    pub contact: Option<BookingContact>,
    pub default_interval_minutes: u32,
    pub min_interval_minutes: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub config: Config,
    /// Aviso no bloqueante (p. ej. no se pudo cambiar el inicio automático).
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct CatalogProgress {
    message: String,
    done: usize,
    total: usize,
}

fn stored_catalog(store: &Store) -> Option<SiteCatalog> {
    let json = store.get(keys::SITE_CATALOG).ok().flatten()?;
    serde_json::from_str(&json).ok()
}

/// Mensaje para la UI. Si la web cambió, guarda la página para analizarla.
pub(crate) fn site_error_message(paths: &AppPaths, error: &SiteError) -> String {
    if let SiteError::Structure { step, html, .. } = error {
        if !html.is_empty() {
            if let Err(e) = logging::save_debug_html(&paths.debug_dir, step, html) {
                tracing::error!("No se pudo guardar la página inesperada: {e}");
            }
        }
        return format!("{error}. Se ha guardado la página en la carpeta «debug».");
    }
    error.to_string()
}

#[tauri::command]
pub fn get_snapshot(app: AppHandle, state: State<'_, AppState>) -> Snapshot {
    let config = state.config.read().ok().and_then(|c| c.clone());
    let config_errors = config.as_ref().map(|c| c.validate(Local::now().date_naive())).unwrap_or_default();
    Snapshot {
        version: env!("CARGO_PKG_VERSION"),
        config,
        config_errors,
        config_problem: state.config_problem.read().ok().and_then(|p| p.clone()),
        status: state.current_status(),
        stations: state.store.station_results().unwrap_or_default(),
        alerts: state.store.recent_alerts(20).unwrap_or_default(),
        catalog: stored_catalog(&state.store),
        appointment: appointment::load(&state.store),
        autostart: autostart::is_enabled(&app),
        contact: state.contact(),
        default_interval_minutes: config::DEFAULT_INTERVAL_MINUTES,
        min_interval_minutes: config::MIN_INTERVAL_MINUTES,
    }
}

#[tauri::command]
pub async fn save_config(app: AppHandle, state: State<'_, AppState>, config: Config) -> Result<SaveResult, CommandError> {
    let mut config = config;
    config.normalize();
    let errors = config.validate(Local::now().date_naive());
    if !errors.is_empty() {
        return Err(CommandError::Validation { errors });
    }
    config::save(&state.paths.config_file, &config).map_err(|e| failed(e.to_string()))?;
    state.register_secrets(&config.secrets());
    tracing::info!("Configuración guardada ({} estaciones)", config.stations.len());

    let warning = autostart::set(&app, config.autostart).err().map(|e| {
        tracing::error!("Inicio automático: {e}");
        format!("Configuración guardada, pero {e}")
    });

    let ids: Vec<u32> = config.stations.iter().map(|s| s.id).collect();
    if let Err(e) = state.store.retain_stations(&ids) {
        tracing::error!("{e}");
    }
    if let Ok(mut guard) = state.config.write() {
        *guard = Some(config.clone());
    }
    if let Ok(mut problem) = state.config_problem.write() {
        *problem = None;
    }
    state
        .worker
        .send(WorkerCommand::ConfigChanged(Some(Box::new(config.clone()))))
        .await
        .map_err(|_| failed("El vigilante no responde; reinicia la app."))?;
    Ok(SaveResult { config, warning })
}

/// "Cargar estaciones": valida el vehículo con la web y lee tipos de inspección y estaciones.
#[tauri::command]
pub async fn load_site_catalog(
    app: AppHandle,
    state: State<'_, AppState>,
    vehicle: Vehicle,
    inspection: Option<InspectionChoice>,
    trailer: Option<Trailer>,
) -> Result<SiteCatalog, CommandError> {
    let _guard = state.catalog_lock.try_lock().map_err(|_| failed("Ya se están cargando las estaciones."))?;
    let today = Local::now().date_naive();
    let mut vehicle = vehicle;
    vehicle.normalize();
    let mut errors = vehicle.validate(today);
    let trailer = trailer.map(|mut t| {
        t.plate = config::normalize_plate(&t.plate).replace(' ', "");
        t
    });
    if let Some(t) = &trailer {
        errors.extend(t.validate());
    }
    if !errors.is_empty() {
        return Err(CommandError::Validation { errors });
    }
    let mut secrets = vehicle.secrets();
    secrets.extend(trailer.iter().map(|t| t.plate.clone()));
    state.register_secrets(&secrets);

    // Si el tipo de inspección elegido está incompleto se usa el que proponga la web.
    let inspection = inspection.filter(|c| !c.kind.is_empty() && (!c.needs_subtype() || c.subtype.is_some()));
    let locator = appointment::upcoming(&state.store, &vehicle.plate).map(|a| a.locator);
    let request = SessionRequest { vehicle, inspection, trailer, locator };
    let progress = |message: String, done: usize, total: usize| {
        let _ = app.emit("catalog-progress", CatalogProgress { message, done, total });
    };

    progress("Comprobando los datos del vehículo en la web…".into(), 0, 1);
    let client = state.client.clone();
    let site_error = |e: SiteError| failed(site_error_message(&state.paths, &e));
    let session = client.open_session(&request).await.map_err(site_error)?;
    let provinces = session.provinces().await.map_err(site_error)?;
    let total = provinces.len();
    let mut groups = Vec::with_capacity(total);
    for (index, province) in provinces.iter().enumerate() {
        progress(format!("Cargando estaciones de {}…", province.name), index, total);
        let stations = session.stations(province).await.map_err(site_error)?;
        groups.push(ProvinceStations { id: province.id.clone(), name: province.name.clone(), stations });
    }
    let catalog = SiteCatalog { loaded_at: Local::now(), inspection: session.inspection_options().clone(), provinces: groups };
    match serde_json::to_string(&catalog) {
        Ok(json) => {
            if let Err(e) = state.store.set(keys::SITE_CATALOG, &json) {
                tracing::error!("{e}");
            }
        }
        Err(e) => tracing::error!("No se pudo guardar el catálogo: {e}"),
    }
    let count: usize = catalog.provinces.iter().map(|p| p.stations.len()).sum();
    tracing::info!("Catálogo cargado: {count} estaciones en {total} provincias");
    progress(format!("{count} estaciones cargadas."), total, total);
    Ok(catalog)
}

/// Inicia el vigilante. Con `contact`, al encontrar un hueco se abre la reserva asistida.
#[tauri::command]
pub async fn start_watcher(state: State<'_, AppState>, contact: Option<BookingContact>) -> Result<(), CommandError> {
    if state.valid_config().is_none() {
        return Err(failed("Guarda primero una configuración válida."));
    }
    state.set_contact(contact)?;
    #[cfg(target_os = "android")]
    crate::android::ask_permissions();
    send(&state, WorkerCommand::Start).await
}

/// Cambia los datos de la reserva asistida sin tocar el vigilante (`None` = solo avisar).
#[tauri::command]
pub async fn save_contact(state: State<'_, AppState>, contact: Option<BookingContact>) -> Result<(), CommandError> {
    state.set_contact(contact)
}

#[tauri::command]
pub async fn pause_watcher(state: State<'_, AppState>) -> Result<(), CommandError> {
    send(&state, WorkerCommand::Pause).await
}

/// Una pasada ahora con la configuración guardada.
#[tauri::command]
pub async fn check_now(state: State<'_, AppState>) -> Result<(), CommandError> {
    if state.valid_config().is_none() {
        return Err(failed("Guarda primero una configuración válida."));
    }
    if state.current_status().checking {
        return Err(failed("Ya hay una comprobación en curso."));
    }
    send(&state, WorkerCommand::CheckNow).await
}

async fn send(state: &AppState, command: WorkerCommand) -> Result<(), CommandError> {
    state.worker.send(command).await.map_err(|_| failed("El vigilante no responde; reinicia la app."))
}

/// Estación cuya reserva hay que empezar en cuanto la interfaz pueda.
static BOOKING_REQUEST: Mutex<Option<u32>> = Mutex::new(None);

/// Pide a la interfaz que empiece una reserva. En Android puede llegar antes de que exista (al pulsar
/// un aviso con la app cerrada): por eso se guarda y la interfaz la recoge.
pub(crate) fn request_booking(app: Option<&AppHandle>, station_id: u32) {
    if let Ok(mut request) = BOOKING_REQUEST.lock() {
        *request = Some(station_id);
    }
    if let Some(app) = app {
        let _ = app.emit("booking-requested", ());
    }
}

#[tauri::command]
pub fn take_booking_request() -> Option<u32> {
    BOOKING_REQUEST.lock().ok()?.take()
}

#[tauri::command]
pub async fn test_notification(state: State<'_, AppState>) -> Result<(), CommandError> {
    let notification = Notification {
        title: "Prueba de NotVEIASA".into(),
        body: "Así se verán los avisos de citas.".into(),
        alarm: false,
        station: None,
    };
    let sent = state.notifier.send(&notification).await;
    // Lo normal es que falte el permiso: se pide, y al volver a probar ya funciona.
    #[cfg(target_os = "android")]
    if sent.is_err() {
        crate::android::ask_permissions();
    }
    sent.map_err(|e| failed(e.to_string()))
}
