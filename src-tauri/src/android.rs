//! Puente con la parte de Android escrita en Kotlin (`gen/android/app/src/main/java/es/notveiasa/app`).
//!
//! - De Rust a Kotlin: avisos, estado del vigilante, cifrado y ajustes (métodos de `Bridge.kt`).
//! - De Kotlin a Rust: las funciones `Java_es_notveiasa_app_Bridge_*` del final.
//!
//! Android puede arrancar el proceso sin abrir la app (al reiniciar el móvil, o a la hora de consultar si
//! la había cerrado). Entonces vigila un vigilante sin ventana ([`start_background_watcher`]), que
//! se retira en cuanto se abre la app: nunca hay dos a la vez.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint};
use jni::{JNIEnv, JavaVM};
use tauri::AppHandle;
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tracing_appender::non_blocking::WorkerGuard;

use crate::config::StationRef;
use crate::notifiers::Notification;
use crate::paths::AppPaths;
use crate::store::{AlertRecord, StationResult, keys};
use crate::worker::{WatcherState, WatcherStatus, Worker, WorkerCommand, WorkerEvents};
use crate::{Core, commands};

struct Java {
    vm: JavaVM,
    /// La clase `Bridge`. Se guarda porque los hilos de Rust no pueden buscar clases de la app.
    bridge: GlobalRef,
    data_dir: PathBuf,
}

static JAVA: OnceLock<Java> = OnceLock::new();
static APP: OnceLock<AppHandle> = OnceLock::new();
/// La app está a la vista.
static VISIBLE: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------- de Rust a Kotlin

/// Ejecuta `run` con la clase `Bridge`. Una excepción de Kotlin se devuelve como error.
fn with_bridge<T>(run: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<T>) -> Result<T, String> {
    let java = JAVA.get().ok_or("la parte de Android no está lista")?;
    let mut env = java.vm.attach_current_thread_as_daemon().map_err(|e| e.to_string())?;
    let result = env.with_local_frame(16, |env| run(env, java.bridge.as_obj().into()));
    result.map_err(|e| {
        let exception = env.exception_occurred().ok().filter(|t| !t.is_null());
        let _ = env.exception_clear();
        let detail = exception.and_then(|t| {
            let text = env.call_method(&t, "toString", "()Ljava/lang/String;", &[]).and_then(|v| v.l()).ok()?;
            env.get_string(&JString::from(text)).ok().map(String::from)
        });
        detail.unwrap_or_else(|| e.to_string())
    })
}

fn log_error(result: Result<(), String>) {
    if let Err(e) = result {
        tracing::error!("Android: {e}");
    }
}

pub fn data_dir() -> Option<&'static Path> {
    JAVA.get().map(|java| java.data_dir.as_path())
}

pub fn notify(notification: &Notification) -> Result<(), String> {
    let problem = with_bridge(|env, bridge| {
        let title = env.new_string(&notification.title)?;
        let body = env.new_string(&notification.body)?;
        let station = notification.station.and_then(|id| i32::try_from(id).ok()).unwrap_or(-1);
        let args = [
            JValue::from(&title),
            JValue::from(&body),
            JValue::from(notification.alarm),
            JValue::from(station),
        ];
        let signature = "(Ljava/lang/String;Ljava/lang/String;ZI)Ljava/lang/String;";
        let problem = JString::from(env.call_static_method(bridge, "notify", signature, &args)?.l()?);
        if problem.is_null() { Ok(None) } else { env.get_string(&problem).map(|text| Some(String::from(text))) }
    })?;
    problem.map_or(Ok(()), Err)
}

/// Pide los permisos que falten: avisos y seguir funcionando en segundo plano.
pub fn ask_permissions() {
    log_error(with_bridge(|env, bridge| env.call_static_method(bridge, "askPermissions", "()V", &[])?.v()));
}

pub fn autostart() -> Option<bool> {
    with_bridge(|env, bridge| env.call_static_method(bridge, "autostart", "()Z", &[])?.z()).ok()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    with_bridge(|env, bridge| env.call_static_method(bridge, "setAutostart", "(Z)V", &[JValue::from(enabled)])?.v())
}

fn crypt(method: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    with_bridge(|env, bridge| {
        let input = env.byte_array_from_slice(data)?;
        let output = env.call_static_method(bridge, method, "([B)[B", &[JValue::from(&input)])?.l()?;
        env.convert_byte_array(JByteArray::from(output))
    })
    .map_err(io::Error::other)
}

/// Cifra con una clave del Keystore de Android.
pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
    crypt("encrypt", data)
}

pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
    crypt("decrypt", data)
}

/// Con esto, Android mantiene la app en marcha lo necesario y despierta el móvil para la próxima consulta.
pub fn watcher_changed(status: &WatcherStatus) {
    let active = matches!(status.state, WatcherState::Active | WatcherState::Error);
    let title = if status.state == WatcherState::Error { "NotVEIASA: hay un problema" } else { "Buscando cita para la ITV" };
    let problem = status.message.as_deref().filter(|_| status.state == WatcherState::Error).unwrap_or_default();
    let next_check = status.next_check_at.map_or(0, |at| at.timestamp_millis());
    log_error(with_bridge(|env, bridge| {
        let title = env.new_string(title)?;
        let problem = env.new_string(problem)?;
        let args = [
            JValue::from(active),
            JValue::from(status.checking),
            JValue::from(&title),
            JValue::from(&problem),
            JValue::from(next_check),
        ];
        env.call_static_method(bridge, "watcherChanged", "(ZZLjava/lang/String;Ljava/lang/String;J)V", &args)?.v()
    }));
}

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// La app se ha abierto: a partir de aquí se le pueden enviar eventos.
pub fn app_ready(app: &AppHandle) {
    let _ = APP.set(app.clone());
}

/// El registro solo se puede iniciar una vez por proceso, lo abra la app o el vigilante sin ventana.
pub fn start_logging(paths: &AppPaths) {
    static GUARD: OnceLock<Option<WorkerGuard>> = OnceLock::new();
    GUARD.get_or_init(|| crate::start_logging(paths));
}

// ---------------------------------------------------------------- vigilante sin ventana

#[derive(Default)]
struct Background {
    /// La app ya está abierta en este proceso y tiene su propio vigilante.
    app_started: bool,
    /// Cerrar el canal de órdenes detiene el vigilante.
    watcher: Option<(mpsc::Sender<WorkerCommand>, JoinHandle<()>)>,
}

static BACKGROUND: Mutex<Background> = Mutex::new(Background { app_started: false, watcher: None });

struct BackgroundEvents {
    can_book: bool,
}

impl WorkerEvents for BackgroundEvents {
    fn status_changed(&self, status: &WatcherStatus) {
        watcher_changed(status);
    }
    fn station_updated(&self, _result: &StationResult) {}
    fn alert_sent(&self, _alert: &AlertRecord) {}
    fn appointment_gone(&self) {}
    fn open_booking(&self, _station: &StationRef) -> bool {
        self.can_book
    }
}

fn start_background_watcher() {
    let Ok(mut background) = BACKGROUND.lock() else { return };
    if background.app_started || background.watcher.is_some() {
        return;
    }
    let (sender, receiver) = mpsc::channel(1);
    background.watcher = Some((sender, std::thread::spawn(move || watch_in_background(receiver))));
}

fn watch_in_background(commands: mpsc::Receiver<WorkerCommand>) {
    let paths = crate::resolve_paths();
    start_logging(&paths);
    tracing::info!("Vigilante en marcha sin abrir la app");
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => return tracing::error!("No se pudo iniciar el vigilante: {e}"),
    };
    let core = Core::load(paths);
    let deps = core.worker_deps(Arc::new(BackgroundEvents { can_book: core.contact.is_some() }));
    let commands = Arc::new(AsyncMutex::new(commands));
    runtime.block_on(async {
        loop {
            let enabled = core.store.get_flag(keys::WATCHER_ENABLED);
            let worker = Worker::new(deps.clone(), core.valid_config(), enabled);
            match tokio::spawn(worker.run(commands.clone())).await {
                Ok(()) => break,
                Err(e) => {
                    tracing::error!("El vigilante se detuvo por un error interno ({e}). Se reinicia en 5 s.");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
    // Sin esperar a una consulta DNS a medias.
    runtime.shutdown_background();
}

/// Se abre la app: retira el vigilante sin ventana, si lo hay, y espera a que termine.
pub fn stop_background_watcher() {
    let watcher = BACKGROUND.lock().ok().and_then(|mut background| {
        background.app_started = true;
        background.watcher.take()
    });
    if let Some((sender, thread)) = watcher {
        drop(sender);
        let _ = thread.join();
    }
}

// ---------------------------------------------------------------- de Kotlin a Rust

/// Primera llamada de Kotlin: guarda lo necesario para poder llamarlo desde cualquier hilo.
#[unsafe(no_mangle)]
pub extern "system" fn Java_es_notveiasa_app_Bridge_register(mut env: JNIEnv, class: JClass, data_dir: JString) {
    let java = (|| -> jni::errors::Result<Java> {
        Ok(Java {
            vm: env.get_java_vm()?,
            bridge: env.new_global_ref(JObject::from(class))?,
            data_dir: PathBuf::from(String::from(env.get_string(&data_dir)?)),
        })
    })();
    if let Ok(java) = java {
        let _ = JAVA.set(java);
    }
}

/// Toca vigilar: tiene que haber un vigilante, con la app abierta o sin ella.
#[unsafe(no_mangle)]
pub extern "system" fn Java_es_notveiasa_app_Bridge_ensureWatcher(_env: JNIEnv, _class: JClass) {
    start_background_watcher();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_es_notveiasa_app_Bridge_setVisible(_env: JNIEnv, _class: JClass, visible: jboolean) {
    VISIBLE.store(visible != 0, Ordering::Relaxed);
}

/// Se ha pulsado el aviso de un hueco.
#[unsafe(no_mangle)]
pub extern "system" fn Java_es_notveiasa_app_Bridge_requestBooking(_env: JNIEnv, _class: JClass, station_id: jint) {
    if let Ok(station_id) = u32::try_from(station_id) {
        commands::request_booking(APP.get(), station_id);
    }
}
