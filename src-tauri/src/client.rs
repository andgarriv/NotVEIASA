//! Acceso a itvcita.com.
//!
//! [`SiteClient`] abre una sesión (pasos 1 y 2 del formulario) y [`SiteSession`] hace las
//! consultas que necesita la app. [`HttpSiteClient`] los implementa con peticiones HTTP normales
//! (`reqwest`), reproduciendo el flujo documentado en `docs/flujo.md`. Los traits permiten
//! probar el vigilante con un cliente falso y, si algún día hiciera falta, añadir otra
//! implementación (p. ej. con navegador) sin tocar el resto.
//!
//! Uso responsable: User-Agent honesto, peticiones de una en una con una pausa mínima entre
//! ellas, como mucho 2 reintentos (solo ante errores de red o 5xx) y nunca se intenta sortear un
//! CAPTCHA o un bloqueo: se devuelve el error y el vigilante se detiene.

use std::time::Duration;

use async_trait::async_trait;
use chrono::{NaiveDate, NaiveTime};
use reqwest::{RequestBuilder, Url};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::config::{InspectionChoice, Trailer, Vehicle, VehicleIdKind};
use crate::parser::{self, AppointmentDetails, InspectionOptions, NextDay, ParseError, Province, SiteProblem, StationEntry, TOKEN_FIELD};

pub const SITE_BASE_URL: &str = "https://www.itvcita.com";

const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Pausa mínima entre dos peticiones de la misma sesión.
const REQUEST_GAP: Duration = Duration::from_millis(1200);
/// La misma pausa cuando hay una persona reservando y esperando la respuesta.
const BOOKING_GAP: Duration = Duration::from_millis(300);
/// Esperas antes de cada reintento (máximo 2 reintentos).
const RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];
/// Límite de seguridad al recorrer la paginación de estaciones.
const MAX_STATION_PAGES: usize = 20;

/// Datos para abrir una sesión: vehículo, tipo de inspección y remolque opcional.
#[derive(Debug, Clone)]
pub struct SessionRequest {
    pub vehicle: Vehicle,
    /// `None` = la primera opción que ofrezca la web (normalmente "Periódica").
    pub inspection: Option<InspectionChoice>,
    pub trailer: Option<Trailer>,
    /// Localizador de la cita que ya tiene el vehículo. Con ella la web solo enseña otros huecos si
    /// se entra por «Modificar» (que no cambia nada hasta confirmar la nueva).
    pub locator: Option<String>,
}

/// Primer hueco de una estación.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Slot {
    pub date: NaiveDate,
    pub time: NaiveTime,
}

#[derive(Debug, thiserror::Error)]
pub enum SiteError {
    #[error("La web rechazó los datos: {0}")]
    Rejected(String),
    #[error("Tu matrícula ya tiene cita en la web. Para buscar otra, escribe su localizador en Estado, en «¿Ya tienes cita?»")]
    HasAppointment,
    #[error("La web pide un CAPTCHA o una comprobación anti-bots")]
    Captcha,
    #[error("La web ha bloqueado el acceso (HTTP {0})")]
    Blocked(u16),
    #[error("La sesión con la web ha caducado")]
    SessionExpired,
    #[error("La web ha cambiado y no se reconoce la página ({step}): {detail}")]
    Structure { step: &'static str, detail: String, html: String },
    #[error("La web devolvió un error del servidor (HTTP {0})")]
    Server(u16),
    #[error("Error de conexión: {0}")]
    Network(String),
}

/// Cómo debe reaccionar el vigilante ante un error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    /// CAPTCHA, 403 o 429: parar, avisar y esperar con backoff. Nunca intentar saltarlo.
    Blocking,
    /// La web rechaza los datos configurados o falta el localizador de la cita: no tiene sentido
    /// reintentar hasta que cambien.
    Config,
    /// Página irreconocible: guardar el HTML, avisar y reintentar con backoff.
    Structure,
    /// Red, 5xx o sesión caducada: reintentar más tarde sin molestar.
    Transient,
}

impl SiteError {
    pub fn class(&self) -> ErrorClass {
        match self {
            SiteError::Captcha | SiteError::Blocked(_) => ErrorClass::Blocking,
            SiteError::Rejected(_) | SiteError::HasAppointment => ErrorClass::Config,
            SiteError::Structure { .. } => ErrorClass::Structure,
            SiteError::SessionExpired | SiteError::Server(_) | SiteError::Network(_) => ErrorClass::Transient,
        }
    }

    fn retryable(&self) -> bool {
        matches!(self, SiteError::Network(_) | SiteError::Server(_))
    }
}

#[async_trait]
pub trait SiteClient: Send + Sync {
    /// Abre una sesión nueva recorriendo los pasos 1 y 2 del formulario.
    async fn open_session(&self, request: &SessionRequest) -> Result<Box<dyn SiteSession>, SiteError>;
    /// Datos de una cita ya reservada ("Consultar cita"), o `None` si no existe. Solo lectura.
    async fn appointment(&self, plate: &str, locator: &str) -> Result<Option<AppointmentDetails>, SiteError>;
}

#[async_trait]
pub trait SiteSession: Send + Sync {
    /// Tipos de inspección que ofrece la web para este vehículo (Paso 2).
    fn inspection_options(&self) -> &InspectionOptions;
    async fn provinces(&self) -> Result<Vec<Province>, SiteError>;
    async fn stations(&self, province: &Province) -> Result<Vec<StationEntry>, SiteError>;
    async fn first_available_day(&self, station_id: u32) -> Result<NextDay, SiteError>;
    /// Horas libres del día `day_label` (texto devuelto por `first_available_day`), en orden.
    /// Siempre hay al menos una.
    async fn day_slots(&self, station_id: u32, day_label: &str) -> Result<Vec<Slot>, SiteError>;
}

/// Implementación HTTP (sin navegador).
#[derive(Debug, Clone)]
pub struct HttpSiteClient {
    base: String,
    user_agent: String,
    request_gap: Duration,
    retry_delays: Vec<Duration>,
}

impl Default for HttpSiteClient {
    fn default() -> Self {
        Self::with_base_url(SITE_BASE_URL)
    }
}

impl HttpSiteClient {
    pub fn with_base_url(base: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            user_agent: format!("NotVEIASA/{} (uso personal)", env!("CARGO_PKG_VERSION")),
            request_gap: REQUEST_GAP,
            retry_delays: RETRY_DELAYS.to_vec(),
        }
    }

    /// Sin pausas ni esperas entre reintentos (solo para tests).
    pub fn without_delays(mut self) -> Self {
        self.request_gap = Duration::ZERO;
        self.retry_delays = vec![Duration::ZERO; RETRY_DELAYS.len()];
        self
    }

    /// Para las reservas, que hace una persona paso a paso.
    pub fn for_booking(mut self) -> Self {
        self.request_gap = self.request_gap.min(BOOKING_GAP);
        self
    }

    pub(crate) fn transport(&self) -> Result<Transport, SiteError> {
        let builder = reqwest::Client::builder();
        // El verificador de certificados del sistema necesita en Android una inicialización propia.
        #[cfg(target_os = "android")]
        let builder = builder.tls_certs_only(
            webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|der| reqwest::Certificate::from_der(der).ok()),
        );
        let http = builder
            .cookie_store(true) // almacén nuevo por sesión
            .user_agent(self.user_agent.clone())
            .timeout(REQUEST_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|e| SiteError::Network(format!("no se pudo preparar el cliente HTTP: {e}")))?;
        Ok(Transport {
            http,
            base: self.base.clone(),
            gap: self.request_gap,
            retry_delays: self.retry_delays.clone(),
            last_request: Mutex::new(None),
        })
    }
}

/// Respuesta ya descargada.
pub(crate) struct Page {
    url: Url,
    pub(crate) body: String,
}

/// Cliente HTTP de una sesión: cookies propias, pausa entre peticiones y reintentos.
pub(crate) struct Transport {
    pub(crate) http: reqwest::Client,
    base: String,
    gap: Duration,
    retry_delays: Vec<Duration>,
    last_request: Mutex<Option<Instant>>,
}

impl Transport {
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    async fn pace(&self) {
        let mut last = self.last_request.lock().await;
        if let Some(previous) = *last {
            let elapsed = previous.elapsed();
            if elapsed < self.gap {
                tokio::time::sleep(self.gap - elapsed).await;
            }
        }
        *last = Some(Instant::now());
    }

    /// Envía la petición que construye `make`, con hasta 2 reintentos ante errores de red o 5xx.
    pub(crate) async fn fetch(&self, step: &'static str, make: impl Fn() -> RequestBuilder) -> Result<Page, SiteError> {
        let mut attempt = 0;
        loop {
            self.pace().await;
            match self.fetch_once(step, make()).await {
                Err(e) if e.retryable() && attempt < self.retry_delays.len() => {
                    tracing::warn!("{step}: {e}. Reintento {} de {}", attempt + 1, self.retry_delays.len());
                    tokio::time::sleep(self.retry_delays[attempt]).await;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    /// Como [`Self::fetch`], pero sin reintentos: para lo que no se debe enviar dos veces.
    pub(crate) async fn fetch_single(&self, step: &'static str, request: RequestBuilder) -> Result<Page, SiteError> {
        self.pace().await;
        self.fetch_once(step, request).await
    }

    async fn fetch_once(&self, step: &'static str, request: RequestBuilder) -> Result<Page, SiteError> {
        let response = request.send().await.map_err(network_error)?;
        let status = response.status().as_u16();
        let url = response.url().clone();
        match status {
            200..=299 => {}
            403 | 429 => return Err(SiteError::Blocked(status)),
            500..=599 => return Err(SiteError::Server(status)),
            _ => {
                let html = response.text().await.unwrap_or_default();
                return Err(SiteError::Structure { step, detail: format!("respuesta HTTP {status} inesperada"), html });
            }
        }
        let body = response.text().await.map_err(network_error)?;
        if parser::has_captcha(&body) {
            return Err(SiteError::Captcha);
        }
        tracing::debug!("{step}: HTTP {status} ({} bytes)", body.len());
        Ok(Page { url, body })
    }
}

fn network_error(e: reqwest::Error) -> SiteError {
    let message = if e.is_timeout() {
        "la web no respondió a tiempo".to_string()
    } else if e.is_connect() {
        "no se pudo conectar con la web (¿hay conexión a Internet?)".to_string()
    } else {
        e.without_url().to_string()
    };
    SiteError::Network(message)
}

/// Traduce una página que no es la esperada al error adecuado.
pub(crate) fn unexpected_page(step: &'static str, body: String, cause: Option<ParseError>) -> SiteError {
    match parser::site_problem(&body) {
        Some(SiteProblem::Captcha) => SiteError::Captcha,
        Some(SiteProblem::GenericError) => SiteError::SessionExpired,
        Some(SiteProblem::HasAppointment) => SiteError::HasAppointment,
        Some(SiteProblem::FormError(message)) | Some(SiteProblem::Notice(message)) => SiteError::Rejected(message),
        None => SiteError::Structure {
            step,
            detail: cause.map_or_else(|| "página no reconocida".to_string(), |c| c.to_string()),
            html: body,
        },
    }
}

/// Codifica un valor para la URL como lo hace el navegador (espacios como `%20`).
fn encode_query_value(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn choice_fields(
    fields: &mut Vec<(String, String)>,
    choice: &InspectionChoice,
    kind_field: &'static str,
    subtype_field: &'static str,
) {
    fields.push((kind_field.into(), choice.kind.clone()));
    if choice.needs_subtype() {
        fields.push((subtype_field.into(), choice.subtype.clone().unwrap_or_default()));
    }
}

impl HttpSiteClient {
    /// Pasos 1 y 2: devuelve la sesión y la página de "Cita propuesta" (que no reserva nada).
    pub(crate) async fn start(&self, request: &SessionRequest) -> Result<(HttpSession, Page), SiteError> {
        if let Some(locator) = &request.locator {
            let (inspection, trailer) = (request.inspection.as_ref(), request.trailer.as_ref());
            return self.start_change(&request.vehicle.plate, locator, inspection, trailer).await;
        }
        let t = self.transport()?;
        let vehicle = &request.vehicle;

        // Paso 1: cookies de sesión, token y campo "aleatorio".
        let page = t.fetch("Paso 1", || t.http.get(t.url("/accesoSolicitudCitaPaso1.do"))).await?;
        let form = parser::parse_paso1_form(&page.body).map_err(|e| unexpected_page("Paso 1", page.body, Some(e)))?;

        // Envío del Paso 1: matrícula + fecha de matriculación o bastidor.
        let (access, date, vin) = match vehicle.id_kind {
            VehicleIdKind::RegistrationDate => (
                "1",
                vehicle.registration_date.map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_default(),
                String::new(),
            ),
            VehicleIdKind::Vin => ("2", String::new(), vehicle.vin_suffix().unwrap_or_default()),
        };
        let fields: Vec<(&str, String)> = vec![
            (TOKEN_FIELD, form.token.clone()),
            ("aleatorio", form.aleatorio.clone()),
            ("matricula", vehicle.plate.clone()),
            ("tipoAcceso", access.to_string()),
            ("fechaMatriculacion", date),
            ("bastidor", vin),
            ("dni", String::new()),
        ];
        let page = t
            .fetch("envío del Paso 1", || t.http.post(t.url("/solicitudCitaPaso1.do")).form(&fields))
            .await?;
        if !page.url.path().ends_with("/accesoSolicitudCitaPaso2.do") {
            return Err(unexpected_page("envío del Paso 1", page.body, None));
        }
        let options =
            parser::parse_inspection_options(&page.body).map_err(|e| unexpected_page("Paso 2", page.body, Some(e)))?;
        if options.plate_is_trailer {
            return Err(SiteError::Rejected(
                "La matrícula indicada es la de un remolque. Escribe la del vehículo que lo arrastra y añade el remolque en su apartado."
                    .into(),
            ));
        }

        let fields = vec![
            (TOKEN_FIELD.to_string(), form.token.clone()),
            ("remolque".into(), "false".into()),
            ("matricula".into(), vehicle.plate.clone()),
        ];
        let session = HttpSession { t, token: form.token, options };
        let page = session.submit_inspection(fields, request.inspection.as_ref(), request.trailer.as_ref()).await?;
        tracing::info!("Sesión abierta con la web para {}", vehicle.plate);
        Ok((session, page))
    }

    /// Como [`Self::start`], para un vehículo que ya tiene cita: entra por «Modificar». La cita se
    /// mantiene mientras no se confirme otra.
    pub(crate) async fn start_change(
        &self,
        plate: &str,
        locator: &str,
        inspection: Option<&InspectionChoice>,
        trailer: Option<&Trailer>,
    ) -> Result<(HttpSession, Page), SiteError> {
        let t = self.transport()?;
        let details = open_details(&t, plate, locator, true).await?;
        let form = parser::parse_form_with(&details.body, "input[onclick^='modificaCita']")
            .map_err(|e| unexpected_page("datos de la cita", details.body, Some(e)))?;
        let page = t.fetch("cambio de la cita", || t.http.post(t.url("/modificaCitaPaso1.do")).form(&form.0)).await?;
        let parsed = parser::parse_inspection_options(&page.body)
            .and_then(|options| Ok((options, parser::parse_form(&page.body, "form[name='citaPaso2Form']")?)));
        let (options, mut form) = parsed.map_err(|e| unexpected_page("cambio de la cita", page.body, Some(e)))?;
        form.remove(&[
            "tipoInspeccionVeh", "idInspeccion", "conjunto", "matriculaRemolque", "tipoInspeccionRem", "idInspeccionRemolque",
        ]);
        let token = form.get(TOKEN_FIELD).unwrap_or_default().to_string();
        let session = HttpSession { t, token, options };
        let page = session.submit_inspection(form.0, inspection, trailer).await?;
        tracing::info!("Sesión abierta con la web para cambiar la cita de {plate}");
        Ok((session, page))
    }
}

/// Datos de la cita, con el botón para modificarla o para anularla.
pub(crate) async fn open_details(t: &Transport, plate: &str, locator: &str, modify: bool) -> Result<Page, SiteError> {
    let page = t.fetch("Paso 1", || t.http.get(t.url("/accesoSolicitudCitaPaso1.do"))).await?;
    let css = if modify { "form#formulario3[name='citaCanceladaForm']" } else { "form#formulario[name='citaCanceladaForm']" };
    let mut form = parser::parse_form(&page.body, css).map_err(|e| unexpected_page("Paso 1", page.body, Some(e)))?;
    if form.get("modificaCita").is_some() != modify {
        return Err(SiteError::Structure { step: "Paso 1", detail: "formularios de cita cambiados".into(), html: String::new() });
    }
    form.set("localizador", locator);
    form.set("matriculaAnulacion", plate);
    t.fetch("datos de la cita", || t.http.post(t.url("/accesoCancelarCita.do")).form(&form.0)).await
}

#[async_trait]
impl SiteClient for HttpSiteClient {
    async fn open_session(&self, request: &SessionRequest) -> Result<Box<dyn SiteSession>, SiteError> {
        Ok(Box::new(self.start(request).await?.0))
    }

    async fn appointment(&self, plate: &str, locator: &str) -> Result<Option<AppointmentDetails>, SiteError> {
        let t = self.transport()?;
        let page = t.fetch("Paso 1", || t.http.get(t.url("/accesoSolicitudCitaPaso1.do"))).await?;
        let form = parser::parse_paso1_form(&page.body).map_err(|e| unexpected_page("Paso 1", page.body, Some(e)))?;
        let fields = [
            (TOKEN_FIELD, form.token.as_str()),
            ("matriculaConsulta", plate),
            ("tipoAcceso", "3"), // 3 = localizador
            ("fechaMatriculacion", ""),
            ("bastidor", ""),
            ("localizador", locator),
            ("dni", ""),
        ];
        let page = t
            .fetch("consulta de la cita", || t.http.post(t.url("/accesoConsultarCita.do")).form(&fields))
            .await?;
        parser::parse_appointment(&page.body).map_err(|e| unexpected_page("consulta de la cita", page.body, Some(e)))
    }
}

pub(crate) struct HttpSession {
    pub(crate) t: Transport,
    pub(crate) token: String,
    pub(crate) options: InspectionOptions,
}

impl HttpSession {
    /// Envío del Paso 2: tipo de inspección (y remolque si lo hay). `fields`: campos ocultos.
    pub(crate) async fn submit_inspection(
        &self,
        mut fields: Vec<(String, String)>,
        inspection: Option<&InspectionChoice>,
        trailer: Option<&Trailer>,
    ) -> Result<Page, SiteError> {
        let inspection = match inspection {
            Some(choice) => choice.clone(),
            None => self
                .options
                .vehicle_types
                .first()
                .map(|o| InspectionChoice { kind: o.value.clone(), kind_label: o.label.clone(), subtype: None, subtype_label: None })
                .unwrap_or_else(InspectionChoice::periodic),
        };
        choice_fields(&mut fields, &inspection, "tipoInspeccionVeh", "idInspeccion");
        if let Some(trailer) = trailer {
            fields.push(("conjunto".into(), "on".into()));
            fields.push(("matriculaRemolque".into(), trailer.plate.clone()));
            choice_fields(&mut fields, &trailer.inspection, "tipoInspeccionRem", "idInspeccionRemolque");
        }
        let page = self
            .t
            .fetch("envío del Paso 2", || self.t.http.post(self.t.url("/solicitudCitaPaso2.do")).form(&fields))
            .await?;
        // La respuesta correcta es la "Cita propuesta".
        match parser::parse_proposal(&page.body) {
            Ok(_) => Ok(page),
            Err(e) => Err(unexpected_page("envío del Paso 2", page.body, Some(e))),
        }
    }

    /// "Cita propuesta" en esa estación y ese día, con sus horas libres.
    pub(crate) async fn day_page(&self, station_id: u32, day_label: &str) -> Result<(Page, parser::Proposal), SiteError> {
        let url = format!(
            "{}?idEstacion={station_id}&dia={}",
            self.t.url("/solicitudCitaPaso3.do"),
            encode_query_value(day_label)
        );
        let page = self.t.fetch("horas del día", || self.t.http.get(&url)).await?;
        let proposal = match parser::parse_proposal(&page.body) {
            Ok(p) => p,
            Err(e) => return Err(unexpected_page("horas del día", page.body, Some(e))),
        };
        if proposal.station_id.is_some_and(|id| id != station_id) {
            return Err(SiteError::Structure {
                step: "horas del día",
                detail: format!("se pidió la estación {station_id} y la web devolvió {}", proposal.station_name),
                html: page.body,
            });
        }
        Ok((page, proposal))
    }

    async fn search(&self, province_id: &str) -> Result<Page, SiteError> {
        let fields: Vec<(&str, String)> = vec![
            (TOKEN_FIELD, self.token.clone()),
            ("nombre", String::new()),
            ("idProvincia", province_id.to_string()),
            ("codigoPostal", String::new()),
        ];
        self.t
            .fetch("lista de estaciones", || self.t.http.post(self.t.url("/accesoSolicitudCitaPaso3.do")).form(&fields))
            .await
    }
}

#[async_trait]
impl SiteSession for HttpSession {
    fn inspection_options(&self) -> &InspectionOptions {
        &self.options
    }

    async fn provinces(&self) -> Result<Vec<Province>, SiteError> {
        let page = self.search("-1").await?;
        parser::parse_provinces(&page.body).map_err(|e| unexpected_page("lista de provincias", page.body, Some(e)))
    }

    async fn stations(&self, province: &Province) -> Result<Vec<StationEntry>, SiteError> {
        let mut page = self.search(&province.id).await?;
        let mut all = Vec::new();
        for _ in 0..MAX_STATION_PAGES {
            let parsed = match parser::parse_station_page(&page.body) {
                Ok(parsed) => parsed,
                Err(e) => return Err(unexpected_page("lista de estaciones", page.body, Some(e))),
            };
            all.extend(parsed.stations);
            let Some(href) = parsed.next_href.filter(|_| parsed.page < parsed.total_pages) else {
                break;
            };
            let mut next = page.url.join(&href).map_err(|e| SiteError::Structure {
                step: "lista de estaciones",
                detail: format!("enlace de página siguiente no válido: {e}"),
                html: String::new(),
            })?;
            // El enlace de la web lleva "//" en la ruta; se normaliza.
            let path = next.path().replace("//", "/");
            next.set_path(&path);
            page = self.t.fetch("lista de estaciones", || self.t.http.get(next.clone())).await?;
        }
        Ok(all)
    }

    async fn first_available_day(&self, station_id: u32) -> Result<NextDay, SiteError> {
        let fields = [("idEstacion", station_id.to_string())];
        let page = self
            .t
            .fetch("primer día disponible", || {
                self.t
                    .http
                    .post(self.t.url("/calcularDiaProximaCita.do"))
                    .header("X-Requested-With", "XMLHttpRequest")
                    .form(&fields)
            })
            .await?;
        if parser::looks_like_html(&page.body) {
            return Err(unexpected_page("primer día disponible", page.body, None));
        }
        parser::parse_next_day(&page.body).map_err(|e| SiteError::Structure {
            step: "primer día disponible",
            detail: e.to_string(),
            html: page.body,
        })
    }

    async fn day_slots(&self, station_id: u32, day_label: &str) -> Result<Vec<Slot>, SiteError> {
        let (_, proposal) = self.day_page(station_id, day_label).await?;
        let mut times = proposal.times;
        times.push(proposal.first_time);
        times.sort();
        times.dedup();
        Ok(times.into_iter().map(|time| Slot { date: proposal.date, time }).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_encoded_like_the_browser() {
        assert_eq!(encode_query_value("martes, 19 enero, 2027"), "martes%2C%2019%20enero%2C%202027");
        assert_eq!(encode_query_value("miércoles"), "mi%C3%A9rcoles");
    }

    #[test]
    fn error_classes() {
        assert_eq!(SiteError::Captcha.class(), ErrorClass::Blocking);
        assert_eq!(SiteError::Blocked(429).class(), ErrorClass::Blocking);
        assert_eq!(SiteError::Rejected("x".into()).class(), ErrorClass::Config);
        assert_eq!(SiteError::Network("x".into()).class(), ErrorClass::Transient);
        assert!(SiteError::Server(503).retryable());
        assert!(!SiteError::Blocked(403).retryable());
    }
}
