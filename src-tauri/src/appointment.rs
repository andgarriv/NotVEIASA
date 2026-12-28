//! La cita ya reservada: se guarda con su localizador y se puede consultar, modificar o anular.
//!
//! Consultar solo lee datos de la web. Modificar y anular están en `booking.rs`.

use chrono::{Local, NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::commands::{AppState, CommandError, failed, site_error_message};
use crate::store::{Store, keys};
use crate::worker::WorkerCommand;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Appointment {
    pub locator: String,
    pub plate: String,
    pub station: String,
    pub date: NaiveDate,
    pub time: NaiveTime,
}

pub fn load(store: &Store) -> Option<Appointment> {
    let json = store.get(keys::APPOINTMENT).ok().flatten()?;
    serde_json::from_str(&json).ok()
}

/// La cita guardada de ese vehículo, si aún no ha pasado.
pub fn upcoming(store: &Store, plate: &str) -> Option<Appointment> {
    load(store).filter(|a| a.plate == plate && a.date.and_time(a.time) > Local::now().naive_local())
}

/// Quita la cita guardada, salvo que ya sea otra (se acaba de cambiar).
pub fn forget(store: &Store, appointment: &Appointment) -> bool {
    load(store).as_ref() == Some(appointment) && store.set(keys::APPOINTMENT, "").is_ok()
}

fn save(app: &AppHandle, appointment: Option<&Appointment>) -> Result<(), CommandError> {
    let json = match appointment {
        Some(appointment) => serde_json::to_string(appointment).map_err(|e| failed(e.to_string()))?,
        None => String::new(),
    };
    app.state::<AppState>().store.set(keys::APPOINTMENT, &json).map_err(|e| failed(e.to_string()))?;
    let _ = app.emit("appointment-changed", appointment);
    Ok(())
}

/// Consulta la cita en la web y la guarda.
async fn register(app: &AppHandle, plate: String, locator: &str) -> Result<(), CommandError> {
    let locator = locator.trim().to_string();
    if locator.chars().count() != 4 || !locator.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(failed("El localizador son 4 letras o números."));
    }
    let state = app.state::<AppState>();
    let details = state
        .client
        .appointment(&plate, &locator)
        .await
        .map_err(|e| failed(site_error_message(&state.paths, &e)))?
        .ok_or_else(|| failed("La web no tiene ninguna cita con esa matrícula y ese localizador."))?;
    let is_new = load(&state.store).is_none_or(|saved| saved.locator != locator);
    let appointment = Appointment { locator, plate, station: details.station, date: details.date, time: details.time };
    if is_new { save_new(app, &appointment).await } else { save(app, Some(&appointment)) }
}

/// Guarda una cita nueva. El vigilante sigue buscando, por si sale otra que convenga más; si se había
/// parado porque faltaba el localizador, continúa.
pub async fn save_new(app: &AppHandle, appointment: &Appointment) -> Result<(), CommandError> {
    let state = app.state::<AppState>();
    save(app, Some(appointment))?;
    if let Some(config) = state.valid_config() {
        let _ = state.worker.send(WorkerCommand::ConfigChanged(Some(Box::new(config)))).await;
    }
    tracing::info!("Cita guardada: {} el {}", appointment.station, appointment.date.format("%d/%m/%Y"));
    Ok(())
}

/// Guarda la cita cuyo localizador escribe el usuario (con la matrícula de la configuración).
#[tauri::command]
pub async fn save_appointment(app: AppHandle, state: State<'_, AppState>, locator: String) -> Result<(), CommandError> {
    let plate = state
        .config
        .read()
        .ok()
        .and_then(|c| c.as_ref().map(|c| c.vehicle.plate.clone()))
        .ok_or_else(|| failed("Guarda primero la matrícula en Configuración."))?;
    register(&app, plate, &locator).await
}

pub(crate) fn saved(state: &AppState) -> Result<Appointment, CommandError> {
    load(&state.store).ok_or_else(|| failed("No hay ninguna cita guardada."))
}

/// Vuelve a leer la cita de la web (p. ej. después de modificarla). Si la web ya no la tiene
/// (se ha anulado), la quita de la app y devuelve `false`.
#[tauri::command]
pub async fn refresh_appointment(app: AppHandle, state: State<'_, AppState>) -> Result<bool, CommandError> {
    let current = saved(&state)?;
    let details = state
        .client
        .appointment(&current.plate, &current.locator)
        .await
        .map_err(|e| failed(site_error_message(&state.paths, &e)))?;
    let updated = details.map(|d| Appointment { station: d.station, date: d.date, time: d.time, ..current });
    save(&app, updated.as_ref())?;
    if updated.is_none() {
        tracing::info!("La web ya no tiene la cita guardada: se quita de la app");
    }
    Ok(updated.is_some())
}

/// Olvida la cita en la app. No la anula en la web.
#[tauri::command]
pub async fn forget_appointment(app: AppHandle) -> Result<(), CommandError> {
    save(&app, None)
}

/// Anula la cita en la web y comprueba que ya no está.
#[tauri::command]
pub async fn cancel_appointment(app: AppHandle, state: State<'_, AppState>) -> Result<(), CommandError> {
    let current = saved(&state)?;
    let sent = state.booking.cancel(&current).await;
    // Manda lo que diga la consulta, aunque el envío haya parecido ir bien o mal.
    match (state.client.appointment(&current.plate, &current.locator).await, sent) {
        (Ok(None), _) => {
            tracing::info!("Cita anulada");
            save(&app, None)
        }
        (Ok(Some(_)), Err(e)) => Err(failed(format!("Tu cita no se ha anulado. {}", site_error_message(&state.paths, &e)))),
        (Ok(Some(_)), Ok(())) => Err(failed("La web no ha anulado la cita: sigue en pie. Inténtalo otra vez.")),
        (Err(e), _) => Err(failed(format!(
            "No se sabe si la cita se ha anulado. {} Pulsa «Comprobar en la web» dentro de un rato.",
            site_error_message(&state.paths, &e)
        ))),
    }
}
