//! Configuración del usuario: modelo, normalización, validación y carga/guardado atómico.
//!
//! El fichero `config.json` lo escribe solo la app. Se valida al cargar y al guardar; los
//! errores se devuelven por campo para mostrarlos junto al campo correspondiente en la UI.

use std::io::Write;
use std::path::Path;

use chrono::{NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};

pub const MIN_INTERVAL_MINUTES: u32 = 5;
pub const MAX_INTERVAL_MINUTES: u32 = 24 * 60;
pub const DEFAULT_INTERVAL_MINUTES: u32 = 15;
/// Valor de `tipoInspeccionVeh` / `tipoInspeccionRem` que exige elegir un subtipo.
pub const NON_PERIODIC: &str = "noperiodica";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub vehicle: Vehicle,
    pub inspection: InspectionChoice,
    /// Remolque opcional (inspección de un conjunto vehículo + remolque).
    #[serde(default)]
    pub trailer: Option<Trailer>,
    #[serde(default)]
    pub stations: Vec<StationRef>,
    /// Si se indica, no avisar de citas anteriores a esta fecha.
    #[serde(default)]
    pub start_date: Option<NaiveDate>,
    /// Avisar si hay cita en esta fecha o antes.
    pub deadline: NaiveDate,
    /// Si se indica, solo avisar de citas a estas horas (ambos extremos incluidos).
    #[serde(default)]
    pub slot_hours: Option<HourRange>,
    pub interval_minutes: u32,
    /// Si se indica, solo se consulta dentro de este horario.
    #[serde(default)]
    pub active_hours: Option<HourRange>,
    #[serde(default)]
    pub autostart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VehicleIdKind {
    /// La web pide la fecha de matriculación (`tipoAcceso=1`).
    RegistrationDate,
    /// La web pide los 6 últimos caracteres del bastidor (`tipoAcceso=2`).
    Vin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Vehicle {
    pub plate: String,
    pub id_kind: VehicleIdKind,
    #[serde(default)]
    pub registration_date: Option<NaiveDate>,
    /// Bastidor completo o sus últimos caracteres; a la web se envían los 6 últimos.
    #[serde(default)]
    pub vin: Option<String>,
}

/// Tipo de inspección tal como lo ofrece la web (valor + texto visible).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectionChoice {
    pub kind: String,
    pub kind_label: String,
    #[serde(default)]
    pub subtype: Option<String>,
    #[serde(default)]
    pub subtype_label: Option<String>,
}

impl InspectionChoice {
    pub fn periodic() -> Self {
        Self {
            kind: "periodica".into(),
            kind_label: "Periódica".into(),
            subtype: None,
            subtype_label: None,
        }
    }

    pub fn needs_subtype(&self) -> bool {
        self.kind == NON_PERIODIC
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trailer {
    pub plate: String,
    pub inspection: InspectionChoice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StationRef {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub province: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HourRange {
    #[serde(with = "hhmm")]
    pub from: NaiveTime,
    #[serde(with = "hhmm")]
    pub to: NaiveTime,
}

/// Error de validación asociado a un campo del formulario (`vehicle.plate`, `deadline`…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

impl FieldError {
    pub fn new(field: &str, message: &str) -> Self {
        Self { field: field.into(), message: message.into() }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("No se pudo leer o escribir la configuración: {0}")]
    Io(#[from] std::io::Error),
    #[error("El fichero de configuración está dañado: {0}")]
    Parse(#[from] serde_json::Error),
}

/// Mayúsculas, sin guiones ni espacios sobrantes (`1234-bcd` → `1234BCD`, `h  0000 p` → `H 0000P`).
pub fn normalize_plate(raw: &str) -> String {
    let upper = raw.trim().to_uppercase().replace(['-', '.'], " ");
    let parts: Vec<&str> = upper.split_whitespace().collect();
    // Las antiguas matrículas provinciales de una letra llevan un espacio tras la sigla.
    match parts.as_slice() {
        [prefix, rest @ ..] if prefix.len() == 1 && !rest.is_empty() && prefix.chars().all(|c| c.is_ascii_alphabetic()) => {
            format!("{prefix} {}", rest.concat())
        }
        _ => parts.concat(),
    }
}

fn plate_is_valid(plate: &str, max_len: usize) -> bool {
    let len = plate.chars().count();
    (2..=max_len).contains(&len)
        && plate.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ')
        && plate.chars().any(|c| c.is_ascii_digit())
}

impl Vehicle {
    pub fn normalize(&mut self) {
        self.plate = normalize_plate(&self.plate);
        self.vin = self
            .vin
            .as_deref()
            .map(|v| v.trim().to_uppercase().replace([' ', '-'], ""))
            .filter(|v| !v.is_empty());
    }

    /// Lo que se envía en el campo `bastidor`: los 6 últimos caracteres.
    pub fn vin_suffix(&self) -> Option<String> {
        let vin = self.vin.as_deref()?;
        let chars: Vec<char> = vin.chars().collect();
        let start = chars.len().saturating_sub(6);
        Some(chars[start..].iter().collect())
    }

    pub fn validate(&self, today: NaiveDate) -> Vec<FieldError> {
        let mut errors = Vec::new();
        if !plate_is_valid(&self.plate, 10) {
            errors.push(FieldError::new(
                "vehicle.plate",
                "Matrícula no válida. Escríbela sin guiones, por ejemplo 1234BCD (o H 1234P en las antiguas provinciales).",
            ));
        }
        match self.id_kind {
            VehicleIdKind::RegistrationDate => match self.registration_date {
                None => errors.push(FieldError::new("vehicle.registrationDate", "Indica la fecha de matriculación.")),
                Some(date) if date > today => errors.push(FieldError::new(
                    "vehicle.registrationDate",
                    "La fecha de matriculación no puede ser futura.",
                )),
                Some(_) => {}
            },
            VehicleIdKind::Vin => {
                let ok = self
                    .vin
                    .as_deref()
                    .is_some_and(|v| (1..=17).contains(&v.len()) && v.chars().all(|c| c.is_ascii_alphanumeric()));
                if !ok {
                    errors.push(FieldError::new(
                        "vehicle.vin",
                        "Indica el número de bastidor (completo o sus 6 últimos caracteres), solo letras y números.",
                    ));
                }
            }
        }
        errors
    }

    /// Datos personales que hay que enmascarar en logs.
    pub fn secrets(&self) -> Vec<String> {
        let mut out = vec![self.plate.clone(), self.plate.replace(' ', "")];
        if let Some(vin) = &self.vin {
            out.push(vin.clone());
        }
        if let Some(suffix) = self.vin_suffix() {
            out.push(suffix);
        }
        if let Some(date) = self.registration_date {
            out.push(date.format("%d/%m/%Y").to_string());
        }
        out
    }
}

fn validate_inspection(choice: &InspectionChoice, prefix: &str) -> Vec<FieldError> {
    let mut errors = Vec::new();
    if choice.kind.trim().is_empty() {
        errors.push(FieldError::new(&format!("{prefix}.kind"), "Elige el tipo de inspección."));
    } else if choice.needs_subtype() && choice.subtype.as_deref().is_none_or(|s| s.is_empty() || s == "-1") {
        errors.push(FieldError::new(
            &format!("{prefix}.subtype"),
            "Elige el tipo de inspección no periódica.",
        ));
    }
    errors
}

impl Trailer {
    pub fn validate(&self) -> Vec<FieldError> {
        let mut errors = Vec::new();
        if !plate_is_valid(&self.plate, 9) {
            errors.push(FieldError::new(
                "trailer.plate",
                "Matrícula del remolque no válida (máximo 9 caracteres, sin guiones; por ejemplo R1234BBB).",
            ));
        }
        errors.extend(validate_inspection(&self.inspection, "trailer.inspection"));
        errors
    }
}

impl Config {
    pub fn normalize(&mut self) {
        self.vehicle.normalize();
        if let Some(trailer) = &mut self.trailer {
            trailer.plate = normalize_plate(&trailer.plate).replace(' ', "");
        }
        for choice in std::iter::once(&mut self.inspection).chain(self.trailer.as_mut().map(|t| &mut t.inspection)) {
            if !choice.needs_subtype() {
                choice.subtype = None;
                choice.subtype_label = None;
            }
        }
        let mut seen = std::collections::HashSet::new();
        self.stations.retain(|s| seen.insert(s.id));
    }

    /// Valida toda la configuración. Lista vacía = válida.
    pub fn validate(&self, today: NaiveDate) -> Vec<FieldError> {
        let mut errors = self.vehicle.validate(today);
        errors.extend(validate_inspection(&self.inspection, "inspection"));
        if let Some(trailer) = &self.trailer {
            errors.extend(trailer.validate());
        }
        if self.stations.is_empty() {
            errors.push(FieldError::new("stations", "Selecciona al menos una estación."));
        }
        if self.deadline < today {
            errors.push(FieldError::new("deadline", "La fecha límite ya ha pasado."));
        }
        if self.start_date.is_some_and(|start| start > self.deadline) {
            errors.push(FieldError::new("startDate", "La fecha de inicio no puede ser posterior a la fecha límite."));
        }
        if self.slot_hours.is_some_and(|hours| hours.from >= hours.to) {
            errors.push(FieldError::new("slotHours", "La hora «desde» tiene que ser anterior a la hora «hasta»."));
        }
        if self.interval_minutes < MIN_INTERVAL_MINUTES {
            errors.push(FieldError::new("intervalMinutes", "El intervalo mínimo es de 5 minutos."));
        } else if self.interval_minutes > MAX_INTERVAL_MINUTES {
            errors.push(FieldError::new("intervalMinutes", "El intervalo máximo es de 24 horas (1440 minutos)."));
        }
        if let Some(hours) = self.active_hours {
            if hours.from == hours.to {
                errors.push(FieldError::new(
                    "activeHours",
                    "El horario activo necesita una hora de inicio y otra de fin distintas.",
                ));
            }
        }
        errors
    }

    pub fn secrets(&self) -> Vec<String> {
        let mut out = self.vehicle.secrets();
        if let Some(trailer) = &self.trailer {
            out.push(trailer.plate.clone());
        }
        out
    }
}

/// Carga la configuración. `Ok(None)` si todavía no existe (primera ejecución).
pub fn load(path: &Path) -> Result<Option<Config>, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut config: Config = serde_json::from_str(&text)?;
    config.normalize();
    Ok(Some(config))
}

/// Guarda de forma atómica: escribe un temporal, lo sincroniza a disco y lo renombra.
pub fn save(path: &Path, config: &Config) -> Result<(), ConfigError> {
    let json = serde_json::to_string_pretty(config)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Aparta un fichero de configuración dañado para no perderlo y poder empezar de cero.
pub fn quarantine(path: &Path) -> std::io::Result<std::path::PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let target = path.with_extension(format!("json.danado-{stamp}"));
    std::fs::rename(path, &target)?;
    Ok(target)
}

/// (De)serializa `NaiveTime` como `"HH:MM"`, el formato de `<input type="time">`.
mod hhmm {
    use chrono::NaiveTime;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(time: &NaiveTime, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&time.format("%H:%M").to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<NaiveTime, D::Error> {
        let text = String::deserialize(d)?;
        NaiveTime::parse_from_str(&text, "%H:%M")
            .or_else(|_| NaiveTime::parse_from_str(&text, "%H:%M:%S"))
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap_or_default()
    }

    pub fn sample() -> Config {
        Config {
            vehicle: Vehicle {
                plate: "0000BBB".into(),
                id_kind: VehicleIdKind::Vin,
                registration_date: None,
                vin: Some("VF1AA000000123456".into()),
            },
            inspection: InspectionChoice::periodic(),
            trailer: None,
            stations: vec![StationRef { id: 207, name: "ITV SEVILLA".into(), province: "SEVILLA".into() }],
            start_date: None,
            deadline: date(2027, 1, 31),
            slot_hours: None,
            interval_minutes: 15,
            active_hours: None,
            autostart: false,
        }
    }

    fn fields(errors: &[FieldError]) -> Vec<&str> {
        errors.iter().map(|e| e.field.as_str()).collect()
    }

    #[test]
    fn plates_are_normalized() {
        assert_eq!(normalize_plate(" 1234-bcd "), "1234BCD");
        assert_eq!(normalize_plate("h  0000 p"), "H 0000P");
        assert_eq!(normalize_plate("GR-0000-KF"), "GR0000KF");
    }

    #[test]
    fn vin_suffix_takes_last_six() {
        let mut config = sample();
        config.normalize();
        assert_eq!(config.vehicle.vin_suffix().as_deref(), Some("123456"));
        config.vehicle.vin = Some("12ab".into());
        assert_eq!(config.vehicle.vin_suffix().as_deref(), Some("12ab"));
    }

    #[test]
    fn valid_sample_has_no_errors() {
        assert!(sample().validate(date(2026, 12, 18)).is_empty());
    }

    #[test]
    fn reports_each_invalid_field() {
        let mut config = sample();
        config.vehicle.plate = "??".into();
        config.vehicle.vin = None;
        config.stations.clear();
        config.deadline = date(2026, 12, 1);
        config.interval_minutes = 4;
        config.inspection = InspectionChoice { kind: NON_PERIODIC.into(), kind_label: "No periódica".into(), subtype: None, subtype_label: None };
        config.active_hours = Some(HourRange { from: NaiveTime::MIN, to: NaiveTime::MIN });
        let errors = config.validate(date(2026, 12, 18));
        assert_eq!(
            fields(&errors),
            vec!["vehicle.plate", "vehicle.vin", "inspection.subtype", "stations", "deadline", "intervalMinutes", "activeHours"]
        );
    }

    #[test]
    fn start_date_and_slot_hours_are_validated() {
        let hour = |h| NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default();
        let today = date(2026, 12, 18);
        let mut config = sample();
        config.start_date = Some(config.deadline);
        config.slot_hours = Some(HourRange { from: hour(9), to: hour(13) });
        assert!(config.validate(today).is_empty());
        config.start_date = Some(date(2027, 2, 1));
        config.slot_hours = Some(HourRange { from: hour(13), to: hour(9) });
        assert_eq!(fields(&config.validate(today)), vec!["startDate", "slotHours"]);
    }

    #[test]
    fn configs_from_older_versions_still_load() {
        let mut json = serde_json::to_value(sample()).unwrap_or_default();
        if let Some(object) = json.as_object_mut() {
            object.remove("startDate");
            object.remove("slotHours");
        }
        assert_eq!(serde_json::from_value::<Config>(json).ok(), Some(sample()));
    }

    #[test]
    fn registration_date_is_required_and_not_future() {
        let mut config = sample();
        config.vehicle.id_kind = VehicleIdKind::RegistrationDate;
        assert_eq!(fields(&config.validate(date(2026, 12, 18))), vec!["vehicle.registrationDate"]);
        config.vehicle.registration_date = Some(date(2030, 1, 1));
        assert_eq!(fields(&config.validate(date(2026, 12, 18))), vec!["vehicle.registrationDate"]);
        config.vehicle.registration_date = Some(date(2019, 5, 2));
        assert!(config.validate(date(2026, 12, 18)).is_empty());
    }

    #[test]
    fn trailer_is_validated() {
        let mut config = sample();
        config.trailer = Some(Trailer { plate: "R-1234-BBBBB".into(), inspection: InspectionChoice::periodic() });
        config.normalize();
        assert_eq!(fields(&config.validate(date(2026, 12, 18))), vec!["trailer.plate"]);
        config.trailer = Some(Trailer { plate: "r1234bbb".into(), inspection: InspectionChoice::periodic() });
        config.normalize();
        assert!(config.validate(date(2026, 12, 18)).is_empty());
        assert_eq!(config.trailer.as_ref().map(|t| t.plate.as_str()), Some("R1234BBB"));
    }

    #[test]
    fn save_and_load_roundtrip_is_atomic() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let path = dir.path().join("config.json");
        assert!(matches!(load(&path), Ok(None)));
        let mut config = sample();
        config.active_hours = Some(HourRange {
            from: NaiveTime::from_hms_opt(7, 30, 0).unwrap_or_default(),
            to: NaiveTime::from_hms_opt(22, 0, 0).unwrap_or_default(),
        });
        save(&path, &config).unwrap_or_else(|e| panic!("save: {e}"));
        assert!(!path.with_extension("json.tmp").exists());
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(text.contains("\"from\": \"07:30\""));
        let loaded = load(&path).ok().flatten();
        assert_eq!(loaded, Some(config));
    }

    #[test]
    fn corrupt_file_is_reported() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir: {e}"));
        let path = dir.path().join("config.json");
        std::fs::write(&path, "{ esto no es json").unwrap_or_default();
        assert!(matches!(load(&path), Err(ConfigError::Parse(_))));
        let moved = quarantine(&path).unwrap_or_else(|e| panic!("quarantine: {e}"));
        assert!(moved.exists() && !path.exists());
    }
}
