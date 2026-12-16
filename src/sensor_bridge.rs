//! Local process bridge for LibreHardwareMonitor.
//!
//! The dashboard never gets raw privileged I/O.  This sidecar owns the
//! LibreHardwareMonitor library, writes a small JSON snapshot to its stdout,
//! and exits when its parent dashboard exits.  It has no socket, pipe, or
//! network listener.

use serde::Deserialize;
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, RwLock},
    thread,
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LocalSensorSnapshot {
    pub cpu_temperature_c: Option<f64>,
    pub cpu_temperature_source: Option<String>,
    pub gpu_temperature_c: Option<f64>,
    pub gpu_temperature_source: Option<String>,
    pub gpu_usage_pct: Option<f64>,
    pub gpu_frequency_mhz: Option<f64>,
    pub gpu_fan_rpm: Option<f64>,
    pub gpu_provider: Option<String>,
    pub fan_rpm: Option<f64>,
    pub fan_rpm_source: Option<String>,
    pub pawn_io_installed: bool,
    pub status: String,
}

pub struct LocalSensorBridge {
    readings: Arc<RwLock<LocalSensorSnapshot>>,
    _child: Option<Child>,
}

impl LocalSensorBridge {
    pub fn start() -> Self {
        let readings = Arc::new(RwLock::new(LocalSensorSnapshot {
            status: "Local sensor bridge is not packaged".to_owned(),
            ..LocalSensorSnapshot::default()
        }));
        let Some(path) = sidecar_path() else {
            return Self {
                readings,
                _child: None,
            };
        };

        let mut command = Command::new(&path);
        command
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        // A console-subsystem child normally gets its own visible console even
        // when spawned by this GUI-subsystem app. Keep the redirected sensor
        // bridge windowless while its stdout pipe continues to carry readings.
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let command = command.spawn();

        let mut child = match command {
            Ok(child) => child,
            Err(error) => {
                set_status(
                    &readings,
                    format!("Could not start local sensor bridge: {error}"),
                );
                return Self {
                    readings,
                    _child: None,
                };
            }
        };

        let Some(stdout) = child.stdout.take() else {
            set_status(&readings, "Local sensor bridge did not provide output".to_owned());
            return Self {
                readings,
                _child: Some(child),
            };
        };
        let reader_state = Arc::clone(&readings);
        let _ = thread::Builder::new()
            .name("local-sensor-bridge".to_owned())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    match line {
                        Ok(line) => match serde_json::from_str::<LocalSensorSnapshot>(&line) {
                            Ok(snapshot) => {
                                let mut target = reader_state
                                    .write()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                *target = snapshot;
                            }
                            Err(error) => set_status(
                                &reader_state,
                                format!("Local sensor bridge sent invalid data: {error}"),
                            ),
                        },
                        Err(error) => {
                            set_status(
                                &reader_state,
                                format!("Local sensor bridge stopped: {error}"),
                            );
                            return;
                        }
                    }
                }
                set_status(&reader_state, "Local sensor bridge stopped".to_owned());
            });

        Self {
            readings,
            _child: Some(child),
        }
    }

    pub fn snapshot(&self) -> LocalSensorSnapshot {
        self.readings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

fn sidecar_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let directory = executable.parent()?;
    let candidate = directory.join("sensor-agent").join("aio-lcd-sensor.exe");
    candidate.is_file().then_some(candidate)
}

fn set_status(readings: &Arc<RwLock<LocalSensorSnapshot>>, status: String) {
    let mut target = readings
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    target.status = status;
}
