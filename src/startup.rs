#[cfg(target_os = "windows")]
mod platform {
    use anyhow::{anyhow, Context, Result};
    use windows::{
        core::w,
        Win32::System::Registry::{
            RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
            RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
            REG_VALUE_TYPE,
        },
    };

    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_SUCCESS: u32 = 0;

    struct RegistryKey(HKEY);

    impl Drop for RegistryKey {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    pub fn is_enabled() -> Result<bool> {
        let key = match open_run_key(KEY_QUERY_VALUE) {
            Ok(key) => key,
            Err(code) if code == ERROR_FILE_NOT_FOUND => return Ok(false),
            Err(code) => return Err(registry_error("open the current-user startup key", code)),
        };

        let mut value_type = REG_VALUE_TYPE(0);
        let mut byte_count = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                w!("AquaControlStudio"),
                None,
                Some(&mut value_type),
                None,
                Some(&mut byte_count),
            )
        };
        if status.0 == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if status.0 != ERROR_SUCCESS {
            return Err(registry_error("read the startup setting", status.0));
        }
        Ok(value_type == REG_SZ && byte_count > 0)
    }

    pub fn set_enabled(enabled: bool) -> Result<()> {
        if enabled {
            let mut handle = HKEY::default();
            let status = unsafe {
                RegCreateKeyW(
                    HKEY_CURRENT_USER,
                    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                    &mut handle,
                )
            };
            if status.0 != ERROR_SUCCESS {
                return Err(registry_error(
                    "create the current-user startup key",
                    status.0,
                ));
            }
            let key = RegistryKey(handle);
            let executable = std::env::current_exe().context("locate the running application")?;
            use std::os::windows::ffi::OsStrExt;
            let mut wide = vec![b'"' as u16];
            wide.extend(executable.as_os_str().encode_wide());
            wide.extend("\" --tray".encode_utf16());
            wide.push(0);
            let data: Vec<u8> = wide.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            let status = unsafe {
                RegSetValueExW(key.0, w!("AquaControlStudio"), None, REG_SZ, Some(&data))
            };
            if status.0 != ERROR_SUCCESS {
                return Err(registry_error(
                    "save the current-user startup setting",
                    status.0,
                ));
            }
            Ok(())
        } else {
            let key = match open_run_key(KEY_SET_VALUE) {
                Ok(key) => key,
                Err(code) if code == ERROR_FILE_NOT_FOUND => return Ok(()),
                Err(code) => return Err(registry_error("open the current-user startup key", code)),
            };
            let status = unsafe { RegDeleteValueW(key.0, w!("AquaControlStudio")) };
            if status.0 == ERROR_SUCCESS || status.0 == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(registry_error(
                    "remove the current-user startup setting",
                    status.0,
                ))
            }
        }
    }

    fn open_run_key(
        access: windows::Win32::System::Registry::REG_SAM_FLAGS,
    ) -> std::result::Result<RegistryKey, u32> {
        let mut handle = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                None,
                access,
                &mut handle,
            )
        };
        if status.0 == ERROR_SUCCESS {
            Ok(RegistryKey(handle))
        } else {
            Err(status.0)
        }
    }

    fn registry_error(action: &str, code: u32) -> anyhow::Error {
        anyhow!("could not {action} (Windows error {code})")
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use anyhow::{bail, Result};

    pub fn is_enabled() -> Result<bool> {
        Ok(false)
    }

    pub fn set_enabled(_enabled: bool) -> Result<()> {
        bail!("Windows startup registration is available only on Windows")
    }
}

pub use platform::{is_enabled, set_enabled};
