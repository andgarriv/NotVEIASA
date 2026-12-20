//! NotVEIASA: vigila la web de citas de la ITV (itvcita.com) y avisa con una notificación de
//! Windows cuando aparece un hueco en una fecha igual o anterior a la elegida.
//!
//! Mapa del código:
//! - `config`: configuración del usuario (modelo, validación, guardado atómico).
//! - `parser`: extracción de datos del HTML (funciones puras, con tests sobre páginas reales).
//! - `client`: flujo de la web por HTTP (`SiteClient` / `SiteSession`).
//! - `worker` + `schedule`: el vigilante (bucle, desfase aleatorio, horario activo, backoff).
//! - `notifiers`: canales de aviso (de momento, toast de Windows).
//! - `store`: estado e histórico en SQLite.
//! - `commands`: comandos de la UI. `tray`: bandeja del sistema. `logging`: logs enmascarados.

pub mod client;
pub mod commands;
pub mod config;
pub mod logging;
pub mod notifiers;
pub mod parser;
pub mod paths;
pub mod schedule;
pub mod store;
pub mod tray;
pub mod worker;

use std::sync::{Arc, RwLock};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as _};
use tokio::sync::{Mutex, mpsc};

use crate::client::{HttpSiteClient, SiteClient};
use crate::commands::AppState;
use crate::notifiers::windows::WindowsToastNotifier;
use crate::notifiers::{Notification, Notifier, NotifierHub};
use crate::paths::AppPaths;
use crate::store::{AlertRecord, StationResult, Store, keys};
use crate::worker::{Pacing, WatcherState, WatcherStatus, Worker, WorkerCommand, WorkerDeps, WorkerEvents};

/// Argumento con el que Windows arranca la app al iniciar sesión: arranca en la bandeja.
const AUTOSTART_ARG: &str = "--minimized";
/// Solo para pruebas: apunta la app a un servidor simulado en lugar de itvcita.com.
const BASE_URL_ENV: &str = "NOTVEIASA_BASE_URL";
/// Solo para pruebas: usa otra carpeta de datos en lugar de `%APPDATA%\NotVEIASA`.
const DATA_DIR_ENV: &str = "NOTVEIASA_DATA_DIR";

/// Conecta el vigilante con la interfaz (eventos de Tauri) y con la bandeja.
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
        tray::update(&self.app, status);
    }

    fn station_updated(&self, result: &StationResult) {
        let _ = self.app.emit("station-updated", result);
    }

    fn alert_sent(&self, alert: &AlertRecord) {
        let _ = self.app.emit("alert-sent", alert);
    }
}

fn resolve_paths() -> AppPaths {
    let custom = std::env::var_os(DATA_DIR_ENV).filter(|dir| !dir.is_empty());
    custom
        .map_or_else(AppPaths::resolve, |dir| AppPaths::under(std::path::Path::new(&dir)))
        .or_else(|e| {
            eprintln!("No se pudo usar %APPDATA%: {e}. Se usa la carpeta temporal.");
            AppPaths::under(&std::env::temp_dir().join(paths::APP_DIR_NAME))
        })
        .unwrap_or_else(|_| AppPaths {
            root: std::env::temp_dir(),
            config_file: std::env::temp_dir().join("notveiasa-config.json"),
            db_file: std::env::temp_dir().join("notveiasa-state.db"),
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

/// La primera vez que se cierra la ventana se explica que la app sigue en la bandeja.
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
        let notice = Notification {
            title: "NotVEIASA sigue funcionando".into(),
            body: "Sigue vigilando desde la bandeja del sistema, junto al reloj.\nPara cerrarla del todo, usa «Salir» en su menú."
                .into(),
            url: None,
        };
        if let Err(e) = notifier.send(&notice).await {
            tracing::error!("{e}");
        }
    });
}

pub fn run() {
    let paths = resolve_paths();
    let log_guard = match logging::init(&paths.logs_dir) {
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
    if paths.migrated {
        tracing::info!("Configuración copiada de la versión anterior (ITV Watcher)");
    }

    let (config, config_problem) = load_config(&paths);
    if let Some(config) = &config {
        logging::set_secrets(&config.secrets());
    }
    let store = open_store(&paths);
    let context = tauri::generate_context!();
    let identifier = context.config().identifier.clone();
    let product_name = context.config().product_name.clone().unwrap_or_else(|| "NotVEIASA".into());
    let autostart_wanted = config.as_ref().is_some_and(|c| c.autostart);

    let (worker_tx, worker_rx) = mpsc::channel(16);
    let status = Arc::new(RwLock::new(WatcherStatus::initial()));
    let client: Arc<dyn SiteClient> = match std::env::var(BASE_URL_ENV).ok().filter(|u| !u.trim().is_empty()) {
        Some(url) => {
            tracing::warn!("Modo de pruebas: se consulta {url} en lugar de itvcita.com");
            Arc::new(HttpSiteClient::with_base_url(&url))
        }
        None => Arc::new(HttpSiteClient::default()),
    };
    let windows_toasts: Arc<dyn Notifier> = Arc::new(WindowsToastNotifier::new(&identifier, &product_name, &paths.root));
    let notifier = NotifierHub::new(vec![windows_toasts]);
    let has_valid_config = config.as_ref().is_some_and(|c| c.validate(chrono::Local::now().date_naive()).is_empty());
    let start_hidden = std::env::args().any(|a| a == AUTOSTART_ARG) && has_valid_config;

    let state = AppState {
        paths: paths.clone(),
        config: RwLock::new(config),
        config_problem: RwLock::new(config_problem),
        store: store.clone(),
        worker: worker_tx,
        status: status.clone(),
        client: client.clone(),
        notifier: notifier.clone(),
        catalog_lock: tokio::sync::Mutex::new(()),
    };

    let result = tauri::Builder::default()
        // Debe ser el primer plugin: una segunda instancia solo muestra la ventana existente.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| tray::show_main_window(app)))
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec![AUTOSTART_ARG])))
        .plugin(tauri_plugin_opener::init())
        .manage(state)
        .setup(move |app| {
            let handle = app.handle().clone();
            tray::create(&handle)?;
            let deps = WorkerDeps {
                client,
                store,
                notifier,
                events: Arc::new(TauriEvents { app: handle.clone(), status }),
                debug_dir: paths.debug_dir.clone(),
                pacing: Pacing::default(),
            };
            spawn_worker(handle.clone(), deps, Arc::new(Mutex::new(worker_rx)));
            if autostart_wanted {
                // La app es portable: si el .exe cambió de carpeta, el inicio con Windows apuntaría
                // a la ruta antigua. Se vuelve a registrar con la ruta actual.
                if let Err(e) = handle.autolaunch().enable() {
                    tracing::warn!("No se pudo actualizar el inicio con Windows: {e}");
                }
            }
            if !start_hidden {
                tray::show_main_window(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // Cerrar la ventana solo la oculta: la app sigue en la bandeja.
                api.prevent_close();
                let _ = window.hide();
                first_close_notice(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_snapshot,
            commands::save_config,
            commands::load_site_catalog,
            commands::start_watcher,
            commands::pause_watcher,
            commands::check_now,
            commands::test_notification,
            commands::open_logs_folder,
            commands::get_log_tail,
        ])
        .run(context);

    if let Err(e) = result {
        tracing::error!("La aplicación terminó con un error: {e}");
    }
    drop(log_guard);
}
