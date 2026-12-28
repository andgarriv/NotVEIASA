//! NotVEIASA: vigila la web de citas de la ITV (itvcita.com) y avisa con una notificación (de Windows
//! o de Android) cuando aparece un hueco en una fecha igual o anterior a la elegida.
//!
//! Mapa del código:
//! - `config`: configuración del usuario (modelo, validación, guardado atómico).
//! - `parser`: extracción de datos del HTML (funciones puras, con tests sobre páginas reales).
//! - `client`: flujo de la web por HTTP (`SiteClient` / `SiteSession`).
//! - `worker` + `schedule`: el vigilante (bucle, desfase aleatorio, horario activo, backoff).
//! - `notifiers`: canales de aviso (toast de Windows, notificación de Android).
//! - `appointment`: la cita ya reservada (localizador; consultar, modificar y anular).
//! - `booking`: reserva, cambio y anulación de citas (la confirmación es de la persona).
//! - `contact`: datos de contacto de la reserva, cifrados en disco.
//! - `store`: estado e histórico en SQLite.
//! - `wipe`: borrar todos los datos guardados.
//! - `commands`: comandos de la UI. `tray`: bandeja del sistema. `logging`: logs enmascarados.
//! - `autostart`: inicio con Windows o con el móvil. `android`: puente con la parte en Kotlin.

#[cfg(target_os = "android")]
pub mod android;
pub mod appointment;
pub mod autostart;
pub mod booking;
pub mod client;
pub mod commands;
pub mod config;
pub mod contact;
pub mod logging;
pub mod notifiers;
pub mod parser;
pub mod paths;
pub mod schedule;
pub mod store;
#[cfg(windows)]
pub mod tray;
pub mod wipe;
pub mod worker;

use std::sync::{Arc, RwLock};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{Mutex, mpsc};
use tracing_appender::non_blocking::WorkerGuard;

use crate::client::{HttpSiteClient, SiteClient};
use crate::commands::AppState;
use crate::notifiers::{Notifier, NotifierHub};
use crate::paths::AppPaths;
use crate::store::{AlertRecord, StationResult, Store, keys};
use crate::worker::{Pacing, WatcherState, WatcherStatus, Worker, WorkerCommand, WorkerDeps, WorkerEvents};

/// Identidad ante Windows (la misma que en `tauri.conf.json`).
#[cfg(windows)]
const APP_ID: &str = "es.notveiasa.desktop";
#[cfg(windows)]
const APP_NAME: &str = "NotVEIASA";
/// Argumento con el que Windows arranca la app al iniciar sesión: arranca en la bandeja.
#[cfg(windows)]
const AUTOSTART_ARG: &str = "--minimized";
/// Solo para pruebas: apunta la app a un servidor simulado en lugar de itvcita.com.
const BASE_URL_ENV: &str = "NOTVEIASA_BASE_URL";
/// Solo para pruebas: usa otra carpeta de datos en lugar de `%APPDATA%\NotVEIASA`.
const DATA_DIR_ENV: &str = "NOTVEIASA_DATA_DIR";

/// Lo que se carga al arrancar. En Android el vigilante también puede ir solo, sin abrir la app.
struct Core {
    paths: AppPaths,
    config: Option<config::Config>,
    config_problem: Option<String>,
    contact: Option<booking::BookingContact>,
    store: Arc<Store>,
    http: HttpSiteClient,
    notifier: NotifierHub,
}

impl Core {
    fn load(paths: AppPaths) -> Self {
        let (config, config_problem) = load_config(&paths);
        if let Some(config) = &config {
            logging::set_secrets(&config.secrets());
        }
        let contact = contact::load(&paths.contact_file);
        if let Some(contact) = &contact {
            let mut secrets = config.as_ref().map(config::Config::secrets).unwrap_or_default();
            secrets.extend(contact.secrets());
            logging::set_secrets(&secrets);
        }
        let store = open_store(&paths);
        let test_url = std::env::var(BASE_URL_ENV).ok().filter(|u| !u.trim().is_empty());
        let http = match test_url {
            Some(url) => {
                tracing::warn!("Modo de pruebas: se consulta {url} en lugar de itvcita.com");
                HttpSiteClient::with_base_url(&url)
            }
            None => HttpSiteClient::default(),
        };
        let notifier = NotifierHub::new(vec![system_notifier(&paths)]);
        Self { paths, config, config_problem, contact, store, http, notifier }
    }

    /// La configuración guardada, solo si es válida hoy.
    fn valid_config(&self) -> Option<config::Config> {
        self.config.clone().filter(|c| c.validate(chrono::Local::now().date_naive()).is_empty())
    }

    fn worker_deps(&self, events: Arc<dyn WorkerEvents>) -> WorkerDeps {
        WorkerDeps {
            client: Arc::new(self.http.clone()),
            store: self.store.clone(),
            notifier: self.notifier.clone(),
            events,
            debug_dir: self.paths.debug_dir.clone(),
            pacing: Pacing::default(),
        }
    }
}

#[cfg(windows)]
fn system_notifier(paths: &AppPaths) -> Arc<dyn Notifier> {
    Arc::new(notifiers::windows::WindowsToastNotifier::new(APP_ID, APP_NAME, &paths.root))
}

#[cfg(target_os = "android")]
fn system_notifier(_paths: &AppPaths) -> Arc<dyn Notifier> {
    Arc::new(notifiers::android::AndroidNotifier)
}

/// Conecta el vigilante con la interfaz (eventos de Tauri) y con la bandeja o el servicio de Android.
struct TauriEvents {
    app: AppHandle,
    status: Arc<RwLock<WatcherStatus>>,
}

impl WorkerEvents for TauriEvents {
    fn status_changed(&self, status: &WatcherStatus) {
        if let Ok(mut current) = self.status.write() {
            *current = status.clone();
        }
        let _ = self.app.emit("status-changed", status);
        #[cfg(windows)]
        tray::update(&self.app, status);
        #[cfg(target_os = "android")]
        android::watcher_changed(status);
    }

    fn station_updated(&self, result: &StationResult) {
        let _ = self.app.emit("station-updated", result);
    }

    fn alert_sent(&self, alert: &AlertRecord) {
        let _ = self.app.emit("alert-sent", alert);
    }

    fn appointment_gone(&self) {
        let _ = self.app.emit("appointment-changed", None::<appointment::Appointment>);
    }

    fn open_booking(&self, station: &config::StationRef) -> bool {
        let state = self.app.state::<AppState>();
        let can_book = state.contact().is_some() && !state.booking.busy();
        #[cfg(windows)]
        tray::call_attention(&self.app);
        // Android no deja que la app se ponga delante sola: la reserva empieza al pulsar el aviso.
        #[cfg(target_os = "android")]
        if !android::is_visible() {
            return can_book;
        }
        if can_book {
            commands::request_booking(Some(&self.app), station.id);
        }
        can_book
    }
}

fn resolve_paths() -> AppPaths {
    let custom = std::env::var_os(DATA_DIR_ENV).filter(|dir| !dir.is_empty());
    custom
        .map_or_else(AppPaths::resolve, |dir| AppPaths::under(std::path::Path::new(&dir)))
        .or_else(|e| {
            eprintln!("No se pudo usar la carpeta de datos: {e}. Se usa la temporal.");
            AppPaths::under(&std::env::temp_dir().join(paths::APP_DIR_NAME))
        })
        .unwrap_or_else(|_| AppPaths {
            root: std::env::temp_dir(),
            config_file: std::env::temp_dir().join("notveiasa-config.json"),
            db_file: std::env::temp_dir().join("notveiasa-state.db"),
            contact_file: std::env::temp_dir().join("notveiasa-contact.bin"),
            logs_dir: std::env::temp_dir(),
            debug_dir: std::env::temp_dir(),
            migrated: false,
        })
}

fn load_config(paths: &AppPaths) -> (Option<config::Config>, Option<String>) {
    match config::load(&paths.config_file) {
        Ok(config) => (config, None),
        Err(config::ConfigError::Parse(e)) => {
            let moved = config::quarantine(&paths.config_file)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|err| format!("no se pudo apartar: {err}"));
            tracing::error!("Configuración dañada ({e}); apartada en {moved}");
            (None, Some("La configuración guardada estaba dañada y se ha apartado. Vuelve a configurar la app.".into()))
        }
        Err(e) => {
            tracing::error!("{e}");
            (None, Some(e.to_string()))
        }
    }
}

fn open_store(paths: &AppPaths) -> Arc<Store> {
    let store = Store::open(&paths.db_file).or_else(|e| {
        tracing::error!("{e}. Se usa un estado temporal en memoria.");
        Store::open_in_memory()
    });
    match store {
        Ok(store) => Arc::new(store),
        Err(e) => {
            // Sin SQLite no se puede funcionar; se informa y se termina de forma ordenada.
            tracing::error!("No se pudo abrir ninguna base de datos de estado: {e}");
            std::process::exit(1);
        }
    }
}

/// Lanza el vigilante y lo reinicia si sufre un pánico (sin tumbar la app).
fn spawn_worker(app: AppHandle, deps: WorkerDeps, commands: Arc<Mutex<mpsc::Receiver<WorkerCommand>>>) {
    tauri::async_runtime::spawn(async move {
        loop {
            let (config, enabled) = {
                let state = app.state::<AppState>();
                (state.valid_config(), state.store.get_flag(keys::WATCHER_ENABLED))
            };
            let worker = Worker::new(deps.clone(), config, enabled);
            match tauri::async_runtime::spawn(worker.run(commands.clone())).await {
                Ok(()) => break,
                Err(e) => {
                    tracing::error!("El vigilante se detuvo por un error interno ({e}). Se reinicia en 5 s.");
                    let status = WatcherStatus {
                        state: WatcherState::Error,
                        checking: false,
                        message: Some("Error interno del vigilante; reiniciándolo…".into()),
                        next_check_at: None,
                        last_check_at: None,
                    };
                    deps.events.status_changed(&status);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
}

/// Registro en disco y mensajes de los pánicos. Hay que conservar lo que devuelve.
fn start_logging(paths: &AppPaths) -> Option<WorkerGuard> {
    let guard = match logging::init(&paths.logs_dir) {
        Ok(guard) => Some(guard),
        Err(e) => {
            eprintln!("{e}");
            None
        }
    };
    std::panic::set_hook(Box::new(|info| {
        tracing::error!("Error interno (pánico): {info}");
    }));
    tracing::info!("NotVEIASA {} arrancando", env!("CARGO_PKG_VERSION"));
    guard
}

/// La primera vez que se cierra la ventana se explica que la app sigue en la bandeja.
#[cfg(windows)]
fn first_close_notice(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.store.get_flag(keys::TRAY_NOTICE_SHOWN) {
        return;
    }
    if let Err(e) = state.store.set_flag(keys::TRAY_NOTICE_SHOWN, true) {
        tracing::error!("{e}");
    }
    let notifier = state.notifier.clone();
    tauri::async_runtime::spawn(async move {
        let notice = notifiers::Notification {
            title: "NotVEIASA sigue funcionando".into(),
            body: "Sigue vigilando desde la bandeja del sistema, junto al reloj.\nPara cerrarla del todo, usa «Salir» en su menú."
                .into(),
            alarm: false,
            station: None,
        };
        if let Err(e) = notifier.send(&notice).await {
            tracing::error!("{e}");
        }
    });
}

/// Los plugins y la ventana que solo tienen sentido en el escritorio.
#[cfg(windows)]
fn desktop(builder: tauri::Builder<tauri::Wry>) -> tauri::Builder<tauri::Wry> {
    use tauri_plugin_autostart::MacosLauncher;
    builder
        // Debe ser el primer plugin: una segunda instancia solo muestra la ventana existente.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| tray::show_main_window(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![AUTOSTART_ARG])))
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Cerrar la ventana solo la oculta: la app sigue en la bandeja.
                api.prevent_close();
                let _ = window.hide();
                first_close_notice(window.app_handle());
            }
        })
}

/// En Android el proceso no termina al cerrarse la ventana: el vigilante sigue en marcha y, si está en
/// pausa, ya lo cerrará el sistema (salir a la fuerza hace fallar los hilos del WebView). Al volver a
/// abrir la app hay que crear la ventana de nuevo.
#[cfg(target_os = "android")]
fn keep_alive(app: &AppHandle, event: tauri::RunEvent) {
    match event {
        tauri::RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
        tauri::RunEvent::ActivityRequested { activity_id, .. } => {
            let window = app.config().app.windows.first().cloned().unwrap_or_default();
            let created = tauri::WebviewWindowBuilder::from_config(app, &window)
                .and_then(|builder| builder.activity_id(activity_id).build());
            if let Err(e) = created {
                tracing::error!("No se pudo volver a abrir la ventana: {e}");
            }
        }
        _ => {}
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "android")]
    android::stop_background_watcher();

    let paths = resolve_paths();
    #[cfg(windows)]
    let log_guard = start_logging(&paths);
    #[cfg(target_os = "android")]
    android::start_logging(&paths);
    if paths.migrated {
        tracing::info!("Configuración copiada de la versión anterior (ITV Watcher)");
    }

    let core = Core::load(paths);
    let (worker_tx, worker_rx) = mpsc::channel(16);
    let status = Arc::new(RwLock::new(WatcherStatus::initial()));
    let client: Arc<dyn SiteClient> = Arc::new(core.http.clone());
    #[cfg(windows)]
    let autostart_wanted = core.config.as_ref().is_some_and(|c| c.autostart);
    #[cfg(windows)]
    let start_hidden = std::env::args().any(|a| a == AUTOSTART_ARG) && core.valid_config().is_some();

    let state = AppState {
        paths: core.paths.clone(),
        config: RwLock::new(core.config.clone()),
        config_problem: RwLock::new(core.config_problem.clone()),
        store: core.store.clone(),
        worker: worker_tx,
        status: status.clone(),
        client,
        notifier: core.notifier.clone(),
        booking: booking::BookingDesk::new(core.http.clone()),
        contact: RwLock::new(core.contact.clone()),
        catalog_lock: tokio::sync::Mutex::new(()),
    };

    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = desktop(builder);
    let result = builder
        .manage(state)
        .setup(move |app| {
            let handle = app.handle().clone();
            #[cfg(windows)]
            tray::create(&handle)?;
            #[cfg(target_os = "android")]
            android::app_ready(&handle);
            let deps = core.worker_deps(Arc::new(TauriEvents { app: handle.clone(), status }));
            spawn_worker(handle.clone(), deps, Arc::new(Mutex::new(worker_rx)));
            #[cfg(windows)]
            {
                if autostart_wanted {
                    // La app es portable: si el .exe cambió de carpeta, el inicio con Windows apuntaría
                    // a la ruta antigua. Se vuelve a registrar con la ruta actual.
                    if let Err(e) = autostart::set(&handle, true) {
                        tracing::warn!("Inicio automático: {e}");
                    }
                }
                if !start_hidden {
                    tray::show_main_window(&handle);
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::save_config,
            commands::load_site_catalog,
            commands::start_watcher,
            commands::save_contact,
            commands::pause_watcher,
            commands::check_now,
            commands::take_booking_request,
            booking::start_booking,
            booking::choose_station,
            booking::choose_time,
            booking::confirm_booking,
            booking::close_booking,
            appointment::save_appointment,
            appointment::refresh_appointment,
            appointment::forget_appointment,
            appointment::cancel_appointment,
            commands::test_notification,
            wipe::wipe_data,
        ])
        .build(tauri::generate_context!());

    match result {
        #[cfg(windows)]
        Ok(app) => app.run(|_, _| {}),
        #[cfg(target_os = "android")]
        Ok(app) => app.run(keep_alive),
        Err(e) => tracing::error!("La aplicación terminó con un error: {e}"),
    }
    #[cfg(windows)]
    drop(log_guard);
}
