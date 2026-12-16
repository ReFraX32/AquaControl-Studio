//! Explicit, integrity-checked launcher for the optional PawnIO installer
//! and external sensor tools (HWiNFO, MSI Afterburner).
//!
//! No third-party installers are bundled in the repository or release ZIP.
//! When the user chooses to install PawnIO, this module checks a local cache
//! or downloads the official installer on demand, verifies its SHA-256 hash,
//! and invokes Windows UAC (`runas`) while the dashboard itself stays `asInvoker`.

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(target_os = "windows")]
const PAWNIO_SHA256: &str = "A3A46226C5E2824F4CDD42BE0EECBABFC672C86F7889710F5AB1E6AD385B47A0";
#[cfg(target_os = "windows")]
const PAWNIO_DOWNLOAD_URL: &str =
    "https://github.com/namazso/PawnIO.Setup/releases/latest/download/PawnIO_setup.exe";

#[cfg(target_os = "windows")]
pub fn installer_status() -> Result<String> {
    if let Ok(path) = cached_installer_path() {
        if path.is_file() && verify_installer(&path).is_ok() {
            return Ok(
                "Official PawnIO 2.2 installer ready · installs only when you choose Enable"
                    .to_owned(),
            );
        }
    }
    Ok("Downloads & verifies official PawnIO 2.2 from GitHub when you click Enable".to_owned())
}

#[cfg(target_os = "windows")]
pub fn launch_install() -> Result<()> {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };

    let path = ensure_verified_installer()?;
    let file = wide_null(path.as_os_str());
    let working_directory = wide_null(
        path.parent()
            .ok_or_else(|| anyhow!("installer has no parent directory"))?
            .as_os_str(),
    );
    let instance = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(file.as_ptr()),
            w!("-install"),
            PCWSTR(working_directory.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    if instance.0 as usize <= 32 {
        return Err(anyhow!(
            "Windows did not start the optional sensor installer (ShellExecute code {})",
            instance.0 as usize
        ));
    }
    Ok(())
}

/// Opens an `https://` URL in the user's default web browser.
#[cfg(target_os = "windows")]
pub fn open_url(url: &str) -> Result<()> {
    use windows::{
        core::{w, PCWSTR},
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };

    if !url.starts_with("https://") {
        bail!("only HTTPS URLs may be opened");
    }
    let wide = wide_null(std::ffi::OsStr::new(url));
    let instance = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if instance.0 as usize <= 32 {
        bail!("could not open browser (ShellExecute code {})", instance.0 as usize);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn ensure_verified_installer() -> Result<PathBuf> {
    if let Ok(bundled) = bundled_installer_path() {
        if bundled.is_file() && verify_installer(&bundled).is_ok() {
            return Ok(bundled);
        }
    }

    let cache_path = cached_installer_path()?;
    if cache_path.is_file() && verify_installer(&cache_path).is_ok() {
        return Ok(cache_path);
    }

    if let Some(parent) = cache_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_path = cache_path.with_extension("exe.part");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(45))
        .build()
        .context("build HTTP client")?;
    let mut response = client
        .get(PAWNIO_DOWNLOAD_URL)
        .send()
        .context("download PawnIO_setup.exe from GitHub")?
        .error_for_status()
        .context("PawnIO download returned an HTTP error")?;

    let mut out = File::create(&tmp_path).context("create temporary installer file")?;
    let mut buf = [0u8; 65_536];
    loop {
        let n = response.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    drop(out);

    if let Err(err) = verify_installer(&tmp_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    std::fs::rename(&tmp_path, &cache_path).context("finalize verified installer")?;
    Ok(cache_path)
}

#[cfg(target_os = "windows")]
fn bundled_installer_path() -> Result<PathBuf> {
    let executable = std::env::current_exe().context("locate the running application")?;
    Ok(executable
        .parent()
        .ok_or_else(|| anyhow!("application has no parent directory"))?
        .join("third_party")
        .join("PawnIO")
        .join("PawnIO_setup.exe"))
}

#[cfg(target_os = "windows")]
fn cached_installer_path() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("LOCALAPPDATA is not set"))?;
    Ok(base
        .join("AquaControlStudio")
        .join("cache")
        .join("PawnIO_setup.exe"))
}

#[cfg(target_os = "windows")]
fn verify_installer(path: &Path) -> Result<()> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65_536];
    loop {
        let bytes = file.read(&mut buffer)?;
        if bytes == 0 {
            break;
        }
        hash.update(&buffer[..bytes]);
    }
    let actual = format!("{:X}", hash.finalize());
    if actual == PAWNIO_SHA256 {
        Ok(())
    } else {
        Err(anyhow!(
            "PawnIO installer hash mismatch (expected {PAWNIO_SHA256}, got {actual}). Use the PawnIO website button to download manually."
        ))
    }
}

#[cfg(target_os = "windows")]
fn wide_null(value: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    value.encode_wide().chain(Some(0)).collect()
}

#[cfg(not(target_os = "windows"))]
pub fn installer_status() -> Result<String> {
    Err(anyhow!("optional hardware-sensor installation is only available on Windows"))
}

#[cfg(not(target_os = "windows"))]
pub fn launch_install() -> Result<()> {
    Err(anyhow!("optional hardware-sensor installation is only available on Windows"))
}

#[cfg(not(target_os = "windows"))]
pub fn open_url(_url: &str) -> Result<()> {
    Err(anyhow!("opening URLs is only implemented on Windows"))
}

/// Checks standard install locations to see if MSI Afterburner is installed.
pub fn is_afterburner_installed() -> bool {
    let candidates = [
        r"C:\Program Files (x86)\MSI Afterburner\MSIAfterburner.exe",
        r"C:\Program Files\MSI Afterburner\MSIAfterburner.exe",
    ];
    candidates.iter().any(|p| Path::new(p).is_file())
}

/// Checks standard install locations to see if HWiNFO is installed.
pub fn is_hwinfo_installed() -> bool {
    let candidates = [
        r"C:\Program Files\HWiNFO64\HWiNFO64.exe",
        r"C:\Program Files (x86)\HWiNFO64\HWiNFO64.exe",
        r"C:\Program Files\HWiNFO32\HWiNFO32.exe",
        r"C:\Program Files (x86)\HWiNFO32\HWiNFO32.exe",
    ];
    candidates.iter().any(|p| Path::new(p).is_file())
}
