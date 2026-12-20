//! Comandos que invoca la interfaz (`invoke("nombre", {...})`) y estado compartido de la app.
//!
//! Los errores llegan a la UI como `{ kind: "validation", errors: [...] }` (errores por campo)
//! o `{ kind: "failed", message: "..." }` (mensaje listo para mostrar).

use std::sync::{Arc, RwLock};

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_opener::OpenerExt as _;
use tokio::sync::mpsc;

use crate::client::{BOOKING_URL, SessionRequest, SiteClient, SiteError};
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

    /// Datos personales a enmascarar en logs: los guardados más los que se estén probando.
    fn register_secrets(&self, extra: &[String]) {
        let mut secrets: Vec<String> = extra.to_vec();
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

fn failed(message: impl Into<String>) -> CommandError {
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
    pub autostart: bool,
    pub default_interval_minutes: u32,
    pub min_interval_minutes: u32,
    pub booking_url: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub config: Config,
    /// Aviso no bloqueante (p. ej. no se pudo cambiar el inicio con Windows).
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
fn site_error_message(paths: &AppPaths, error: &SiteError) -> String {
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
        autostart: app.autolaunch().is_enabled().unwrap_or(false),
        default_interval_minutes: config::DEFAULT_INTERVAL_MINUTES,
        min_interval_minutes: config::MIN_INTERVAL_MINUTES,
        booking_url: BOOKING_URL,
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
    logging::set_secrets(&config.secrets());
    tracing::info!("Configuración guardada ({} estaciones)", config.stations.len());

    let autostart = app.autolaunch();
    let result = if config.autostart { autostart.enable() } else { autostart.disable() };
    let warning = result.err().map(|e| {
        tracing::error!("Inicio con Windows: {e}");
        format!("Configuración guardada, pero no se pudo cambiar el inicio con Windows: {e}")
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
        .send(WorkerCommand::ConfigChanged(Some(config.clone())))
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
    let request = SessionRequest { vehicle, inspection, trailer };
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

#[tauri::command]
pub async fn start_watcher(state: State<'_, AppState>) -> Result<(), CommandError> {
    if state.valid_config().is_none() {
        return Err(failed("Guarda primero una configuración válida."));
    }
    send(&state, WorkerCommand::Start).await
}

#[tauri::command]
pub async fn pause_watcher(state: State<'_, AppState>) -> Result<(), CommandError> {
    send(&state, WorkerCommand::Pause).await
}

/// Una pasada ahora. Con `config`, usa los datos del formulario aunque no estén guardados.
#[tauri::command]
pub async fn check_now(state: State<'_, AppState>, config: Option<Config>) -> Result<(), CommandError> {
    let command = match config {
        Some(mut config) => {
            config.normalize();
            let errors = config.validate(Local::now().date_naive());
            if !errors.is_empty() {
                return Err(CommandError::Validation { errors });
            }
            state.register_secrets(&config.secrets());
            WorkerCommand::CheckNow(Some(config))
        }
        None if state.valid_config().is_some() => WorkerCommand::CheckNow(None),
        None => return Err(failed("Guarda primero una configuración válida.")),
    };
    if state.current_status().checking {
        return Err(failed("Ya hay una comprobación en curso."));
    }
    send(&state, command).await
}

async fn send(state: &AppState, command: WorkerCommand) -> Result<(), CommandError> {
    state.worker.send(command).await.map_err(|_| failed("El vigilante no responde; reinicia la app."))
}

#[tauri::command]
pub async fn test_notification(state: State<'_, AppState>) -> Result<(), CommandError> {
    let notification = Notification {
        title: "Prueba de NotVEIASA".into(),
        body: "Así se verán los avisos de citas.\nPulsa aquí para abrir la web de citas.".into(),
        url: Some(BOOKING_URL.into()),
    };
    state.notifier.send(&notification).await.map_err(|e| failed(e.to_string()))
}

#[tauri::command]
pub fn open_logs_folder(app: AppHandle, state: State<'_, AppState>) -> Result<(), CommandError> {
    let path = state.paths.logs_dir.to_string_lossy().to_string();
    app.opener().open_path(path, None::<&str>).map_err(|e| failed(format!("No se pudo abrir la carpeta de logs: {e}")))
}

#[tauri::command]
pub fn get_log_tail(state: State<'_, AppState>, lines: Option<usize>) -> Vec<String> {
    logging::tail(&state.paths.logs_dir, lines.unwrap_or(80).min(500))
}
