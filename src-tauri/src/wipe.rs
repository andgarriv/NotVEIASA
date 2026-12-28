//! «Borrar datos»: deja la app como recién instalada. No anula nada en la web.

use std::io;

use tauri::{AppHandle, State};
use tokio::sync::mpsc;

use crate::autostart;
use crate::commands::{AppState, CommandError, failed};
use crate::logging;
use crate::paths::AppPaths;
use crate::worker::WorkerCommand;

fn remove_if_exists(path: &std::path::Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Borra los ficheros de la app, uno a uno por su nombre: si no se pudo usar `%APPDATA%`, las
/// carpetas pueden ser la temporal del sistema. La base de datos se vacía aparte (está abierta).
fn remove_files(paths: &AppPaths) -> io::Result<()> {
    remove_if_exists(&paths.contact_file)?;
    remove_if_exists(&paths.config_file)?;
    // Configuraciones dañadas que se apartaron (ver `config::quarantine`).
    if let Some(name) = paths.config_file.file_name().and_then(|n| n.to_str()) {
        let prefix = format!("{name}.danado-");
        for entry in std::fs::read_dir(&paths.root)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                remove_if_exists(&entry.path())?;
            }
        }
    }
    if paths.debug_dir != paths.root && paths.debug_dir.exists() {
        for entry in std::fs::read_dir(&paths.debug_dir)?.flatten() {
            if entry.path().extension().is_some_and(|ext| ext == "html") {
                remove_if_exists(&entry.path())?;
            }
        }
    }
    logging::clear(&paths.logs_dir)
}

#[tauri::command]
pub async fn wipe_data(app: AppHandle, state: State<'_, AppState>) -> Result<(), CommandError> {
    let _catalog = state.catalog_lock.try_lock().map_err(|_| failed("Espera a que terminen de cargarse las estaciones."))?;
    if !state.booking.reset() {
        return Err(failed("Hay una reserva en marcha. Espera a que termine."));
    }
    // Primero se para el vigilante, para que no escriba nada después de borrar.
    let (done, mut stopped) = mpsc::channel(1);
    let sent = state.worker.send(WorkerCommand::Reset(done)).await;
    if sent.is_err() || stopped.recv().await.is_none() {
        return Err(failed("El vigilante no responde; reinicia la app."));
    }
    if let Ok(mut config) = state.config.write() {
        *config = None;
    }
    if let Ok(mut problem) = state.config_problem.write() {
        *problem = None;
    }
    if let Ok(mut contact) = state.contact.write() {
        *contact = None;
    }

    // Un fallo no impide borrar el resto.
    let mut problems: Vec<String> = Vec::new();
    problems.extend(autostart::reset(&app).err());
    problems.extend(state.store.clear().err().map(|e| e.to_string()));
    problems.extend(remove_files(&state.paths).err().map(|e| e.to_string()));
    if !problems.is_empty() {
        let detail = problems.join("; ");
        tracing::error!("Borrado incompleto: {detail}");
        return Err(failed(format!("No se han podido borrar todos los datos. Inténtalo otra vez. ({detail})")));
    }
    logging::set_secrets::<&str>(&[]);
    tracing::info!("Datos borrados");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_app_files_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(dir.path()).unwrap();
        let old_log = paths.logs_dir.join("notveiasa.2026-12-01.log");
        let current_log = paths.logs_dir.join("notveiasa.2026-12-02.log");
        let damaged = dir.path().join("config.json.danado-20261201-101010");
        let page = paths.debug_dir.join("pagina.html");
        let foreign = dir.path().join("otro.txt");
        for file in [&paths.config_file, &paths.contact_file, &old_log, &current_log, &damaged, &page, &foreign] {
            std::fs::write(file, "x").unwrap();
        }
        remove_files(&paths).unwrap();
        for file in [&paths.config_file, &paths.contact_file, &old_log, &damaged, &page] {
            assert!(!file.exists(), "{}", file.display());
        }
        assert_eq!(std::fs::read(&current_log).unwrap(), b"", "el log abierto se vacía");
        assert!(foreign.exists());
        remove_files(&paths).unwrap();
    }
}
