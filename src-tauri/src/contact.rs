//! Datos de contacto de la reserva asistida, guardados en disco cifrados. En Windows, con DPAPI: solo
//! los puede descifrar el mismo usuario en este equipo. En Android, con una clave del Keystore que no
//! sale del móvil.

use std::io;
use std::path::Path;

use crate::booking::BookingContact;

#[cfg(target_os = "android")]
use crate::android::{protect, unprotect};
#[cfg(windows)]
use dpapi::{protect, unprotect};

#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;
    use std::io;

    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        let len = u32::try_from(data.len()).map_err(io::Error::other)?;
        Ok(CRYPT_INTEGER_BLOB { cbData: len, pbData: data.as_ptr().cast_mut() })
    }

    /// Copia el resultado de DPAPI y libera su memoria.
    ///
    /// # Safety
    /// `output` tiene que ser la salida de una llamada a DPAPI que haya ido bien.
    unsafe fn take(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        unsafe {
            let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(output.pbData.cast::<c_void>())));
            data
        }
    }

    pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(data)?;
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` apunta a `data`, que vive durante la llamada; DPAPI no lo modifica.
        unsafe {
            CryptProtectData(&input, PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
                .map_err(io::Error::other)?;
            Ok(take(output))
        }
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(data)?;
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: como en `protect`.
        unsafe {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
                .map_err(io::Error::other)?;
            Ok(take(output))
        }
    }
}

/// Guarda los datos; con `None`, los borra.
pub fn save(path: &Path, contact: Option<&BookingContact>) -> io::Result<()> {
    let Some(contact) = contact else {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    std::fs::write(path, protect(&serde_json::to_vec(contact)?)?)
}

/// `None` si no hay datos guardados o no se pueden usar (otro equipo o usuario, fichero dañado).
pub fn load(path: &Path) -> Option<BookingContact> {
    let encrypted = std::fs::read(path).ok()?;
    let contact: Option<BookingContact> =
        unprotect(&encrypted).ok().and_then(|data| serde_json::from_slice(&data).ok());
    if contact.is_none() {
        tracing::warn!("No se pudieron leer los datos de contacto guardados");
    }
    contact.filter(|c| c.validate().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_is_saved_encrypted_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("contact.bin");
        let contact = BookingContact {
            name: "Ana".into(),
            surname: "Ejemplo".into(),
            postal_code: "41001".into(),
            phone: "600000000".into(),
            email: "ana@example.com".into(),
        };
        assert!(load(&path).is_none());
        save(&path, Some(&contact)).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("ana@example.com"), "no va en claro");
        assert!(load(&path) == Some(contact));
        save(&path, None).unwrap();
        assert!(!path.exists());
        save(&path, None).unwrap();
    }
}
