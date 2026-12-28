//! Tests del flujo HTTP completo contra un servidor simulado que sirve las páginas reales
//! (anonimizadas) de `tests/fixtures/`. No se conecta a itvcita.com.

use chrono::{NaiveDate, NaiveTime};
use itv_watcher_lib::booking::{self, BookingContact, BookingFlow, Submitted};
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
    SessionRequest { vehicle, inspection: Some(InspectionChoice::periodic()), trailer, locator: None }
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

    let slots = session.day_slots(207, &label).await.unwrap();
    assert_eq!(slots.len(), 16);
    assert_eq!(slots[0], Slot { date, time: NaiveTime::from_hms_opt(7, 59, 0).unwrap() });
    assert_eq!(slots[15], Slot { date, time: NaiveTime::from_hms_opt(15, 46, 0).unwrap() });

    // El día se envía codificado como lo hace el navegador (espacios como %20).
    let requests = server.received_requests().await.unwrap();
    let hour_request = requests.iter().find(|r| r.url.path() == "/solicitudCitaPaso3.do").unwrap();
    assert_eq!(hour_request.url.query(), Some("idEstacion=207&dia=martes%2C%2019%20enero%2C%202027"));
    // User-Agent honesto.
    let agent = requests[0].headers.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or_default();
    assert!(agent.starts_with("NotVEIASA/"), "{agent}");
}

#[tokio::test]
async fn appointment_is_read_with_plate_and_locator() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/accesoConsultarCita.do"))
            .and(body_string_contains("matriculaConsulta=0000BBB"))
            .and(body_string_contains("tipoAcceso=3"))
            .and(body_string_contains("localizador=AB12"))
            .respond_with(html("consulta_cita.html")),
    )
    .await;
    let details = client(&server).appointment("0000BBB", "AB12").await.unwrap().unwrap();
    assert_eq!(details.station, "ITV SEVILLA - Pol. Inds. El Pino");
    assert_eq!(details.date, NaiveDate::from_ymd_opt(2027, 1, 19).unwrap());
    assert_eq!(details.time, NaiveTime::from_hms_opt(11, 23, 0).unwrap());
}

#[tokio::test]
async fn cancelled_appointment_is_none() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    let page = r#"<html><body><div class="contenido"><div class="mensaje">
        No existen citas registradas actualmente.
        </div></div></body></html>"#;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/accesoConsultarCita.do"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(page, "text/html")),
    )
    .await;
    assert_eq!(client(&server).appointment("0000BBB", "AB12").await.unwrap(), None);
}

#[tokio::test]
async fn plain_notices_are_shown_instead_of_a_structure_error() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    let page = r#"<html><body><div class="mensaje"><UL><LI>La caducidad es muy posterior.</LI></UL></div></body></html>"#;
    mount(
        &server,
        Mock::given(method("POST"))
            .and(path("/accesoConsultarCita.do"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(page, "text/html")),
    )
    .await;
    let error = client(&server).appointment("0000BBB", "AB12").await.err().unwrap();
    assert!(matches!(&error, SiteError::Rejected(m) if m.contains("muy posterior")), "{error:?}");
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

// ---------------------------------------------------------------- reservar, cambiar y anular

fn contact() -> BookingContact {
    BookingContact {
        name: "Ana".into(),
        surname: "Ejemplo".into(),
        postal_code: "41001".into(),
        phone: "600000000".into(),
        email: "ana@example.com".into(),
    }
}

fn page(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(format!("<html><body>{body}</body></html>"), "text/html;charset=UTF-8")
}

/// Lo que hace falta para elegir la estación 207 y ver la operación.
async fn mount_booking(server: &MockServer) {
    mount(server, Mock::given(method("POST")).and(path("/calcularDiaProximaCita.do")).respond_with(text(&fixture("calcular_con_fecha.txt")))).await;
    mount(server, Mock::given(method("GET")).and(path("/solicitudCitaPaso3.do")).respond_with(html("paso3_horas_estacion.html"))).await;
    mount(server, Mock::given(method("POST")).and(path("/solicitudCitaPaso5.do")).respond_with(html("paso3_horas_estacion.html"))).await;
    mount(server, Mock::given(method("GET")).and(path("/servlet/captcha")).respond_with(text(r#"{"question":"4 x 2"}"#))).await;
}

async fn sent(server: &MockServer, path: &str) -> Vec<String> {
    let requests = server.received_requests().await.unwrap();
    requests.iter().filter(|r| r.url.path() == path).map(|r| String::from_utf8_lossy(&r.body).into_owned()).collect()
}

async fn open_booking(server: &MockServer) -> BookingFlow {
    mount_session(server).await;
    mount_booking(server).await;
    let mut flow = BookingFlow::book(&client(server), &request(vehicle(), None)).await.unwrap();
    flow.choose_station(207, |_| true).await.unwrap();
    flow
}

#[tokio::test]
async fn booking_sends_the_form_only_with_the_persons_answer() {
    let server = MockServer::start().await;
    let mut flow = open_booking(&server).await;
    let offer = flow.offer().unwrap();
    assert_eq!((offer.station.as_str(), offer.times.len()), ("ITV SEVILLA - Pol. Inds. El Pino", 16));
    assert_eq!(flow.question().await.unwrap(), "4 x 2");

    // El valor del desplegable no coincide con la hora visible.
    flow.choose_time(NaiveTime::from_hms_opt(15, 46, 0).unwrap()).await.unwrap();
    assert!(sent(&server, "/solicitudCitaPaso5.do").await[0].contains("horasCita=15%3A55%3A00"));
    assert!(sent(&server, "/solicitudCitaPaso4.do").await.is_empty(), "nada se confirma sin respuesta");

    let done = page(r#"<div class="localizador"><input type="text" readonly="readonly" value="AB12"></div>"#);
    mount(&server, Mock::given(method("POST")).and(path("/solicitudCitaPaso4.do")).respond_with(done)).await;
    assert_eq!(flow.submit("8", Some(&contact())).await.unwrap(), Submitted::Confirmed("AB12".into()));
    let bodies = sent(&server, "/solicitudCitaPaso4.do").await;
    assert_eq!(bodies.len(), 1);
    for field in ["jcaptchaResponse=8", "nombre=Ana", "apellido1=Ejemplo", "cp=41001", "telefono=600000000",
        "email=ana%40example.com", "idEstacion=207", "fecha=1800313200000", "idCitaMod=citaProp",
        "org.apache.struts.taglib.html.TOKEN=0000"] {
        assert!(bodies[0].contains(field), "falta {field} en {}", bodies[0]);
    }
}

#[tokio::test]
async fn wrong_answer_lets_the_person_try_again() {
    let server = MockServer::start().await;
    let mut flow = open_booking(&server).await;
    let again = fixture("paso3_horas_estacion.html")
        .replace(r#"<div class="contenido">"#, r#"<div class="mensaje error"><ul><li>Operación incorrecta.</li></ul></div><div class="contenido">"#);
    mount(&server, Mock::given(method("POST")).and(path("/solicitudCitaPaso4.do"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(again, "text/html;charset=UTF-8"))).await;
    assert_eq!(flow.submit("9", Some(&contact())).await.unwrap(), Submitted::Retry("Operación incorrecta.".into()));
    assert!(flow.offer().is_some());
}

#[tokio::test]
async fn confirmation_is_never_sent_twice() {
    let server = MockServer::start().await;
    let mut flow = open_booking(&server).await;
    mount(&server, Mock::given(method("POST")).and(path("/solicitudCitaPaso4.do")).respond_with(ResponseTemplate::new(503)).expect(1)).await;
    assert_eq!(flow.submit("8", Some(&contact())).await.unwrap(), Submitted::Unknown);
}

#[tokio::test]
async fn station_without_days_has_no_offer() {
    let server = MockServer::start().await;
    mount_session(&server).await;
    mount(&server, Mock::given(method("POST")).and(path("/calcularDiaProximaCita.do")).respond_with(text("No hay disponibles."))).await;
    let mut flow = BookingFlow::book(&client(&server), &request(vehicle(), None)).await.unwrap();
    flow.choose_station(207, |_| true).await.unwrap();
    assert!(flow.offer().is_none());
}

/// `marked`: la web reconoce que se está cambiando una cita.
async fn modify(server: &MockServer, marked: bool) -> BookingFlow {
    mount_modify(server, marked).await;
    BookingFlow::modify(&client(server), "0000BBB", "AB12", Some(&InspectionChoice::periodic()), None).await.unwrap()
}

async fn mount_modify(server: &MockServer, marked: bool) {
    mount(server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    let details = r#"<form><input type="hidden" name="idCita" value="77"><input type="button" value="Modificar" onclick="modificaCita()"></form>"#;
    mount(server, Mock::given(method("POST")).and(path("/accesoCancelarCita.do")).and(body_string_contains("modificaCita=1"))
        .and(body_string_contains("localizador=AB12")).and(body_string_contains("matriculaAnulacion=0000BBB")).respond_with(page(details))).await;
    mount(server, Mock::given(method("POST")).and(path("/modificaCitaPaso1.do")).and(body_string_contains("idCita=77"))
        .respond_with(html("paso2_tipo_inspeccion.html"))).await;
    let mut proposal = fixture("paso2_cita_propuesta.html");
    if marked {
        proposal = proposal.replace(r#"name="idCitaMod" value="citaProp""#, r#"name="idCitaMod" value="77""#)
            .replace(r#"name="nombre" maxlength="50" size="28" value="""#, r#"name="nombre" maxlength="50" size="28" value="Eva""#);
    }
    mount(server, Mock::given(method("POST")).and(path("/solicitudCitaPaso2.do"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(proposal, "text/html;charset=UTF-8"))).await;
    let done = page(r#"<div class="localizador"><input readonly value="CD34"></div>"#);
    mount(server, Mock::given(method("POST")).and(path("/solicitudCitaPaso4.do")).respond_with(done)).await;
}

#[tokio::test]
async fn vehicle_with_an_appointment_is_recognised() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    mount(&server, Mock::given(method("POST")).and(path("/solicitudCitaPaso1.do"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/accesoSolicitudCitaPaso2.do"))).await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso2.do")).respond_with(html("paso2_tipo_inspeccion.html"))).await;
    mount(&server, Mock::given(method("POST")).and(path("/solicitudCitaPaso2.do")).respond_with(html("paso2_ya_tiene_cita.html"))).await;
    let error = client(&server).open_session(&request(vehicle(), None)).await.err().unwrap();
    assert!(matches!(error, SiteError::HasAppointment), "{error:?}");
}

/// Con el localizador se buscan huecos por «Modificar», y nada se confirma ni se anula.
#[tokio::test]
async fn searching_with_an_appointment_leaves_it_untouched() {
    let server = MockServer::start().await;
    mount_modify(&server, true).await;
    mount_booking(&server).await;
    let request = SessionRequest { locator: Some("AB12".into()), ..request(vehicle(), None) };
    let session = client(&server).open_session(&request).await.unwrap();
    let NextDay::Available { label, .. } = session.first_available_day(207).await.unwrap() else { panic!("se esperaba fecha") };
    assert_eq!(session.day_slots(207, &label).await.unwrap().len(), 16);
    for path in ["/solicitudCitaPaso1.do", "/solicitudCitaPaso4.do", "/cancelarCita.do"] {
        assert!(sent(&server, path).await.is_empty(), "no debe enviarse {path}");
    }
}

/// Reservar en una estación con una cita ya cogida es cambiarla, no pedir otra.
#[tokio::test]
async fn booking_with_an_appointment_changes_it() {
    let server = MockServer::start().await;
    mount_modify(&server, false).await;
    let request = SessionRequest { locator: Some("AB12".into()), ..request(vehicle(), None) };
    let mut flow = BookingFlow::book(&client(&server), &request).await.unwrap();
    // La web no lo reconoce como un cambio: no se envía, porque crearía una segunda cita.
    assert!(matches!(flow.submit("8", Some(&contact())).await, Err(SiteError::Rejected(_))));
    assert!(sent(&server, "/solicitudCitaPaso4.do").await.is_empty());
}

#[tokio::test]
async fn modifying_keeps_the_personal_data_of_the_appointment() {
    let server = MockServer::start().await;
    let mut flow = modify(&server, true).await;
    assert_eq!(flow.submit("8", Some(&contact())).await.unwrap(), Submitted::Confirmed("CD34".into()));
    let body = &sent(&server, "/solicitudCitaPaso4.do").await[0];
    assert!(body.contains("idCitaMod=77") && body.contains("nombre=Eva") && !body.contains("nombre=Ana"), "{body}");
}

#[tokio::test]
async fn modifying_never_creates_a_second_appointment() {
    let server = MockServer::start().await;
    let mut flow = modify(&server, false).await;
    assert!(matches!(flow.submit("8", Some(&contact())).await, Err(SiteError::Rejected(_))));
    assert!(sent(&server, "/solicitudCitaPaso4.do").await.is_empty());
}

#[tokio::test]
async fn cancelling_submits_the_details_form() {
    let server = MockServer::start().await;
    mount(&server, Mock::given(method("GET")).and(path("/accesoSolicitudCitaPaso1.do")).respond_with(html("paso1_formulario.html"))).await;
    let details = r#"<form><input type="hidden" name="idCita" value="77"><input type="submit" value="Confirmar anulación"></form>"#;
    mount(&server, Mock::given(method("POST")).and(path("/accesoCancelarCita.do")).respond_with(page(details))).await;
    mount(&server, Mock::given(method("POST")).and(path("/cancelarCita.do")).respond_with(page("ok")).expect(1)).await;
    booking::cancel(&client(&server), "0000BBB", "AB12").await.unwrap();
    assert!(!sent(&server, "/accesoCancelarCita.do").await[0].contains("modificaCita"));
    assert_eq!(sent(&server, "/cancelarCita.do").await, ["idCita=77"]);
}
