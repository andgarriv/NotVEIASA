//! Logs con rotación diaria y enmascarado de datos personales.
//!
//! Todo lo que se escribe en el log (y en los HTML de depuración) pasa por [`redact`], que
//! sustituye la matrícula, el bastidor y la fecha de matriculación configurados por su versión
//! enmascarada (`1234***`). Así ningún mensaje de error de una librería puede filtrarlos.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use tracing_appender::non_blocking::{NonBlocking, WorkerGuard};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::fmt::time::ChronoLocal;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const LOG_PREFIX: &str = "notveiasa";
const LOG_SUFFIX: &str = "log";
const MAX_LOG_FILES: usize = 14;
const MAX_DEBUG_FILES: usize = 20;

/// Pares (secreto, versión enmascarada), del más largo al más corto.
static SECRETS: RwLock<Vec<(String, String)>> = RwLock::new(Vec::new());

/// Enmascara un dato personal dejando visible como mucho la mitad (máx. 4 caracteres):
/// `1234BCD` → `1234***`, `123456` → `123***`.
pub fn mask(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let visible = chars.len().div_ceil(2).min(4);
    let mut out: String = chars.iter().take(visible).collect();
    out.push_str(&"*".repeat(chars.len() - visible));
    out
}

/// Registra los datos que nunca deben aparecer en claro en logs ni ficheros de depuración.
pub fn set_secrets<S: AsRef<str>>(values: &[S]) {
    let mut pairs: Vec<(String, String)> = values
        .iter()
        .map(|v| v.as_ref().trim().to_string())
        .filter(|v| v.chars().count() >= 3)
        .map(|v| {
            let masked = mask(&v);
            (v, masked)
        })
        .collect();
    pairs.sort_by_key(|(secret, _)| std::cmp::Reverse(secret.len()));
    pairs.dedup_by(|a, b| a.0 == b.0);
    if let Ok(mut guard) = SECRETS.write() {
        *guard = pairs;
    }
}

/// Sustituye los datos personales registrados por su versión enmascarada.
pub fn redact(text: &str) -> String {
    let Ok(secrets) = SECRETS.read() else {
        return text.to_string();
    };
    let mut out = text.to_string();
    for (secret, masked) in secrets.iter() {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), masked);
        }
    }
    out
}

/// Escritor que enmascara cada línea antes de pasarla al destino real.
#[derive(Clone)]
struct RedactingMakeWriter<M> {
    inner: M,
}

struct RedactingWriter<W> {
    inner: W,
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        self.inner.write_all(redact(&text).as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for RedactingMakeWriter<M> {
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter { inner: self.inner.make_writer() }
    }
}

/// Inicia el registro en `logs_dir` con rotación diaria (se conservan 14 días).
/// Hay que conservar el `WorkerGuard` devuelto mientras viva la app.
pub fn init(logs_dir: &Path) -> Result<WorkerGuard, String> {
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_PREFIX)
        .filename_suffix(LOG_SUFFIX)
        .max_log_files(MAX_LOG_FILES)
        .build(logs_dir)
        .map_err(|e| format!("No se pudo crear el fichero de log: {e}"))?;
    let (writer, guard): (NonBlocking, WorkerGuard) = tracing_appender::non_blocking(appender);

    let filter = Targets::new()
        .with_default(LevelFilter::WARN)
        .with_target("itv_watcher_lib", LevelFilter::INFO);

    // Hora local, la misma que muestra la ventana.
    let timer = || ChronoLocal::new("%Y-%m-%d %H:%M:%S".to_string());
    let file_layer = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_target(false)
        .with_timer(timer())
        .with_writer(RedactingMakeWriter { inner: writer });

    let console_layer = cfg!(debug_assertions).then(|| {
        tracing_subscriber::fmt::layer()
            .with_target(false)
            .with_timer(timer())
            .with_writer(RedactingMakeWriter { inner: io::stdout })
    });

    tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(console_layer)
        .try_init()
        .map_err(|e| format!("No se pudo iniciar el registro: {e}"))?;
    Ok(guard)
}

/// Fichero de log más reciente (el nombre incluye la fecha, así que el orden alfabético sirve).
fn newest_log_file(logs_dir: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(logs_dir)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(LOG_PREFIX) && n.ends_with(LOG_SUFFIX))
        })
        .collect();
    files.sort();
    files.pop()
}

/// Últimas `lines` líneas del log más reciente.
pub fn tail(logs_dir: &Path, lines: usize) -> Vec<String> {
    let Some(file) = newest_log_file(logs_dir) else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(file) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    all[start..].iter().map(|l| (*l).to_string()).collect()
}

/// Guarda (enmascarado) el HTML de una página inesperada para analizarla después.
/// Conserva solo los 20 ficheros más recientes.
pub fn save_debug_html(debug_dir: &Path, context: &str, html: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(debug_dir)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let safe_context: String = context
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = debug_dir.join(format!("{stamp}-{safe_context}.html"));
    std::fs::write(&path, redact(html))?;

    let mut files: Vec<PathBuf> = std::fs::read_dir(debug_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "html"))
        .collect();
    files.sort();
    let excess = files.len().saturating_sub(MAX_DEBUG_FILES);
    for old in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_at_most_half_and_four_chars() {
        assert_eq!(mask("1234BCD"), "1234***");
        assert_eq!(mask("123456"), "123***");
        assert_eq!(mask("VF1AA000000123456"), "VF1A*************");
        assert_eq!(mask("AB"), "A*");
        assert_eq!(mask(""), "");
    }

    #[test]
    fn redact_replaces_registered_secrets() {
        set_secrets(&["1234BCD", "123456", "x"]);
        let text = "matricula=1234BCD&bastidor=123456 y 1234BCD otra vez";
        assert_eq!(redact(text), "matricula=1234***&bastidor=123*** y 1234*** otra vez");
        set_secrets::<&str>(&[]);
        assert_eq!(redact("1234BCD"), "1234BCD");
    }
}
