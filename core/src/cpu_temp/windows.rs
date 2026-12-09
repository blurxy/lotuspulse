use super::{FILE, Sample};
use crate::{Result, wide};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    slice,
};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, ERROR_DIR_NOT_EMPTY, LocalFree},
    Security::{
        ACE_HEADER, ACL,
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
            SE_FILE_OBJECT,
        },
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetSecurityDescriptorControl,
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, SE_DACL_PROTECTED, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateDirectoryW, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo, READ_CONTROL,
        SetFileInformationByHandle,
    },
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath},
};

const DIRECTORY_SECURITY: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";

pub(super) fn program_data() -> io::Result<PathBuf> {
    unsafe {
        let mut path = null_mut();
        let code = SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, null_mut(), &mut path);
        if code < 0 {
            return Err(io::Error::other(format!(
                "Cannot locate ProgramData ({code:#x})"
            )));
        }
        let length = (0..).take_while(|&i| *path.add(i) != 0).count();
        let folder = OsString::from_wide(slice::from_raw_parts(path, length));
        CoTaskMemFree(path.cast());
        Ok(PathBuf::from(folder).join("LotusPulse"))
    }
}

struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let mut descriptor = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl).as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(descriptor))
    }

    fn create_directory(&self, path: &Path) -> io::Result<()> {
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        };
        if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
                return Err(error);
            }
        }
        Ok(())
    }

    fn for_file(file: &File) -> io::Result<Self> {
        let mut descriptor = null_mut();
        let result = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if result != 0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        Ok(Self(descriptor))
    }

    fn matches(&self, expected: &Self) -> bool {
        unsafe {
            let (mut control, mut revision) = (0, 0);
            let (mut owner, mut expected_owner) = (null_mut(), null_mut());
            let mut defaulted = 0;
            // An untrusted owner can rewrite a DACL even when all its ACEs are correct.
            if GetSecurityDescriptorControl(self.0, &mut control, &mut revision) == 0
                || control & SE_DACL_PROTECTED == 0
                || GetSecurityDescriptorOwner(self.0, &mut owner, &mut defaulted) == 0
                || GetSecurityDescriptorOwner(expected.0, &mut expected_owner, &mut defaulted) == 0
                || owner.is_null()
                || expected_owner.is_null()
                || EqualSid(owner, expected_owner) == 0
            {
                return false;
            }

            let (mut actual, mut template) = (null_mut(), null_mut());
            let mut present = 0;
            GetSecurityDescriptorDacl(self.0, &mut present, &mut actual, &mut defaulted) != 0
                && present != 0
                && !actual.is_null()
                && GetSecurityDescriptorDacl(
                    expected.0,
                    &mut present,
                    &mut template,
                    &mut defaulted,
                ) != 0
                && (*actual).AceCount == (*template).AceCount
                && (0..u32::from((*template).AceCount)).all(|index| {
                    matches!((ace(&*actual, index), ace(&*template, index)),
                        (Some(left), Some(right)) if left == right)
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn validates_descriptors_with_a_protected_dacl_and_explicit_owner() {
        let actual = Descriptor::from_sddl(DIRECTORY_SECURITY).unwrap();
        let expected = Descriptor::from_sddl(DIRECTORY_SECURITY).unwrap();
        assert!(actual.matches(&expected));
    }

    #[test]
    fn rejects_a_directory_with_inherited_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let error = open_checked(dir.path(), 0).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("protected ACL"));
    }

    #[test]
    fn rejects_a_junction_without_touching_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        let junction = dir.path().join("junction");
        fs::create_dir(&target).unwrap();
        let output = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/j"])
            .arg(&junction)
            .arg(&target)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let result = open_checked(&junction, 0);
        fs::remove_dir(junction).unwrap();
        let error = result.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("regular CPU temperature directory")
        );
        assert!(target.is_dir());
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn ace(acl: &ACL, index: u32) -> Option<&[u8]> {
    let mut entry = null_mut();
    unsafe {
        if GetAce(acl, index, &mut entry) == 0 {
            return None;
        }
        let length = usize::from((*entry.cast::<ACE_HEADER>()).AceSize);
        Some(slice::from_raw_parts(entry.cast::<u8>(), length))
    }
}

pub(super) fn open_checked(path: &Path, access: u32) -> io::Result<File> {
    // Open the leaf itself and keep it pinned without FILE_SHARE_DELETE while using its path.
    let directory = OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES | access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let attributes = directory.metadata()?.file_attributes();
    if attributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
        != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(io::Error::other(
            "Expected a regular CPU temperature directory",
        ));
    }
    let expected = Descriptor::from_sddl(DIRECTORY_SECURITY)?;
    if !Descriptor::for_file(&directory)?.matches(&expected) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "CPU temperature directory must have an Administrators owner and the LotusPulse protected ACL",
        ));
    }
    Ok(directory)
}

pub struct SampleDirectory {
    path: PathBuf,
    _directory: File,
}

impl SampleDirectory {
    pub fn create() -> Result<Self> {
        let path = program_data()?;
        Descriptor::from_sddl(DIRECTORY_SECURITY)?.create_directory(&path)?;
        let directory = open_checked(&path, 0)?;
        Ok(Self {
            path,
            _directory: directory,
        })
    }

    pub fn publish(&self, sample: &Sample) -> Result<()> {
        sample.publish(&self.path)
    }

    pub fn create_probe_log(&self) -> io::Result<File> {
        File::create(self.path.join("probe.txt"))
    }

    pub fn remove() -> Result<()> {
        let path = program_data()?;
        let directory = match open_checked(&path, DELETE) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        match fs::remove_file(path.join(FILE)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        if unsafe {
            SetFileInformationByHandle(
                directory.as_raw_handle(),
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            // Preserve any contents other than the sample.
            if error.raw_os_error() != Some(ERROR_DIR_NOT_EMPTY as i32) {
                return Err(error.into());
            }
        }
        Ok(())
    }
}
