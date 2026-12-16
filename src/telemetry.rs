use chrono::Local;
use crate::sensor_bridge::LocalSensorBridge;
use crate::sensor_broker::SensorBrokerClient;
use serde_json::Value;
use std::{
    sync::{Arc, Mutex, RwLock},
    thread,
    time::Duration,
};
use sysinfo::{Components, System};

/// Accept only URLs that stay on this machine. The HWiNFO REST client never
/// sends sensor data to a LAN host or an Internet endpoint.
pub fn validate_hwinfo_sensor_url(raw: &str) -> Result<(), String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(());
    }
    let url = reqwest::Url::parse(raw).map_err(|error| format!("invalid HWiNFO URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("HWiNFO sensor URL must use HTTP or HTTPS".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("credentials are not allowed in the HWiNFO sensor URL".to_owned());
    }
    let host = url
        .host_str()
        .unwrap_or_default()
        .trim_matches(|character| character == '[' || character == ']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    if !loopback {
        return Err("HWiNFO sensor URL must use localhost, 127.0.0.1, or ::1".to_owned());
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
struct HwinfoReadings {
    cpu_temperature_c: Option<f64>,
    cpu_temperature_source: Option<String>,
    afterburner_cpu_temperature_c: Option<f64>,
    afterburner_cpu_temperature_source: Option<String>,
    afterburner_status: String,
    fan_rpm: Option<f64>,
    fan_rpm_source: Option<String>,
    status: String,
}

#[cfg(target_os = "windows")]
mod afterburner {
    use std::mem::size_of;
    use std::ptr::read_unaligned;
    use windows::{
        core::w,
        Win32::{
            Foundation::{CloseHandle, HANDLE},
            System::Memory::{
                MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ,
                MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS,
            },
        },
    };

    const MAX_PATH: usize = 260;
    const CPU_TEMPERATURE_SOURCE: u32 = 0x80;
    const GLOBAL_SENSOR_GPU_INDEX: u32 = u32::MAX;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Header {
        signature: u32,
        version: u32,
        header_size: u32,
        entry_count: u32,
        entry_size: u32,
        _poll_time: i32,
        _gpu_entry_count: u32,
        _gpu_entry_size: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Entry {
        name: [u8; MAX_PATH],
        units: [u8; MAX_PATH],
        _localized_name: [u8; MAX_PATH],
        _localized_units: [u8; MAX_PATH],
        _recommended_format: [u8; MAX_PATH],
        value: f32,
        _minimum: f32,
        _maximum: f32,
        _flags: u32,
        gpu_index: u32,
        source_id: u32,
    }

    struct Mapping(HANDLE);

    impl Drop for Mapping {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    struct View(MEMORY_MAPPED_VIEW_ADDRESS);

    impl Drop for View {
        fn drop(&mut self) {
            unsafe {
                let _ = UnmapViewOfFile(self.0);
            }
        }
    }

    pub fn read_cpu_temperature() -> Option<(f64, String)> {
        unsafe {
            let mapping =
                Mapping(OpenFileMappingW(FILE_MAP_READ.0, false, w!("MAHMSharedMemory")).ok()?);
            let view = View(MapViewOfFile(mapping.0, FILE_MAP_READ, 0, 0, 0));
            if view.0.Value.is_null() {
                return None;
            }

            let mut memory_info = MEMORY_BASIC_INFORMATION::default();
            let queried = VirtualQuery(
                Some(view.0.Value.cast_const()),
                &mut memory_info,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            );
            if queried == 0 || memory_info.RegionSize < size_of::<Header>() {
                return None;
            }

            let base = view.0.Value.cast::<u8>();
            let header = read_unaligned(base.cast::<Header>());
            let signature = u32::from_le_bytes(*b"MHAM");
            if header.signature != signature
                || header.version >> 16 != 2
                || (header.header_size as usize) < size_of::<Header>()
                || (header.entry_size as usize) < size_of::<Entry>()
                || header.entry_size > 4096
                || header.entry_count > 4096
            {
                return None;
            }

            let entries_bytes =
                (header.entry_count as usize).checked_mul(header.entry_size as usize)?;
            let required_bytes = (header.header_size as usize).checked_add(entries_bytes)?;
            if required_bytes > memory_info.RegionSize {
                return None;
            }

            let mut best: Option<(i32, f64, String)> = None;
            for index in 0usize..header.entry_count as usize {
                let offset = (header.header_size as usize)
                    .checked_add(index.checked_mul(header.entry_size as usize)?)?;
                let entry = read_unaligned(base.add(offset).cast::<Entry>());
                if entry.source_id != CPU_TEMPERATURE_SOURCE
                    || entry.gpu_index != GLOBAL_SENSOR_GPU_INDEX
                    || !unit_is_celsius(&entry.units)
                {
                    continue;
                }
                let value = f64::from(entry.value);
                if !value.is_finite() || !(-40.0..=200.0).contains(&value) {
                    continue;
                }
                let name = ansi_string(&entry.name);
                let lower_name = name.to_ascii_lowercase();
                let score = if lower_name == "cpu temperature" {
                    100
                } else if lower_name.starts_with("cpu") && lower_name.contains("temperature") {
                    50
                } else {
                    continue;
                };
                if best
                    .as_ref()
                    .is_none_or(|(best_score, _, _)| score > *best_score)
                {
                    best = Some((score, value, name));
                }
            }
            best.map(|(_, value, name)| (value, name))
        }
    }

    fn ansi_string(bytes: &[u8; MAX_PATH]) -> String {
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
    }

    fn unit_is_celsius(bytes: &[u8; MAX_PATH]) -> bool {
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        let unit = bytes[..end].trim_ascii();
        unit == b"C" || unit == b"\xB0C" || unit == "°C".as_bytes()
    }
}

#[cfg(target_os = "windows")]
mod asus_fan {
    use windows::{
        core::{w, IUnknown, GUID},
        Win32::{
            Foundation::RPC_E_CHANGED_MODE,
            System::{
                Com::{
                    CLSIDFromProgID, CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch,
                    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, DISPATCH_PROPERTYGET,
                    DISPPARAMS,
                },
                Variant::{VariantClear, VARIANT, VT_I4, VT_R4, VT_R8, VT_UI4},
            },
        },
    };

    struct ComApartment(bool);

    impl ComApartment {
        fn initialize() -> Option<Self> {
            let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if result.0 >= 0 {
                Some(Self(true))
            } else if result == RPC_E_CHANGED_MODE {
                Some(Self(false))
            } else {
                None
            }
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Read only the ASUS service's live AIC2 RPM property. No fan control
    /// methods or setters are invoked. Missing service/registration is normal.
    pub fn read_aic2_rpm() -> (Option<f64>, &'static str) {
        let Some(_apartment) = ComApartment::initialize() else {
            return (None, "Could not initialize COM for ASUS fan telemetry");
        };
        unsafe {
            let Ok(class_id) = CLSIDFromProgID(w!("AsusFanControlService.FanControlManager")) else {
                return (None, "ASUS fan service is not registered");
            };
            let manager: IDispatch = match CoCreateInstance(
                &class_id,
                None::<&IUnknown>,
                CLSCTX_LOCAL_SERVER,
            ) {
                Ok(manager) => manager,
                Err(error) if error.code().0 == 0x8007_0005u32 as i32 => {
                    return (None, "ASUS fan service denied RPM access to this Windows user (0x80070005)");
                }
                Err(_) => return (None, "ASUS fan service could not be opened"),
            };

            let names = [w!("GetAic2Rpm")];
            let mut property_id = 0i32;
            if manager
                .GetIDsOfNames(&GUID::zeroed(), names.as_ptr(), 1, 0, &mut property_id)
                .is_err()
            {
                return (None, "ASUS fan service does not expose its AIC2 RPM property");
            }

            let parameters = DISPPARAMS::default();
            let mut value = VARIANT::default();
            let invoked = manager
                .Invoke(
                    property_id,
                    &GUID::zeroed(),
                    0,
                    DISPATCH_PROPERTYGET,
                    &parameters,
                    Some(&mut value),
                    None,
                    None,
                )
                .is_ok();
            let rpm = if invoked {
                variant_number(&value)
            } else {
                None
            };
            let _ = VariantClear(&mut value);
            let rpm = rpm.filter(|rpm| rpm.is_finite() && (0.0..=65535.0).contains(rpm));
            if rpm.is_some() {
                (rpm, "ASUS AIC2 RPM available")
            } else {
                (None, "ASUS AIC2 RPM property returned no numeric reading")
            }
        }
    }

    unsafe fn variant_number(value: &VARIANT) -> Option<f64> {
        let data = &value.Anonymous.Anonymous;
        match data.vt {
            VT_UI4 => Some(f64::from(data.Anonymous.ulVal)),
            VT_I4 => Some(f64::from(data.Anonymous.lVal)),
            VT_R4 => Some(f64::from(data.Anonymous.fltVal)),
            VT_R8 => Some(data.Anonymous.dblVal),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TelemetrySnapshot {
    pub cpu_usage_pct: f64,
    pub cpu_temperature_c: Option<f64>,
    pub cpu_temperature_source: Option<String>,
    pub hwinfo_status: String,
    pub afterburner_status: String,
    /// State of the bundled LibreHardwareMonitor sidecar. It has no network
    /// listener and uses the optional signed sensor driver only when the user
    /// has explicitly installed it.
    pub local_sensor_status: String,
    pub local_sensor_driver_installed: bool,
    pub cpu_frequency_mhz: Option<f64>,
    pub gpu_usage_pct: Option<f64>,
    pub gpu_temperature_c: Option<f64>,
    pub gpu_frequency_mhz: Option<f64>,
    pub gpu_vram_used_mb: Option<f64>,
    pub gpu_vram_total_mb: Option<f64>,
    pub gpu_fan_rpm: Option<f64>,
    pub gpu_source: Option<String>,
    pub memory_used_gib: f64,
    pub memory_total_gib: f64,
    pub memory_percent: f64,
    /// Live ASUS AIC2 RPM when the vendor's user-mode service is installed.
    pub fan_rpm: Option<f64>,
    pub fan_rpm_source: Option<String>,
    pub fan_rpm_status: String,
    pub rpm_broker_status: String,
    pub clock: String,
}

pub struct TelemetryReader {
    system: System,
    components: Components,
    hwinfo_url: Arc<Mutex<String>>,
    hwinfo_readings: Arc<RwLock<HwinfoReadings>>,
    #[cfg(feature = "nvidia")]
    nvml: Option<nvml_wrapper::Nvml>,
    #[cfg(feature = "nvidia")]
    nvml_tried: bool,
    local_sensors: LocalSensorBridge,
    sensor_broker: SensorBrokerClient,
}

impl TelemetryReader {
    pub fn new() -> Self {
        let mut system = System::new();
        system.refresh_cpu_all();
        system.refresh_memory();
        let components = Components::new();
        let hwinfo_url = Arc::new(Mutex::new(String::new()));
        let hwinfo_readings = Arc::new(RwLock::new(HwinfoReadings {
            status: "HWiNFO API URL not configured".to_owned(),
            afterburner_status: "MSI Afterburner sensor map not found".to_owned(),
            ..HwinfoReadings::default()
        }));
        spawn_hwinfo_reader(Arc::clone(&hwinfo_url), Arc::clone(&hwinfo_readings));
        let local_sensors = LocalSensorBridge::start();
        let sensor_broker = SensorBrokerClient::start();

        Self {
            system,
            components,
            hwinfo_url,
            hwinfo_readings,
            #[cfg(feature = "nvidia")]
            nvml: None,
            #[cfg(feature = "nvidia")]
            nvml_tried: false,
            local_sensors,
            sensor_broker,
        }
    }

    pub fn set_hwinfo_sensor_url(&mut self, url: &str) -> Result<(), String> {
        validate_hwinfo_sensor_url(url)?;
        let mut configured = self
            .hwinfo_url
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *configured = url.trim().to_owned();
        Ok(())
    }

    pub fn snapshot(&mut self) -> TelemetrySnapshot {
        #[cfg(feature = "nvidia")]
        if !self.nvml_tried {
            self.nvml_tried = true;
            self.nvml = nvml_wrapper::Nvml::init().ok();
        }
        self.system.refresh_cpu_all();
        self.system.refresh_memory();
        self.components.refresh(true);

        let total_bytes = self.system.total_memory();
        let used_bytes = self.system.used_memory();
        let total_gib = total_bytes as f64 / 1_073_741_824.0;
        let used_gib = used_bytes as f64 / 1_073_741_824.0;
        let memory_percent = if total_bytes == 0 {
            0.0
        } else {
            (used_bytes as f64 * 100.0 / total_bytes as f64).clamp(0.0, 100.0)
        };

        let cpu_sensor = self.components.iter().find(|component| {
            let label = component.label().to_ascii_lowercase();
            (label.contains("cpu") || label.contains("package"))
                && component.temperature().is_some()
        });
        let system_cpu_temperature_c = cpu_sensor
            .and_then(|component| component.temperature())
            .map(f64::from)
            .filter(|value| (1.0..=125.0).contains(value));
        let system_cpu_temperature_source =
            cpu_sensor.map(|component| component.label().to_owned());

        let hwinfo = self
            .hwinfo_readings
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let local = self.local_sensors.snapshot();
        let afterburner_temperature_c = hwinfo.afterburner_cpu_temperature_c;
        let cpu_temperature_c = hwinfo
            .cpu_temperature_c
            .filter(|value| (1.0..=125.0).contains(value))
            .or(local.cpu_temperature_c)
            .or(afterburner_temperature_c.filter(|value| (1.0..=125.0).contains(value)))
            .or(system_cpu_temperature_c);
        let cpu_temperature_source = hwinfo
            .cpu_temperature_source
            .clone()
            .or(local.cpu_temperature_source.clone().map(|source| format!("Local sensor · {source}")))
            .or_else(|| {
                hwinfo
                    .afterburner_cpu_temperature_source
                    .as_ref()
                    .map(|name| format!("MSI Afterburner · {name}"))
            })
            .or(system_cpu_temperature_source);

        let cpu_frequency_mhz = self
            .system
            .cpus()
            .first()
            .map(|cpu| cpu.frequency() as f64)
            .filter(|frequency| *frequency > 0.0);

        #[cfg(feature = "nvidia")]
        let (
            nvidia_gpu_usage_pct,
            nvidia_gpu_temperature_c,
            nvidia_gpu_frequency_mhz,
            gpu_vram_used_mb,
            gpu_vram_total_mb,
            nvidia_gpu_fan_rpm,
        ) = self.nvidia_metrics();
        #[cfg(not(feature = "nvidia"))]
        let (
            nvidia_gpu_usage_pct,
            nvidia_gpu_temperature_c,
            nvidia_gpu_frequency_mhz,
            gpu_vram_used_mb,
            gpu_vram_total_mb,
            nvidia_gpu_fan_rpm,
        ) = (None, None, None, None, None, None);

        let gpu_usage_pct = nvidia_gpu_usage_pct.or(local.gpu_usage_pct);
        let gpu_temperature_c = nvidia_gpu_temperature_c.or(local.gpu_temperature_c);
        let gpu_frequency_mhz = nvidia_gpu_frequency_mhz.or(local.gpu_frequency_mhz);
        let gpu_fan_rpm = nvidia_gpu_fan_rpm.or(local.gpu_fan_rpm);
        let gpu_source = if nvidia_gpu_temperature_c.is_some() || nvidia_gpu_usage_pct.is_some() {
            Some("NVIDIA driver · NVML".to_owned())
        } else {
            local.gpu_provider.clone()
        };

        #[cfg(target_os = "windows")]
        let (asus_fan_rpm, asus_fan_status) = asus_fan::read_aic2_rpm();
        #[cfg(not(target_os = "windows"))]
        let (asus_fan_rpm, asus_fan_status) = (None, "ASUS AIC2 telemetry is Windows-only");
        let mut broker = self.sensor_broker.snapshot();
        if broker.fan_rpm.is_none()
            && (broker.status.starts_with("RPM broker unavailable")
                || broker.status == "RPM broker is not installed or not running")
        {
            if let Some(status) = crate::sensor_broker::setup_launch_status()
                .or_else(crate::sensor_broker::setup_result_message)
            {
                broker.status = status;
            }
        }
        let fan_rpm = broker.fan_rpm.or(hwinfo.fan_rpm).or(local.fan_rpm).or(asus_fan_rpm);
        let fan_rpm_source = broker.fan_rpm_source.clone().or_else(|| {
            hwinfo
                .fan_rpm_source
                .clone()
                .or(local.fan_rpm_source.clone().map(|source| format!("Local sensor · {source}")))
                .or_else(|| asus_fan_rpm.map(|_| "ASUS AIC2 RPM".to_owned()))
        });
        let fan_rpm_status = if fan_rpm.is_some() {
            "RPM reading available".to_owned()
        } else if !broker.status.starts_with("RPM broker unavailable")
            && broker.status != "RPM broker is not installed or not running"
        {
            broker.status.clone()
        } else {
            asus_fan_status.to_owned()
        };

        TelemetrySnapshot {
            cpu_usage_pct: f64::from(self.system.global_cpu_usage()).clamp(0.0, 100.0),
            cpu_temperature_c,
            cpu_temperature_source,
            hwinfo_status: hwinfo.status,
            afterburner_status: hwinfo.afterburner_status,
            local_sensor_status: local.status,
            local_sensor_driver_installed: local.pawn_io_installed,
            cpu_frequency_mhz,
            gpu_usage_pct,
            gpu_temperature_c,
            memory_used_gib: used_gib,
            memory_total_gib: total_gib,
            memory_percent,
            fan_rpm,
            fan_rpm_source,
            fan_rpm_status,
            rpm_broker_status: broker.status,
            gpu_frequency_mhz,
            gpu_vram_used_mb,
            gpu_vram_total_mb,
            gpu_fan_rpm,
            gpu_source,
            clock: Local::now().format("%H:%M:%S").to_string(),
        }
    }

    #[cfg(feature = "nvidia")]
    fn nvidia_metrics(
        &self,
    ) -> (
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
    ) {
        use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};

        let Some(nvml) = &self.nvml else {
            return (None, None, None, None, None, None);
        };
        let Ok(device) = nvml.device_by_index(0) else {
            return (None, None, None, None, None, None);
        };
        let utilization = device
            .utilization_rates()
            .ok()
            .map(|rates| f64::from(rates.gpu));
        let temperature = device
            .temperature(TemperatureSensor::Gpu)
            .ok()
            .map(f64::from);
        let frequency = device.clock_info(Clock::Graphics).ok().map(f64::from);
        let memory = device.memory_info().ok();
        let vram_used = memory
            .as_ref()
            .map(|memory| memory.used as f64 / 1_048_576.0);
        let vram_total = memory
            .as_ref()
            .map(|memory| memory.total as f64 / 1_048_576.0);
        let fan_rpm = device.fan_speed_rpm(0).ok().map(f64::from);
        (
            utilization,
            temperature,
            frequency,
            vram_used,
            vram_total,
            fan_rpm,
        )
    }
}

fn spawn_hwinfo_reader(url: Arc<Mutex<String>>, readings: Arc<RwLock<HwinfoReadings>>) {
    let _ = thread::Builder::new()
        .name("hwinfo-rest-sensors".to_owned())
        .spawn(move || {
            let client = reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_millis(700))
                .timeout(Duration::from_millis(1200))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build();

            loop {
                let configured_url = url
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                let mut next =
                    if configured_url.is_empty() {
                        HwinfoReadings {
                            status: "HWiNFO API URL not configured".to_owned(),
                            afterburner_status: "MSI Afterburner sensor map not found".to_owned(),
                            ..HwinfoReadings::default()
                        }
                    } else {
                        match &client {
                            Ok(client) => read_hwinfo_sensors(client, &configured_url)
                                .unwrap_or_else(|error| HwinfoReadings {
                                    status: format!("HWiNFO API unavailable · {error}"),
                                    ..HwinfoReadings::default()
                                }),
                            Err(error) => HwinfoReadings {
                                status: format!("Could not initialize HTTP client · {error}"),
                                ..HwinfoReadings::default()
                            },
                        }
                    };
                #[cfg(target_os = "windows")]
                match afterburner::read_cpu_temperature() {
                    Some((temperature, name)) => {
                        next.afterburner_cpu_temperature_c = Some(temperature);
                        next.afterburner_cpu_temperature_source = Some(name);
                        next.afterburner_status = "CPU temperature available".to_owned();
                    }
                    None => {
                        next.afterburner_status =
                            "MSI Afterburner map missing or CPU temperature not enabled".to_owned();
                    }
                }
                #[cfg(not(target_os = "windows"))]
                {
                    next.afterburner_status = "MSI Afterburner is Windows-only".to_owned();
                }
                *readings
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = next;
                thread::sleep(Duration::from_secs(1));
            }
        });
}

#[derive(Debug)]
struct SensorCandidate {
    name: String,
    path: String,
    unit: String,
    value: f64,
}

fn read_hwinfo_sensors(
    client: &reqwest::blocking::Client,
    url: &str,
) -> Result<HwinfoReadings, String> {
    let response = client
        .get(url)
        .send()
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let document: Value = response.json().map_err(|error| error.to_string())?;
    let mut sensors = Vec::new();
    collect_sensor_candidates(&document, &mut Vec::new(), &mut sensors);

    let cpu_temperature = sensors
        .iter()
        .filter_map(|sensor| {
            let score = cpu_temperature_score(sensor);
            (score > 0).then_some((score, sensor))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, sensor)| sensor);
        let fan = sensors
        .iter()
        .filter_map(|sensor| {
            let score = fan_score(sensor);
            (score > 0).then_some((score, sensor))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, sensor)| sensor);

    let cpu_temperature_c = cpu_temperature
        .map(|sensor| sensor.value)
        .filter(|value| (-40.0..=200.0).contains(value));
    let cpu_temperature_source =
        cpu_temperature_c.and_then(|_| cpu_temperature.map(|sensor| sensor.name.clone()));
    let fan_rpm = fan
        .map(|sensor| sensor.value)
        .filter(|value| (0.0..=65_535.0).contains(value));
    let fan_rpm_source = fan_rpm.and_then(|_| fan.map(|sensor| sensor.name.clone()));

    let status = match (cpu_temperature_source.as_deref(), fan_rpm_source.as_deref()) {
        (Some(cpu), Some(fan)) => format!("Connected · {cpu} · {fan}"),
        (Some(cpu), None) => format!("Connected · {cpu} · no fan RPM matched"),
        (None, Some(fan)) => format!("Connected · {fan} · no CPU temperature matched"),
        (None, None) => "Connected · no CPU temperature or fan RPM matched".to_owned(),
    };

    Ok(HwinfoReadings {
        cpu_temperature_c,
        cpu_temperature_source,
        fan_rpm,
        fan_rpm_source,
        status,
        ..HwinfoReadings::default()
    })
}

fn collect_sensor_candidates(
    value: &Value,
    path: &mut Vec<String>,
    output: &mut Vec<SensorCandidate>,
) {
    match value {
        Value::Object(object) => {
            let name = object_text(
                object,
                &[
                    "name",
                    "label",
                    "sensor",
                    "sensorname",
                    "displayname",
                    "itemname",
                    "title",
                    "description",
                ],
            );
            let pushed_name = name.as_ref().is_some_and(|name| path.last() != Some(name));
            if let Some(name) = &name {
                if pushed_name {
                    path.push(name.clone());
                }
            }
            let unit = object_text(object, &["unit", "units", "unitname", "unitstring"]);
            let reading = object_reading(object);
            if let (Some(unit), Some(value)) = (unit, reading) {
                if let Some(name) = name.clone().or_else(|| path.last().cloned()) {
                    if !path.is_empty() {
                        output.push(SensorCandidate {
                            name,
                            path: path.join(" / "),
                            unit,
                            value,
                        });
                    }
                }
            }
            for child in object.values() {
                collect_sensor_candidates(child, path, output);
            }
            if pushed_name {
                path.pop();
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_sensor_candidates(item, path, output);
            }
        }
        _ => {}
    }
}

fn normalized_key(key: &str) -> String {
    key.chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn object_text(object: &serde_json::Map<String, Value>, aliases: &[&str]) -> Option<String> {
    object.iter().find_map(|(key, value)| {
        let key = normalized_key(key);
        (aliases.iter().any(|alias| key == *alias))
            .then(|| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
            })
            .flatten()
            .map(str::to_owned)
    })
}

fn object_reading(object: &serde_json::Map<String, Value>) -> Option<f64> {
    object.iter().find_map(|(key, value)| {
        let key = normalized_key(key);
        if ![
            "value",
            "current",
            "reading",
            "currentvalue",
            "displayvalue",
            "valuecurrent",
            "valueraw",
        ]
        .contains(&key.as_str())
        {
            return None;
        }
        value
            .as_f64()
            .or_else(|| value.as_i64().map(|number| number as f64))
            .or_else(|| value.as_u64().map(|number| number as f64))
            .or_else(|| value.as_str().and_then(parse_number_prefix))
    })
}

fn parse_number_prefix(value: &str) -> Option<f64> {
    let prefix: String = value
        .trim()
        .chars()
        .take_while(|character| character.is_ascii_digit() || matches!(character, '.' | '-' | '+'))
        .collect();
    prefix.parse().ok()
}

fn cpu_temperature_score(sensor: &SensorCandidate) -> i32 {
    let unit = sensor.unit.to_ascii_lowercase();
    if !unit.contains("°c") && !unit.contains("celsius") && unit.trim() != "c" {
        return 0;
    }
    let path = sensor.path.to_ascii_lowercase();
    if path.contains("gpu") || path.contains("graphics") || path.contains("nvidia") {
        return 0;
    }
    if path.contains("tctl") || path.contains("tdie") {
        110
    } else if path.contains("cpu package") || path.contains("processor package") {
        100
    } else if path.contains("cpu") || path.contains("processor") {
        80
    } else {
        0
    }
}

fn fan_score(sensor: &SensorCandidate) -> i32 {
    if !sensor.unit.to_ascii_lowercase().contains("rpm") {
        return 0;
    }
    let path = sensor.path.to_ascii_lowercase();
    if ["gpu", "graphics", "nvidia", "radeon"].iter().any(|marker| path.contains(marker)) {
        return 0;
    }
    if path.contains("pump") {
        110
    } else if path.contains("cpu fan") {
        100
    } else if path.contains("fan") {
        80
    } else {
        0
    }
}

pub fn metric_value(snapshot: &TelemetrySnapshot, metric: &str) -> Option<f64> {
    match metric {
        "cpu_usage_pct" => Some(snapshot.cpu_usage_pct),
        "cpu_temperature_c" => snapshot.cpu_temperature_c,
        "cpu_frequency_mhz" => snapshot.cpu_frequency_mhz,
        "gpu_usage_pct" => snapshot.gpu_usage_pct,
        "gpu_temperature_c" => snapshot.gpu_temperature_c,
        "memory_used_gib" => Some(snapshot.memory_used_gib),
        "memory_total_gib" => Some(snapshot.memory_total_gib),
        "memory_percent" => Some(snapshot.memory_percent),
        "fan_rpm" => snapshot.fan_rpm,
        "gpu_fan_rpm" => snapshot.gpu_fan_rpm,
        _ => None,
    }
}

pub fn format_metric(snapshot: &TelemetrySnapshot, metric: &str) -> String {
    let Some(value) = metric_value(snapshot, metric) else {
        return "--".to_owned();
    };
    match metric {
        "cpu_temperature_c" | "gpu_temperature_c" => format!("{value:.0}°C"),
        "cpu_frequency_mhz" => format!("{value:.0} MHz"),
        "fan_rpm" | "gpu_fan_rpm" => format!("{value:.0} RPM"),
        "memory_used_gib" | "memory_total_gib" => format!("{value:.1} GiB"),
        _ => format!("{value:.0}%"),
    }
}
