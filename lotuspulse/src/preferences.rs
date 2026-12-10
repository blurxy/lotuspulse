use lotuspulse_core::{Config, Result, Theme, wide};
use std::{io, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::*,
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

fn login_command(path: &Path) -> Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    if !path.is_absolute() {
        return Err("Expected an absolute executable path".into());
    }
    Ok([34]
        .into_iter()
        .chain(path.as_os_str().encode_wide())
        .chain([34, 0])
        .collect())
}

pub fn set_login(enabled: bool) -> Result<()> {
    let key = wide(RUN);
    let name = wide("LotusPulse");
    let status = if enabled {
        let command = login_command(&std::env::current_exe()?)?;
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
    let expected = String::from_utf16(&login_command(&std::env::current_exe()?)?)?;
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
        ERROR_SUCCESS => {
            Ok(String::from_utf16_lossy(&buffer[..bytes as usize / 2])
                .eq_ignore_ascii_case(&expected))
        }
        ERROR_FILE_NOT_FOUND => Ok(false),
        error => Err(io::Error::from_raw_os_error(error as i32).into()),
    }
}

/// An already-running tray may be shown after another writer replaced the sidecar.
pub fn refresh_appearance(data: &Path, current: &mut Config) -> Result<bool> {
    let saved = Config::read(data)?;
    let changed = (current.skin(), current.mode()) != (saved.skin(), saved.mode());
    current.skin = saved.skin;
    current.mode = saved.mode;
    current.theme = saved.theme;
    Ok(changed)
}

pub fn dark(theme: Theme) -> bool {
    match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => system_dark("AppsUseLightTheme"),
    }
}

pub fn taskbar_dark() -> bool {
    system_dark("SystemUsesLightTheme")
}

fn system_dark(setting: &str) -> bool {
    let mut light = 1u32;
    let mut size = 4;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(PERSONALIZE).as_ptr(),
            wide(setting).as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    ok == ERROR_SUCCESS && light == 0
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn running_tray_reloads_a_replaced_skin_and_preserves_last_good_on_error() {
        let data = tempfile::tempdir().unwrap();
        let path = data.path().join("appearance.json");
        std::fs::write(&path, r#"{"skin":"fluent-sovereign","mode":"light"}"#).unwrap();
        let mut current = Config::read(data.path()).unwrap();
        std::fs::write(&path, r#"{"skin":"needle-and-lamp","mode":"dark"}"#).unwrap();
        assert!(refresh_appearance(data.path(), &mut current).unwrap());
        assert_eq!(current.skin(), lotuspulse_core::SkinId::NeedleAndLamp);
        assert_eq!(current.mode(), Theme::Dark);
        assert!(!refresh_appearance(data.path(), &mut current).unwrap());
        std::fs::write(&path, "{").unwrap();
        assert!(refresh_appearance(data.path(), &mut current).is_err());
        assert_eq!(current.skin(), lotuspulse_core::SkinId::NeedleAndLamp);
        std::fs::remove_file(path).unwrap();
        assert!(refresh_appearance(data.path(), &mut current).unwrap());
        assert_eq!(current.skin(), lotuspulse_core::SkinId::LotusInInk);
    }

    #[test]
    fn startup_quotes_the_installed_binary_and_preserves_spaces() {
        let cmd = login_command(Path::new(
            r"X:\Sample Profile\Programs\LotusPulse\lotuspulse.exe",
        ))
        .unwrap();
        assert_eq!(
            String::from_utf16(&cmd[..cmd.len() - 1]).unwrap(),
            r#""X:\Sample Profile\Programs\LotusPulse\lotuspulse.exe""#
        );
        assert_eq!(cmd.last(), Some(&0));
    }
    #[test]
    fn startup_rejects_a_relative_profile() {
        assert!(login_command(Path::new("profile")).is_err());
    }
}
