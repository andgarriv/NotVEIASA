//! Tests del parser con páginas reales de itvcita.com (anonimizadas, ver `docs/flujo.md`).
//! Si la web cambia: guardar la página nueva en `tests/fixtures/` y ajustar el parser.

use chrono::{NaiveDate, NaiveTime};
use itv_watcher_lib::parser::*;

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("no se pudo leer {path}: {e}"))
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn time(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

fn values(options: &[SelectOption]) -> Vec<&str> {
    options.iter().map(|o| o.value.as_str()).collect()
}

#[test]
fn paso1_form_has_token_and_aleatorio() {
    let form = parse_paso1_form(&fixture("paso1_formulario.html")).unwrap();
    assert_eq!(form.token, "0".repeat(32));
    assert!(["1", "2"].contains(&form.aleatorio.as_str()), "aleatorio = {}", form.aleatorio);
}

#[test]
fn paso1_wrong_data_shows_the_site_message() {
    assert_eq!(
        site_problem(&fixture("paso1_error_datos.html")),
        Some(SiteProblem::FormError("La fecha de matriculación no corresponde a la matrícula introducida.".into()))
    );
}

#[test]
fn paso2_lists_inspection_types_for_vehicle_and_trailer() {
    let options = parse_inspection_options(&fixture("paso2_tipo_inspeccion.html")).unwrap();
    assert_eq!(values(&options.vehicle_types), ["periodica", "noperiodica", "163", "143", "144"]);
    assert_eq!(options.vehicle_types[0].label, "Periódica");
    assert_eq!(options.vehicle_types[4].label, "Verificación del taxímetro por cambio de vehículo");
    assert_eq!(values(&options.vehicle_non_periodic), ["6", "2", "141", "8", "0"]);
    assert_eq!(options.vehicle_non_periodic[0].label, "CAMBIO DE DESTINO");
    assert_eq!(values(&options.trailer_types), ["periodica", "noperiodica"]);
    assert_eq!(values(&options.trailer_non_periodic), ["6", "141", "8", "0"]);
    assert!(!options.plate_is_trailer);
}

#[test]
fn paso2_response_is_a_proposal_chosen_by_the_site() {
    let proposal = parse_proposal(&fixture("paso2_cita_propuesta.html")).unwrap();
    assert_eq!(proposal.station_name, "ITV OSUNA");
    assert_eq!(proposal.station_id, None);
    assert_eq!(proposal.date, date(2027, 1, 27));
    assert_eq!(proposal.first_time, time(13, 5));
    assert_eq!(proposal.times.len(), 15);
    assert_eq!(proposal.times.first(), Some(&time(13, 5)));
    assert_eq!(proposal.times.last(), Some(&time(20, 21)));
    assert_eq!(proposal.vehicle_type, "TURISMO");
}

#[test]
fn selected_station_page_gives_the_first_hour() {
    let proposal = parse_proposal(&fixture("paso3_horas_estacion.html")).unwrap();
    assert_eq!(proposal.station_name, "ITV SEVILLA - Pol. Inds. El Pino");
    assert_eq!(proposal.station_id, Some(207));
    assert_eq!(proposal.date, date(2027, 1, 19));
    assert_eq!(proposal.first_time, time(7, 59));
    assert_eq!(proposal.times.len(), 16);
}

#[test]
fn station_list_first_page_with_pagination() {
    let page = parse_station_page(&fixture("estaciones_sevilla_p1de2.html")).unwrap();
    assert_eq!((page.page, page.total_pages), (1, 2));
    assert_eq!(page.stations.len(), 10);
    assert_eq!(page.stations[0].name, "ITV ALCALÁ DE GUADAIRA");
    assert!(page.stations.iter().any(|s| s.name == "ITV OSUNA"));
    let next = page.next_href.unwrap();
    assert!(next.contains("d-4005866-p=2") && next.contains("idProvincia=8"), "{next}");
}

#[test]
fn station_list_last_page() {
    let page = parse_station_page(&fixture("estaciones_sevilla_p2de2.html")).unwrap();
    assert_eq!((page.page, page.total_pages), (2, 2));
    assert_eq!(
        page.stations,
        vec![
            StationEntry { id: 207, name: "ITV SEVILLA - Pol. Inds. El Pino".into() },
            StationEntry { id: 1, name: "ITV UTRERA".into() },
            StationEntry { id: 557, name: "TAXÍMETROS ITV SEVILLA - Pol. Inds. El Pino".into() },
        ]
    );
    assert_eq!(page.next_href, None);
}

#[test]
fn station_list_single_page_has_no_pagination() {
    let page = parse_station_page(&fixture("estaciones_huelva_pagina_unica.html")).unwrap();
    assert_eq!((page.page, page.total_pages), (1, 1));
    assert_eq!(page.stations.len(), 8);
    assert_eq!(page.stations[0].name, "ITV GALAROZA");
    assert_eq!(page.next_href, None);
}

#[test]
fn provinces_without_the_all_option() {
    let provinces = parse_provinces(&fixture("estaciones_sevilla_p1de2.html")).unwrap();
    assert_eq!(provinces.len(), 8);
    assert_eq!(provinces[0], Province { id: "1".into(), name: "ALMERÍA".into() });
    assert_eq!(provinces[7], Province { id: "8".into(), name: "SEVILLA".into() });
}

#[test]
fn next_day_responses() {
    assert_eq!(
        parse_next_day(&fixture("calcular_con_fecha.txt")).unwrap(),
        NextDay::Available { date: date(2027, 1, 19), label: "martes, 19 enero, 2027".into() }
    );
    assert_eq!(parse_next_day(&fixture("calcular_sin_huecos.txt")).unwrap(), NextDay::NoneAvailable);
    assert!(!looks_like_html(&fixture("calcular_con_fecha.txt")));
    assert!(looks_like_html(&fixture("error_generico.html")));
}

#[test]
fn generic_error_page_is_recognised() {
    let html = fixture("error_generico.html");
    assert_eq!(site_problem(&html), Some(SiteProblem::GenericError));
    assert!(parse_proposal(&html).is_err());
    assert!(parse_station_page(&html).is_err());
}

#[test]
fn unregistered_trailer_notice_is_recognised() {
    match site_problem(&fixture("paso2_remolque_no_registrado.html")) {
        Some(SiteProblem::Notice(message)) => {
            assert!(message.starts_with("El vehículo para el que pretende obtener cita no se encuentra registrado"), "{message}");
        }
        other => panic!("se esperaba un aviso, llegó {other:?}"),
    }
}

#[test]
fn normal_pages_have_no_problem_and_no_captcha() {
    // La página de propuesta incluye el CAPTCHA matemático de confirmar la cita: no cuenta.
    for name in [
        "paso1_formulario.html",
        "paso2_tipo_inspeccion.html",
        "paso2_cita_propuesta.html",
        "paso3_horas_estacion.html",
        "estaciones_sevilla_p1de2.html",
        "estaciones_sevilla_p2de2.html",
        "estaciones_huelva_pagina_unica.html",
    ] {
        let html = fixture(name);
        assert!(!has_captcha(&html), "{name}: CAPTCHA inesperado");
        assert_eq!(site_problem(&html), None, "{name}");
    }
}

#[test]
fn third_party_captcha_is_detected() {
    let html = r#"<html><body><div class="g-recaptcha" data-sitekey="x"></div></body></html>"#;
    assert!(has_captcha(html));
    assert_eq!(site_problem(html), Some(SiteProblem::Captcha));
}
