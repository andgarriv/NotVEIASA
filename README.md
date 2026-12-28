# NotVEIASA

App para Windows y Android que vigila la web de cita previa de la ITV de Andalucía
(VEIASA, [itvcita.com](https://www.itvcita.com/accesoSolicitudCitaPaso1.do)). Avisa con una
notificación cuando aparece un hueco **entre las fechas y horas que elijas**,
en cualquiera de las estaciones que marques.

También puedes **reservar, cambiar y anular la cita sin salir de la app**. No confirma nada por su
cuenta: tú compruebas la cita y resuelves la operación matemática que pide VEIASA.

> **Proyecto personal y no oficial.** No tiene relación con VEIASA ni con la Junta de Andalucía,
> ni cuenta con su respaldo. Úsalo con moderación y bajo tu responsabilidad.

**Descarga:** `NotVEIASA.exe` (Windows) y `NotVEIASA.apk` (Android) están en la sección **Releases** de
este repositorio.

---

## Para usar la app

### Cómo empezar en Windows (no se instala)

NotVEIASA es un único archivo, `NotVEIASA.exe`: no hay instalador.

1. Guarda `NotVEIASA.exe` donde quieras (por ejemplo, en `Documentos`) y ábrelo con doble clic.
2. La primera vez, Windows puede mostrar «Windows protegió su PC», porque el `.exe` no está
   firmado. Pulsa **Más información → Ejecutar de todas formas**.
3. Si tenías la versión anterior (**ITV Watcher**), ciérrala desde la bandeja (clic derecho →
   Salir) y desinstálala. NotVEIASA copia tu configuración la primera vez que arranca.

Requisitos: Windows 10 u 11 con WebView2 (viene de serie en Windows 11 y llega por Windows Update
en Windows 10). Si la ventana no se abre, instala
[WebView2](https://developer.microsoft.com/microsoft-edge/webview2/).

Si mueves el `.exe` a otra carpeta, ábrelo una vez desde la nueva: así se actualiza el inicio con
Windows.

### Cómo empezar en Android

Hace falta Android 8 o posterior, con el navegador interno (Android System WebView o Chrome) en la versión
105 o posterior. Se actualiza solo desde Google Play; si el tuyo es más antiguo, la app te lo dice. La app no
está en Google Play: se instala con el archivo `NotVEIASA.apk`.

1. Pasa `NotVEIASA.apk` al móvil y ábrelo. Android te pedirá permiso para instalar apps desde ahí.
   Si Play Protect avisa de que no conoce la app, elige instalarla de todas formas.
2. Al pulsar **Iniciar** en **Estado**, acepta los dos permisos:
   - **Notificaciones**: sin él no hay avisos.
   - **Batería sin restricciones**: con él la app busca sin ningún aviso fijo. Sin él, Android puede retrasar
     las consultas con la pantalla apagada y obliga a mostrar uno, **Buscando cita para la ITV**, mientras
     busca. Para quitarlo, tócalo y concede el permiso.

Cuando aparece un hueco y tienes activada la reserva, suena una alarma (dos minutos como mucho). **Pulsa el
aviso** y se abre la app con la cita preparada. Suena aunque el móvil esté en silencio o en «No molestar»,
pero no con «Silencio total». Se calla al tocar la app o al bajar la cortina de notificaciones.

El móvil y el PC no comparten datos: cada uno se configura por separado. Si vigilas con los dos, la web
recibe el doble de consultas; mejor usa solo uno.

### Primeros pasos

1. **Vehículo**: escribe la matrícula sin guiones (`1234BCD`). Elige qué dato adicional das:
   - el **bastidor**: puedes pegarlo completo, solo se envían los 6 últimos caracteres;
   - o la **fecha de matriculación**.
2. **Cargar estaciones**: la app comprueba tus datos en la web y trae las estaciones y los tipos
   de inspección reales. Si los datos no son correctos, verás el mensaje de la propia web.
   Marca las que te vengan bien; hay un buscador.
3. **Tipo de inspección**: normalmente «Periódica». Si pasas la ITV con remolque, marca la casilla y
   escribe su matrícula.
4. **Cuándo te viene bien**: hasta qué día te sirve y, si quieres, desde qué día y entre qué horas.
   La web solo enseña el **primer** día libre de cada estación. Si ese día no te encaja, la app no
   puede ver los siguientes hasta que se ocupe; en **Estado** verás el motivo.
5. **Más opciones** (si las necesitas): cada cuántos minutos consultar (mínimo 5; por defecto 15), un
   horario para no consultar la web de madrugada, el inicio con Windows, **Probar notificación** (para
   comprobar que los avisos se ven) y **Borrar datos**.
6. Pulsa **Guardar**. Después, en **Estado**, pulsa **Iniciar**. Ahí aparecen los resultados.

### Reservar

La primera vez que empiezas, la app te pide nombre, apellidos, código postal, móvil y email. Si prefieres
que solo te avise, pulsa **Solo avisarme**. Cuando aparece un hueco nuevo:

1. Suena una alarma (se para con **Silenciar**) y la app se pone delante con la cita preparada.
2. Si quieres, cambia de estación o de hora.
3. **Tú escribes el resultado de la operación matemática y pulsas Confirmar cita.** Hasta entonces el
   hueco no es tuyo. La app no resuelve esa operación ni confirma sola.

Si la cierras sin querer, pulsa **Reservar** junto a la estación en **Estado**. Tus datos de contacto
se guardan cifrados (con tu usuario de Windows, o con una clave que no sale del móvil), así que la reserva asistida también funciona cuando la
app arranca sola. Para cambiarlos, pulsa **Cambiar** en **Estado**; ahí mismo, **Solo avisarme** los borra.

### Tu cita: consultar, modificar y anular

Cuando confirmas una cita desde la app, se guarda sola con su localizador en **Estado → Tu cita**. Si la reservaste por otro lado, abre **¿Ya tienes cita?** y escribe el localizador (usa la matrícula de
**Configuración**).

Con una cita guardada, el vigilante **sigue buscando** por si sale otra que te cuadre más:

- Avisa de cualquier hueco que cumpla tu **Configuración**, aunque sea posterior a tu cita. Ajusta estaciones,
  fechas y horas a lo que te haría cambiarla.
- El aviso abre el cambio de cita. La actual se mantiene hasta que confirmes la nueva.
- Si ya no quieres cambiarla, pulsa **Pausar**.
- Si la matrícula ya tiene cita pero no has guardado su localizador, la web no enseña huecos: la app te lo pide.

Los botones de **Tu cita**:

- **Comprobar en la web** lee la cita de la web y actualiza los datos.
- **Modificar** te propone otra cita. La actual se mantiene hasta que confirmes la nueva.
- **Anular cita** pide confirmación, la anula y comprueba en la web que ya no está.
- **Quitar de la app** solo la olvida: no la anula.

### Día a día

En Windows:

- **Cerrar la ventana no cierra la app**: sigue en la bandeja del sistema, junto al reloj. El
  icono lleva un punto verde (vigilando), gris (en pausa) o rojo (hay un problema).
- Menú de la bandeja (clic derecho): Abrir, Pausar/Reanudar, Comprobar ahora y **Salir**, que la
  cierra del todo.
- Con **Iniciar con Windows** marcado, la app arranca en la bandeja al encender el PC y retoma la
  vigilancia si la dejaste en marcha.

En Android:

- **Cerrar la app no detiene la búsqueda**, aunque la quites de «Recientes». Para pararla, pulsa **Pausar**.
- Con **Seguir buscando al reiniciar el móvil** marcado (viene así), retoma la búsqueda al encenderlo.
- En los ajustes de notificaciones de NotVEIASA puedes cambiar el sonido de cada tipo de aviso.

En los dos:

- El tema es de primeras el del sistema. El botón de la esquina superior derecha alterna entre claro y
  oscuro, y recuerda lo que elijas.
- Solo avisa una vez de cada hueco (estación + día + hora). Si después aparece uno **mejor** en
  la misma estación, vuelve a avisar.
- Las horas libres solo se consultan cuando la fecha te encaja, para hacer menos
  peticiones a la web.

### Si algo va mal

| Lo que ves | Qué significa | Qué hacer |
|---|---|---|
| «La web rechazó los datos…» | La matrícula o el bastidor/fecha no coinciden | Corrígelos y guarda. El vigilante no reintenta hasta entonces |
| «…CAPTCHA…» o «…bloqueado el acceso (HTTP 403/429)» | La web ha frenado las consultas automáticas | Entra en la web a mano. La app **no intenta saltarlo**: espera cada vez más (hasta 1 h) antes de reintentar |
| «La web ha cambiado…» | La página ya no tiene el formato conocido | La página se guarda en la carpeta `debug`. Hay que adaptar la app (ver «Para desarrollo») |
| «Error de conexión…» | No hay Internet o la web no responde | Nada: reintenta sola más tarde |
| No aparecen las notificaciones (Windows) | Notificaciones de Windows desactivadas o modo «No molestar» | Configuración de Windows → Sistema → Notificaciones |
| No aparecen las notificaciones (Android) | Falta el permiso, o está activado el «Silencio total» | Ajustes → Aplicaciones → NotVEIASA → Notificaciones |
| En el móvil deja de consultar al rato | El ahorro de batería cierra la app (pasa sobre todo en Xiaomi, Huawei, Oppo y Samsung) | Ajustes → Aplicaciones → NotVEIASA → Batería → **Sin restricciones** y, si existe, activa el **inicio automático** |

### Dónde guarda sus datos

En Android, en la carpeta privada de la app: ninguna otra puede leerla, no entra en las copias de seguridad
y se borra al desinstalar.

En Windows, todo está en `%APPDATA%\NotVEIASA\` (puedes pegarlo en la barra del Explorador):

- `config.json`: tu configuración. La escribe solo la app; no hace falta tocarlo.
- `state.db`: últimos resultados y avisos enviados.
- `contact.bin`: tus datos de contacto, cifrados (solo si usas la reserva asistida).
- `logs\`: registro diario (se guardan 14 días). La matrícula y el bastidor aparecen
  enmascarados (`1234***`).
- `debug\`: páginas inesperadas de la web, también enmascaradas.

**Configuración → Más opciones → Borrar datos** borra todo eso y, en Windows, quita el inicio automático. No anula tu cita en la
web: apunta antes el localizador. Si usaste la versión anterior, su carpeta `%APPDATA%\ITVWatcher` no
se toca.

Para quitarla del todo de Windows:
1. Pulsa **Borrar datos** en **Configuración → Más opciones**.
2. Ciérrala desde la bandeja (clic derecho → Salir).
3. Borra `NotVEIASA.exe` y la carpeta `%APPDATA%\NotVEIASA`.

La app también deja dos rastros pequeños: el nombre y el icono para las notificaciones, en el
registro (`HKEY_CURRENT_USER\Software\Classes\AppUserModelId\es.notveiasa.desktop`), y los datos
de la ventana, en `%LOCALAPPDATA%\es.notveiasa.desktop`. No molestan, pero también puedes
borrarlos.

### Uso responsable

El `robots.txt` de itvcita.com pide que ningún programa automático visite la web. NotVEIASA
hace lo mismo que harías tú a mano, a un ritmo bajo:
- consultas cada 5 minutos como mínimo, con un desfase aleatorio de hasta ±1 minuto;
- estaciones una detrás de otra, con 3–8 s de pausa entre ellas;
- se identifica con un User-Agent honesto (`NotVEIASA/x.y`);
- se para ante cualquier CAPTCHA o bloqueo.

Usa intervalos razonables y solo las estaciones que de verdad te sirvan.

---

## Para desarrollo

### Requisitos

- **Rust** estable con toolchain MSVC ([rustup.rs](https://rustup.rs)).
- **Visual Studio Build Tools** con «Desarrollo para el escritorio con C++» (lo pide Rust).
- **Node.js LTS**: `winget install OpenJS.NodeJS.LTS`.
- **WebView2**: ya viene con Windows 10/11.
- **tauri-cli**: `cargo install tauri-cli --version "^2" --locked`. `build.ps1` lo instala si
  falta.

Para la app de Android, además (no hace falta Android Studio):

- **JDK 17** en `%LOCALAPPDATA%\Android\jdk-17` ([adoptium.net](https://adoptium.net)).
- **SDK de Android** en `%LOCALAPPDATA%\Android\Sdk`, con `platforms/android-37.0`,
  `build-tools/37.0.0` y `ndk/28.2.13676358`. Se instalan con
  `cmdline-tools\latest\bin\android.exe sdk install <paquete>`.

Si los tienes en otro sitio, define `JAVA_HOME`, `ANDROID_HOME` y `NDK_HOME`.

### Comandos

```powershell
npm install                 # dependencias del frontend
cargo tauri dev             # app en modo desarrollo (recarga el frontend al guardar)
.\build.ps1                 # tests + clippy + release\NotVEIASA.exe (portable)
.\build.ps1 -Installer      # además, el instalador NSIS (opcional)
.\build-android.ps1         # tests + clippy + release\NotVEIASA.apk
cd src-tauri; cargo test    # tests (parser con páginas reales, flujo HTTP simulado, vigilante…)
cd src-tauri; cargo clippy --all-targets -- -D warnings
```

El `.exe` portable queda en `release\NotVEIASA.exe`: es el archivo para compartir o subir a
una release de GitHub. Hay que generarlo con `cargo tauri build` y no con `cargo build`, porque
solo así la interfaz va dentro del `.exe`. El instalador opcional queda en
`src-tauri\target\release\bundle\nsis\`.

`build-android.ps1` crea la primera vez la clave que firma el APK, en
`%USERPROFILE%\.android\notveiasa`. **Guarda una copia de esa carpeta y no la subas al repositorio**: Android
solo acepta actualizaciones firmadas con la misma clave. Para firmar en GitHub Actions va en dos secretos
(ver «Publicar una versión»).

### Publicar una versión

Solo la primera vez, guarda la clave de firma en los secretos del repositorio (**Settings → Secrets and
variables → Actions → New repository secret**). Van cifrados y solo los lee el workflow:

- `ANDROID_KEYSTORE_BASE64`: el fichero de la clave. Esto lo copia al portapapeles:

  ```powershell
  [Convert]::ToBase64String([IO.File]::ReadAllBytes("$env:USERPROFILE\.android\notveiasa\notveiasa.jks")) | Set-Clipboard
  ```

- `ANDROID_KEY_PASSWORD`: lo que hay detrás de `password=` en `keystore.properties`, en esa misma carpeta.

En cada versión:

1. Cambia la versión en `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` y `package.json`.
   Después compila una vez (`.\build.ps1`) para que se actualice `Cargo.lock`, y haz commit.
2. Crea la etiqueta con esa versión y súbela:

   ```powershell
   git tag v0.2.0
   git push origin main v0.2.0
   ```

El workflow `.github/workflows/release.yml` pasa los tests y clippy, compila `NotVEIASA.exe` y
`NotVEIASA.apk` y crea la release con los dos adjuntos. Si algo falla, si faltan los secretos o si la
etiqueta no coincide con la versión de `tauri.conf.json`, no publica nada.

### Estructura

```
src/                     interfaz (Vite + TypeScript sin framework)
  main.ts                arranque, pestañas y eventos del backend
  config-tab.ts          pestaña Configuración
  status-tab.ts          pestaña Estado
  booking-flow.ts        diálogo para reservar o cambiar la cita
  api.ts                 tipos y llamadas a los comandos de Rust
src-tauri/src/
  lib.rs                 arranque: plugins, bandeja, instancia única, vigilante
  commands.rs            comandos que llama la interfaz
  config.rs              configuración: modelo, validación, guardado atómico
  contact.rs             datos de contacto de la reserva, cifrados (DPAPI)
  client.rs              flujo de la web por HTTP (traits SiteClient / SiteSession)
  parser.rs              extracción de datos del HTML (funciones puras)
  booking.rs             reservar, cambiar y anular citas
  appointment.rs         la cita guardada
  worker.rs              vigilante: pasadas, deduplicación de avisos, errores
  schedule.rs            intervalo + desfase aleatorio, horario activo, backoff
  notifiers/             canales de aviso (mod.rs = trait Notifier; windows.rs, android.rs)
  autostart.rs           inicio con Windows o con el móvil
  android.rs             puente con Kotlin y vigilante sin ventana
  store.rs               SQLite (resultados, avisos, ajustes internos)
  tray.rs, logging.rs, paths.rs
src-tauri/gen/android/   proyecto de Android; lo propio está en app/src/main/java/es/notveiasa/app
  Bridge.kt              llamadas entre Kotlin y Rust
  Watcher.kt             servicio en primer plano, despertador e inicio con el móvil
  Alerts.kt              notificaciones
  Vault.kt               cifrado de los datos de contacto
src-tauri/tests/         tests del parser y del flujo HTTP con páginas reales anonimizadas
docs/flujo.md            cómo funciona la web, paso a paso (Fase 0)
tools/recon/             herramienta de reconocimiento con Playwright (solo desarrollo)
```

### Si la web cambia

1. Mira la página guardada en `%APPDATA%\NotVEIASA\debug\` y el log.
2. Recorre la web con `tools/recon/recon.mjs`: abre un Chromium visible y vuelca el HTML y la
   red de cada paso. Las instrucciones están en su cabecera.
3. Guarda la página nueva, **anonimizada**, en `src-tauri/tests/fixtures/`, añade o ajusta el
   test en `tests/parser.rs` y corrige `parser.rs` o `client.rs`.
4. Actualiza `docs/flujo.md`.

### Probar bloqueos sin tocar la web real

La variable `NOTVEIASA_BASE_URL` apunta la app a otro servidor, por ejemplo uno local que
responda `429` a todo:

```powershell
$env:NOTVEIASA_BASE_URL = 'http://127.0.0.1:8765'; cargo tauri dev
```

Con `NOTVEIASA_DATA_DIR` la app usa otra carpeta de datos, para no tocar tu configuración real.
La app avisa en el log de que está en modo de pruebas. Lo esperado: una única petición, estado
**Error** en rojo, la notificación «revisa la web manualmente» y un nuevo intento más tarde (el
intervalo se duplica en cada fallo, hasta 1 h).

### Añadir un canal de aviso (p. ej. Telegram)

1. Crea `src-tauri/src/notifiers/telegram.rs` con un tipo que implemente `Notifier`.
2. Añade sus ajustes a `Config` (`config.rs`) y su apartado en la pestaña Configuración.
3. Regístralo en el `NotifierHub` al arrancar (`lib.rs`).

El vigilante no cambia: envía cada aviso al hub, que lo reparte a todos los canales.

### Notas técnicas

- Las notificaciones usan WinRT directamente y solo informan. Cuando hay algo que hacer, la app pone su
  ventana delante.
- Sin instalador no hay acceso directo que identifique la app ante Windows. Por eso, al arrancar,
  la app registra su identidad (`es.notveiasa.desktop`), su nombre y su icono en
  `HKCU\Software\Classes\AppUserModelId`. Es el mecanismo del Windows App SDK para apps sin
  paquete.
- El tema de Windows se pregunta a Tauri (`window.theme()`) y no a `prefers-color-scheme`: WebView2
  guarda en su carpeta de datos el último tema aplicado, así que esa consulta no es fiable.
- Si la tarea del vigilante sufre un pánico, se registra y se reinicia sola a los 5 s. El perfil
  release mantiene `panic = "unwind"` para que esto funcione.

- En Android el vigilante es el mismo código de Rust. Un servicio en primer plano mantiene vivo el proceso y
  una alarma del sistema despierta el móvil para cada consulta. Si Android arranca el proceso sin abrir la app
  (al encender el móvil, o tras cerrarlo por falta de memoria), vigila uno sin ventana hasta que se abre.
- En Android los certificados raíz van dentro de la app (`webpki-root-certs`), así que se actualizan al
  compilar una versión nueva.

## Licencia

[MIT](LICENSE) © 2026 andgarriv.

El icono contiene logotipos de terceros (Junta de Andalucía, Gobierno de España y Toshiba). Son
de sus titulares y la licencia MIT no los cubre.
