//! Client for the optional, per-user ACL'd privileged RPM reader service.

use serde::Deserialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    sync::{Arc, RwLock},
    thread,
    time::Duration,
};
use std::sync::OnceLock;

const PIPE_PATH: &str = r"\\.\pipe\AquaControl.SensorBroker.v1";
static SETUP_LAUNCH_STATUS: OnceLock<RwLock<Option<String>>> = OnceLock::new();

pub fn setup_launch_status() -> Option<String> {
    SETUP_LAUNCH_STATUS
        .get()
        .and_then(|status| status.read().ok().and_then(|status| status.clone()))
}

pub fn setup_result_message() -> Option<String> {
    read_setup_result()
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SensorBrokerSnapshot {
    pub fan_rpm: Option<f64>,
    pub fan_rpm_source: Option<String>,
    pub status: String,
}

pub struct SensorBrokerClient {
    snapshot: Arc<RwLock<SensorBrokerSnapshot>>,
}

impl SensorBrokerClient {
    pub fn start() -> Self {
        let snapshot = Arc::new(RwLock::new(SensorBrokerSnapshot {
            status: "RPM broker is not installed or not running".to_owned(),
            ..SensorBrokerSnapshot::default()
        }));
        let thread_snapshot = Arc::clone(&snapshot);
        let _ = thread::Builder::new()
            .name("privileged-rpm-broker".to_owned())
            .spawn(move || loop {
                let next = read_snapshot().unwrap_or_else(|error| SensorBrokerSnapshot {
                    status: if error.kind() == std::io::ErrorKind::NotFound {
                        setup_launch_status()
                            .or_else(|| {
                                read_setup_result().map(|msg| {
                                    if msg.eq_ignore_ascii_case("RPM broker installed and started.") {
                                        "RPM broker is installed but stopped — click Enable / Repair RPM Reader".to_owned()
                                    } else {
                                        msg
                                    }
                                })
                            })
                            .unwrap_or_else(|| "RPM broker is not installed or not running".to_owned())
                    } else {
                        format!("RPM broker unavailable: {error}")
                    },
                    ..SensorBrokerSnapshot::default()
                });
                *thread_snapshot
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
                thread::sleep(Duration::from_secs(1));
            });
        Self { snapshot }
    }

    pub fn snapshot(&self) -> SensorBrokerSnapshot {
        self.snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

fn write_setup_result(message: &str) {
    let Some(root) = std::env::var_os("PROGRAMDATA") else {
        return;
    };
    let dir = std::path::PathBuf::from(root)
        .join("AquaControlStudio")
        .join("SensorBroker");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("setup-status.txt"), message.as_bytes());
}

fn read_setup_result() -> Option<String> {
    let root = std::env::var_os("PROGRAMDATA")?;
    let path = std::path::PathBuf::from(root)
        .join("AquaControlStudio")
        .join("SensorBroker")
        .join("setup-status.txt");
    std::fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(target_os = "windows")]
fn read_snapshot() -> std::io::Result<SensorBrokerSnapshot> {
    use windows::{
        core::PCWSTR,
        Win32::System::Pipes::WaitNamedPipeW,
    };

    let pipe_name: Vec<u16> = PIPE_PATH.encode_utf16().chain(Some(0)).collect();
    let available = unsafe { WaitNamedPipeW(PCWSTR(pipe_name.as_ptr()), 100) }.as_bool();
    if !available {
        return Err(std::io::Error::last_os_error());
    }
    let mut pipe = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(PIPE_PATH)?;
    pipe.write_all(b"READ_RPM\n")?;
    pipe.flush()?;
    let mut response = String::new();
    BufReader::new(pipe).take(8192).read_line(&mut response)?;
    serde_json::from_str(&response).map_err(|error| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
    })
}

#[cfg(not(target_os = "windows"))]
fn read_snapshot() -> std::io::Result<SensorBrokerSnapshot> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "the privileged RPM broker is Windows-only",
    ))
}

#[cfg(not(target_os = "windows"))]
pub fn launch_install() -> anyhow::Result<()> {
    anyhow::bail!("the privileged RPM broker is available only on Windows")
}

#[cfg(target_os = "windows")]
pub fn launch_install() -> anyhow::Result<()> {
    launch_script(false)
}

#[cfg(target_os = "windows")]
pub fn launch_uninstall() -> anyhow::Result<()> {
    launch_script(true)
}

#[cfg(not(target_os = "windows"))]
pub fn launch_uninstall() -> anyhow::Result<()> {
    anyhow::bail!("the privileged RPM broker is available only on Windows")
}

#[cfg(target_os = "windows")]
pub fn run_elevated_script_hidden(uninstall: bool, allowed_sid: Option<&str>) -> anyhow::Result<()> {
    let res = run_elevated_script_hidden_inner(uninstall, allowed_sid);
    if let Err(ref error) = res {
        write_setup_result(&format!("RPM broker setup failed: {error:#}"));
    }
    res
}

#[cfg(target_os = "windows")]
fn run_elevated_script_hidden_inner(uninstall: bool, allowed_sid: Option<&str>) -> anyhow::Result<()> {
    use anyhow::{anyhow, Context};
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    write_setup_result("RPM broker setup started...");

    let app_dir = std::env::current_exe()
        .context("locate the running AquaControl executable")?
        .parent()
        .ok_or_else(|| anyhow!("AquaControl executable has no parent directory"))?
        .to_path_buf();
    let package_dir = app_dir.join("sensor-broker");
    let script = package_dir.join("install-broker.ps1");
    let broker = package_dir.join("aio-lcd-sensor-broker.exe");
    if !script.is_file() || (!uninstall && !broker.is_file()) {
        return Err(anyhow!("the RPM broker installer package is missing beside AquaControl"));
    }

    let powershell = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_default())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !powershell.is_file() {
        return Err(anyhow!("Windows PowerShell was not found"));
    }

    let mut cmd = Command::new(powershell);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .current_dir(&package_dir)
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script);
    if uninstall {
        cmd.arg("-Uninstall");
    } else {
        let sid = match allowed_sid.filter(|s| s.starts_with("S-1-")) {
            Some(s) => s.to_owned(),
            None => current_user_sid()?,
        };
        cmd.args(["-AllowedSid", &sid, "-SourceExe"]).arg(&broker);
    }
    let output = cmd.output().context("run PowerShell RPM broker setup")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit code {:?}", output.status.code())
        };
        return Err(anyhow!("{detail}"));
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn run_elevated_script_hidden(_uninstall: bool, _allowed_sid: Option<&str>) -> anyhow::Result<()> {
    anyhow::bail!("the privileged RPM broker is available only on Windows")
}

#[cfg(target_os = "windows")]
fn launch_script(uninstall: bool) -> anyhow::Result<()> {
    use anyhow::{anyhow, Context};
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::{CloseHandle, RPC_E_CHANGED_MODE, WAIT_OBJECT_0},
            System::{
                Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
                Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE},
            },
            UI::{
                Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
                WindowsAndMessaging::SW_HIDE,
            },
        },
    };

    let current_exe = std::env::current_exe().context("locate the running AquaControl executable")?;
    let app_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("AquaControl executable has no parent directory"))?
        .to_path_buf();
    let package_dir = app_dir.join("sensor-broker");
    let script = package_dir.join("install-broker.ps1");
    let broker = package_dir.join("aio-lcd-sensor-broker.exe");
    if !script.is_file() || (!uninstall && !broker.is_file()) {
        return Err(anyhow!("the RPM broker installer package is missing beside AquaControl"));
    }

    let launch_status = SETUP_LAUNCH_STATUS.get_or_init(|| RwLock::new(None));

    if is_current_process_elevated() {
        *launch_status
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some("Running RPM broker setup…".to_owned());
        let res = run_elevated_script_hidden(uninstall, None);
        *launch_status
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        return res;
    }

    let flag = if uninstall {
        "--elevated-broker-uninstall".to_owned()
    } else if let Ok(sid) = current_user_sid() {
        format!("--elevated-broker-install --allowed-sid {sid}")
    } else {
        "--elevated-broker-install".to_owned()
    };
    let params: Vec<u16> = flag.encode_utf16().chain(Some(0)).collect();
    let executable: Vec<u16> = current_exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let directory: Vec<u16> = app_dir.as_os_str().encode_wide().chain(Some(0)).collect();
    *launch_status
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some("Waiting for Windows UAC setup…".to_owned());

    let com_result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if com_result.0 < 0 && com_result != RPC_E_CHANGED_MODE {
        *launch_status
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        return Err(anyhow!(
            "Could not initialize Windows shell for UAC setup (HRESULT 0x{:08X})",
            com_result.0 as u32
        ));
    }

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(executable.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        lpDirectory: PCWSTR(directory.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if com_result.0 >= 0 {
        unsafe { CoUninitialize() };
    }
    if let Err(err) = ok {
        *launch_status
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        return Err(anyhow!("Windows did not start RPM broker setup: {err}"));
    }

    let mut exit_code = 0u32;
    if !sei.hProcess.is_invalid() {
        unsafe {
            let wait = WaitForSingleObject(sei.hProcess, INFINITE);
            if wait == WAIT_OBJECT_0 {
                let _ = GetExitCodeProcess(sei.hProcess, &mut exit_code);
            }
            let _ = CloseHandle(sei.hProcess);
        }
    }

    *launch_status
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

    if exit_code != 0 {
        let msg = read_setup_result()
            .unwrap_or_else(|| format!("RPM broker setup failed (exit code {exit_code})"));
        return Err(anyhow!("{msg}"));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_current_process_elevated() -> bool {
    use std::mem::size_of;
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

#[cfg(target_os = "windows")]
fn current_user_sid() -> anyhow::Result<String> {
    use anyhow::{anyhow, Context};
    let system_root = std::env::var_os("WINDIR").unwrap_or_default();
    let whoami = std::path::PathBuf::from(system_root).join(r"System32\whoami.exe");
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new(whoami)
        .creation_flags(0x0800_0000)
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .context("read the current user's SID")?;
    if !output.status.success() {
        return Err(anyhow!("whoami could not return the current user's SID"));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let start = text
        .rfind("S-1-")
        .ok_or_else(|| anyhow!("whoami output did not include a Windows SID"))?;
    let suffix: String = text[start + 4..]
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '-')
        .collect();
    let sid = format!("S-1-{suffix}");
    if sid.len() < 7 || !sid.starts_with("S-1-") {
        return Err(anyhow!("whoami returned a malformed Windows SID"));
    }
    Ok(sid)
}
