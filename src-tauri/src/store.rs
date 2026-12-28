//! Estado persistente en SQLite (`state.db`): resultados por estación, avisos enviados,
//! el aviso vigente de cada estación (para no repetir) y pequeños valores clave-valor.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Local, NaiveDate, NaiveTime};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::client::Slot;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Error de la base de datos de estado: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("La base de datos de estado está bloqueada por un error anterior")]
    Poisoned,
}

/// Resultado de la última comprobación de una estación.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    /// Hay un primer día disponible.
    Available,
    /// La web responde "No hay disponibles".
    NoAvailability,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StationResult {
    pub station_id: u32,
    pub station_name: String,
    pub first_date: Option<NaiveDate>,
    /// Solo se consulta cuando la fecha cumple el límite (ahorra peticiones).
    pub first_time: Option<NaiveTime>,
    pub meets_deadline: bool,
    pub checked_at: DateTime<Local>,
    pub outcome: Outcome,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRecord {
    pub station_id: u32,
    pub station_name: String,
    pub slot_date: NaiveDate,
    pub slot_time: NaiveTime,
    pub sent_at: DateTime<Local>,
}

pub mod keys {
    /// "1" si el usuario quiere el vigilante en marcha (se recuerda entre arranques).
    pub const WATCHER_ENABLED: &str = "watcher_enabled";
    /// Lo que el vigilante recuerda entre arranques, en JSON.
    pub const WATCHER_MEMORY: &str = "watcher_memory";
    /// "1" cuando ya se avisó de que la app sigue en la bandeja al cerrar la ventana.
    pub const TRAY_NOTICE_SHOWN: &str = "tray_notice_shown";
    /// Catálogo de la web (tipos de inspección y estaciones) en JSON.
    pub const SITE_CATALOG: &str = "site_catalog";
    /// Cita ya reservada, en JSON (vacío = ninguna).
    pub const APPOINTMENT: &str = "appointment";
}

pub struct Store {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS station_status (
    station_id    INTEGER PRIMARY KEY,
    station_name  TEXT NOT NULL,
    first_date    TEXT,
    first_time    TEXT,
    meets_deadline INTEGER NOT NULL DEFAULT 0,
    checked_at    TEXT NOT NULL,
    outcome       TEXT NOT NULL,
    message       TEXT
);
CREATE TABLE IF NOT EXISTS alerts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    station_id   INTEGER NOT NULL,
    station_name TEXT NOT NULL,
    slot_date    TEXT NOT NULL,
    slot_time    TEXT NOT NULL,
    sent_at      TEXT NOT NULL,
    UNIQUE (station_id, slot_date, slot_time)
);
CREATE TABLE IF NOT EXISTS current_alerts (
    station_id INTEGER PRIMARY KEY,
    slot_date  TEXT NOT NULL,
    slot_time  TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS kv (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

fn outcome_to_str(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Available => "available",
        Outcome::NoAvailability => "none",
        Outcome::Error => "error",
    }
}

fn outcome_from_str(text: &str) -> Outcome {
    match text {
        "available" => Outcome::Available,
        "none" => Outcome::NoAvailability,
        _ => Outcome::Error,
    }
}

fn time_to_str(time: NaiveTime) -> String {
    time.format("%H:%M").to_string()
}

fn parse_time(text: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(text, "%H:%M").ok()
}

fn parse_date(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
}

fn parse_datetime(text: &str) -> DateTime<Local> {
    DateTime::parse_from_rfc3339(text).map(|d| d.with_timezone(&Local)).unwrap_or_else(|_| Local::now())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>, StoreError> {
        self.conn.lock().map_err(|_| StoreError::Poisoned)
    }

    pub fn upsert_station_result(&self, r: &StationResult) -> Result<(), StoreError> {
        self.conn()?.execute(
            "INSERT INTO station_status (station_id, station_name, first_date, first_time, meets_deadline, checked_at, outcome, message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(station_id) DO UPDATE SET station_name = ?2, first_date = ?3, first_time = ?4,
                 meets_deadline = ?5, checked_at = ?6, outcome = ?7, message = ?8",
            params![
                r.station_id,
                r.station_name,
                r.first_date.map(|d| d.to_string()),
                r.first_time.map(time_to_str),
                r.meets_deadline,
                r.checked_at.to_rfc3339(),
                outcome_to_str(r.outcome),
                r.message,
            ],
        )?;
        Ok(())
    }

    pub fn station_results(&self) -> Result<Vec<StationResult>, StoreError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT station_id, station_name, first_date, first_time, meets_deadline, checked_at, outcome, message
             FROM station_status ORDER BY station_name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StationResult {
                station_id: row.get(0)?,
                station_name: row.get(1)?,
                first_date: row.get::<_, Option<String>>(2)?.as_deref().and_then(parse_date),
                first_time: row.get::<_, Option<String>>(3)?.as_deref().and_then(parse_time),
                meets_deadline: row.get(4)?,
                checked_at: parse_datetime(&row.get::<_, String>(5)?),
                outcome: outcome_from_str(&row.get::<_, String>(6)?),
                message: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Olvida las estaciones que ya no están seleccionadas.
    pub fn retain_stations(&self, ids: &[u32]) -> Result<(), StoreError> {
        let conn = self.conn()?;
        let list = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        conn.execute(&format!("DELETE FROM station_status WHERE station_id NOT IN ({list})"), [])?;
        conn.execute(&format!("DELETE FROM current_alerts WHERE station_id NOT IN ({list})"), [])?;
        Ok(())
    }

    pub fn alert_exists(&self, station_id: u32, slot: Slot) -> Result<bool, StoreError> {
        let found: Option<i64> = self
            .conn()?
            .query_row(
                "SELECT 1 FROM alerts WHERE station_id = ?1 AND slot_date = ?2 AND slot_time = ?3",
                params![station_id, slot.date.to_string(), time_to_str(slot.time)],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn record_alert(&self, alert: &AlertRecord) -> Result<(), StoreError> {
        self.conn()?.execute(
            "INSERT OR IGNORE INTO alerts (station_id, station_name, slot_date, slot_time, sent_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                alert.station_id,
                alert.station_name,
                alert.slot_date.to_string(),
                time_to_str(alert.slot_time),
                alert.sent_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn recent_alerts(&self, limit: u32) -> Result<Vec<AlertRecord>, StoreError> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT station_id, station_name, slot_date, slot_time, sent_at FROM alerts ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (station_id, station_name, date, time, sent_at) = row?;
            if let (Some(slot_date), Some(slot_time)) = (parse_date(&date), parse_time(&time)) {
                out.push(AlertRecord { station_id, station_name, slot_date, slot_time, sent_at: parse_datetime(&sent_at) });
            }
        }
        Ok(out)
    }

    /// Último hueco avisado de una estación mientras siga habiendo huecos dentro del límite.
    pub fn current_alert(&self, station_id: u32) -> Result<Option<Slot>, StoreError> {
        let row: Option<(String, String)> = self
            .conn()?
            .query_row(
                "SELECT slot_date, slot_time FROM current_alerts WHERE station_id = ?1",
                [station_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(d, t)| Some(Slot { date: parse_date(&d)?, time: parse_time(&t)? })))
    }

    pub fn set_current_alert(&self, station_id: u32, slot: Option<Slot>) -> Result<(), StoreError> {
        let conn = self.conn()?;
        match slot {
            Some(slot) => conn.execute(
                "INSERT INTO current_alerts (station_id, slot_date, slot_time) VALUES (?1, ?2, ?3)
                 ON CONFLICT(station_id) DO UPDATE SET slot_date = ?2, slot_time = ?3",
                params![station_id, slot.date.to_string(), time_to_str(slot.time)],
            )?,
            None => conn.execute("DELETE FROM current_alerts WHERE station_id = ?1", [station_id])?,
        };
        Ok(())
    }

    /// Borra todo, también del fichero (`VACUUM` quita los restos de las filas borradas).
    pub fn clear(&self) -> Result<(), StoreError> {
        self.conn()?.execute_batch(
            "BEGIN;
             DELETE FROM station_status; DELETE FROM alerts; DELETE FROM current_alerts; DELETE FROM kv;
             COMMIT;
             VACUUM;",
        )?;
        Ok(())
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn()?
            .query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| row.get(0))
            .optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn()?.execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_flag(&self, key: &str) -> bool {
        matches!(self.get(key), Ok(Some(v)) if v == "1")
    }

    pub fn set_flag(&self, key: &str, value: bool) -> Result<(), StoreError> {
        self.set(key, if value { "1" } else { "0" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(d: u32, h: u32, m: u32) -> Slot {
        Slot {
            date: NaiveDate::from_ymd_opt(2027, 1, d).unwrap(),
            time: NaiveTime::from_hms_opt(h, m, 0).unwrap(),
        }
    }

    #[test]
    fn station_results_roundtrip_and_retain() {
        let store = Store::open_in_memory().unwrap();
        let mut result = StationResult {
            station_id: 207,
            station_name: "ITV SEVILLA".into(),
            first_date: Some(slot(19, 7, 59).date),
            first_time: Some(slot(19, 7, 59).time),
            meets_deadline: true,
            checked_at: Local::now(),
            outcome: Outcome::Available,
            message: None,
        };
        store.upsert_station_result(&result).unwrap();
        result.outcome = Outcome::Error;
        result.message = Some("sin conexión".into());
        store.upsert_station_result(&result).unwrap();
        let saved = store.station_results().unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].outcome, Outcome::Error);
        assert_eq!(saved[0].first_time, Some(slot(19, 7, 59).time));
        store.retain_stations(&[1, 2]).unwrap();
        assert!(store.station_results().unwrap().is_empty());
    }

    #[test]
    fn alerts_are_unique_per_station_and_slot() {
        let store = Store::open_in_memory().unwrap();
        let alert = AlertRecord {
            station_id: 207,
            station_name: "ITV SEVILLA".into(),
            slot_date: slot(19, 7, 59).date,
            slot_time: slot(19, 7, 59).time,
            sent_at: Local::now(),
        };
        assert!(!store.alert_exists(207, slot(19, 7, 59)).unwrap());
        store.record_alert(&alert).unwrap();
        store.record_alert(&alert).unwrap();
        assert!(store.alert_exists(207, slot(19, 7, 59)).unwrap());
        assert_eq!(store.recent_alerts(10).unwrap().len(), 1);
    }

    #[test]
    fn current_alert_and_flags() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.current_alert(207).unwrap(), None);
        store.set_current_alert(207, Some(slot(19, 7, 59))).unwrap();
        assert_eq!(store.current_alert(207).unwrap(), Some(slot(19, 7, 59)));
        store.set_current_alert(207, None).unwrap();
        assert_eq!(store.current_alert(207).unwrap(), None);
        assert!(!store.get_flag(keys::WATCHER_ENABLED));
        store.set_flag(keys::WATCHER_ENABLED, true).unwrap();
        assert!(store.get_flag(keys::WATCHER_ENABLED));
        store.set_current_alert(207, Some(slot(19, 7, 59))).unwrap();
        store.clear().unwrap();
        assert_eq!(store.current_alert(207).unwrap(), None);
        assert_eq!(store.get(keys::WATCHER_ENABLED).unwrap(), None);
    }
}
