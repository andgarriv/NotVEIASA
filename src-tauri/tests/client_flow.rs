//! Tests del flujo HTTP completo contra un servidor simulado que sirve las páginas reales
//! (anonimizadas) de `tests/fixtures/`. No se conecta a itvcita.com.

use chrono::{NaiveDate, NaiveTime};
use itv_watcher_lib::client::{HttpSiteClient, SessionRequest, SiteClient, SiteError, Slot};
use itv_watcher_lib::config::{InspectionChoice, Trailer, Vehicle, VehicleIdKind};
use itv_watcher_lib::parser::{NextDay, Province};
use wiremock::matchers::{body_string_contains, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("no se pudo leer {path}: {e}"))
}

fn html(name: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(fixture(name), "text/html;charset=UTF-8")
}

fn text(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.to_string(), "text/plain;charset=UTF-8")
}

fn vehicle() -> Vehicle {
    Vehicle {
        plate: "0000BBB".into(),
        id_kind: VehicleIdKind::Vin,
        registration_date: None,
        vin: Some("VF1AA000000123456".into()),
    }
}

fn request(vehicle: Vehicle, trailer: Option<Trailer>) -> SessionRequest {
    SessionRequest { vehicle, inspection: Some(InspectionChoice::periodic()), trailer }
}

fn client(server: &MockServer) -> HttpSiteClient {
    HttpSiteClient::with_base_url(&server.uri()).without_delays()
}

async fn mount(server: &MockServer, mock: Mock) {
    mock.mount(server).await;
}

/// Pasos 1 y 2 correctos.
async fn mount_session(server: &MockServer) {
    mount(server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    mount(
        server,
        Mock::given(method("POST"))
            .and(path("/solicitudCitaPaso1.do"))
            .and(body_string_contains("matricula=0000BBB"))
            .and(body_string_contains("tipoAcceso=2"))
            .and(body_string_contains("bastidor=123456"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/accesoSolicitudCitaPaso2.do")),
    )
    .await;
    mount(server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso2.do")).respond_with(html("paso2_tipo_inspeccion.html"))).await;
    mount(
        server,
        Mock::given(method("POST"))
            .and(path("/solicitudCitaPaso2.do"))
            .and(body_string_contains("tipoInspeccionVeh=periodica"))
            .respond_with(html("paso2_cita_propuesta.html")),
    )
    .await;
}

#[tokio::test]
async fn full_flow_reads_stations_days_and_hours() {
    let server = MockServer::start().await;
    mount_session(&server).await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/accesoSolicitudCitaPaso3.do"))
            .and(body_string_contains("idProvincia=-1"))
            .respond_with(html("estaciones_sevilla_p1de2.html")),
    )
    .await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/accesoSolicitudCitaPaso3.do"))
            .and(body_string_contains("idProvincia=8"))
            .respond_with(html("estaciones_sevilla_p1de2.html")),
    )
    .await;
    mount(
        &server,
        Mock::given(method("GET"))
            .and(path("/accesoSolicitudCitaPaso3.do"))
            .and(query_param("d-4005866-p", "2"))
            .respond_with(html("estaciones_sevilla_p2de2.html")),
    )
    .await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/calcularDiaProximaCita.do"))
            .and(body_string_contains("idEstacion=207"))
            .respond_with(text(&fixture("calcular_con_fecha.txt"))),
    )
    .await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/calcularDiaProximaCita.do"))
            .and(body_string_contains("idEstacion=557"))
            .respond_with(text(&fixture("calcular_sin_huecos.txt"))),
    )
    .await;
    mount(
        &server,
        Mock::given(method("GET"))
            .and(path("/solicitudCitaPaso3.do"))
            .and(query_param("idEstacion", "207"))
            .and(query_param("dia", "martes, 19 enero, 2027"))
            .respond_with(html("paso3_horas_estacion.html")),
    )
    .await;

    let session = client(&server).open_session(&request(vehicle(), None)).await.unwrap();
    assert_eq!(session.inspection_options().vehicle_types.len(), 5);

    let provinces = session.provinces().await.unwrap();
    assert_eq!(provinces.len(), 8);
    let sevilla = Province { id: "8".into(), name: "SEVILLA".into() };
    let stations = session.stations(&sevilla).await.unwrap();
    assert_eq!(stations.len(), 13);
    assert!(stations.iter().any(|s| s.id == 207));

    let day = session.first_available_day(207).await.unwrap();
    let NextDay::Available { date, label } = day else { panic!("se esperaba fecha, llegó {day:?}") };
    assert_eq!(date, NaiveDate::from_ymd_opt(2027, 1, 19).unwrap());
    assert_eq!(session.first_available_day(557).await.unwrap(), NextDay::NoneAvailable);

    let slot = session.first_slot(207, &label).await.unwrap();
    assert_eq!(slot, Slot { date, time: NaiveTime::from_hms_opt(7, 59, 0).unwrap() });

    // El día se envía codificado como lo hace el navegador (espacios como %20).
    let requests = server.received_requests().await.unwrap();
    let hour_request = requests.iter().find(|r| r.url.path() == "/solicitudCitaPaso3.do").unwrap();
    assert_eq!(hour_request.url.query(), Some("idEstacion=207&dia=martes%2C%2019%20enero%2C%202027"));
    // User-Agent honesto.
    let agent = requests[0].headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or_default();
    assert!(agent.starts_with("NotVEIASA/"), "{agent}");
}

#[tokio::test]
async fn wrong_vehicle_data_is_rejected_with_the_site_message() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    mount(&server, Mock::given(method("POST")).and(path("/solicitudCitaPaso1.do")).respond_with(html("paso1_error_datos.html"))).await;

    let error = client(&server).open_session(&request(vehicle(), None)).await.err().unwrap();
    match error {
        SiteError::Rejected(message) => assert!(message.contains("no corresponde a la matrícula"), "{message}"),
        other => panic!("se esperaba Rejected, llegó {other:?}"),
    }
}

#[tokio::test]
async fn registration_date_is_sent_in_site_format() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/solicitudCitaPaso1.do"))
            .and(body_string_contains("tipoAcceso=1"))
            .and(body_string_contains("fechaMatriculacion=02%2F05%2F2019"))
            .and(body_string_contains("bastidor=&"))
            .respond_with(html("paso1_error_datos.html")),
    )
    .await;
    let vehicle = Vehicle {
        id_kind: VehicleIdKind::RegistrationDate,
        registration_date: NaiveDate::from_ymd_opt(2019, 5, 2),
        vin: None,
        ..vehicle()
    };
    // El servidor simulado solo responde si el cuerpo es el esperado.
    let error = client(&server).open_session(&request(vehicle, None)).await.err().unwrap();
    assert!(matches!(error, SiteError::Rejected(_)), "{error:?}");
}

#[tokio::test]
async fn trailer_fields_are_sent_and_unknown_trailer_is_rejected() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/solicitudCitaPaso1.do"))
            .respond_with(ResponseTemplate::new(302).insert_header("Location", "/accesoSolicitudCitaPaso2.do")),
    )
    .await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso2.do")).respond_with(html("paso2_tipo_inspeccion.html"))).await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/solicitudCitaPaso2.do"))
            .and(body_string_contains("conjunto=on"))
            .and(body_string_contains("matriculaRemolque=R1234BBB"))
            .and(body_string_contains("tipoInspeccionRem=noperiodica"))
            .and(body_string_contains("idInspeccionRemolque=8"))
            .respond_with(html("paso2_remolque_no_registrado.html")),
    )
    .await;
    let trailer = Trailer {
        plate: "R1234BBB".into(),
        inspection: InspectionChoice {
            kind: "noperiodica".into(),
            kind_label: "No Periódica".into(),
            subtype: Some("8".into()),
            subtype_label: Some("VOLUNTARIAS".into()),
        },
    };
    let error = client(&server).open_session(&request(vehicle(), Some(trailer))).await.err().unwrap();
    match error {
        SiteError::Rejected(message) => assert!(message.contains("no se encuentra registrado"), "{message}"),
        other => panic!("se esperaba Rejected, llegó {other:?}"),
    }
}

#[tokio::test]
async fn too_many_requests_is_a_block_and_is_not_retried() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(ResponseTemplate::new(429)).expect(1)).await;
    let error = client(&server).open_session(&request(vehicle(), None)).await.err().unwrap();
    assert!(matches!(error, SiteError::Blocked(429)), "{error:?}");
}

#[tokio::test]
async fn captcha_page_stops_the_flow() {
    let server = MockServer::start().await;
    let page = r#"<html><body><form><div class="g-recaptcha" data-sitekey="x"></div></form></body></html>"#;
    mount(
        &server,
        Mock::given(method("GET"))
            .and(path("/accesoSolicitudCitaPaso1.do"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(page, "text/html")),
    )
    .await;
    let error = client(&server).open_session(&request(vehicle(), None)).await.err().unwrap();
    assert!(matches!(error, SiteError::Captcha), "{error:?}");
}

#[tokio::test]
async fn server_errors_are_retried_at_most_twice() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(ResponseTemplate::new(503)).expect(3)).await;
    let error = client(&server).open_session(&request(vehicle(), None)).await.err().unwrap();
    assert!(matches!(error, SiteError::Server(503)), "{error:?}");
}

#[tokio::test]
async fn expired_session_is_detected_on_next_day_requests() {
    let server = MockServer::start().await;
    mount_session(&server).await;
    mount(&server, Mock::given(method("POST")).and(path("/calcularDiaProximaCita.do")).respond_with(html("error_generico.html"))).await;
    let session = client(&server).open_session(&request(vehicle(), None)).await.unwrap();
    let error = session.first_available_day(207).await.err().unwrap();
    assert!(matches!(error, SiteError::SessionExpired), "{error:?}");
}

#[tokio::test]
async fn unknown_page_is_a_structure_change_with_the_html() {
    let server = MockServer::start().await;
    mount(
        &server,
        Mock::given(method("GET"))
            .and(path("/accesoSolicitudCitaPaso1.do"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("<html><body>Nueva web</body></html>", "text/html")),
    )
    .await;
    let error = client(&server).open_session(&request(vehicle(), None)).await.err().unwrap();
    match error {
        SiteError::Structure { html, .. } => assert!(html.contains("Nueva web")),
        other => panic!("se esperaba Structure, llegó {other:?}"),
    }
}
