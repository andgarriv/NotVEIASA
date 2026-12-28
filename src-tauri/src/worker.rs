//! El vigilante: tarea en segundo plano, independiente de la ventana.
//!
//! Recibe órdenes por un canal ([`WorkerCommand`]) y comunica su estado mediante
//! [`WorkerEvents`] (en la app, eventos de Tauri + icono de la bandeja o servicio de Android). En cada pasada abre una
//! sesión nueva y recorre las estaciones seleccionadas de una en una, con una pausa aleatoria
//! entre ellas. Nunca en paralelo.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Weekday};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc};

use crate::appointment::{self, Appointment};
use crate::client::{ErrorClass, SessionRequest, SiteClient, SiteError, SiteSession, Slot};
use crate::config::{Config, StationRef};
use crate::notifiers::{Notification, NotifierHub};
use crate::parser::NextDay;
use crate::schedule;
use crate::store::{AlertRecord, Outcome, StationResult, Store, keys};

/// Cada cuánto se revisa el reloj mientras se espera (robusto ante suspensiones del equipo).
const TICK: StdDuration = StdDuration::from_secs(20);

/// Cuánto dormir hasta la próxima consulta: nada si ya toca, y como mucho [`TICK`] para
/// revisar a menudo (p. ej. tras suspender el PC el reloj salta).
fn wait_until(next: Option<NaiveDateTime>, now: NaiveDateTime) -> StdDuration {
    match next {
        Some(next) => (next - now).to_std().unwrap_or(StdDuration::ZERO).min(TICK),
        None => TICK,
    }
}
/// Espera antes de la primera consulta tras arrancar la app o cambiar la configuración
/// (al iniciar sesión en Windows la red puede tardar unos segundos en estar lista).
const START_DELAY_SECS: i64 = 20;

#[derive(Debug, Clone)]
pub enum WorkerCommand {
    /// Iniciar o reanudar el vigilante (consulta enseguida).
    Start,
    Pause,
    /// Una pasada ahora.
    CheckNow,
    /// Nueva configuración guardada (`None` = ya no hay configuración válida).
    ConfigChanged(Option<Box<Config>>),
    /// Parar y olvidarlo todo (se van a borrar los datos). Avisa por el canal al terminar.
    Reset(mpsc::Sender<()>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WatcherState {
    /// Sin configuración válida: no puede arrancar.
    Unconfigured,
    Paused,
    Active,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatcherStatus {
    pub state: WatcherState,
    /// Hay una pasada en curso.
    pub checking: bool,
    pub message: Option<String>,
    pub next_check_at: Option<DateTime<Local>>,
    pub last_check_at: Option<DateTime<Local>>,
}

impl WatcherStatus {
    pub fn initial() -> Self {
        Self { state: WatcherState::Unconfigured, checking: false, message: None, next_check_at: None, last_check_at: None }
    }
}

/// Lo que el vigilante comunica al exterior.
pub trait WorkerEvents: Send + Sync {
    fn status_changed(&self, status: &WatcherStatus);
    fn station_updated(&self, result: &StationResult);
    fn alert_sent(&self, alert: &AlertRecord);
    /// La web ya no tiene la cita guardada y se ha quitado de la app.
    fn appointment_gone(&self);
    /// Hay un hueco nuevo: pone la app delante y, si puede, empieza la reserva (en Android, con la
    /// app en segundo plano, empieza al pulsar el aviso). `false` si no se puede empezar (sin datos
    /// de contacto u otra a medias).
    fn open_booking(&self, station: &StationRef) -> bool;
}

/// Pausas aleatorias (configurables para que los tests no esperen).
#[derive(Debug, Clone, Copy)]
pub struct Pacing {
    /// Pausa entre estaciones, en segundos (mínimo, máximo).
    pub station_pause_secs: (u64, u64),
    pub jitter_secs: i64,
}

impl Default for Pacing {
    fn default() -> Self {
        Self { station_pause_secs: (3, 8), jitter_secs: schedule::JITTER_SECS }
    }
}

impl Pacing {
    pub fn none() -> Self {
        Self { station_pause_secs: (0, 0), jitter_secs: 0 }
    }
}

#[derive(Clone)]
pub struct WorkerDeps {
    pub client: Arc<dyn SiteClient>,
    pub store: Arc<Store>,
    pub notifier: NotifierHub,
    pub events: Arc<dyn WorkerEvents>,
    pub debug_dir: PathBuf,
    pub pacing: Pacing,
}

/// Qué hacer con el hueco encontrado en una estación (deduplicación de avisos).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertDecision {
    /// Hueco nuevo, o mejor que el último avisado: avisar.
    Notify,
    /// Recordar el hueco sin avisar (ya avisado antes, o peor que el último avisado).
    Track,
    /// Ya no hay hueco dentro del límite: olvidar el último aviso.
    Clear,
    /// Nada que hacer.
    Keep,
}

/// `current`: último hueco avisado y vigente de la estación. `already_alerted`: este mismo hueco
/// (estación + fecha + hora) ya se avisó alguna vez. `found`: hueco dentro del límite, si lo hay.
pub fn decide_alert(current: Option<Slot>, already_alerted: bool, found: Option<Slot>) -> AlertDecision {
    match found {
        None if current.is_some() => AlertDecision::Clear,
        None => AlertDecision::Keep,
        Some(slot) if current == Some(slot) => AlertDecision::Keep,
        Some(_) if already_alerted => AlertDecision::Track,
        Some(slot) if current.is_none_or(|c| slot < c) => AlertDecision::Notify,
        Some(_) => AlertDecision::Track,
    }
}

pub fn weekday_es(date: NaiveDate) -> &'static str {
    match date.weekday() {
        Weekday::Mon => "lunes",
        Weekday::Tue => "martes",
        Weekday::Wed => "miércoles",
        Weekday::Thu => "jueves",
        Weekday::Fri => "viernes",
        Weekday::Sat => "sábado",
        Weekday::Sun => "domingo",
    }
}

/// `booking`: se ha abierto la reserva asistida para este hueco. `change`: ya hay una cita, y sería
/// cambiarla por esta.
fn alert_notification(station: &StationRef, slot: Slot, booking: bool, change: bool) -> Notification {
    let next = match (change, booking) {
        (true, _) => "cambia tu cita en NotVEIASA",
        (false, true) => "confírmala en NotVEIASA",
        (false, false) => "resérvala en NotVEIASA",
    };
    Notification {
        title: "¡Hay cita ITV disponible!".into(),
        body: format!(
            "{}\n{} {} a las {} · {next}",
            station.name,
            weekday_es(slot.date),
            slot.date.format("%d/%m/%Y"),
            slot.time.format("%H:%M")
        ),
        alarm: booking,
        station: Some(station.id),
    }
}

fn local(dt: NaiveDateTime) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&dt).earliest()
}

fn log_store_error<T>(result: Result<T, crate::store::StoreError>) {
    if let Err(e) = result {
        tracing::error!("{e}");
    }
}

/// Resultado de una estación en una pasada.
enum StationCheck {
    NoAvailability,
    /// Hay un primer día disponible, pero no encaja con lo pedido (`reason` se muestra en la UI).
    Unsuitable { date: NaiveDate, reason: String },
    /// Primer hueco que cumple fechas y horas.
    Qualifying(Slot),
}

/// Por qué no sirve ese día según las fechas elegidas. `None` si sirve.
pub(crate) fn date_mismatch(config: &Config, date: NaiveDate) -> Option<String> {
    if date > config.deadline {
        Some("Es después de tu fecha límite.".into())
    } else if config.start_date.is_some_and(|start| date < start) {
        Some("Es antes de tu fecha de inicio. La web solo muestra el primer día libre.".into())
    } else {
        None
    }
}

/// La web solo da el primer día libre de cada estación (con todas sus horas): si ese día no
/// encaja, no se sabe si lo hará uno posterior. `current`: la cita que ya se tiene, que no cuenta.
async fn check_station(
    session: &dyn SiteSession,
    station: &StationRef,
    config: &Config,
    current: Option<&Appointment>,
) -> Result<StationCheck, SiteError> {
    let (date, label) = match session.first_available_day(station.id).await? {
        NextDay::NoneAvailable => return Ok(StationCheck::NoAvailability),
        NextDay::Available { date, label } => (date, label),
    };
    if let Some(reason) = date_mismatch(config, date) {
        return Ok(StationCheck::Unsuitable { date, reason });
    }
    let slots = session.day_slots(station.id, &label).await?;
    // Entre una petición y otra alguien pudo coger el hueco: se vuelve a comprobar la fecha.
    let date = slots.first().map_or(date, |slot| slot.date);
    if let Some(reason) = date_mismatch(config, date) {
        return Ok(StationCheck::Unsuitable { date, reason });
    }
    let is_current = |slot: &Slot| {
        current.is_some_and(|c| c.station == station.name && (c.date, c.time) == (slot.date, slot.time))
    };
    let fits = |slot: &&Slot| config.slot_hours.is_none_or(|h| (h.from..=h.to).contains(&slot.time)) && !is_current(slot);
    Ok(match slots.iter().find(fits) {
        Some(slot) => StationCheck::Qualifying(*slot),
        None => StationCheck::Unsuitable { date, reason: "Ese día no quedan citas a las horas que pides.".into() },
    })
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PassSummary {
    pub checked: u32,
    pub qualifying: u32,
    pub notified: u32,
    pub errors: u32,
}

impl WorkerDeps {
    fn record(&self, result: &StationResult) {
        log_store_error(self.store.upsert_station_result(result));
        self.events.station_updated(result);
    }

    /// Aplica la deduplicación y, si toca, envía el aviso. Devuelve `Ok(true)` si se avisó y
    /// `Err(mensaje)` si el aviso no pudo mostrarse (no se guarda: se reintentará).
    async fn handle_alert(&self, station: &StationRef, found: Option<Slot>, change: bool) -> Result<bool, String> {
        let current = self.store.current_alert(station.id).unwrap_or_else(|e| {
            tracing::error!("{e}");
            None
        });
        let already = found.is_some_and(|slot| self.store.alert_exists(station.id, slot).unwrap_or(false));
        match (decide_alert(current, already, found), found) {
            (AlertDecision::Notify, Some(slot)) => {
                // Primero la reserva: cada segundo cuenta.
                let booking = self.events.open_booking(station);
                self.notifier
                    .send(&alert_notification(station, slot, booking, change))
                    .await
                    .map_err(|e| format!("No se pudo mostrar el aviso: {e}"))?;
                let alert = AlertRecord {
                    station_id: station.id,
                    station_name: station.name.clone(),
                    slot_date: slot.date,
                    slot_time: slot.time,
                    sent_at: Local::now(),
                };
                tracing::info!(
                    "Aviso enviado: {} el {} a las {}",
                    station.name,
                    slot.date.format("%d/%m/%Y"),
                    slot.time.format("%H:%M")
                );
                log_store_error(self.store.record_alert(&alert));
                log_store_error(self.store.set_current_alert(station.id, Some(slot)));
                self.events.alert_sent(&alert);
                Ok(true)
            }
            (AlertDecision::Track, Some(slot)) => {
                log_store_error(self.store.set_current_alert(station.id, Some(slot)));
                Ok(false)
            }
            (AlertDecision::Clear, _) => {
                log_store_error(self.store.set_current_alert(station.id, None));
                Ok(false)
            }
            _ => Ok(false),
        }
    }

    async fn pause_between_stations(&self) {
        let (min, max) = self.pacing.station_pause_secs;
        if max == 0 {
            return;
        }
        let secs = rand::rng().random_range(min..=max.max(min));
        tokio::time::sleep(StdDuration::from_secs(secs)).await;
    }

    /// Abre una sesión con la web. Si hay una cita guardada, para cambiarla (se devuelve también).
    async fn open_session(&self, config: &Config) -> Result<(Box<dyn SiteSession>, Option<Appointment>), SiteError> {
        let current = appointment::upcoming(&self.store, &config.vehicle.plate);
        let mut request = SessionRequest {
            vehicle: config.vehicle.clone(),
            inspection: Some(config.inspection.clone()),
            trailer: config.trailer.clone(),
            locator: current.as_ref().map(|a| a.locator.clone()),
        };
        let error = match self.client.open_session(&request).await {
            Ok(session) => return Ok((session, current)),
            Err(e) => e,
        };
        let Some(current) = current else { return Err(error) };
        if matches!(error, SiteError::Captcha | SiteError::Blocked(_) | SiteError::Network(_) | SiteError::Server(_)) {
            return Err(error);
        }
        // Puede que la cita ya no exista (anulada o cambiada en la web): entonces se busca sin ella.
        if self.client.appointment(&current.plate, &current.locator).await?.is_some() {
            return Err(error);
        }
        self.forget_appointment(&current).await;
        request.locator = None;
        Ok((self.client.open_session(&request).await?, None))
    }

    async fn forget_appointment(&self, gone: &Appointment) {
        if !appointment::forget(&self.store, gone) {
            return;
        }
        tracing::warn!("La web ya no tiene la cita guardada: se quita de la app");
        self.events.appointment_gone();
        let notification = Notification {
            title: "NotVEIASA: tu cita ya no está en la web".into(),
            body: format!(
                "{}\n{} {} a las {} · Si la has cambiado, escribe el localizador nuevo.",
                gone.station,
                weekday_es(gone.date),
                gone.date.format("%d/%m/%Y"),
                gone.time.format("%H:%M")
            ),
            alarm: false,
            station: None,
        };
        if let Err(e) = self.notifier.send(&notification).await {
            tracing::error!("No se pudo avisar de que la cita ya no existe: {e}");
        }
    }

    /// Una pasada completa. Devuelve error si la pasada no pudo completarse o hay que parar.
    pub async fn run_pass(&self, config: &Config) -> Result<PassSummary, SiteError> {
        let (mut session, mut current) = self.open_session(config).await?;
        let mut reopened = false;
        let mut summary = PassSummary::default();
        let mut last_transient: Option<SiteError> = None;

        for (index, station) in config.stations.iter().enumerate() {
            if index > 0 {
                self.pause_between_stations().await;
            }
            let mut result = check_station(session.as_ref(), station, config, current.as_ref()).await;
            if matches!(result, Err(SiteError::SessionExpired)) && !reopened {
                tracing::info!("La sesión caducó; se abre una nueva");
                reopened = true;
                (session, current) = self.open_session(config).await?;
                result = check_station(session.as_ref(), station, config, current.as_ref()).await;
            }

            let mut record = StationResult {
                station_id: station.id,
                station_name: station.name.clone(),
                first_date: None,
                first_time: None,
                meets_deadline: false,
                checked_at: Local::now(),
                outcome: Outcome::Error,
                message: None,
            };
            match result {
                Ok(check) => {
                    summary.checked += 1;
                    let found = match check {
                        StationCheck::NoAvailability => {
                            record.outcome = Outcome::NoAvailability;
                            None
                        }
                        StationCheck::Unsuitable { date, reason } => {
                            record.outcome = Outcome::Available;
                            record.first_date = Some(date);
                            record.message = Some(reason);
                            None
                        }
                        StationCheck::Qualifying(slot) => {
                            summary.qualifying += 1;
                            record.outcome = Outcome::Available;
                            record.first_date = Some(slot.date);
                            record.first_time = Some(slot.time);
                            record.meets_deadline = true;
                            Some(slot)
                        }
                    };
                    match self.handle_alert(station, found, current.is_some()).await {
                        Ok(true) => summary.notified += 1,
                        Ok(false) => {}
                        Err(message) => record.message = Some(message),
                    }
                    self.record(&record);
                }
                Err(e) => {
                    summary.errors += 1;
                    record.message = Some(e.to_string());
                    self.record(&record);
                    if e.class() != ErrorClass::Transient {
                        return Err(e);
                    }
                    tracing::warn!("{}: {e}", station.name);
                    last_transient = Some(e);
                }
            }
        }
        match last_transient {
            Some(e) if summary.checked == 0 => Err(e),
            _ => Ok(summary),
        }
    }
}

/// Lo que se recuerda entre arranques. Android puede cerrar la app entre dos consultas, y no por eso
/// hay que repetir los avisos de un problema ni dejar de espaciar los intentos.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Memory {
    next_at: Option<DateTime<Local>>,
    last_check_at: Option<DateTime<Local>>,
    failures: u32,
    problem_notified: bool,
    halted: Option<String>,
    error: Option<String>,
    info: Option<String>,
}

impl Memory {
    fn load(store: &Store) -> Self {
        store.get(keys::WATCHER_MEMORY).ok().flatten().and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default()
    }
}

/// Estado del vigilante y bucle principal.
pub struct Worker {
    deps: WorkerDeps,
    config: Option<Config>,
    enabled: bool,
    /// Error que exige intervención del usuario (datos rechazados, fecha límite pasada…).
    halted: Option<String>,
    failures: u32,
    /// Ya se avisó del problema actual (no repetir el aviso en cada reintento).
    problem_notified: bool,
    error: Option<String>,
    info: Option<String>,
    checking: bool,
    next_at: Option<NaiveDateTime>,
    last_check_at: Option<DateTime<Local>>,
}

impl Worker {
    /// `config` debe venir ya validada (o `None`). `enabled`: el usuario lo dejó en marcha.
    pub fn new(deps: WorkerDeps, config: Option<Config>, enabled: bool) -> Self {
        let memory = Memory::load(&deps.store);
        Self {
            deps,
            config,
            enabled,
            halted: memory.halted,
            failures: memory.failures,
            problem_notified: memory.problem_notified,
            error: memory.error,
            info: memory.info,
            checking: false,
            next_at: memory.next_at.map(|at| at.naive_local()),
            last_check_at: memory.last_check_at,
        }
    }

    fn remember(&self) {
        let memory = Memory {
            next_at: self.next_at.and_then(local),
            last_check_at: self.last_check_at,
            failures: self.failures,
            problem_notified: self.problem_notified,
            halted: self.halted.clone(),
            error: self.error.clone(),
            info: self.info.clone(),
        };
        if let Ok(json) = serde_json::to_string(&memory) {
            log_store_error(self.deps.store.set(keys::WATCHER_MEMORY, &json));
        }
    }

    pub fn status(&self) -> WatcherStatus {
        let (state, message) = if self.config.is_none() {
            (WatcherState::Unconfigured, Some("Rellena la configuración y guárdala. Después podrás iniciar la búsqueda desde aquí.".to_string()))
        } else if let Some(reason) = &self.halted {
            (WatcherState::Error, Some(reason.clone()))
        } else if !self.enabled {
            let message = self.error.clone().or_else(|| self.info.clone()).unwrap_or_else(|| "Pulsa «Iniciar» para buscar cita.".into());
            (WatcherState::Paused, Some(message))
        } else if let Some(error) = &self.error {
            (WatcherState::Error, Some(error.clone()))
        } else {
            (WatcherState::Active, self.info.clone())
        };
        WatcherStatus {
            state,
            checking: self.checking,
            message,
            next_check_at: if self.enabled && self.halted.is_none() { self.next_at.and_then(local) } else { None },
            last_check_at: self.last_check_at,
        }
    }

    fn publish(&self) {
        if !self.checking {
            self.remember();
        }
        self.deps.events.status_changed(&self.status());
    }

    fn now() -> NaiveDateTime {
        Local::now().naive_local()
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        log_store_error(self.deps.store.set_flag(keys::WATCHER_ENABLED, enabled));
    }

    fn schedule_soon(&mut self) {
        let window = self.config.as_ref().and_then(|c| c.active_hours);
        let offset = rand::rng().random_range(0..=120);
        self.next_at = Some(schedule::fit_active_hours(
            Self::now() + chrono::Duration::seconds(START_DELAY_SECS),
            window,
            offset,
        ));
    }

    /// Hay una consulta pendiente de antes de cerrar la app. Más allá de un día es que ha cambiado el reloj.
    fn has_plan(&self) -> bool {
        let now = Self::now();
        self.next_at.is_some_and(|next| next > now && next <= now + chrono::Duration::days(1))
    }

    fn due(&self) -> bool {
        self.enabled
            && self.halted.is_none()
            && self.config.is_some()
            && self.next_at.is_some_and(|next| Self::now() >= next)
    }

    /// Bucle principal. Termina cuando se cierran todos los emisores del canal.
    pub async fn run(mut self, commands: Arc<Mutex<mpsc::Receiver<WorkerCommand>>>) {
        let mut rx = commands.lock().await;
        if self.enabled && self.config.is_some() && self.halted.is_none() && !self.has_plan() {
            self.schedule_soon();
        }
        self.publish();
        loop {
            let wait = wait_until(self.next_at.filter(|_| self.enabled && self.halted.is_none()), Self::now());
            tokio::select! {
                command = rx.recv() => match command {
                    Some(command) => self.handle(command, &mut rx).await,
                    None => return,
                },
                _ = tokio::time::sleep(wait) => {
                    if self.due() {
                        if let Some(config) = self.config.clone() {
                            self.pass(config, &mut rx).await;
                        }
                    }
                }
            }
        }
    }

    async fn handle(&mut self, command: WorkerCommand, rx: &mut mpsc::Receiver<WorkerCommand>) {
        match command {
            WorkerCommand::Start => {
                if self.config.is_none() {
                    self.publish();
                    return;
                }
                self.set_enabled(true);
                self.halted = None;
                self.failures = 0;
                self.error = None;
                self.problem_notified = false;
                self.info = Some("Vigilante en marcha.".into());
                self.next_at = Some(Self::now());
                tracing::info!("Vigilante iniciado");
                self.publish();
            }
            WorkerCommand::Pause => {
                self.set_enabled(false);
                self.next_at = None;
                self.info = None;
                self.error = None;
                tracing::info!("Vigilante en pausa");
                self.publish();
            }
            WorkerCommand::CheckNow => match self.config.clone() {
                Some(config) => self.pass(config, rx).await,
                None => self.publish(),
            },
            WorkerCommand::ConfigChanged(config) => self.apply_config(config.map(|c| *c)),
            WorkerCommand::Reset(done) => self.reset(&done),
        }
    }

    fn reset(&mut self, done: &mpsc::Sender<()>) {
        log_store_error(self.deps.store.set(keys::WATCHER_MEMORY, ""));
        *self = Self::new(self.deps.clone(), None, false);
        self.publish();
        let _ = done.try_send(());
    }

    fn apply_config(&mut self, config: Option<Config>) {
        self.config = config;
        self.halted = None;
        self.error = None;
        self.failures = 0;
        self.problem_notified = false;
        if self.enabled && self.config.is_some() && self.next_at.is_none() {
            self.schedule_soon();
        }
        self.publish();
    }

    /// Ejecuta una pasada atendiendo a la vez las órdenes (p. ej. "Pausar" la interrumpe).
    async fn pass(&mut self, config: Config, rx: &mut mpsc::Receiver<WorkerCommand>) {
        let started = Self::now();
        let today = started.date();
        let problems = config.validate(today);
        if !problems.is_empty() {
            let detail: Vec<String> = problems.iter().map(|p| p.message.clone()).collect();
            self.halted = Some(format!("Revisa la configuración: {}", detail.join(" ")));
            self.publish();
            return;
        }

        self.checking = true;
        self.publish();
        let mut reset = None;
        let deps = self.deps.clone();
        let pass_config = config.clone();
        let task = async move { deps.run_pass(&pass_config).await };
        tokio::pin!(task);
        let outcome = loop {
            tokio::select! {
                result = &mut task => break Some(result),
                command = rx.recv() => match command {
                    Some(WorkerCommand::Pause) => {
                        self.set_enabled(false);
                        self.next_at = None;
                        tracing::info!("Pasada interrumpida: vigilante en pausa");
                        break None;
                    }
                    Some(WorkerCommand::ConfigChanged(new_config)) => {
                        self.config = new_config.map(|c| *c);
                    }
                    Some(WorkerCommand::Reset(done)) => {
                        reset = Some(done);
                        break None;
                    }
                    Some(WorkerCommand::Start) => self.set_enabled(true),
                    Some(WorkerCommand::CheckNow) => tracing::info!("Ya hay una comprobación en curso"),
                    None => break None,
                }
            }
        };
        if let Some(done) = reset {
            self.reset(&done);
            return;
        }
        self.checking = false;
        self.last_check_at = local(started);
        match outcome {
            Some(Ok(summary)) => self.on_success(started, summary),
            Some(Err(error)) => self.on_failure(error, &config).await,
            None => {}
        }
        self.publish();
    }

    fn on_success(&mut self, started: NaiveDateTime, summary: PassSummary) {
        self.failures = 0;
        self.error = None;
        self.halted = None;
        self.problem_notified = false;
        let mut text = format!(
            "Última comprobación: {} {} consultada{}",
            summary.checked,
            if summary.checked == 1 { "estación" } else { "estaciones" },
            if summary.checked == 1 { "" } else { "s" },
        );
        if summary.qualifying > 0 {
            text.push_str(&format!(", {} con hueco que encaja", summary.qualifying));
        }
        if summary.errors > 0 {
            text.push_str(&format!(", {} con error", summary.errors));
        }
        text.push('.');
        self.info = Some(text);
        tracing::info!(
            "Pasada completada: {} consultadas, {} con hueco que encaja, {} avisos nuevos, {} con error",
            summary.checked,
            summary.qualifying,
            summary.notified,
            summary.errors
        );
        self.next_at = match (&self.config, self.enabled) {
            (Some(config), true) => {
                let mut rng = rand::rng();
                let jitter = rng.random_range(-self.deps.pacing.jitter_secs..=self.deps.pacing.jitter_secs);
                let offset = rng.random_range(0..=120);
                Some(schedule::next_run(started, config.interval_minutes, jitter, Self::now(), config.active_hours, offset))
            }
            _ => None,
        };
    }

    async fn on_failure(&mut self, error: SiteError, config: &Config) {
        tracing::error!("Pasada fallida: {error}");
        let class = error.class();
        if matches!(error, SiteError::HasAppointment) {
            // Al guardar la cita, la búsqueda continúa sola.
            self.halted = Some(format!("{error}."));
            self.next_at = None;
            self.notify_problem("NotVEIASA: ya tienes cita", "Escribe su localizador en la app para seguir buscando otra.").await;
            return;
        }
        if class == ErrorClass::Config {
            self.halted = Some(format!("{error}. Revisa los datos en Configuración y guarda de nuevo."));
            self.next_at = None;
            self.notify_problem("NotVEIASA: la web rechaza los datos", &error.to_string()).await;
            return;
        }

        self.failures += 1;
        let interval = self.config.as_ref().unwrap_or(config).interval_minutes;
        let window = self.config.as_ref().and_then(|c| c.active_hours);
        // El generador aleatorio no es `Send`: no debe sobrevivir a ningún `await`.
        let (jitter, offset) = {
            let mut rng = rand::rng();
            (rng.random_range(0..=self.deps.pacing.jitter_secs.max(0)), rng.random_range(0..=120))
        };
        let next = schedule::retry_after_failure(Self::now(), self.failures, interval, jitter, window, offset);
        self.next_at = Some(next);
        let retry = if self.enabled {
            format!("Nuevo intento a las {}.", next.format("%H:%M"))
        } else {
            "El vigilante está en pausa.".to_string()
        };

        match &error {
            SiteError::Structure { step, html, .. } => {
                match crate::logging::save_debug_html(&self.deps.debug_dir, step, html) {
                    Ok(path) => tracing::warn!("Página inesperada guardada en {}", path.display()),
                    Err(e) => tracing::error!("No se pudo guardar la página inesperada: {e}"),
                }
                self.error = Some(format!(
                    "{error}. Se ha guardado la página en la carpeta «debug» para analizarla. {retry}"
                ));
                self.notify_problem("NotVEIASA: la web ha cambiado", "No se reconoce la página de citas. Revisa la web manualmente.")
                    .await;
            }
            _ if class == ErrorClass::Blocking => {
                self.error = Some(format!("{error}. No se intentará saltar: revisa la web manualmente. {retry}"));
                self.notify_problem(
                    "NotVEIASA: revisa la web manualmente",
                    "La web de citas pide un CAPTCHA o ha bloqueado las consultas. El vigilante espera antes de reintentar.",
                )
                .await;
            }
            _ => {
                self.error = Some(format!("{error}. {retry}"));
            }
        }
    }

    /// Avisa una sola vez por cada episodio de problemas.
    async fn notify_problem(&mut self, title: &str, body: &str) {
        if self.problem_notified {
            return;
        }
        self.problem_notified = true;
        let notification = Notification { title: title.into(), body: body.into(), alarm: false, station: None };
        if let Err(e) = self.deps.notifier.send(&notification).await {
            tracing::error!("No se pudo avisar del problema: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{InspectionChoice, Vehicle, VehicleIdKind};
    use crate::notifiers::testing::RecordingNotifier;
    use crate::parser::{AppointmentDetails, InspectionOptions, Province, StationEntry};
    use async_trait::async_trait;
    use chrono::NaiveTime;
    use std::collections::HashMap;
    use std::sync::Mutex as StdMutex;

    fn slot(day: u32, h: u32, m: u32) -> Slot {
        Slot { date: NaiveDate::from_ymd_opt(2027, 1, day).unwrap(), time: NaiveTime::from_hms_opt(h, m, 0).unwrap() }
    }

    #[test]
    fn wait_is_zero_when_the_check_is_due() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap().and_hms_opt(12, 0, 0).unwrap();
        let secs = chrono::Duration::seconds;
        assert_eq!(wait_until(Some(now - secs(5)), now), StdDuration::ZERO);
        assert_eq!(wait_until(Some(now), now), StdDuration::ZERO);
        assert_eq!(wait_until(Some(now + secs(7)), now), StdDuration::from_secs(7));
        assert_eq!(wait_until(Some(now + secs(600)), now), TICK);
        assert_eq!(wait_until(None, now), TICK);
    }

    #[test]
    fn alert_decisions() {
        use AlertDecision::*;
        // Primer hueco dentro del límite → avisar.
        assert_eq!(decide_alert(None, false, Some(slot(10, 9, 0))), Notify);
        // El mismo hueco en la siguiente pasada → nada.
        assert_eq!(decide_alert(Some(slot(10, 9, 0)), true, Some(slot(10, 9, 0))), Keep);
        // Aparece uno mejor → avisar del nuevo.
        assert_eq!(decide_alert(Some(slot(10, 9, 0)), false, Some(slot(8, 12, 0))), Notify);
        // El avisado desaparece y queda uno peor → solo recordarlo.
        assert_eq!(decide_alert(Some(slot(10, 9, 0)), false, Some(slot(12, 9, 0))), Track);
        // Un hueco ya avisado antes no se repite aunque vuelva a aparecer.
        assert_eq!(decide_alert(Some(slot(12, 9, 0)), true, Some(slot(10, 9, 0))), Track);
        // Ya no hay hueco dentro del límite → olvidar.
        assert_eq!(decide_alert(Some(slot(10, 9, 0)), false, None), Clear);
        assert_eq!(decide_alert(None, false, None), Keep);
    }

    /// Cliente falso: primer día por estación configurable; errores simulados.
    #[derive(Default)]
    struct FakeSite {
        days: StdMutex<HashMap<u32, Option<Slot>>>,
        fail_with: StdMutex<Option<fn() -> SiteError>>,
        sessions: StdMutex<u32>,
        /// Localizador de la cita que tiene el vehículo en la web.
        booked: StdMutex<Option<String>>,
    }

    struct FakeSession {
        site: Arc<FakeSite>,
        options: InspectionOptions,
    }

    #[async_trait]
    impl SiteClient for Arc<FakeSite> {
        async fn open_session(&self, request: &SessionRequest) -> Result<Box<dyn SiteSession>, SiteError> {
            *self.sessions.lock().unwrap() += 1;
            if let Some(make_error) = *self.fail_with.lock().unwrap() {
                return Err(make_error());
            }
            match (&*self.booked.lock().unwrap(), &request.locator) {
                (Some(_), None) => return Err(SiteError::HasAppointment),
                (booked, Some(_)) if *booked != request.locator => return Err(SiteError::SessionExpired),
                _ => {}
            }
            Ok(Box::new(FakeSession { site: self.clone(), options: InspectionOptions::default() }))
        }
        async fn appointment(&self, _plate: &str, locator: &str) -> Result<Option<AppointmentDetails>, SiteError> {
            let Slot { date, time } = slot(12, 9, 0);
            let exists = self.booked.lock().unwrap().as_deref() == Some(locator);
            Ok(exists.then(|| AppointmentDetails { station: "ITV DOS".into(), date, time }))
        }
    }

    #[async_trait]
    impl SiteSession for FakeSession {
        fn inspection_options(&self) -> &InspectionOptions {
            &self.options
        }
        async fn provinces(&self) -> Result<Vec<Province>, SiteError> {
            Ok(Vec::new())
        }
        async fn stations(&self, _province: &Province) -> Result<Vec<StationEntry>, SiteError> {
            Ok(Vec::new())
        }
        async fn first_available_day(&self, station_id: u32) -> Result<NextDay, SiteError> {
            Ok(match self.site.days.lock().unwrap().get(&station_id).copied().flatten() {
                Some(s) => NextDay::Available { date: s.date, label: s.date.to_string() },
                None => NextDay::NoneAvailable,
            })
        }
        /// Dos horas libres: la configurada y otra tres horas después.
        async fn day_slots(&self, station_id: u32, _day_label: &str) -> Result<Vec<Slot>, SiteError> {
            let first = self.site.days.lock().unwrap().get(&station_id).copied().flatten().ok_or(SiteError::SessionExpired)?;
            Ok(vec![first, Slot { time: first.time + chrono::Duration::hours(3), ..first }])
        }
    }

    /// `books`: estación para la que se abre la reserva asistida.
    #[derive(Default)]
    struct FakeEvents {
        books: Option<u32>,
    }
    impl WorkerEvents for FakeEvents {
        fn open_booking(&self, station: &StationRef) -> bool {
            self.books == Some(station.id)
        }
        fn status_changed(&self, _status: &WatcherStatus) {}
        fn station_updated(&self, _result: &StationResult) {}
        fn alert_sent(&self, _alert: &AlertRecord) {}
        fn appointment_gone(&self) {}
    }

    fn config() -> Config {
        Config {
            vehicle: Vehicle {
                plate: "0000BBB".into(),
                id_kind: VehicleIdKind::Vin,
                registration_date: None,
                vin: Some("123456".into()),
            },
            inspection: InspectionChoice::periodic(),
            trailer: None,
            stations: vec![
                StationRef { id: 1, name: "ITV UNO".into(), province: "SEVILLA".into() },
                StationRef { id: 2, name: "ITV DOS".into(), province: "SEVILLA".into() },
            ],
            start_date: None,
            deadline: NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
            slot_hours: None,
            interval_minutes: 15,
            active_hours: None,
            autostart: false,
        }
    }

    fn deps(site: &Arc<FakeSite>, notifier: &Arc<RecordingNotifier>) -> WorkerDeps {
        WorkerDeps {
            client: Arc::new(site.clone()),
            store: Arc::new(Store::open_in_memory().unwrap()),
            notifier: NotifierHub::new(vec![notifier.clone()]),
            events: Arc::new(FakeEvents::default()),
            debug_dir: std::env::temp_dir(),
            pacing: Pacing::none(),
        }
    }

    fn sent(notifier: &RecordingNotifier) -> Vec<Notification> {
        notifier.sent.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn pass_notifies_once_and_again_only_for_a_better_slot() {
        let site = Arc::new(FakeSite::default());
        site.days.lock().unwrap().insert(1, Some(slot(10, 9, 0))); // dentro del límite
        site.days.lock().unwrap().insert(2, Some(slot(20, 9, 0))); // fuera del límite
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);

        let summary = deps.run_pass(&config()).await.unwrap();
        assert_eq!(summary, PassSummary { checked: 2, qualifying: 1, notified: 1, errors: 0 });
        assert_eq!(sent(&notifier).len(), 1);
        assert!(sent(&notifier)[0].body.contains("ITV UNO"));
        assert!(sent(&notifier)[0].body.contains("domingo 10/01/2027 a las 09:00"));

        // Repetir la consulta no duplica el aviso.
        deps.run_pass(&config()).await.unwrap();
        assert_eq!(sent(&notifier).len(), 1);

        // Aparece un hueco mejor en la misma estación → aviso nuevo.
        site.days.lock().unwrap().insert(1, Some(slot(5, 11, 30)));
        deps.run_pass(&config()).await.unwrap();
        assert_eq!(sent(&notifier).len(), 2);

        let results = deps.store.station_results().unwrap();
        let uno = results.iter().find(|r| r.station_id == 1).unwrap();
        assert!(uno.meets_deadline);
        assert_eq!(uno.first_time, NaiveTime::from_hms_opt(11, 30, 0));
        let dos = results.iter().find(|r| r.station_id == 2).unwrap();
        assert!(!dos.meets_deadline);
        assert_eq!(dos.first_time, None);
        assert_eq!(deps.store.recent_alerts(10).unwrap().len(), 2);
    }

    #[tokio::test]
    async fn start_date_and_slot_hours_filter_the_alerts() {
        let site = Arc::new(FakeSite::default());
        site.days.lock().unwrap().insert(1, Some(slot(10, 9, 0))); // horas libres: 09:00 y 12:00
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let hours = |from, to| {
            let time = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap();
            Some(crate::config::HourRange { from: time(from), to: time(to) })
        };
        let message = |deps: &WorkerDeps| {
            let results = deps.store.station_results().unwrap();
            results.into_iter().find(|r| r.station_id == 1).unwrap().message.unwrap_or_default()
        };

        // El primer día libre es anterior a la fecha de inicio.
        let mut config = config();
        config.start_date = NaiveDate::from_ymd_opt(2027, 1, 11);
        assert_eq!(deps.run_pass(&config).await.unwrap().qualifying, 0);
        assert!(message(&deps).contains("antes de tu fecha de inicio"));

        // El día sirve, pero no hay citas a esas horas.
        config.start_date = NaiveDate::from_ymd_opt(2027, 1, 10);
        config.slot_hours = hours(10, 11);
        assert_eq!(deps.run_pass(&config).await.unwrap().qualifying, 0);
        assert!(message(&deps).contains("a las horas que pides"));
        assert!(sent(&notifier).is_empty());

        // La primera hora no sirve, pero otra del mismo día sí (el extremo cuenta).
        config.slot_hours = hours(10, 12);
        assert_eq!(deps.run_pass(&config).await.unwrap().notified, 1);
        assert!(sent(&notifier)[0].body.contains("a las 12:00"));
    }

    #[tokio::test]
    async fn assisted_booking_sounds_an_alarm_only_for_the_opened_slot() {
        let site = Arc::new(FakeSite::default());
        site.days.lock().unwrap().insert(1, Some(slot(10, 9, 0)));
        site.days.lock().unwrap().insert(2, Some(slot(11, 9, 0)));
        let notifier = Arc::new(RecordingNotifier::default());
        let mut deps = deps(&site, &notifier);
        deps.events = Arc::new(FakeEvents { books: Some(1) });
        assert_eq!(deps.run_pass(&config()).await.unwrap().notified, 2);
        let sent = sent(&notifier);
        assert!(sent[0].alarm && sent[0].body.contains("confírmala en NotVEIASA"));
        assert!(!sent[1].alarm);
    }

    /// Guarda en la app una cita en ITV DOS (no pasa nunca de fecha, para que el test no caduque).
    fn save_appointment(deps: &WorkerDeps, locator: &str) -> Appointment {
        let date = NaiveDate::from_ymd_opt(2999, 1, 12).unwrap();
        let time = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
        let saved = Appointment { locator: locator.into(), plate: "0000BBB".into(), station: "ITV DOS".into(), date, time };
        deps.store.set(keys::APPOINTMENT, &serde_json::to_string(&saved).unwrap()).unwrap();
        saved
    }

    #[tokio::test]
    async fn keeps_looking_for_other_slots_with_an_appointment() {
        let site = Arc::new(FakeSite::default());
        *site.booked.lock().unwrap() = Some("AB12".into());
        site.days.lock().unwrap().insert(1, Some(slot(10, 9, 0)));
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let saved = save_appointment(&deps, "AB12");
        assert_eq!(deps.run_pass(&config()).await.unwrap().notified, 1);
        assert!(sent(&notifier)[0].body.contains("cambia tu cita"));
        assert_eq!(appointment::load(&deps.store), Some(saved));
    }

    #[tokio::test]
    async fn the_current_appointment_is_not_a_new_slot() {
        let site = Arc::new(FakeSite::default());
        *site.booked.lock().unwrap() = Some("AB12".into());
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let saved = save_appointment(&deps, "AB12");
        site.days.lock().unwrap().insert(2, Some(Slot { date: saved.date, time: saved.time }));
        let mut config = config();
        config.deadline = saved.date;
        // Ese día hay otra hora libre: es la que cuenta.
        assert_eq!(deps.run_pass(&config).await.unwrap().notified, 1);
        assert!(sent(&notifier)[0].body.contains("a las 12:00"));
    }

    #[tokio::test]
    async fn an_appointment_gone_from_the_site_is_forgotten_and_the_search_goes_on() {
        let site = Arc::new(FakeSite::default());
        site.days.lock().unwrap().insert(1, Some(slot(10, 9, 0)));
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        save_appointment(&deps, "AB12");
        assert_eq!(deps.run_pass(&config()).await.unwrap().notified, 1);
        assert_eq!(appointment::load(&deps.store), None);
        let sent = sent(&notifier);
        assert!(sent[0].title.contains("ya no está en la web"));
        assert!(sent[1].body.contains("resérvala"));
    }

    #[tokio::test]
    async fn network_errors_do_not_forget_the_appointment() {
        let site = Arc::new(FakeSite::default());
        *site.fail_with.lock().unwrap() = Some(|| SiteError::Network("sin conexión".into()));
        let deps = deps(&site, &Arc::new(RecordingNotifier::default()));
        let saved = save_appointment(&deps, "AB12");
        assert!(deps.run_pass(&config()).await.is_err());
        assert_eq!(appointment::load(&deps.store), Some(saved));
    }

    #[tokio::test]
    async fn an_unknown_appointment_asks_for_its_locator_and_resumes_when_saved() {
        let site = Arc::new(FakeSite::default());
        *site.booked.lock().unwrap() = Some("AB12".into());
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let mut worker = Worker::new(deps.clone(), Some(config()), true);
        let (_tx, mut rx) = mpsc::channel(4);
        worker.pass(config(), &mut rx).await;
        assert!(worker.status().message.unwrap().contains("escribe su localizador"));
        assert_eq!(worker.next_at, None, "no insiste hasta tener el localizador");

        save_appointment(&deps, "AB12");
        worker.apply_config(Some(config()));
        assert_eq!(worker.status().state, WatcherState::Active);
        assert!(worker.next_at.is_some());
        worker.pass(config(), &mut rx).await;
        assert_eq!(worker.status().state, WatcherState::Active);
    }

    #[tokio::test]
    async fn blocking_errors_stop_the_pass() {
        let site = Arc::new(FakeSite::default());
        *site.fail_with.lock().unwrap() = Some(|| SiteError::Captcha);
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let error = deps.run_pass(&config()).await.unwrap_err();
        assert_eq!(error.class(), ErrorClass::Blocking);
    }

    #[tokio::test]
    async fn worker_reports_blocking_errors_notifies_once_and_backs_off() {
        let site = Arc::new(FakeSite::default());
        *site.fail_with.lock().unwrap() = Some(|| SiteError::Blocked(429));
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let mut worker = Worker::new(deps, Some(config()), true);
        let (_tx, mut rx) = mpsc::channel(4);

        let config = config();
        worker.pass(config.clone(), &mut rx).await;
        assert_eq!(worker.status().state, WatcherState::Error);
        assert_eq!(sent(&notifier).len(), 1);
        let first_retry = worker.next_at.unwrap();
        assert!(first_retry >= Worker::now() + chrono::Duration::minutes(14));

        worker.pass(config, &mut rx).await;
        assert_eq!(sent(&notifier).len(), 1, "el problema se avisa una sola vez");
        assert!(worker.next_at.unwrap() >= Worker::now() + chrono::Duration::minutes(29));
    }

    #[tokio::test]
    async fn restarting_the_app_keeps_the_plan_and_does_not_repeat_notices() {
        let site = Arc::new(FakeSite::default());
        *site.fail_with.lock().unwrap() = Some(|| SiteError::Captcha);
        let notifier = Arc::new(RecordingNotifier::default());
        let deps = deps(&site, &notifier);
        let (_tx, mut rx) = mpsc::channel(4);

        let mut worker = Worker::new(deps.clone(), Some(config()), true);
        assert!(!worker.has_plan());
        worker.pass(config(), &mut rx).await;
        let before = worker.status();

        // Android cierra la app y vuelve a abrirla a la hora de la siguiente consulta.
        let mut worker = Worker::new(deps, Some(config()), true);
        assert!(worker.has_plan());
        assert_eq!(worker.status(), before);
        worker.pass(config(), &mut rx).await;
        assert_eq!(sent(&notifier).len(), 1, "el problema se avisa una sola vez");
        assert!(worker.next_at.unwrap() >= Worker::now() + chrono::Duration::minutes(29), "cada vez espera más");
    }

    #[tokio::test]
    async fn rejected_data_halts_until_config_changes() {
        let site = Arc::new(FakeSite::default());
        *site.fail_with.lock().unwrap() = Some(|| SiteError::Rejected("La fecha no corresponde".into()));
        let notifier = Arc::new(RecordingNotifier::default());
        let mut worker = Worker::new(deps(&site, &notifier), Some(config()), true);
        let (_tx, mut rx) = mpsc::channel(4);
        worker.pass(config(), &mut rx).await;
        assert_eq!(worker.status().state, WatcherState::Error);
        assert!(!worker.due());
        worker.apply_config(Some(config()));
        assert_eq!(worker.status().state, WatcherState::Active);
    }

    #[tokio::test]
    async fn reset_interrupts_the_pass_and_forgets_everything() {
        let site = Arc::new(FakeSite::default());
        let notifier = Arc::new(RecordingNotifier::default());
        let mut deps = deps(&site, &notifier);
        // La pasada se queda esperando entre estaciones: solo puede acabar si se interrumpe.
        deps.pacing.station_pause_secs = (3600, 3600);
        let mut worker = Worker::new(deps, Some(config()), true);
        let (tx, mut rx) = mpsc::channel(4);
        let (done, mut stopped) = mpsc::channel(1);
        tx.send(WorkerCommand::Reset(done)).await.unwrap();
        let pass = worker.pass(config(), &mut rx);
        tokio::time::timeout(StdDuration::from_secs(5), pass).await.expect("la pasada se interrumpe");
        assert!(stopped.recv().await.is_some());
        assert_eq!(worker.status(), WatcherStatus { message: worker.status().message, ..WatcherStatus::initial() });
        assert!(!worker.enabled);
    }
}
