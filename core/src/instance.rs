use crate::{Result, wide};
use std::{io, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE},
    System::Threading::{CreateMutexW, MUTEX_MODIFY_STATE, OpenMutexW},
};

pub fn window_class(data: &Path) -> String {
    // Keep the name stable across builds and scope isolated data directories independently.
    let mut hash = 0xcbf29ce484222325u64;
    for unit in data.to_string_lossy().to_lowercase().encode_utf16() {
        hash = (hash ^ u64::from(unit)).wrapping_mul(0x100000001b3);
    }
    format!("blurxy.LotusPulse.Panel.{hash:016x}")
}

fn mutex_name(data: &Path) -> Vec<u16> {
    wide(&format!(r"Local\{}", window_class(data)))
}

pub struct Instance(HANDLE);

impl Instance {
    pub fn start(data: &Path) -> Result<Option<Self>> {
        let handle = unsafe { CreateMutexW(null_mut(), 0, mutex_name(data).as_ptr()) };
        let error = unsafe { GetLastError() };
        if handle.is_null() {
            return Err(io::Error::from_raw_os_error(error as i32).into());
        }
        let instance = Self(handle);
        Ok((error != ERROR_ALREADY_EXISTS).then_some(instance))
    }

    pub fn running(data: &Path) -> Result<bool> {
        let handle = unsafe { OpenMutexW(MUTEX_MODIFY_STATE, 0, mutex_name(data).as_ptr()) };
        if !handle.is_null() {
            drop(Self(handle));
            return Ok(true);
        }
        let error = unsafe { GetLastError() };
        if error == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        Err(io::Error::from_raw_os_error(error as i32).into())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}
