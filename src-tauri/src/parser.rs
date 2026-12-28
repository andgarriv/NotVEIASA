//! Extracción de datos del HTML de itvcita.com. Solo funciones puras (sin red).
//!
//! La estructura de cada página está documentada en `docs/flujo.md` y cubierta por los tests de
//! `tests/parser.rs` con páginas reales anonimizadas (`tests/fixtures/`).

use chrono::{DateTime, NaiveDate, NaiveTime};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};

/// Nombre del campo oculto con el token de Struts que hay que reenviar en cada formulario.
pub const TOKEN_FIELD: &str = "org.apache.struts.taglib.html.TOKEN";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("no se encontró {0}")]
    Missing(&'static str),
    #[error("valor inesperado en {what}: «{value}»")]
    Invalid { what: &'static str, value: String },
    #[error("selector CSS inválido: {0}")]
    Selector(&'static str),
}

/// Campos ocultos del formulario del Paso 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paso1Form {
    pub token: String,
    pub aleatorio: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub value: String,
    pub label: String,
}

/// Opciones del Paso 2 (tipo de inspección del vehículo y del remolque).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectionOptions {
    pub vehicle_types: Vec<SelectOption>,
    pub vehicle_non_periodic: Vec<SelectOption>,
    pub trailer_types: Vec<SelectOption>,
    pub trailer_non_periodic: Vec<SelectOption>,
    /// La matrícula del Paso 1 es de un remolque (`remolque=true`): flujo no soportado.
    #[serde(default)]
    pub plate_is_trailer: bool,
}

/// Página de "Cita propuesta": estación, día y horas libres.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub station_name: String,
    pub station_id: Option<u32>,
    pub date: NaiveDate,
    pub first_time: NaiveTime,
    pub times: Vec<NaiveTime>,
    pub vehicle_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StationEntry {
    pub id: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationPage {
    pub stations: Vec<StationEntry>,
    pub page: u32,
    pub total_pages: u32,
    /// Enlace (relativo) a la página siguiente, si la hay.
    pub next_href: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Province {
    pub id: String,
    pub name: String,
}

/// Respuesta de `calcularDiaProximaCita.do`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextDay {
    /// `label` es el texto tal cual (`martes, 19 enero, 2027`): se reenvía en `dia=` para pedir la hora.
    Available { date: NaiveDate, label: String },
    NoneAvailable,
}

/// Situaciones que la web comunica con una página propia en lugar de la esperada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteProblem {
    /// reCAPTCHA, hCaptcha, Turnstile u otra comprobación anti-bots (no el CAPTCHA de confirmar la cita).
    Captcha,
    /// "Se ha producido un error": normalmente sesión caducada o pasos fuera de orden.
    GenericError,
    /// Errores de validación de un formulario (`div.mensaje.error li`).
    FormError(String),
    /// El vehículo ya tiene cita: la web solo deja modificarla o anularla con su localizador.
    HasAppointment,
    /// Página "Notificación" con un aviso (`div.mensaje.aviso`), p. ej. vehículo no registrado.
    Notice(String),
}

fn sel(css: &'static str) -> Result<Selector, ParseError> {
    Selector::parse(css).map_err(|_| ParseError::Selector(css))
}

/// Texto de un elemento con los espacios colapsados.
fn text_of(el: ElementRef<'_>) -> String {
    clean(&el.text().collect::<String>())
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr(doc: &Html, css: &'static str, name: &str) -> Result<Option<String>, ParseError> {
    let selector = sel(css)?;
    Ok(doc.select(&selector).next().and_then(|el| el.value().attr(name)).map(str::to_string))
}

fn options(doc: &Html, css: &'static str, skip_placeholder: bool) -> Result<Vec<SelectOption>, ParseError> {
    let selector = sel(css)?;
    Ok(doc
        .select(&selector)
        .map(|opt| SelectOption {
            value: opt.value().attr("value").unwrap_or_default().trim().to_string(),
            label: text_of(opt),
        })
        .filter(|o| !(skip_placeholder && o.value == "-1"))
        .collect())
}

/// ¿Parece HTML? (las respuestas de `calcularDiaProximaCita.do` son texto plano).
pub fn looks_like_html(body: &str) -> bool {
    let start = body.trim_start();
    start.starts_with('<') || body.contains("<html") || body.contains("<HTML")
}

/// ¿Hay un CAPTCHA o comprobación anti-bots? No cuenta el CAPTCHA matemático de la página de
/// confirmación de cita (`jcaptchaResponse`), que es normal y lo resuelve la persona.
pub fn has_captcha(html: &str) -> bool {
    const CAPTCHA_MARKERS: [&str; 6] = [
        "g-recaptcha",
        "www.google.com/recaptcha",
        "h-captcha",
        "hcaptcha.com",
        "cf-turnstile",
        "challenges.cloudflare.com",
    ];
    let lower = html.to_lowercase();
    CAPTCHA_MARKERS.iter().any(|m| lower.contains(m))
}

/// Detecta las páginas de error, aviso o comprobación anti-bots. `None` si no hay ninguna.
pub fn site_problem(html: &str) -> Option<SiteProblem> {
    if has_captcha(html) {
        return Some(SiteProblem::Captcha);
    }
    let doc = Html::parse_document(html);

    let headings: Vec<String> = sel("h2").map(|s| doc.select(&s).map(text_of).collect()).unwrap_or_default();
    if headings.iter().any(|h| h.contains("Se ha producido un error")) {
        return Some(SiteProblem::GenericError);
    }

    if let Ok(s) = sel("p.mensaje") {
        if doc.select(&s).any(|p| text_of(p).starts_with("Existe una cita para la matrícula")) {
            return Some(SiteProblem::HasAppointment);
        }
    }

    if let Ok(s) = sel("div.mensaje.aviso") {
        let notices: Vec<String> = doc.select(&s).map(text_of).filter(|t| !t.is_empty()).collect();
        if !notices.is_empty() {
            return Some(SiteProblem::Notice(dedup_join(notices)));
        }
    }

    if let Ok(s) = sel("div.mensaje.error li") {
        let errors: Vec<String> = doc.select(&s).map(text_of).filter(|t| !t.is_empty()).collect();
        if !errors.is_empty() {
            return Some(SiteProblem::FormError(dedup_join(errors)));
        }
    }

    // Avisos sin clase propia, p. ej. "La caducidad o plazo de validez de la inspección es muy posterior…".
    if let Ok(s) = sel("div.mensaje li") {
        let notices: Vec<String> = doc.select(&s).map(text_of).filter(|t| !t.is_empty()).collect();
        if !notices.is_empty() {
            return Some(SiteProblem::Notice(dedup_join(notices)));
        }
    }
    None
}

fn dedup_join(mut messages: Vec<String>) -> String {
    let mut seen = std::collections::HashSet::new();
    messages.retain(|m| seen.insert(m.clone()));
    messages.join(" ")
}

/// Paso 1: token de sesión y campo `aleatorio`.
pub fn parse_paso1_form(html: &str) -> Result<Paso1Form, ParseError> {
    let doc = Html::parse_document(html);
    let token = attr(
        &doc,
        "form[name='citaPaso1Form'] input[name='org.apache.struts.taglib.html.TOKEN']",
        "value",
    )?
    .filter(|t| !t.is_empty())
    .ok_or(ParseError::Missing("el token del formulario del Paso 1"))?;
    let aleatorio = attr(&doc, "form[name='citaPaso1Form'] input[name='aleatorio']", "value")?
        .ok_or(ParseError::Missing("el campo «aleatorio» del Paso 1"))?;
    Ok(Paso1Form { token, aleatorio })
}

/// Paso 2: tipos de inspección del vehículo y del remolque.
pub fn parse_inspection_options(html: &str) -> Result<InspectionOptions, ParseError> {
    let doc = Html::parse_document(html);
    let vehicle_types = options(&doc, "select#tipoInspeccionVeh option", true)?;
    if vehicle_types.is_empty() {
        return Err(ParseError::Missing("el desplegable de tipo de inspección (Paso 2)"));
    }
    Ok(InspectionOptions {
        vehicle_types,
        vehicle_non_periodic: options(&doc, "select#idInspeccion option", true)?,
        trailer_types: options(&doc, "select#tipoInspeccionRem option", true)?,
        trailer_non_periodic: options(&doc, "select#idInspeccionRemolque option", true)?,
        plate_is_trailer: attr(&doc, "input#remolque", "value")?.is_some_and(|v| v == "true"),
    })
}

/// Página de "Cita propuesta" (respuesta del Paso 2 y del enlace "seleccionar" de una estación).
pub fn parse_proposal(html: &str) -> Result<Proposal, ParseError> {
    let doc = Html::parse_document(html);
    let field = |name: &'static str, css: &'static str| -> Result<String, ParseError> {
        attr(&doc, css, "value")?.map(|v| clean(&v)).ok_or(ParseError::Missing(name))
    };
    let station_name = field("la estación propuesta", "form[name='citaPaso4Form'] input[name='estacion']")?;
    let day_label = field("la fecha propuesta", "form[name='citaPaso4Form'] input[name='fechaCita']")?;
    let time_label = field("la hora propuesta", "form[name='citaPaso4Form'] input[name='horaCita']")?;
    let station_id = attr(&doc, "form[name='citaPaso4Form'] input[name='idEstacion']", "value")?
        .and_then(|v| v.trim().parse::<u32>().ok());
    let vehicle_type = attr(&doc, "form[name='citaPaso4Form'] input[name='nombreVehiculo']", "value")?
        .map(|v| clean(&v))
        .unwrap_or_default();

    let date = match parse_spanish_date(&day_label) {
        Some(date) => date,
        None => attr(&doc, "form[name='citaPaso4Form'] input[name='fecha']", "value")?
            .and_then(|ms| date_from_epoch_ms(&ms))
            .ok_or(ParseError::Invalid { what: "la fecha propuesta", value: day_label.clone() })?,
    };
    let first_time = parse_hhmm(&time_label)
        .ok_or(ParseError::Invalid { what: "la hora propuesta", value: time_label.clone() })?;
    let times = options(&doc, "form[name='citaPaso4Form'] select[name='horasCita'] option", true)?
        .iter()
        .filter_map(|o| parse_hhmm(&o.label))
        .collect();

    Ok(Proposal { station_name, station_id, date, first_time, times, vehicle_type })
}

/// Datos de una cita ya reservada (página "Consulta de Citas").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppointmentDetails {
    pub station: String,
    pub date: NaiveDate,
    pub time: NaiveTime,
}

/// `None` = la web no tiene ninguna cita con esos datos (p. ej. porque se ha anulado).
pub fn parse_appointment(html: &str) -> Result<Option<AppointmentDetails>, ParseError> {
    let doc = Html::parse_document(html);
    if doc.select(&sel("div.mensaje")?).any(|m| text_of(m).starts_with("No existen citas")) {
        return Ok(None);
    }
    let (rows, header, cell) = (sel("table.propuesta tr")?, sel("th")?, sel("td")?);
    let value = |title: &'static str| {
        doc.select(&rows)
            .find(|row| row.select(&header).any(|th| text_of(th).starts_with(title)))
            .and_then(|row| row.select(&cell).next())
            .map(text_of)
            .ok_or(ParseError::Missing(title))
    };
    let (station, day, time) = (value("Estación elegida")?, value("Fecha elegida")?, value("Hora elegida")?);
    Ok(Some(AppointmentDetails {
        station,
        date: parse_spanish_date(&day).ok_or(ParseError::Invalid { what: "la fecha de la cita", value: day })?,
        time: parse_hhmm(&time).ok_or(ParseError::Invalid { what: "la hora de la cita", value: time })?,
    }))
}

/// Campos de un formulario tal como los enviaría el navegador.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FormFields(pub Vec<(String, String)>);

impl FormFields {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }

    pub fn set(&mut self, name: &str, value: &str) {
        self.remove(&[name]);
        self.0.push((name.into(), value.into()));
    }

    pub fn remove(&mut self, names: &[&str]) {
        self.0.retain(|(name, _)| !names.contains(&name.as_str()));
    }
}

fn read_fields(form: ElementRef<'_>) -> Result<FormFields, ParseError> {
    let (controls, option) = (sel("input, select, textarea")?, sel("option")?);
    let mut fields = Vec::new();
    for control in form.select(&controls) {
        let attr = |name| control.value().attr(name);
        let Some(name) = attr("name").filter(|_| attr("disabled").is_none()) else { continue };
        let value = match control.value().name() {
            "select" => {
                let options: Vec<_> = control.select(&option).collect();
                let chosen = options.iter().find(|o| o.value().attr("selected").is_some()).or(options.first());
                let Some(chosen) = chosen else { continue };
                chosen.value().attr("value").map_or_else(|| text_of(*chosen), str::to_string)
            }
            "textarea" => control.text().collect(),
            _ => match attr("type").unwrap_or("text").to_lowercase().as_str() {
                "button" | "submit" | "reset" | "image" | "file" => continue,
                "checkbox" | "radio" if attr("checked").is_none() => continue,
                "checkbox" | "radio" => attr("value").unwrap_or("on").to_string(),
                _ => attr("value").unwrap_or_default().to_string(),
            },
        };
        fields.push((name.to_string(), value));
    }
    Ok(FormFields(fields))
}

/// Campos del formulario que indica `css`.
pub fn parse_form(html: &str, css: &'static str) -> Result<FormFields, ParseError> {
    let doc = Html::parse_document(html);
    let form = doc.select(&sel(css)?).next().ok_or(ParseError::Missing(css))?;
    read_fields(form)
}

/// Campos del formulario que contiene el botón `css`.
pub fn parse_form_with(html: &str, css: &'static str) -> Result<FormFields, ParseError> {
    let doc = Html::parse_document(html);
    let button = doc.select(&sel(css)?).next().ok_or(ParseError::Missing(css))?;
    let form = button.ancestors().filter_map(ElementRef::wrap).find(|el| el.value().name() == "form");
    read_fields(form.ok_or(ParseError::Missing("el formulario del botón"))?)
}

/// Valor del desplegable de horas para la hora visible `time` (no coinciden, ver `docs/flujo.md`).
pub fn hour_value(html: &str, time: NaiveTime) -> Option<String> {
    let doc = Html::parse_document(html);
    let hours = options(&doc, "form[name='citaPaso4Form'] select[name='horasCita'] option", true).ok()?;
    hours.into_iter().find(|o| parse_hhmm(&o.label) == Some(time)).map(|o| o.value)
}

/// Localizador de la cita recién confirmada. La web lo enseña en una casilla de solo lectura.
pub fn parse_locator(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let code = attr(&doc, ".localizador input[readonly]", "value").ok()??.trim().to_string();
    (code.len() == 4 && code.chars().all(|c| c.is_ascii_alphanumeric())).then_some(code)
}

/// Lista de estaciones (una página del listado paginado).
pub fn parse_station_page(html: &str) -> Result<StationPage, ParseError> {
    let doc = Html::parse_document(html);
    let table = sel("table#estacion")?;
    if doc.select(&table).next().is_none() {
        return Err(ParseError::Missing("la tabla de estaciones"));
    }
    let rows = sel("table#estacion tbody tr")?;
    let cells = sel("td")?;
    let calc = sel("input[name='calcular']")?;
    let mut stations = Vec::new();
    for row in doc.select(&rows) {
        let Some(name_cell) = row.select(&cells).next() else { continue };
        let Some(onclick) = row.select(&calc).next().and_then(|i| i.value().attr("onclick")) else {
            continue; // fila sin botón "calcular" (p. ej. mensaje de lista vacía)
        };
        let id = id_in_call(onclick, "calcularDiaProximaCitaEstacion(")
            .ok_or(ParseError::Invalid { what: "el identificador de estación", value: onclick.to_string() })?;
        stations.push(StationEntry { id, name: text_of(name_cell) });
    }

    let nav = sel("div.nav_listado")?;
    let (page, total_pages) = doc
        .select(&nav)
        .next()
        .and_then(|n| page_of(&text_of(n)))
        .unwrap_or((1, 1));
    let next_href = attr(&doc, "div.nav_listado a.siguiente", "href")?;
    Ok(StationPage { stations, page, total_pages, next_href })
}

/// Provincias del buscador de estaciones (sin la opción "Todas").
pub fn parse_provinces(html: &str) -> Result<Vec<Province>, ParseError> {
    let doc = Html::parse_document(html);
    let provinces: Vec<Province> = options(&doc, "select[name='idProvincia'] option", true)?
        .into_iter()
        .map(|o| Province { id: o.value, name: o.label })
        .collect();
    if provinces.is_empty() {
        return Err(ParseError::Missing("el desplegable de provincias"));
    }
    Ok(provinces)
}

/// Respuesta de `calcularDiaProximaCita.do`: `martes, 19 enero, 2027` o `No hay disponibles.`
pub fn parse_next_day(body: &str) -> Result<NextDay, ParseError> {
    // La web hace lo mismo en su JS antes de usar la respuesta.
    let text = clean(&body.replace("null", ""));
    if text.to_lowercase().contains("no hay disponibles") {
        return Ok(NextDay::NoneAvailable);
    }
    let date = parse_spanish_date(&text)
        .ok_or_else(|| ParseError::Invalid { what: "la respuesta del primer día disponible", value: truncate(&text, 120) })?;
    Ok(NextDay::Available { date, label: text })
}

fn truncate(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

/// `miércoles, 27 enero, 2027` → 2027-01-27. Ignora el día de la semana y los signos.
pub fn parse_spanish_date(text: &str) -> Option<NaiveDate> {
    const MONTHS: [&str; 12] = [
        "enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre",
        "noviembre", "diciembre",
    ];
    let mut day = None;
    let mut month = None;
    let mut year = None;
    for token in text.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|t| !t.is_empty()) {
        let lower = token.to_lowercase();
        if let Some(i) = MONTHS.iter().position(|m| *m == lower) {
            month = Some(i as u32 + 1);
        } else if lower == "setiembre" {
            month = Some(9);
        } else if let Ok(n) = lower.parse::<u32>() {
            if lower.len() == 4 {
                year = Some(n as i32);
            } else if day.is_none() && (1..=31).contains(&n) {
                day = Some(n);
            }
        }
    }
    NaiveDate::from_ymd_opt(year?, month?, day?)
}

/// `07:59` → 07:59.
pub fn parse_hhmm(text: &str) -> Option<NaiveTime> {
    let t = text.trim();
    NaiveTime::parse_from_str(t, "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(t, "%H:%M:%S"))
        .ok()
}

/// Campo `fecha` de la propuesta: milisegundos epoch de las 00:00 hora peninsular de ese día.
/// Se suman 12 h para obtener el día correcto sea cual sea el desfase horario.
fn date_from_epoch_ms(ms: &str) -> Option<NaiveDate> {
    let ms: i64 = ms.trim().parse().ok()?;
    let dt = DateTime::from_timestamp_millis(ms.checked_add(12 * 3600 * 1000)?)?;
    Some(dt.date_naive())
}

/// Número entre paréntesis tras `prefix`: `calcularDiaProximaCitaEstacion(207)` → 207.
fn id_in_call(code: &str, prefix: &str) -> Option<u32> {
    let start = code.find(prefix)? + prefix.len();
    let rest = &code[start..];
    let end = rest.find(')')?;
    rest[..end].trim().parse().ok()
}

/// `Siguiente Página 1 de 2` → (1, 2).
fn page_of(text: &str) -> Option<(u32, u32)> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    tokens.windows(3).find_map(|w| match w {
        [a, "de", b] => Some((a.parse().ok()?, b.parse().ok()?)),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spanish_dates() {
        assert_eq!(parse_spanish_date("miércoles, 27 enero, 2027"), NaiveDate::from_ymd_opt(2027, 1, 27));
        assert_eq!(parse_spanish_date("Martes, 7 Septiembre, 2027"), NaiveDate::from_ymd_opt(2027, 9, 7));
        assert_eq!(parse_spanish_date("lunes, 31 febrero, 2027"), None);
        assert_eq!(parse_spanish_date("No hay disponibles."), None);
    }

    #[test]
    fn epoch_ms_is_local_midnight() {
        assert_eq!(date_from_epoch_ms("1801004400000"), NaiveDate::from_ymd_opt(2027, 1, 27));
        assert_eq!(date_from_epoch_ms("1800313200000"), NaiveDate::from_ymd_opt(2027, 1, 19));
    }

    #[test]
    fn helpers() {
        assert_eq!(id_in_call("calcularDiaProximaCitaEstacion(207)", "calcularDiaProximaCitaEstacion("), Some(207));
        assert_eq!(page_of("Siguiente Página 1 de 2"), Some((1, 2)));
        assert_eq!(page_of("sin paginación"), None);
        assert_eq!(parse_hhmm(" 07:59 "), NaiveTime::from_hms_opt(7, 59, 0));
    }

    #[test]
    fn next_day_handles_null_and_none() {
        assert_eq!(parse_next_day("No hay disponibles."), Ok(NextDay::NoneAvailable));
        assert_eq!(
            parse_next_day("martes, 19 enero, 2027null"),
            Ok(NextDay::Available {
                date: NaiveDate::from_ymd_opt(2027, 1, 19).unwrap_or_default(),
                label: "martes, 19 enero, 2027".into()
            })
        );
        assert!(parse_next_day("<html>").is_err());
    }
}
