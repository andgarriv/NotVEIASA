//! Cuándo toca la próxima consulta. Funciones puras (la aleatoriedad llega como parámetro).
//!
//! - Cadencia: inicio de la pasada anterior + intervalo ± desfase aleatorio (hasta 60 s), y
//!   nunca antes de 60 s desde ahora.
//! - Horario activo opcional: si la hora cae fuera, se pasa al siguiente inicio de la franja.
//! - Backoff ante errores: intervalo × 2^(fallos−1), con un máximo de 1 h (o del propio
//!   intervalo, si este es mayor de 1 h).

use chrono::{Duration, NaiveDateTime, NaiveTime};

use crate::config::ActiveHours;

/// Desfase aleatorio máximo (±) sobre el intervalo.
pub const JITTER_SECS: i64 = 60;
/// Separación mínima entre el final de una pasada y el inicio de la siguiente.
pub const MIN_GAP_SECS: i64 = 60;
pub const MAX_BACKOFF_MINUTES: i64 = 60;

/// Próxima consulta tras una pasada que empezó en `pass_start`.
pub fn next_run(
    pass_start: NaiveDateTime,
    interval_minutes: u32,
    jitter_secs: i64,
    now: NaiveDateTime,
    active_hours: Option<ActiveHours>,
    window_offset_secs: i64,
) -> NaiveDateTime {
    let jitter = jitter_secs.clamp(-JITTER_SECS, JITTER_SECS);
    let planned = pass_start + Duration::minutes(i64::from(interval_minutes)) + Duration::seconds(jitter);
    let next = planned.max(now + Duration::seconds(MIN_GAP_SECS));
    fit_active_hours(next, active_hours, window_offset_secs)
}

/// Próxima consulta tras `failures` errores seguidos (failures ≥ 1).
pub fn retry_after_failure(
    now: NaiveDateTime,
    failures: u32,
    interval_minutes: u32,
    jitter_secs: i64,
    active_hours: Option<ActiveHours>,
    window_offset_secs: i64,
) -> NaiveDateTime {
    let next = now + backoff(failures, interval_minutes) + Duration::seconds(jitter_secs.clamp(0, JITTER_SECS));
    fit_active_hours(next, active_hours, window_offset_secs)
}

pub fn backoff(failures: u32, interval_minutes: u32) -> Duration {
    let interval = i64::from(interval_minutes.max(1));
    let cap = interval.max(MAX_BACKOFF_MINUTES);
    let exponent = failures.saturating_sub(1).min(16);
    let minutes = interval.saturating_mul(1_i64 << exponent).min(cap);
    Duration::minutes(minutes)
}

/// ¿Está `time` dentro de la franja? Admite franjas que cruzan la medianoche (22:00–07:00).
pub fn is_active(hours: ActiveHours, time: NaiveTime) -> bool {
    if hours.from <= hours.to {
        time >= hours.from && time < hours.to
    } else {
        time >= hours.from || time < hours.to
    }
}

/// Si `at` cae fuera del horario activo, lo mueve al siguiente inicio de franja (+ `offset_secs`).
pub fn fit_active_hours(at: NaiveDateTime, hours: Option<ActiveHours>, offset_secs: i64) -> NaiveDateTime {
    let Some(hours) = hours else { return at };
    if is_active(hours, at.time()) {
        return at;
    }
    let mut start = at.date().and_time(hours.from);
    if start <= at {
        start += Duration::days(1);
    }
    start + Duration::seconds(offset_secs.max(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2027, 1, 10).unwrap().and_hms_opt(h, m, 0).unwrap()
    }

    fn hours(from: (u32, u32), to: (u32, u32)) -> ActiveHours {
        ActiveHours {
            from: NaiveTime::from_hms_opt(from.0, from.1, 0).unwrap(),
            to: NaiveTime::from_hms_opt(to.0, to.1, 0).unwrap(),
        }
    }

    #[test]
    fn next_run_is_interval_plus_jitter_from_pass_start() {
        assert_eq!(next_run(at(10, 0), 15, 30, at(10, 1), None, 0), at(10, 15) + Duration::seconds(30));
        assert_eq!(next_run(at(10, 0), 15, -60, at(10, 1), None, 0), at(10, 14));
        // El desfase nunca supera ±60 s.
        assert_eq!(next_run(at(10, 0), 15, 999, at(10, 1), None, 0), at(10, 16));
    }

    #[test]
    fn next_run_keeps_a_minimum_gap_after_long_passes() {
        assert_eq!(next_run(at(10, 0), 5, 0, at(10, 7), None, 0), at(10, 8));
    }

    #[test]
    fn active_hours_daytime_window() {
        let window = Some(hours((7, 0), (23, 0)));
        assert_eq!(fit_active_hours(at(12, 0), window, 0), at(12, 0));
        assert_eq!(fit_active_hours(at(3, 0), window, 30), at(7, 0) + Duration::seconds(30));
        assert_eq!(fit_active_hours(at(23, 30), window, 0), at(7, 0) + Duration::days(1));
    }

    #[test]
    fn active_hours_overnight_window() {
        let window = hours((22, 0), (7, 0));
        assert!(is_active(window, at(23, 0).time()));
        assert!(is_active(window, at(6, 59).time()));
        assert!(!is_active(window, at(12, 0).time()));
        assert_eq!(fit_active_hours(at(12, 0), Some(window), 0), at(22, 0));
    }

    #[test]
    fn backoff_doubles_up_to_one_hour() {
        assert_eq!(backoff(1, 15), Duration::minutes(15));
        assert_eq!(backoff(2, 15), Duration::minutes(30));
        assert_eq!(backoff(3, 15), Duration::minutes(60));
        assert_eq!(backoff(10, 15), Duration::minutes(60));
        assert_eq!(backoff(4, 5), Duration::minutes(40));
        assert_eq!(backoff(5, 5), Duration::minutes(60));
        // Con intervalos de más de 1 h, el backoff nunca acorta el intervalo.
        assert_eq!(backoff(3, 180), Duration::minutes(180));
    }

    #[test]
    fn retry_after_failure_respects_active_hours() {
        let window = Some(hours((7, 0), (23, 0)));
        assert_eq!(retry_after_failure(at(22, 50), 2, 15, 0, window, 0), at(7, 0) + Duration::days(1));
        assert_eq!(retry_after_failure(at(10, 0), 1, 15, 20, None, 0), at(10, 15) + Duration::seconds(20));
    }
}
