# NotVEIASA

App de escritorio para Windows que vigila la web de cita previa de la ITV de Andalucía
(VEIASA, [itvcita.com](https://www.itvcita.com/accesoSolicitudCitaPaso1.do)). Avisa con una
notificación de Windows cuando aparece un hueco **en una fecha igual o anterior** a la que elijas,
en cualquiera de las estaciones que marques.

La app **no reserva nada**: al pulsar el aviso se abre la web de citas y reservas tú.

> **Proyecto personal y no oficial.** No tiene relación con VEIASA ni con la Junta de Andalucía,
> ni cuenta con su respaldo. Úsalo con moderación y bajo tu responsabilidad.

**Descarga:** `NotVEIASA.exe` está en la sección **Releases** de este repositorio.

---

## Para usar la app

### Cómo empezar (no se instala)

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

### Primeros pasos

1. **Vehículo**: escribe la matrícula sin guiones (`1234BCD`). Elige qué dato adicional das:
   - el **bastidor**: puedes pegarlo completo, solo se envían los 6 últimos caracteres;
   - o la **fecha de matriculación**.
2. **Cargar estaciones**: la app comprueba tus datos en la web y trae las estaciones y los tipos
   de inspección reales. Si los datos no son correctos, verás el mensaje de la propia web.
3. **Inspección**: normalmente «Periódica». Si pasas la ITV con remolque, marca la casilla y
   escribe su matrícula.
4. **Estaciones**: marca las que te vengan bien. Hay un buscador.
5. **Fecha límite**: te avisará si hay cita ese día o antes.
6. **Frecuencia**: cada cuántos minutos consultar (mínimo 5; por defecto 15). Opcionalmente,
   un horario para no consultar de madrugada.
7. Pulsa **Probar notificación** para comprobar que los avisos se ven, y **Guardar**.
8. Pulsa **Iniciar vigilante**, en el mensaje que aparece al guardar o en la pestaña **Estado**.

**Probar ahora** hace una consulta inmediata con los datos del formulario, aunque no estén
guardados. Los resultados aparecen en **Estado**.

### Día a día

- **Cerrar la ventana no cierra la app**: sigue en la bandeja del sistema, junto al reloj. El
  icono lleva un punto verde (vigilando), gris (en pausa) o rojo (hay un problema).
- Menú de la bandeja (clic derecho): Abrir, Pausar/Reanudar, Comprobar ahora y **Salir**, que la
  cierra del todo.
- Con **Iniciar con Windows** marcado, la app arranca en la bandeja al encender el PC y retoma la
  vigilancia si la dejaste en marcha.
- El botón de la esquina superior derecha cambia el tema: automático (el de Windows), claro u
  oscuro.
- Solo avisa una vez de cada hueco (estación + día + hora). Si después aparece uno **mejor** en
  la misma estación, vuelve a avisar.
- La hora del primer hueco solo se consulta cuando la fecha cumple tu límite, para hacer menos
  peticiones a la web.

### Si algo va mal

| Lo que ves | Qué significa | Qué hacer |
|---|---|---|
| «La web rechazó los datos…» | La matrícula o el bastidor/fecha no coinciden | Corrígelos y guarda. El vigilante no reintenta hasta entonces |
| «…CAPTCHA…» o «…bloqueado el acceso (HTTP 403/429)» | La web ha frenado las consultas automáticas | Entra en la web a mano. La app **no intenta saltarlo**: espera cada vez más (hasta 1 h) antes de reintentar |
| «La web ha cambiado…» | La página ya no tiene el formato conocido | La página se guarda en la carpeta `debug`. Hay que adaptar la app (ver «Para desarrollo») |
| «Error de conexión…» | No hay Internet o la web no responde | Nada: reintenta sola más tarde |
| No aparecen las notificaciones | Notificaciones de Windows desactivadas o modo «No molestar» | Configuración de Windows → Sistema → Notificaciones |

### Dónde guarda sus datos

Todo está en `%APPDATA%\NotVEIASA\` (puedes pegarlo en la barra del Explorador):

- `config.json`: tu configuración. La escribe solo la app; no hace falta tocarlo.
- `state.db`: últimos resultados y avisos enviados.
- `logs\`: registro diario (se guardan 14 días). La matrícula y el bastidor aparecen
  enmascarados (`1234***`). Se abre desde el botón **Abrir carpeta de logs**.
- `debug\`: páginas inesperadas de la web, también enmascaradas.

Para quitarla del todo:
1. Desmarca **Iniciar con Windows** y guarda.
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

### Comandos

```powershell
npm install                 # dependencias del frontend
cargo tauri dev             # app en modo desarrollo (recarga el frontend al guardar)
.\build.ps1                 # tests + clippy + release\NotVEIASA.exe (portable)
.\build.ps1 -Installer      # además, el instalador NSIS (opcional)
cd src-tauri; cargo test    # tests (parser con páginas reales, flujo HTTP simulado, vigilante…)
cd src-tauri; cargo clippy --all-targets -- -D warnings
```

El `.exe` portable queda en `release\NotVEIASA.exe`: es el archivo para compartir o subir a
una release de GitHub. Hay que generarlo con `cargo tauri build` y no con `cargo build`, porque
solo así la interfaz va dentro del `.exe`. El instalador opcional queda en
`src-tauri\target\release\bundle\nsis\`.

### Publicar una versión

1. Cambia la versión en `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` y `package.json`.
   Después compila una vez (`.\build.ps1`) para que se actualice `Cargo.lock`, y haz commit.
2. Crea la etiqueta con esa versión y súbela:

   ```powershell
   git tag v0.2.0
   git push origin main v0.2.0
   ```

El workflow `.github/workflows/release.yml` pasa los tests y clippy, compila `NotVEIASA.exe`
en Windows y crea la release con el `.exe` adjunto. Si la etiqueta no coincide con la versión
de `tauri.conf.json`, se para sin publicar nada.

### Estructura

```
src/                     interfaz (Vite + TypeScript sin framework)
  main.ts                arranque, pestañas y eventos del backend
  config-tab.ts          pestaña Configuración
  status-tab.ts          pestaña Estado
  api.ts                 tipos y llamadas a los comandos de Rust
src-tauri/src/
  lib.rs                 arranque: plugins, bandeja, instancia única, vigilante
  commands.rs            comandos que llama la interfaz
  config.rs              configuración: modelo, validación, guardado atómico
  client.rs              flujo de la web por HTTP (traits SiteClient / SiteSession)
  parser.rs              extracción de datos del HTML (funciones puras)
  worker.rs              vigilante: pasadas, deduplicación de avisos, errores
  schedule.rs            intervalo + desfase aleatorio, horario activo, backoff
  notifiers/             canales de aviso (mod.rs = trait Notifier; windows.rs = toast)
  store.rs               SQLite (resultados, avisos, ajustes internos)
  tray.rs, logging.rs, paths.rs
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

- Las notificaciones usan WinRT directamente con `activationType="protocol"`. Así, al pulsar el
  aviso, en pantalla o en el Centro de actividades, Windows abre la web.
  `tauri-plugin-notification` solo avisa del clic mientras el toast está en pantalla.
- Sin instalador no hay acceso directo que identifique la app ante Windows. Por eso, al arrancar,
  la app registra su identidad (`es.notveiasa.desktop`), su nombre y su icono en
  `HKCU\Software\Classes\AppUserModelId`. Es el mecanismo del Windows App SDK para apps sin
  paquete.
- El tema de Windows se pregunta a Tauri (`window.theme()`) y no a `prefers-color-scheme`: WebView2
  guarda en su carpeta de datos el último tema aplicado, así que esa consulta no es fiable.
- Si la tarea del vigilante sufre un pánico, se registra y se reinicia sola a los 5 s. El perfil
  release mantiene `panic = "unwind"` para que esto funcione.

## Licencia

[MIT](LICENSE) © 2026 Andrés García Rivero.

El icono contiene logotipos de terceros (Junta de Andalucía, Gobierno de España y Toshiba). Son
de sus titulares y la licencia MIT no los cubre.
