use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[default]
    En,
    Es,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum HydroCoreMode {
    #[default]
    Single,
    DualCompact,
    DualStacked,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Layout {
    /// Preferred UI language; `None` auto-detects the OS language (Spanish if set, else English).
    pub language: Option<Language>,
    /// Custom UI accent color `[r, g, b]`; `None` uses the default ocean-blue theme.
    pub accent_color: Option<[u8; 3]>,
    /// Up to 8 user-saved quick-load accent color slots (`""` = empty, `"#RRGGBB"` = saved).
    #[serde(default = "default_saved_colors")]
    pub saved_colors: [String; 8],
    /// Smoothly cycle UI accent color through the RGB spectrum while visible.
    pub rainbow_mode: bool,
    /// Speed multiplier for rainbow mode (`0.2`..=`4.0`, default `1.0`).
    #[serde(default = "default_rainbow_speed")]
    pub rainbow_speed: f32,
    /// Legacy boolean kept for backwards-compatible config loading.
    pub dual_hydro_core: bool,
    /// Hydro-Core display layout: single orb, dual compact side-by-side, or dual large stacked.
    pub hydro_core_mode: HydroCoreMode,
    /// Whether the first-time setup wizard has been completed.
    pub first_run_completed: bool,
    pub canvas: Canvas,
    pub wire: Wire,
    pub hwinfo: HwinfoSettings,
    pub widgets: Vec<Widget>,
}

fn default_rainbow_speed() -> f32 {
    1.0
}

fn default_saved_colors() -> [String; 8] {
    std::array::from_fn(|_| String::new())
}

pub fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

pub fn format_hex_rgb(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            language: None,
            accent_color: None,
            saved_colors: default_saved_colors(),
            rainbow_mode: false,
            rainbow_speed: default_rainbow_speed(),
            dual_hydro_core: false,
            hydro_core_mode: HydroCoreMode::Single,
            first_run_completed: false,
            canvas: Canvas::default(),
            wire: Wire::default(),
            hwinfo: HwinfoSettings::default(),
            widgets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct HwinfoSettings {
    /// Full local JSON sensor endpoint from HWiNFO's REST API documentation.
    pub sensor_url: String,
}

impl Default for HwinfoSettings {
    fn default() -> Self {
        Self {
            sensor_url: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub rotation: u16,
    pub mask: String,
    pub background: String,
    pub gradient_start: Option<String>,
    pub gradient_end: Option<String>,
    pub gradient_angle_deg: f32,
    pub background_image: Option<PathBuf>,
    pub font_path: Option<PathBuf>,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            width: 240,
            height: 240,
            rotation: 0,
            mask: "circle".to_owned(),
            background: "#081521".to_owned(),
            gradient_start: None,
            gradient_end: None,
            gradient_angle_deg: 90.0,
            background_image: None,
            font_path: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Wire {
    /// Periodically send telemetry while the application is open.
    pub enabled: bool,
    pub interval_ms: u64,
    pub protocol: WireProtocol,
    /// Raw protocol value overrides; leave unset to use the available sensor reading.
    pub temperature_raw: Option<u16>,
    pub fan_raw: Option<u16>,
    /// Which tachometer value to send in the LCD's fan field.
    pub fan_source: FanSource,
    /// Which temperature sensor to send in the LCD's temperature field.
    pub temp_source: TempSource,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TempSource {
    /// CPU package / aggregate temperature.
    #[default]
    Cpu,
    /// Discrete or integrated GPU temperature.
    Gpu,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum FanSource {
    /// CPU cooler, pump, or motherboard fan tachometer; excludes GPU fans.
    #[default]
    CpuCooler,
    /// Discrete or integrated GPU fan tachometer.
    Gpu,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WireProtocol {
    /// Five-byte telemetry frame confirmed in the installed SmartMonitor executable.
    #[default]
    SmartMonitor,
    /// Community-documented 23-byte Temp-DISP telemetry variant for VID/PID 1A86:484A.
    TempDisp,
}

impl Default for Wire {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_ms: 1000,
            protocol: WireProtocol::default(),
            temperature_raw: None,
            fan_raw: None,
            fan_source: FanSource::default(),
            temp_source: TempSource::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Widget {
    pub kind: String,
    pub metric: String,
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub radius: u32,
    pub thickness: u32,
    pub font_size: f32,
    pub max_value: f64,
    pub color: String,
    pub track_color: String,
}

impl Default for Widget {
    fn default() -> Self {
        Self {
            kind: "text".to_owned(),
            metric: "cpu_usage_pct".to_owned(),
            label: String::new(),
            x: 12,
            y: 12,
            width: 180,
            height: 12,
            radius: 48,
            thickness: 8,
            font_size: 16.0,
            max_value: 100.0,
            color: "#EAF6FF".to_owned(),
            track_color: "#244154".to_owned(),
        }
    }
}

pub struct LoadedLayout {
    pub layout: Layout,
    pub base_dir: PathBuf,
}

pub fn load(path: &Path) -> Result<LoadedLayout> {
    let contents = std::fs::read_to_string(path)
        .with_context(|| format!("could not read layout {}", path.display()))?;
    let layout: Layout = toml::from_str(&contents)
        .with_context(|| format!("could not parse layout {}", path.display()))?;
    validate(&layout)?;
    let base_dir = path
        .canonicalize()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(LoadedLayout { layout, base_dir })
}

pub fn save(path: &Path, layout: &Layout) -> Result<()> {
    validate(layout)?;
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create layout directory {}", parent.display()))?;
    }
    let contents = toml::to_string_pretty(layout).context("could not serialize layout")?;
    std::fs::write(path, contents)
        .with_context(|| format!("could not write layout {}", path.display()))
}

fn validate(layout: &Layout) -> Result<()> {
    let canvas = &layout.canvas;
    if !(16..=1024).contains(&canvas.width) || !(16..=1024).contains(&canvas.height) {
        bail!("canvas width and height must each be between 16 and 1024 pixels");
    }
    if !matches!(canvas.rotation, 0 | 90 | 180 | 270) {
        bail!("canvas rotation must be 0, 90, 180, or 270 degrees");
    }
    if !matches!(canvas.mask.as_str(), "none" | "circle") {
        bail!("canvas mask must be `none` or `circle`");
    }
    if !(250..=60_000).contains(&layout.wire.interval_ms) {
        bail!("wire interval_ms must be between 250 and 60000");
    }
    crate::telemetry::validate_hwinfo_sensor_url(&layout.hwinfo.sensor_url)
        .map_err(|error| anyhow::anyhow!(error))?;
    for widget in &layout.widgets {
        if !matches!(widget.kind.as_str(), "text" | "bar" | "arc") {
            bail!("widget kind must be `text`, `bar`, or `arc`");
        }
    }
    Ok(())
}

pub fn resolve_asset(base_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}
