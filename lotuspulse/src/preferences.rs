use lotuspulse_core::{Result, Theme, wide};
use std::{
    io,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::*,
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

fn login_command(home: &Path) -> Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    if !home.is_absolute() {
        return Err("Expected an absolute user profile path".into());
    }
    let path = home.join(".local").join("bin").join("lotuspulse.exe");
    Ok([34]
        .into_iter()
        .chain(path.as_os_str().encode_wide())
        .chain([34, 0])
        .collect())
}

fn home() -> Result<PathBuf> {
    Ok(std::env::var_os("USERPROFILE")
        .ok_or("User profile is unavailable")?
        .into())
}

pub fn set_login(enabled: bool) -> Result<()> {
    let key = wide(RUN);
    let name = wide("LotusPulse");
    let status = if enabled {
        let command = login_command(&home()?)?;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if status == ERROR_SUCCESS || (!enabled && status == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32).into())
    }
}

pub fn login_enabled() -> Result<bool> {
    let expected = login_command(&home()?)?;
    let mut buffer = vec![0u16; 32768];
    let mut bytes = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide("LotusPulse").as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(buffer.get(..bytes as usize / 2) == Some(expected.as_slice())),
        ERROR_FILE_NOT_FOUND => Ok(false),
        error => Err(io::Error::from_raw_os_error(error as i32).into()),
    }
}

pub fn dark(theme: Theme) -> bool {
    match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => {
            let mut light = 1u32;
            let mut size = 4;
            let ok = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    wide(PERSONALIZE).as_ptr(),
                    wide("AppsUseLightTheme").as_ptr(),
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    (&mut light as *mut u32).cast(),
                    &mut size,
                )
            };
            ok == ERROR_SUCCESS && light == 0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_quotes_the_installed_binary_and_preserves_spaces() {
        let cmd = login_command(Path::new(r"X:\Sample Profile")).unwrap();
        assert_eq!(
            String::from_utf16(&cmd[..cmd.len() - 1]).unwrap(),
            r#""X:\Sample Profile\.local\bin\lotuspulse.exe""#
        );
        assert_eq!(cmd.last(), Some(&0));
    }
    #[test]
    fn startup_rejects_a_relative_profile() {
        assert!(login_command(Path::new("profile")).is_err());
    }
}
