# Flujo de itvcita.com (Fase 0 — reconocimiento)

Fecha del reconocimiento: 2026-12-18. Web de **VEIASA** (ITV de Andalucía), aplicación Java
Struts clásica: el servidor genera todo el HTML. La única llamada AJAX que nos interesa es
`calcularDiaProximaCita.do`, y se puede reproducir con una petición HTTP normal.

Herramienta usada: `tools/recon/recon.mjs` (Playwright, solo desarrollo). Fixtures
anonimizados en `src-tauri/tests/fixtures/` (matrícula sustituida por `0000BBB`, tokens a ceros).

## Resumen

```
GET  /accesoSolicitudCitaPaso1.do          → cookies de sesión + TOKEN + aleatorio
POST /solicitudCitaPaso1.do                → 302 → GET /accesoSolicitudCitaPaso2.do   (vehículo validado)
POST /solicitudCitaPaso2.do                → "Cita propuesta" (la web elige estación)  (tipo de inspección fijado)
POST /accesoSolicitudCitaPaso3.do          → lista de estaciones (filtro por provincia, paginada)
POST /calcularDiaProximaCita.do            → "martes, 19 enero, 2027" | "No hay disponibles."
GET  /solicitudCitaPaso3.do?idEstacion=&dia= → cita propuesta en esa estación y día, con las horas
```

Las tres primeras peticiones preparan la sesión. Después, cada estación cuesta **1 petición**
(primer día libre) y **1 más** solo si ese día cumple la fecha límite (para saber la hora).

## Sesión, cookies y tokens

- Cookies: `JSESSIONID` (sesión Java), `ROUTEID` y `LBIDSS` (balanceador) y varias de un
  cortafuegos Citrix NetScaler (`NSC_*`, `citrix_ns_id_*`), que se renuevan en cada respuesta.
  Un almacén de cookies (`reqwest` con la feature `cookies`) basta; no hay que tratarlas a mano.
- `org.apache.struts.taglib.html.TOKEN`: campo oculto de 32 hex. **Es el mismo durante toda la
  sesión** y se reenvía en cada formulario. Se lee del Paso 1.
- `aleatorio`: campo oculto del Paso 1, vale `1` o `2` según la sesión. Se reenvía tal cual.
- No hace falta JavaScript, ni cabeceras especiales, ni un User-Agent de navegador: el flujo
  completo funcionó con `curl` y `User-Agent: ITVWatcher/0.1 (uso personal)`.
- `robots.txt` contiene `User-agent: *` / `Disallow: /`.

## Paso 1 — Datos del vehículo

`GET /accesoSolicitudCitaPaso1.do`, formulario `citaPaso1Form` (`#formulario2`), enviado a
`POST /solicitudCitaPaso1.do` (`application/x-www-form-urlencoded`):

| Campo | Tipo | Valor |
|---|---|---|
| `org.apache.struts.taglib.html.TOKEN` | hidden | token de la sesión |
| `aleatorio` | hidden | el que trae la página (`1`/`2`) |
| `matricula` | text, máx. 10 | en mayúsculas, sin espacios ni guiones (salvo matrículas provinciales antiguas de una letra: `H 0000P`) |
| `tipoAcceso` | select | `1` = Fecha de matriculación, `2` = Nº de bastidor |
| `fechaMatriculacion` | text, máx. 10 | `dd/mm/aaaa` si `tipoAcceso=1`, si no vacío |
| `bastidor` | text, máx. 6 | **6 últimos caracteres** del bastidor (o completo si es más corto) si `tipoAcceso=2`, si no vacío |
| `dni` | text | siempre vacío (opción 4 "NIF" existe en el JS pero no se ofrece) |

La página muestra al cargar un aviso modal de jQuery ("Entendido"); solo afecta al navegador.

- **Éxito**: `302 → /accesoSolicitudCitaPaso2.do`.
- **Error de datos**: `200` con la misma página y el mensaje en `div.mensaje.error li`, p. ej.
  *"La fecha de matriculación no corresponde a la matrícula introducida."*
  (fixture `paso1_error_datos.html`).

## Paso 2 — Tipo de inspección

`GET /accesoSolicitudCitaPaso2.do`, formulario `citaPaso2Form` (`#formulario2`), enviado a
`POST /solicitudCitaPaso2.do` (fixture `paso2_tipo_inspeccion.html`):

| Campo | Tipo | Valor |
|---|---|---|
| `org.apache.struts.taglib.html.TOKEN` | hidden | token |
| `remolque` | hidden | `false` |
| `matricula` | hidden | la matrícula |
| `tipoInspeccionVeh` | select `#tipoInspeccionVeh` | ver abajo |
| `idInspeccion` | select `#idInspeccion` | solo si `tipoInspeccionVeh=noperiodica` (si no, va deshabilitado y no se envía) |
| `conjunto`, `matriculaRemolque`, `tipoInspeccionRem`, `idInspeccionRemolque` | remolque | no soportado en la v1 |

Opciones de `tipoInspeccionVeh` (para un turismo):
`periodica` = Periódica · `noperiodica` = No Periódica ·
`163` = Verificación de taxímetro + inspección municipal (Ayto. de Málaga) ·
`143` = Verificación del taxímetro · `144` = Verificación del taxímetro por cambio de vehículo.

Opciones de `idInspeccion` (no periódicas): `6` Cambio de destino · `2` Duplicado de tarjeta ITV ·
`141` Reformas que no requieren proyecto técnico · `8` Voluntarias · `0` Otras.

La app debe leer estas opciones de la página, no fijarlas en el código.

### Remolque (conjunto vehículo + remolque)

Si se marca la casilla `conjunto`, el JS habilita los campos del remolque y se envían además:
`conjunto=on`, `matriculaRemolque` (máx. 9 caracteres, sin guiones; p. ej. `R1234BBB`),
`tipoInspeccionRem` (`periodica`/`noperiodica`) e `idInspeccionRemolque` (solo si es no
periódica; opciones `6`, `141`, `8`, `0`).

Si la matrícula del remolque no existe, la web responde con una página **"Notificación"**
(`<h2>Notificación</h2>` + `div.mensaje.aviso`): *"El vehículo para el que pretende obtener cita
no se encuentra registrado en el sistema por lo que no podrá obtener cita por este medio…"*
(fixture `paso2_remolque_no_registrado.html`). Probado con una matrícula imposible
(`R0000AAA`); el caso de un remolque real no se ha podido probar.

Si la matrícula del Paso 1 es la de un remolque, el Paso 2 trae `remolque=true` y pide la
cabeza tractora (`matricula2`). Ese caso no se soporta: la app pide la matrícula del vehículo
tractor.

## Respuesta del Paso 2 — "Cita propuesta"

El `POST /solicitudCitaPaso2.do` devuelve directamente (200, sin redirección) una **cita
propuesta en una estación que elige la web** (en la prueba, ITV OSUNA). Formulario
`citaPaso4Form` (`#formulario`) con campos ocultos (fixture `paso2_cita_propuesta.html`):

| Campo oculto | Ejemplo |
|---|---|
| `estacion` | `ITV OSUNA` |
| `idEstacion` | vacío en la propuesta inicial; con valor tras elegir estación |
| `fechaCita` | `miércoles, 27 enero, 2027` |
| `horaCita` | `13:05` (primera hora del día) |
| `fecha` | `1801004400000` (milisegundos epoch = 00:00 hora peninsular de ese día) |
| `nombreVehiculo` | `TURISMO` (lo deduce la web de la matrícula) |
| `nombreTipoInspeccion` | `INSPECCIÓN PERIÓDICA` |

Y un `select#horasCita` con todas las horas libres de ese día: `value="13:14:00"` y texto
`13:05`. **El texto visible va siempre 9 minutos por delante del `value`**; la hora que
muestra la web (y la que usaremos) es el texto, que coincide con `horaCita`.

En la misma página está el formulario de datos personales (nombre, apellidos, CP, móvil, email)
y el CAPTCHA. **La propuesta no queda reservada** hasta rellenarlos, resolver el CAPTCHA y pulsar
"Aceptar" (`POST /solicitudCitaPaso4.do`). El vigilante no llega nunca a ese paso; `booking.rs` sí,
cuando la persona escribe el resultado.

- La operación se pide con `GET /servlet/captcha` → `{"question":"4 x 2"}` y va en `jcaptchaResponse`.
- Para cambiar de hora: `form[name=citaPaso5Form]` → `POST /solicitudCitaPaso5.do` con `horasCita` = el
  `value` del desplegable (no la hora visible). Devuelve la misma página.
- Si la confirmación no se acepta, la web vuelve a la propuesta con el mensaje en `div.mensaje`.

Enlaces de la página (por `POST /solicitudCitaPaso4NV.do` con `destino=…`): `cambioEstacion`,
`cambioFecha`, `cambioTipo`. **No hacen falta**: las peticiones de abajo funcionan directamente
tras el Paso 2.

## Lista de estaciones

`POST /accesoSolicitudCitaPaso3.do` con `org.apache.struts.taglib.html.TOKEN`, `nombre=`,
`idProvincia=<id>`, `codigoPostal=` (requiere la sesión preparada por los pasos 1 y 2).

Provincias (`select[name=idProvincia]`): `-1` Todas · `1` Almería · `2` Cádiz · `3` Córdoba ·
`4` Granada · `5` Huelva · `6` Jaén · `7` Málaga · `8` Sevilla.

Resultado: `table#estacion.listado` (caption "Estaciones FIJAS"), 10 filas por página
(`tbody tr`):

- celda 1: nombre de la estación (texto, p. ej. `ITV SEVILLA - Pol. Inds. El Pino`);
- celda 2: `input#calcular<id>` con `onclick="calcularDiaProximaCitaEstacion(<id>)"`, de donde
  sale el `idEstacion` (p. ej. 207).

Paginación (librería *displaytag*): `div.nav_listado` con el texto `Página 1 de 2` y el enlace
`a.siguiente` → `GET /accesoSolicitudCitaPaso3.do?d-4005866-p=2&idProvincia=8&org.apache.struts.taglib.html.TOKEN=…&codigoPostal=&nombre=`.
**Si solo hay una página, `div.nav_listado` no aparece** (fixture `estaciones_huelva_pagina_unica.html`).

Sin filtro hay 9 páginas (unas 85 estaciones). Sevilla: 13 en 2 páginas; Huelva: 8 en 1.
Algunas son específicas de taxímetros (p. ej. `TAXÍMETROS ITV SEVILLA - Pol. Inds. El Pino`,
id 557) y devuelven "No hay disponibles." para inspecciones periódicas.
El JS también contempla estaciones móviles (`calcularDiaProximaCitaUbicacion(idUbicacion)`),
pero no apareció ninguna en la prueba: no se soportan en la v1.

## Primer día disponible de una estación

`POST /calcularDiaProximaCita.do`, cuerpo `idEstacion=<id>` (es lo que hace el botón
"calcular"). Respuesta `text/plain` sin salto de línea:

- `martes, 19 enero, 2027` → formato `<día semana>, <dd> <mes en minúsculas>, <aaaa>` en
  español (fixture `calcular_con_fecha.txt`);
- `No hay disponibles.` (fixture `calcular_sin_huecos.txt`).

El JS de la web hace `response.replace("null", "")` antes de usarla: hay que hacer lo mismo.

**Depende de la sesión**: sin pasar por los pasos 1 y 2 devuelve la página de error genérica.

## Hora del primer hueco

`GET /solicitudCitaPaso3.do?idEstacion=<id>&dia=<texto devuelto por calcular>` (es el enlace
"seleccionar"). Devuelve la misma página de "Cita propuesta" pero en esa estación y día
(fixture `paso3_horas_estacion.html`): `horaCita=07:59`, `idEstacion=207`,
`fecha=1800313200000` y `select#horasCita` con todas las horas.

Solo está comprobado pedir el día que devuelve `calcular`. El enlace `cambioFecha` («Cambiar fecha y
hora») debería dar acceso a otros días, pero no se ha podido explorar (la web dejó de
ofrecer citas al vehículo de prueba). Por eso la app solo ve el primer día libre.

## Consultar, modificar y anular una cita

- **Consultar** (solo lectura): `POST /accesoConsultarCita.do` con TOKEN, `matriculaConsulta`,
  `tipoAcceso=3` y `localizador` (4 caracteres; admite minúsculas). Devuelve `table.propuesta` con filas
  «Estación elegida», «Fecha elegida» y «Hora elegida» (fixture `consulta_cita.html`, recreado con
  datos inventados).
- Sin cita (anulada o cambiada): `div.mensaje` con «No existen citas registradas actualmente.».
- **Anular**: `form[name=citaCanceladaForm]` → `POST /accesoCancelarCita.do` con `localizador` y
  `matriculaAnulacion` → `/detallesCancelarCita.do` (datos de la cita, «Volver» y «Confirmar anulación»)
  → `POST /cancelarCita.do` → «La cita ha sido cancelada correctamente.».
- **Modificar**: el mismo formulario con `modificaCita=1` → detalles con «Volver» y «Modificar» →
  `POST /modificaCitaPaso1.do` → Paso 2 y siguientes, como una reserva. En la confirmación los datos
  personales ya vienen puestos (`idCitaMod`). La cita nueva tiene **otro localizador**; el anterior deja
  de existir.
- **Buscar huecos teniendo cita**: el Paso 2 normal no los enseña (ver «Errores y páginas inesperadas»). El
  vigilante entra por «Modificar» con el localizador guardado y, tras el Paso 2, consulta las estaciones igual
  que siempre. No confirma nada, así que la cita no cambia.
- Confirmada una cita (`/solicitudCitaPaso4.do`), el localizador está en
  `div.localizador input[readonly]` (`parse_locator`).
- La primera página puede abrir un aviso (`.ui-dialog`) que bloquea los clics hasta pulsar «Entendido».

Todo esto se comprobó con la web real el 25/12/2026, salvo la búsqueda periódica por «Modificar».

## Errores y páginas inesperadas

| Situación | Cómo se reconoce |
|---|---|
| Datos del vehículo incorrectos | Paso 1 devuelve 200 (no 302) con `div.mensaje.error li` |
| El vehículo ya tiene cita | El Paso 2 devuelve los datos de la cita con `p.mensaje` «Existe una cita para la matrícula introducida…» (fixture `paso2_ya_tiene_cita.html`) |
| Vehículo/remolque no registrado | Página "Notificación" con `div.mensaje.aviso` |
| Sesión inválida o caducada | `<h2>Se ha producido un error</h2>` con un `div.mensaje.error` vacío (fixture `error_generico.html`); en `calcular` llega HTML en vez de texto |
| CAPTCHA | Solo existe en la confirmación de la reserva: `GET /servlet/captcha` → `{"question":"4 x 2"}` y campo `jcaptchaResponse`. Si apareciera en cualquier otro punto del flujo → parar |
| Bloqueo del cortafuegos | No observado. Se tratará cualquier 403/429/5xx o página no reconocida como bloqueo |

No observado (no aplica a este vehículo): vehículo que no necesita
ITV, tipos de inspección distintos según el vehículo. Cualquier página no reconocida se guardará
en `%APPDATA%\NotVEIASA\debug\` para analizarla.

## Estrategia elegida: HTTP puro

`reqwest` (cookies + rustls) + `scraper`. No hace falta navegador (y Edge no está instalado en
este equipo, así que `chromiumoxide` tampoco sería una opción directa).

Secuencia de una pasada, con sesión nueva en cada pasada:

1. `GET /accesoSolicitudCitaPaso1.do` → leer TOKEN y `aleatorio`.
2. `POST /solicitudCitaPaso1.do` → esperar 302 a Paso 2; si no, leer el error.
3. `POST /solicitudCitaPaso2.do` con el tipo de inspección → comprobar que llega la "Cita propuesta".
4. Por cada estación seleccionada, de una en una y con pausa aleatoria de 3–8 s:
   `POST /calcularDiaProximaCita.do`; si el día ≤ fecha límite,
   `GET /solicitudCitaPaso3.do?idEstacion=…&dia=…` para la hora.

Coste: 4 peticiones (el 302 cuenta como una) + 1 por estación + 1 por cada coincidencia.
Con 5 estaciones cada 15 min: unas 9 peticiones cada cuarto de hora.

"Cargar estaciones" (acción manual desde la UI): pasos 1–3 + una búsqueda por provincia
(8 peticiones) + las páginas siguientes que haya. Así la lista sale agrupada por provincia.
Ese mismo recorrido valida los datos del vehículo y lee los tipos de inspección del Paso 2.
