use crate::{
    core::{AppError, AppResult},
    plugins::Account,
};
use tauri::AppHandle;

pub(crate) async fn read(app: AppHandle, account: Account) -> AppResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(move || native::read(&app, account))
        .await
        .map_err(|_| AppError::Internal)?
}

pub(crate) async fn write(
    app: AppHandle,
    account: Account,
    secret: Option<String>,
) -> AppResult<()> {
    tauri::async_runtime::spawn_blocking(move || native::write(&app, account, secret.as_deref()))
        .await
        .map_err(|_| AppError::Internal)?
}

fn name(account: Account) -> &'static str {
    match account {
        Account::Free => "deepl-free",
        Account::Pro => "deepl-pro",
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    const SERVICE: &str = "io.vtools.launcher";
    const ITEM_NOT_FOUND: i32 = -25300;

    pub fn read(_: &AppHandle, account: Account) -> AppResult<Option<String>> {
        match get_generic_password(SERVICE, name(account)) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| AppError::StorageError),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(AppError::StorageError),
        }
    }

    pub fn write(_: &AppHandle, account: Account, secret: Option<&str>) -> AppResult<()> {
        if let Some(secret) = secret {
            set_generic_password(SERVICE, name(account), secret.as_bytes())
                .map_err(|_| AppError::StorageError)
        } else {
            match delete_generic_password(SERVICE, name(account)) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(AppError::StorageError),
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod native {
    use super::*;
    use std::{fs, io::Write, path::PathBuf};
    use tauri::Manager;
    use windows::Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };

    fn path(app: &AppHandle, account: Account) -> AppResult<PathBuf> {
        Ok(app
            .path()
            .app_data_dir()
            .map_err(|_| AppError::StorageError)?
            .join(format!("{}.dpapi", name(account))))
    }

    pub fn read(app: &AppHandle, account: Account) -> AppResult<Option<String>> {
        let path = path(app, account)?;
        let bytes = match fs::read(path) {
            Ok(bytes) if bytes.len() <= 16 * 1024 => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(AppError::StorageError),
        };
        let plain = match crypt(bytes, false) {
            Ok(plain) => plain,
            Err(_) => return Ok(None),
        };
        Ok(String::from_utf8(plain).ok())
    }

    pub fn write(app: &AppHandle, account: Account, secret: Option<&str>) -> AppResult<()> {
        let path = path(app, account)?;
        let Some(secret) = secret else {
            return match fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(_) => Err(AppError::StorageError),
            };
        };
        let bytes = crypt(secret.as_bytes().to_vec(), true)?;
        let parent = path.parent().ok_or(AppError::StorageError)?;
        fs::create_dir_all(parent).map_err(|_| AppError::StorageError)?;
        let mut file =
            tempfile::NamedTempFile::new_in(parent).map_err(|_| AppError::StorageError)?;
        file.write_all(&bytes).map_err(|_| AppError::StorageError)?;
        file.as_file()
            .sync_all()
            .map_err(|_| AppError::StorageError)?;
        file.persist(path).map_err(|_| AppError::StorageError)?;
        Ok(())
    }

    fn crypt(mut input: Vec<u8>, encrypt: bool) -> AppResult<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB {
            cbData: input.len() as u32,
            pbData: input.as_mut_ptr(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // The input lives through the DPAPI call. DPAPI allocates the result
        // for the current user and transfers an HLOCAL buffer to this caller.
        unsafe {
            if encrypt {
                CryptProtectData(
                    &input,
                    None,
                    None,
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    None,
                    None,
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
            .map_err(|_| AppError::StorageError)?;
            if output.pbData.is_null() {
                return Err(AppError::StorageError);
            }
            let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
            Ok(bytes)
        }
    }
}
