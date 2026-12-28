//! Reservar, cambiar y anular citas sin salir de la app.
//!
//! Envía los mismos formularios que la web (ver `docs/flujo.md`) y enseña cada paso en la interfaz
//! de la app. La operación matemática que pide la web (su CAPTCHA) se muestra tal cual y la
//! resuelve la persona: la app no la interpreta y no envía nada sin su respuesta.

use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tokio::sync::Mutex;

use crate::appointment::{self, Appointment};
use crate::client::{HttpSession, HttpSiteClient, SessionRequest, SiteError, SiteSession, open_details, unexpected_page};
use crate::commands::{AppState, CommandError, failed, site_error_message};
use crate::config::{Config, FieldError, InspectionChoice, StationRef, Trailer};
use crate::parser::{self, FormFields, NextDay};
use crate::worker::date_mismatch;

/// Una reserva más antigua se da por abandonada (la sesión de la web ya habrá caducado).
const ABANDONED_AFTER: Duration = Duration::from_secs(15 * 60);
const PROPOSAL_FORM: &str = "form[name='citaPaso4Form']";
/// Valor de `idCitaMod` en una reserva normal; al modificar es otro.
const NOT_MODIFYING: &str = "citaProp";

/// Lo que pide la web para confirmar una cita. Se pregunta al iniciar el vigilante y se guarda
/// cifrado (ver `contact.rs`).
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookingContact {
    pub name: String,
    pub surname: String,
    pub postal_code: String,
    pub phone: String,
    pub email: String,
}

/// Sin los datos, para que no acaben en un log.
impl std::fmt::Debug for BookingContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BookingContact")
    }
}

impl BookingContact {
    pub fn normalize(&mut self) {
        for field in [&mut self.name, &mut self.surname, &mut self.postal_code, &mut self.email] {
            *field = field.trim().to_string();
        }
        self.phone.retain(|c| !c.is_whitespace() && c != '-');
    }

    pub fn validate(&self) -> Vec<FieldError> {
        let digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
        let phone = self.phone.strip_prefix('+').unwrap_or(&self.phone);
        let email_ok = self.email.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.'))
            && !self.email.contains(char::is_whitespace);
        [
            (!self.name.is_empty(), "booking.name", "Escribe tu nombre."),
            (!self.surname.is_empty(), "booking.surname", "Escribe tus apellidos."),
            (self.postal_code.len() == 5 && digits(&self.postal_code), "booking.postalCode", "El código postal tiene 5 cifras."),
            ((9..=14).contains(&phone.len()) && digits(phone), "booking.phone", "Escribe un móvil válido, por ejemplo 600000000."),
            (email_ok, "booking.email", "Escribe un email válido."),
        ]
        .into_iter()
        .filter(|(ok, ..)| !ok)
        .map(|(_, field, message)| FieldError::new(field, message))
        .collect()
    }

    /// Datos personales que hay que enmascarar en logs.
    pub fn secrets(&self) -> Vec<String> {
        vec![self.phone.clone(), self.email.clone()]
    }
}

/// Resultado de enviar la confirmación.
#[derive(Debug, PartialEq, Eq)]
pub enum Submitted {
    /// Cita confirmada, con su localizador.
    Confirmed(String),
    /// La web no la acepta (p. ej. operación mal resuelta) y propone seguir.
    Retry(String),
    /// Se envió, pero no se sabe si la web la aceptó.
    Unknown,
}

/// Cita propuesta por la web, todavía sin confirmar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub station: String,
    pub date: NaiveDate,
    pub time: NaiveTime,
    pub times: Vec<NaiveTime>,
}

/// Una reserva (o un cambio de cita) a medias, con su sesión de la web.
pub struct BookingFlow {
    session: HttpSession,
    modifying: bool,
    /// Última página «Cita propuesta». `None` si la estación elegida no tiene citas.
    page: Option<String>,
}

impl BookingFlow {
    /// Empieza una reserva o, si `request` lleva localizador, el cambio de esa cita.
    pub async fn book(client: &HttpSiteClient, request: &SessionRequest) -> Result<Self, SiteError> {
        let (session, page) = client.start(request).await?;
        Ok(Self { session, modifying: request.locator.is_some(), page: Some(page.body) })
    }

    /// Empieza a cambiar una cita. La actual se mantiene hasta confirmar la nueva.
    pub async fn modify(
        client: &HttpSiteClient,
        plate: &str,
        locator: &str,
        inspection: Option<&InspectionChoice>,
        trailer: Option<&Trailer>,
    ) -> Result<Self, SiteError> {
        let (session, page) = client.start_change(plate, locator, inspection, trailer).await?;
        Ok(Self { session, modifying: true, page: Some(page.body) })
    }

    pub fn offer(&self) -> Option<Offer> {
        let proposal = parser::parse_proposal(self.page.as_deref()?).ok()?;
        let mut times = proposal.times;
        times.push(proposal.first_time);
        times.sort();
        times.dedup();
        Some(Offer { station: proposal.station_name, date: proposal.date, time: proposal.first_time, times })
    }

    /// Pasa a la primera cita de esa estación, a la primera hora que cumpla `fits` (o la primera
    /// que haya). Si no tiene citas, [`Self::offer`] queda en `None`.
    pub async fn choose_station(&mut self, id: u32, fits: impl Fn(NaiveTime) -> bool) -> Result<(), SiteError> {
        self.page = None;
        let NextDay::Available { label, .. } = self.session.first_available_day(id).await? else { return Ok(()) };
        self.page = Some(self.session.day_page(id, &label).await?.0.body);
        let Some(offer) = self.offer() else { return Ok(()) };
        match offer.times.iter().copied().find(|t| fits(*t)) {
            Some(time) if time != offer.time => self.choose_time(time).await,
            _ => Ok(()),
        }
    }

    pub async fn choose_time(&mut self, time: NaiveTime) -> Result<(), SiteError> {
        let html = self.page.as_deref().ok_or(SiteError::SessionExpired)?;
        let value = parser::hour_value(html, time)
            .ok_or_else(|| SiteError::Rejected("Esa hora ya no está libre. Elige otra.".into()))?;
        let mut form = parser::parse_form(html, "form[name='citaPaso5Form']")
            .map_err(|e| unexpected_page("cambio de hora", html.to_string(), Some(e)))?;
        form.set("horasCita", &value);
        let t = &self.session.t;
        let page = t.fetch("cambio de hora", || t.http.post(t.url("/solicitudCitaPaso5.do")).form(&form.0)).await?;
        parser::parse_proposal(&page.body).map_err(|e| unexpected_page("cambio de hora", page.body.clone(), Some(e)))?;
        self.page = Some(page.body);
        Ok(())
    }

    /// La operación que plantea la web, tal cual (`4 x 2`), para enseñársela a la persona.
    pub async fn question(&self) -> Result<String, SiteError> {
        #[derive(Deserialize)]
        struct Question {
            question: String,
        }
        let t = &self.session.t;
        let page = t.fetch("operación matemática", || t.http.get(t.url("/servlet/captcha"))).await?;
        serde_json::from_str::<Question>(&page.body)
            .map(|q| q.question)
            .map_err(|e| unexpected_page("operación matemática", page.body, Some(parser::ParseError::Invalid {
                what: "la operación matemática",
                value: e.to_string(),
            })))
    }

    /// Envía la confirmación, una sola vez, con el resultado que ha escrito la persona.
    pub async fn submit(&mut self, answer: &str, contact: Option<&BookingContact>) -> Result<Submitted, SiteError> {
        let html = self.page.as_deref().ok_or(SiteError::SessionExpired)?;
        let mut form = parser::parse_form(html, PROPOSAL_FORM)
            .map_err(|e| unexpected_page("confirmación", html.to_string(), Some(e)))?;
        if self.modifying && !is_modification(&form) {
            // Sin esta marca, la web lo tomaría por una cita más.
            return Err(SiteError::Rejected("No reconoce que estés cambiando tu cita. Tu cita actual sigue en pie.".into()));
        }
        if let Some(contact) = contact {
            let values = [
                ("nombre", &contact.name),
                ("apellido1", &contact.surname),
                ("cp", &contact.postal_code),
                ("telefono", &contact.phone),
                ("email", &contact.email),
            ];
            for (name, value) in values {
                // Al modificar, la web ya trae los datos de la cita.
                if form.get(name).is_none_or(|v| v.trim().is_empty()) {
                    form.set(name, value);
                }
            }
        }
        form.set("jcaptchaResponse", answer);
        let t = &self.session.t;
        let sent = t.fetch_single("confirmación", t.http.post(t.url("/solicitudCitaPaso4.do")).form(&form.0)).await;
        let page = match sent {
            Ok(page) => page,
            Err(SiteError::Network(_) | SiteError::Server(_)) => return Ok(Submitted::Unknown),
            Err(e) => return Err(e),
        };
        if let Some(locator) = parser::parse_locator(&page.body) {
            return Ok(Submitted::Confirmed(locator));
        }
        if let Err(e) = parser::parse_proposal(&page.body) {
            return Err(unexpected_page("confirmación", page.body, Some(e)));
        }
        let message = match parser::site_problem(&page.body) {
            Some(parser::SiteProblem::FormError(message) | parser::SiteProblem::Notice(message)) => message,
            _ => "La web no ha aceptado la confirmación. Revisa la cita y resuelve la nueva operación.".into(),
        };
        self.page = Some(page.body);
        Ok(Submitted::Retry(message))
    }
}

/// ¿El formulario de confirmación cambia una cita existente? La web lo marca con el identificador
/// de la cita y trae puestos los datos personales.
fn is_modification(form: &FormFields) -> bool {
    let filled = |name: &str| form.get(name).is_some_and(|v| !v.trim().is_empty());
    filled("nombre") || (filled("idCitaMod") && form.get("idCitaMod") != Some(NOT_MODIFYING))
}

/// Pide a la web que anule la cita. Quien llama debe comprobar después si sigue existiendo.
pub async fn cancel(client: &HttpSiteClient, plate: &str, locator: &str) -> Result<(), SiteError> {
    let t = client.transport()?;
    let details = open_details(&t, plate, locator, false).await?;
    let form = parser::parse_form_with(&details.body, "input[value='Confirmar anulación']")
        .map_err(|e| unexpected_page("datos de la cita", details.body, Some(e)))?;
    t.fetch_single("anulación de la cita", t.http.post(t.url("/cancelarCita.do")).form(&form.0)).await.map(|_| ())
}

// ---------------------------------------------------------------- comandos

struct Open {
    flow: BookingFlow,
    config: Config,
    plate: String,
    /// La cita que se está cambiando, si es un cambio.
    current: Option<Appointment>,
    station_id: Option<u32>,
    touched: Instant,
}

/// La reserva en curso (como mucho una).
pub struct BookingDesk {
    client: HttpSiteClient,
    open: Mutex<Option<Open>>,
}

impl BookingDesk {
    pub fn new(client: HttpSiteClient) -> Self {
        Self { client: client.for_booking(), open: Mutex::new(None) }
    }

    /// Hay una reserva a medias y no está abandonada.
    pub fn busy(&self) -> bool {
        match self.open.try_lock() {
            Ok(open) => open.as_ref().is_some_and(|o| o.touched.elapsed() < ABANDONED_AFTER),
            Err(_) => true,
        }
    }

    /// Olvida la reserva a medias. `false` si está hablando con la web en este momento.
    pub fn reset(&self) -> bool {
        self.open.try_lock().map(|mut open| *open = None).is_ok()
    }

    pub async fn cancel(&self, appointment: &Appointment) -> Result<(), SiteError> {
        cancel(&self.client, &appointment.plate, &appointment.locator).await
    }
}

/// Lo que enseña la interfaz en cada paso.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookingView {
    /// La cita que se está cambiando. `None` = reserva nueva.
    current: Option<Appointment>,
    stations: Vec<StationRef>,
    station_id: Option<u32>,
    /// `None` = la estación elegida no tiene citas.
    offer: Option<OfferView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OfferView {
    station: String,
    date: NaiveDate,
    time: NaiveTime,
    times: Vec<NaiveTime>,
    /// La operación que tiene que resolver la persona.
    question: String,
    /// Entra en las fechas y horas de la configuración.
    fits: bool,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConfirmResult {
    Confirmed { appointment: Appointment },
    Retry { message: String, view: BookingView },
}

impl Open {
    fn fits_hour(config: &Config, time: NaiveTime) -> bool {
        config.slot_hours.is_none_or(|h| (h.from..=h.to).contains(&time))
    }

    async fn choose_station(&mut self, id: u32) -> Result<(), SiteError> {
        self.station_id = Some(id);
        let config = &self.config;
        self.flow.choose_station(id, |time| Self::fits_hour(config, time)).await
    }

    async fn view(&mut self) -> Result<BookingView, SiteError> {
        self.touched = Instant::now();
        let offer = match self.flow.offer() {
            Some(offer) => Some(OfferView {
                question: self.flow.question().await?,
                fits: date_mismatch(&self.config, offer.date).is_none() && Self::fits_hour(&self.config, offer.time),
                station: offer.station,
                date: offer.date,
                time: offer.time,
                times: offer.times,
            }),
            None => None,
        };
        Ok(BookingView {
            current: self.current.clone(),
            stations: self.config.stations.clone(),
            station_id: self.station_id,
            offer,
        })
    }
}

const NOT_OPEN: &str = "La reserva se ha cerrado. Empieza otra vez.";

/// Prepara la reserva en una estación o, sin ella, el cambio de la cita guardada. Si el vehículo ya
/// tiene cita, reservar en una estación es cambiarla.
#[tauri::command]
pub async fn start_booking(state: State<'_, AppState>, station_id: Option<u32>) -> Result<BookingView, CommandError> {
    let mut guard = state.booking.open.lock().await;
    *guard = None;
    let client = &state.booking.client;
    let error = |e: SiteError| failed(site_error_message(&state.paths, &e));
    let mut open = if let Some(id) = station_id {
        let config = state.valid_config().ok_or_else(|| failed("Guarda primero una configuración válida."))?;
        if !config.stations.iter().any(|s| s.id == id) {
            return Err(failed("Esa estación no está en la configuración guardada."));
        }
        let current = appointment::upcoming(&state.store, &config.vehicle.plate);
        let request = SessionRequest {
            vehicle: config.vehicle.clone(),
            inspection: Some(config.inspection.clone()),
            trailer: config.trailer.clone(),
            locator: current.as_ref().map(|c| c.locator.clone()),
        };
        let flow = BookingFlow::book(client, &request).await.map_err(error)?;
        let plate = config.vehicle.plate.clone();
        Open { flow, config, plate, current, station_id, touched: Instant::now() }
    } else {
        let current = appointment::saved(&state)?;
        let config = state.config.read().ok().and_then(|c| c.clone()).ok_or_else(|| failed("Completa primero la configuración."))?;
        // La inspección configurada solo vale si es del mismo vehículo.
        let same = config.vehicle.plate == current.plate;
        let inspection = same.then_some(&config.inspection);
        let trailer = config.trailer.as_ref().filter(|_| same);
        let flow = BookingFlow::modify(client, &current.plate, &current.locator, inspection, trailer).await.map_err(error)?;
        let station = config.stations.iter().find(|s| s.name == current.station).or(config.stations.first());
        let station_id = station.map(|s| s.id);
        Open { flow, config, plate: current.plate.clone(), current: Some(current), station_id, touched: Instant::now() }
    };
    if let Some(id) = open.station_id {
        open.choose_station(id).await.map_err(error)?;
    }
    let view = open.view().await.map_err(error)?;
    tracing::info!("Reserva preparada");
    *guard = Some(open);
    Ok(view)
}

#[tauri::command]
pub async fn choose_station(state: State<'_, AppState>, station_id: u32) -> Result<BookingView, CommandError> {
    let mut guard = state.booking.open.lock().await;
    let open = guard.as_mut().ok_or_else(|| failed(NOT_OPEN))?;
    let error = |e: SiteError| failed(site_error_message(&state.paths, &e));
    open.choose_station(station_id).await.map_err(error)?;
    open.view().await.map_err(error)
}

#[tauri::command]
pub async fn choose_time(state: State<'_, AppState>, time: NaiveTime) -> Result<BookingView, CommandError> {
    let mut guard = state.booking.open.lock().await;
    let open = guard.as_mut().ok_or_else(|| failed(NOT_OPEN))?;
    let error = |e: SiteError| failed(site_error_message(&state.paths, &e));
    open.flow.choose_time(time).await.map_err(error)?;
    open.view().await.map_err(error)
}

/// Confirma la cita con el resultado que ha escrito la persona.
#[tauri::command]
pub async fn confirm_booking(app: AppHandle, state: State<'_, AppState>, answer: String) -> Result<ConfirmResult, CommandError> {
    let answer = answer.trim();
    if answer.is_empty() || !answer.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(failed("Escribe el resultado de la operación."));
    }
    let mut guard = state.booking.open.lock().await;
    let open = guard.as_mut().ok_or_else(|| failed(NOT_OPEN))?;
    let offer = open.flow.offer().ok_or_else(|| failed("No hay ninguna cita elegida."))?;
    let contact = state.contact();
    if contact.is_none() && !open.flow.modifying {
        return Err(failed("Faltan tus datos de contacto."));
    }
    let error = |e: SiteError| failed(site_error_message(&state.paths, &e));
    match open.flow.submit(answer, contact.as_ref()).await.map_err(error)? {
        Submitted::Confirmed(locator) => {
            let appointment = Appointment { locator, plate: open.plate.clone(), station: offer.station, date: offer.date, time: offer.time };
            *guard = None;
            // La cita ya es firme: si no se pudiera guardar, al menos se enseña el localizador.
            if let Err(e) = appointment::save_new(&app, &appointment).await {
                tracing::error!("No se pudo guardar la cita confirmada: {e}");
            }
            Ok(ConfirmResult::Confirmed { appointment })
        }
        Submitted::Retry(message) => Ok(ConfirmResult::Retry { message, view: open.view().await.map_err(error)? }),
        Submitted::Unknown => {
            *guard = None;
            tracing::warn!("La web no respondió al confirmar la cita");
            Err(failed(
                "La web no ha respondido y no se sabe si la cita se ha confirmado. Antes de repetir, mira si \
                 has recibido algún mensaje de VEIASA.",
            ))
        }
    }
}

#[tauri::command]
pub async fn close_booking(state: State<'_, AppState>) -> Result<(), CommandError> {
    *state.booking.open.lock().await = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(name: &str, surname: &str, postal_code: &str, phone: &str, email: &str) -> BookingContact {
        BookingContact {
            name: name.into(),
            surname: surname.into(),
            postal_code: postal_code.into(),
            phone: phone.into(),
            email: email.into(),
        }
    }

    #[test]
    fn contact_is_normalized_and_validated() {
        let mut good = contact(" Ana ", "Ejemplo", "41001", "600 00-00 00", "ana@example.com");
        good.normalize();
        assert!(good.validate().is_empty());
        assert_eq!(good, contact("Ana", "Ejemplo", "41001", "600000000", "ana@example.com"));
        let errors = contact("", "", "4100", "6x", "ana").validate();
        let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(fields, ["booking.name", "booking.surname", "booking.postalCode", "booking.phone", "booking.email"]);
    }
}
