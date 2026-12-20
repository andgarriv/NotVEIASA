//! Rutas de datos de la app: todo vive en `%APPDATA%\NotVEIASA\`.

use std::io;
use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "NotVEIASA";
/// Carpeta de la versión anterior (cuando la app se llamaba "ITV Watcher").
const OLD_APP_DIR_NAME: &str = "ITVWatcher";
/// Lo que se trae de la versión anterior: la configuración y el historial de avisos.
const MIGRATED_FILES: [&str; 2] = ["config.json", "state.db"];

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub config_file: PathBuf,
    pub db_file: PathBuf,
    pub logs_dir: PathBuf,
    pub debug_dir: PathBuf,
    /// Si al arrancar se copiaron los datos de la versión anterior (para dejarlo en el log).
    pub migrated: bool,
}

impl AppPaths {
    /// `%APPDATA%\NotVEIASA` (AppData\Roaming). Crea las carpetas si no existen y, la primera
    /// vez, copia los datos de la versión anterior si los hay.
    pub fn resolve() -> io::Result<Self> {
        let base = directories::BaseDirs::new()
            .ok_or_else(|| io::Error::other("No se encontró la carpeta %APPDATA% del usuario"))?;
        let root = base.config_dir().join(APP_DIR_NAME);
        let migrated = migrate_from(&base.config_dir().join(OLD_APP_DIR_NAME), &root);
        Ok(Self { migrated, ..Self::under(&root)? })
    }

    /// Estructura de carpetas bajo una raíz concreta (también se usa en los tests).
    pub fn under(root: &Path) -> io::Result<Self> {
        let paths = Self {
            root: root.to_path_buf(),
            config_file: root.join("config.json"),
            db_file: root.join("state.db"),
            logs_dir: root.join("logs"),
            debug_dir: root.join("debug"),
            migrated: false,
        };
        std::fs::create_dir_all(&paths.logs_dir)?;
        std::fs::create_dir_all(&paths.debug_dir)?;
        Ok(paths)
    }
}

/// Copia la configuración de la carpeta antigua si la nueva aún no tiene ninguna. La carpeta
/// antigua no se toca (la versión anterior puede seguir abierta). Devuelve si copió algo.
/// Un fallo aquí no impide arrancar: en el peor caso hay que configurar de nuevo.
fn migrate_from(old_root: &Path, new_root: &Path) -> bool {
    if new_root.join("config.json").exists() || !old_root.join("config.json").exists() {
        return false;
    }
    if std::fs::create_dir_all(new_root).is_err() {
        return false;
    }
    let mut copied = false;
    for name in MIGRATED_FILES {
        let from = old_root.join(name);
        if from.exists() && std::fs::copy(&from, new_root.join(name)).is_ok() {
            copied = true;
        }
    }
    copied
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_version_data_is_copied_once() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join(OLD_APP_DIR_NAME);
        let new = dir.path().join(APP_DIR_NAME);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("config.json"), "{\"viejo\":true}").unwrap();
        std::fs::write(old.join("state.db"), "db").unwrap();

        assert!(migrate_from(&old, &new));
        assert_eq!(std::fs::read_to_string(new.join("config.json")).unwrap(), "{\"viejo\":true}");
        assert_eq!(std::fs::read_to_string(new.join("state.db")).unwrap(), "db");
        assert!(old.join("config.json").exists(), "la carpeta antigua no se toca");

        // Con configuración nueva ya presente no se vuelve a copiar.
        std::fs::write(old.join("config.json"), "{\"otro\":true}").unwrap();
        assert!(!migrate_from(&old, &new));
        assert_eq!(std::fs::read_to_string(new.join("config.json")).unwrap(), "{\"viejo\":true}");
    }

    #[test]
    fn nothing_to_migrate_without_previous_config() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!migrate_from(&dir.path().join("no-existe"), &dir.path().join(APP_DIR_NAME)));
        assert!(!dir.path().join(APP_DIR_NAME).exists());
    }
}
