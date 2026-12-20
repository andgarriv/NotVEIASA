//! El vigilante: tarea en segundo plano, independiente de la ventana.
//!
//! Recibe órdenes por un canal ([`WorkerCommand`]) y comunica su estado mediante
//! [`WorkerEvents`] (en la app, eventos de Tauri + icono de la bandeja). En cada pasada abre una
//! sesión nueva y recorre las estaciones seleccionadas de una en una, con una pausa aleatoria
//! entre ellas. Nunca en paralelo.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Weekday};
use rand::RngExt;
use serde::Serialize;
use tokio::sync::{Mutex, mpsc};

use crate::client::{BOOKING_URL, ErrorClass, SessionRequest, SiteClient, SiteError, SiteSession, Slot};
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
    /// Una pasada ahora. Con `Some`, usando esa configuración (botón "Probar ahora").
    CheckNow(Option<Config>),
    /// Nueva configuración guardada (`None` = ya no hay configuración válida).
    ConfigChanged(Option<Config>),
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

fn alert_notification(station: &str, slot: Slot) -> Notification {
    Notification {
        title: "¡Hay cita ITV disponible!".into(),
        body: format!(
            "{station}\n{} {} a las {} · pulsa para abrir la web y reservar",
            weekday_es(slot.date),
            slot.date.format("%d/%m/%Y"),
            slot.time.format("%H:%M")
        ),
        url: Some(BOOKING_URL.into()),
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
    /// Primer día disponible, posterior a la fecha límite.
    Later(NaiveDate),
    /// Primer hueco dentro del límite.
    Qualifying(Slot),
}

async fn check_station(
    session: &dyn SiteSession,
    station: &StationRef,
    deadline: NaiveDate,
) -> Result<StationCheck, SiteError> {
    match session.first_available_day(station.id).await? {
        NextDay::NoneAvailable => Ok(StationCheck::NoAvailability),
        NextDay::Available { date, .. } if date > deadline => Ok(StationCheck::Later(date)),
        NextDay::Available { label, .. } => {
            let slot = session.first_slot(station.id, &label).await?;
            // Entre una petición y otra alguien pudo coger el hueco: se vuelve a comprobar.
            Ok(if slot.date <= deadline { StationCheck::Qualifying(slot) } else { StationCheck::Later(slot.date) })
        }
    }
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
    async fn handle_alert(&self, station: &StationRef, found: Option<Slot>) -> Result<bool, String> {
        let current = self.store.current_alert(station.id).unwrap_or_else(|e| {
            tracing::error!("{e}");
            None
        });
        let already = found.is_some_and(|slot| self.store.alert_exists(station.id, slot).unwrap_or(false));
        match (decide_alert(current, already, found), found) {
            (AlertDecision::Notify, Some(slot)) => {
                self.notifier
                    .send(&alert_notification(&station.name, slot))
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

    /// Una pasada completa. Devuelve error si la pasada no pudo completarse o hay que parar.
    pub async fn run_pass(&self, config: &Config) -> Result<PassSummary, SiteError> {
        let request = SessionRequest {
            vehicle: config.vehicle.clone(),
            inspection: Some(config.inspection.clone()),
            trailer: config.trailer.clone(),
        };
        let mut session = self.client.open_session(&request).await?;
        let mut reopened = false;
        let mut summary = PassSummary::default();
        let mut last_transient: Option<SiteError> = None;

        for (index, station) in config.stations.iter().enumerate() {
            if index > 0 {
                self.pause_between_stations().await;
            }
            let mut result = check_station(session.as_ref(), station, config.deadline).await;
            if matches!(result, Err(SiteError::SessionExpired)) && !reopened {
                tracing::info!("La sesión caducó; se abre una nueva");
                reopened = true;
                session = self.client.open_session(&request).await?;
                result = check_station(session.as_ref(), station, config.deadline).await;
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
                        StationCheck::Later(date) => {
                            record.outcome = Outcome::Available;
                            record.first_date = Some(date);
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
                    match self.handle_alert(station, found).await {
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
        Self {
            deps,
            config,
            enabled,
            halted: None,
            failures: 0,
            problem_notified: false,
            error: None,
            info: None,
            checking: false,
            next_at: None,
            last_check_at: None,
        }
    }

    pub fn status(&self) -> WatcherStatus {
        let (state, message) = if self.config.is_none() {
            (WatcherState::Unconfigured, Some("Completa la configuración y pulsa «Guardar» para empezar.".to_string()))
        } else if let Some(reason) = &self.halted {
            (WatcherState::Error, Some(reason.clone()))
        } else if !self.enabled {
            let message = self.error.clone().or_else(|| self.info.clone()).unwrap_or_else(|| "Vigilante en pausa.".into());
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

    fn due(&self) -> bool {
        self.enabled
            && self.halted.is_none()
            && self.config.is_some()
            && self.next_at.is_some_and(|next| Self::now() >= next)
    }

    /// Bucle principal. Termina cuando se cierran todos los emisores del canal.
    pub async fn run(mut self, commands: Arc<Mutex<mpsc::Receiver<WorkerCommand>>>) {
        let mut rx = commands.lock().await;
        if self.enabled && self.config.is_some() {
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
            WorkerCommand::CheckNow(config) => match config.or_else(|| self.config.clone()) {
                Some(config) => self.pass(config, rx).await,
                None => self.publish(),
            },
            WorkerCommand::ConfigChanged(config) => self.apply_config(config),
        }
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
                        self.config = new_config;
                    }
                    Some(WorkerCommand::Start) => self.set_enabled(true),
                    Some(WorkerCommand::CheckNow(_)) => tracing::info!("Ya hay una comprobación en curso"),
                    None => break None,
                }
            }
        };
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
            text.push_str(&format!(", {} con hueco dentro del límite", summary.qualifying));
        }
        if summary.errors > 0 {
            text.push_str(&format!(", {} con error", summary.errors));
        }
        text.push('.');
        self.info = Some(text);
        tracing::info!(
            "Pasada completada: {} consultadas, {} con hueco dentro del límite, {} avisos nuevos, {} con error",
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
        let notification = Notification { title: title.into(), body: body.into(), url: Some(BOOKING_URL.into()) };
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
    use crate::parser::{InspectionOptions, Province, StationEntry};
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
    }

    struct FakeSession {
        site: Arc<FakeSite>,
        options: InspectionOptions,
    }

    #[async_trait]
    impl SiteClient for Arc<FakeSite> {
        async fn open_session(&self, _request: &SessionRequest) -> Result<Box<dyn SiteSession>, SiteError> {
            *self.sessions.lock().unwrap() += 1;
            if let Some(make_error) = *self.fail_with.lock().unwrap() {
                return Err(make_error());
            }
            Ok(Box::new(FakeSession { site: self.clone(), options: InspectionOptions::default() }))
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
        async fn first_slot(&self, station_id: u32, _day_label: &str) -> Result<Slot, SiteError> {
            self.site.days.lock().unwrap().get(&station_id).copied().flatten().ok_or(SiteError::SessionExpired)
        }
    }

    struct NoEvents;
    impl WorkerEvents for NoEvents {
        fn status_changed(&self, _status: &WatcherStatus) {}
        fn station_updated(&self, _result: &StationResult) {}
        fn alert_sent(&self, _alert: &AlertRecord) {}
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
            deadline: NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(),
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
            events: Arc::new(NoEvents),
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
}
