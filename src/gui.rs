use aio_lcd_rs::{
    config::{self, FanSource, HydroCoreMode, Language, Layout, TempSource, WireProtocol},
    i18n::{self, detect_os_language, Strings},
    protocol::{encode_telemetry, encode_temp_disp_telemetry},
    sensor_setup,
    telemetry::{format_metric, TelemetryReader, TelemetrySnapshot},
    transport::{describe_port, list_ports, select_supported_port, TelemetryTransport},
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, DragValue, FontId, Frame, Layout as UiLayout, Margin,
    Mesh, Pos2, Rect, RichText, Shape, Stroke, Vec2,
};
use eframe::{App, CreationContext, NativeOptions};
use serialport::SerialPortInfo;
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};
use std::time::{Duration, Instant};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

// Default ocean-blue accent & derived palette
const DEFAULT_ACCENT: [u8; 3] = [56, 186, 255];
const TEXT: Color32 = Color32::from_rgb(238, 248, 255);
const MUTED: Color32 = Color32::from_rgb(152, 184, 208);
const ORANGE: Color32 = Color32::from_rgb(255, 182, 92);
const RED: Color32 = Color32::from_rgb(255, 108, 132);
const VIOLET: Color32 = Color32::from_rgb(168, 148, 255);

#[derive(Clone, Copy)]
struct ThemePalette {
    accent: Color32,
    secondary: Color32,
    bg: Color32,
    surface: Color32,
    panel: Color32,
    panel_light: Color32,
    border: Color32,
    dark_box: Color32,
}

impl ThemePalette {
    fn from_rgb(rgb: [u8; 3]) -> Self {
        let r = rgb[0] as f32;
        let g = rgb[1] as f32;
        let b = rgb[2] as f32;

        // Keep dark backgrounds rich and readable regardless of how bright the chosen accent is
        let tint = |base: f32, factor: f32| -> (u8, u8, u8) {
            (
                (base + r * factor).clamp(0.0, 48.0) as u8,
                (base + g * factor).clamp(0.0, 48.0) as u8,
                (base + b * factor).clamp(0.0, 48.0) as u8,
            )
        };
        let (bgr, bgg, bgb) = tint(4.0, 0.045);
        let (sr, sg, sb) = tint(7.0, 0.068);
        let (pr, pg, pb) = tint(10.0, 0.095);
        let (lr, lg, lb) = tint(16.0, 0.145);
        let (dr, dg, db) = tint(8.0, 0.075);

        // Secondary companion color: blend 45% toward a cool highlight or shifted hue
        let sec_r = ((r * 0.55 + b * 0.45).clamp(40.0, 255.0)) as u8;
        let sec_g = ((g * 0.72 + 186.0 * 0.28).clamp(40.0, 255.0)) as u8;
        let sec_b = ((b * 0.55 + r * 0.25 + 255.0 * 0.20).clamp(40.0, 255.0)) as u8;

        Self {
            accent: Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
            secondary: Color32::from_rgb(sec_r, sec_g, sec_b),
            bg: Color32::from_rgb(bgr, bgg, bgb),
            surface: Color32::from_rgb(sr, sg, sb),
            panel: Color32::from_rgba_premultiplied(pr, pg, pb, 222),
            panel_light: Color32::from_rgb(lr, lg, lb),
            border: Color32::from_rgba_premultiplied(
                ((r * 0.65).clamp(40.0, 255.0)) as u8,
                ((g * 0.65).clamp(40.0, 255.0)) as u8,
                ((b * 0.65).clamp(40.0, 255.0)) as u8,
                105,
            ),
            dark_box: Color32::from_rgb(dr, dg, db),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Controller,
}

struct TrayIntegration {
    _icon: TrayIcon,
}

impl TrayIntegration {
    fn new(tr: &Strings) -> anyhow::Result<Self> {
        let icon = make_tray_icon()?;
        let tray_icon = TrayIconBuilder::new()
            .with_tooltip(tr.tray_tooltip)
            .with_icon(icon)
            .build()
            .map_err(|error| anyhow::anyhow!("could not create the system tray icon: {error}"))?;

        Ok(Self { _icon: tray_icon })
    }

    fn set_language(&self, tr: &Strings) {
        let _ = self._icon.set_tooltip(Some(tr.tray_tooltip));
    }
}

fn make_tray_icon() -> anyhow::Result<Icon> {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let dx = x as i32 - 15;
            let dy = y as i32 - 15;
            let distance_squared = dx * dx + dy * dy;
            let offset = (y * size + x) * 4;
            let pixel = &mut rgba[offset..offset + 4];
            if distance_squared <= 225 {
                pixel.copy_from_slice(&[10, 38, 56, 255]);
            }
            if distance_squared <= 144 {
                pixel.copy_from_slice(&[48, 242, 212, 255]);
            }
            let glyph = ((x == 13 || x == 18) && (10..=21).contains(&y))
                || (y == 15 && (13..=18).contains(&x));
            if glyph {
                pixel.copy_from_slice(&[4, 13, 24, 255]);
            }
        }
    }
    Icon::from_rgba(rgba, size as u32, size as u32)
        .map_err(|error| anyhow::anyhow!("could not create tray icon image: {error}"))
}

fn make_window_icon() -> egui::IconData {
    let size = 32usize;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let d = (dx * dx + dy * dy).sqrt();
            let offset = (y * size + x) * 4;
            let pixel = &mut rgba[offset..offset + 4];
            if d <= 14.5 {
                pixel.copy_from_slice(&[8, 34, 52, 255]);
            }
            if (d - 13.0).abs() <= 1.2 {
                pixel.copy_from_slice(&[48, 242, 212, 255]);
            }
            if (d - 9.0).abs() <= 1.0 {
                pixel.copy_from_slice(&[64, 186, 255, 255]);
            }
            if d <= 4.0 {
                pixel.copy_from_slice(&[72, 248, 220, 255]);
            }
        }
    }
    egui::IconData {
        rgba,
        width: size as u32,
        height: size as u32,
    }
}

pub fn run(start_hidden: bool) -> eframe::Result<()> {
    let options = NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AquaControl Studio")
            .with_app_id("AquaControlStudio")
            .with_icon(std::sync::Arc::new(make_window_icon()))
            .with_inner_size([1320.0, 860.0])
            .with_min_inner_size([680.0, 560.0])
            .with_visible(!start_hidden),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "AquaControl Studio",
        options,
        Box::new(move |cc| {
            StudioApp::new(cc, start_hidden)
                .map(|app| Box::new(app) as Box<dyn App>)
                .map_err(|error| {
                    Box::new(std::io::Error::other(format!("{error:#}")))
                        as Box<dyn std::error::Error + Send + Sync>
                })
        }),
    )
}

struct StudioApp {
    layout: Layout,
    config_path: PathBuf,
    language: Language,
    telemetry: TelemetryReader,
    snapshot: TelemetrySnapshot,
    ports: Vec<SerialPortInfo>,
    selected_port: String,
    transport: TelemetryTransport,
    page: Page,
    periodic_enabled: bool,
    last_telemetry: Instant,
    last_send: Instant,
    hwinfo_url_text: String,
    raw_temperature: u16,
    raw_fan: u16,
    temperature_override: bool,
    fan_override: bool,
    status: String,
    status_error: bool,
    start_with_windows: bool,
    tray: TrayIntegration,
    allow_close: bool,
    window_visible: bool,
    impeller_angle: f32,
    orbit_angle: f32,
    last_frame_time: Instant,
    show_setup_wizard: bool,
    sidebar_open: bool,
    sidebar_anim: f32,
    #[cfg(target_os = "windows")]
    tray_cmd_tx: mpsc::Sender<crate::tray_popup::TrayCommand>,
    #[cfg(target_os = "windows")]
    tray_cmd_rx: mpsc::Receiver<crate::tray_popup::TrayCommand>,
    #[cfg(target_os = "windows")]
    tray_live: Arc<Mutex<crate::tray_popup::TrayLiveData>>,
    accent_rgb: [u8; 3],
    color_dirty_since: Option<Instant>,
    rainbow_hue: f32,
    afterburner_installed: bool,
    hwinfo_installed: bool,
    bg_busy: Arc<AtomicBool>,
    bg_result: Arc<Mutex<Option<Result<String, String>>>>,
    init_rx: Option<mpsc::Receiver<(Vec<SerialPortInfo>, String, bool, bool)>>,
}

impl StudioApp {
    fn new(cc: &CreationContext<'_>, start_hidden: bool) -> anyhow::Result<Self> {
        install_symbol_fallback_font(&cc.egui_ctx);
        let config_path = app_config_path()?;
        if !config_path.is_file() {
            let default_layout = Layout::default();
            config::save(&config_path, &default_layout)?;
        }
        let loaded = config::load(&config_path)?;
        let accent_rgb = loaded.layout.accent_color.unwrap_or(DEFAULT_ACCENT);
        apply_style(&cc.egui_ctx, ThemePalette::from_rgb(accent_rgb));
        let language = loaded.layout.language.unwrap_or_else(detect_os_language);
        let tr = i18n::texts(language);

        let wire_enabled = loaded.layout.wire.enabled;
        let raw_temperature = loaded.layout.wire.temperature_raw.unwrap_or(45);
        let raw_fan = loaded.layout.wire.fan_raw.unwrap_or(1200);
        let temperature_override = loaded.layout.wire.temperature_raw.is_some();
        let fan_override = loaded.layout.wire.fan_raw.is_some();
        let start_with_windows = crate::startup::is_enabled().unwrap_or(false);
        let tray = TrayIntegration::new(tr)?;
        let mut telemetry = TelemetryReader::new();
        telemetry
            .set_hwinfo_sensor_url(&loaded.layout.hwinfo.sensor_url)
            .map_err(anyhow::Error::msg)?;
        let hwinfo_url_text = loaded.layout.hwinfo.sensor_url.clone();
        let show_setup_wizard = !loaded.layout.first_run_completed;

        #[cfg(target_os = "windows")]
        let (tray_cmd_tx, tray_cmd_rx) = mpsc::channel();
        let (init_tx, init_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("startup-probe".to_owned())
            .spawn(move || {
                if start_with_windows {
                    let _ = crate::startup::set_enabled(true);
                }
                let ports = list_ports().unwrap_or_default();
                let selected_port = select_supported_port(&ports)
                    .map(|port| port.port_name.clone())
                    .unwrap_or_default();
                let afterburner = sensor_setup::is_afterburner_installed();
                let hwinfo = sensor_setup::is_hwinfo_installed();
                let _ = init_tx.send((ports, selected_port, afterburner, hwinfo));
            })
            .ok();

        let app = Self {
            layout: loaded.layout,
            config_path,
            language,
            telemetry,
            snapshot: TelemetrySnapshot::default(),
            ports: Vec::new(),
            selected_port: String::new(),
            transport: TelemetryTransport::new(None),
            page: Page::Overview,
            periodic_enabled: wire_enabled,
            last_telemetry: Instant::now() - Duration::from_secs(2),
            last_send: Instant::now() - Duration::from_secs(2),
            hwinfo_url_text,
            raw_temperature,
            raw_fan,
            temperature_override,
            fan_override,
            status: tr.status_ready.to_owned(),
            status_error: false,
            start_with_windows,
            tray,
            allow_close: false,
            window_visible: !start_hidden,
            impeller_angle: 0.0,
            orbit_angle: 0.0,
            last_frame_time: Instant::now(),
            show_setup_wizard,
            sidebar_open: true,
            sidebar_anim: 1.0,
            #[cfg(target_os = "windows")]
            tray_cmd_tx,
            #[cfg(target_os = "windows")]
            tray_cmd_rx,
            #[cfg(target_os = "windows")]
            tray_live: Arc::new(Mutex::new(crate::tray_popup::TrayLiveData {
                accent_rgb,
                rainbow_mode: false,
                rainbow_speed: 1.0,
                rainbow_hue: 0.55,
                temp_text: "--".to_owned(),
                rpm_text: "-- RPM".to_owned(),
                temp_source: TempSource::Cpu,
                fan_source: FanSource::CpuCooler,
                streaming: false,
            })),
            accent_rgb,
            color_dirty_since: None,
            rainbow_hue: 0.55,
            afterburner_installed: false,
            hwinfo_installed: false,
            bg_busy: Arc::new(AtomicBool::new(false)),
            bg_result: Arc::new(Mutex::new(None)),
            init_rx: Some(init_rx),
        };
        if start_hidden {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
            trim_working_set();
        }
        cc.egui_ctx.request_repaint();
        Ok(app)
    }

    fn tr(&self) -> &'static Strings {
        i18n::texts(self.language)
    }

    fn palette(&self) -> ThemePalette {
        ThemePalette::from_rgb(self.accent_rgb)
    }

    fn persist_settings(&mut self) {
        if let Err(error) = config::save(&self.config_path, &self.layout) {
            self.set_error(format!("Could not save settings: {error:#}"));
        }
    }

    fn set_language(&mut self, language: Language) {
        if self.language == language && self.layout.language == Some(language) {
            return;
        }
        self.language = language;
        self.layout.language = Some(language);
        let tr = self.tr();
        self.tray.set_language(tr);
        self.persist_settings();
        if !self.status_error {
            self.status = tr.status_lang_saved.to_owned();
        }
    }

    fn logic_tick(&mut self, ctx: &egui::Context) {
        self.poll_tray_menu(ctx);
        self.handle_close_request(ctx);

        if let Some(dirty_at) = self.color_dirty_since {
            if dirty_at.elapsed() >= Duration::from_millis(350) {
                self.color_dirty_since = None;
                self.persist_settings();
            }
        }

        if let Some(rx) = &self.init_rx {
            if let Ok((ports, selected_port, afterburner, hwinfo)) = rx.try_recv() {
                self.ports = ports;
                if self.selected_port.is_empty() && !selected_port.is_empty() {
                    self.selected_port = selected_port.clone();
                    self.transport = TelemetryTransport::new(Some(selected_port));
                }
                self.afterburner_installed = afterburner;
                self.hwinfo_installed = hwinfo;
                self.init_rx = None;
            }
        }

        let outcome = self
            .bg_result
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(outcome) = outcome {
            match outcome {
                Ok(msg) => {
                    self.status = msg;
                    self.status_error = false;
                }
                Err(err) => self.set_error(err),
            }
        }

        let now = Instant::now();
        let dt = (now - self.last_frame_time).as_secs_f32().min(0.1);
        self.last_frame_time = now;

        if self.window_visible {
            let rpm = self.selected_fan_rpm().unwrap_or(600.0) as f32;
            let angular_speed = (rpm / 600.0).clamp(0.4, 5.5);
            self.impeller_angle = (self.impeller_angle + dt * angular_speed) % TAU;

            let load_frac = (self.snapshot.cpu_usage_pct as f32 / 100.0).clamp(0.0, 1.0);
            let orbit_speed = 1.15 + load_frac * 1.65;
            self.orbit_angle = (self.orbit_angle + dt * orbit_speed) % TAU;

            if self.layout.rainbow_mode {
                let speed = self.layout.rainbow_speed.clamp(0.2, 4.0);
                self.rainbow_hue = (self.rainbow_hue + dt * 0.14 * speed) % 1.0;
                self.accent_rgb = hsv_to_rgb(self.rainbow_hue, 0.78, 0.96);
                apply_style(ctx, self.palette());
            }

            let target = if self.sidebar_open { 1.0_f32 } else { 0.0_f32 };
            if (self.sidebar_anim - target).abs() > 0.002 {
                let factor = 1.0 - (-dt * 14.0).exp();
                self.sidebar_anim += (target - self.sidebar_anim) * factor;
                if (self.sidebar_anim - target).abs() <= 0.002 {
                    self.sidebar_anim = target;
                }
                ctx.request_repaint();
            } else {
                self.sidebar_anim = target;
            }
        }

        if self.last_telemetry.elapsed() >= Duration::from_secs(1) {
            self.snapshot = self.telemetry.snapshot();
            self.last_telemetry = Instant::now();
            #[cfg(target_os = "windows")]
            if let Ok(mut live) = self.tray_live.lock() {
                live.accent_rgb = self.accent_rgb;
                live.rainbow_mode = self.layout.rainbow_mode;
                live.rainbow_speed = self.layout.rainbow_speed.clamp(0.2, 4.0);
                live.rainbow_hue = self.rainbow_hue;
                live.temp_text = match self.selected_temp_c() {
                    Some(t) => format!("{t:.0}°C"),
                    None => "--".to_owned(),
                };
                live.rpm_text = match self.selected_fan_rpm() {
                    Some(r) => format!("{r:.0} RPM"),
                    None => "-- RPM".to_owned(),
                };
                live.temp_source = self.layout.wire.temp_source;
                live.fan_source = self.layout.wire.fan_source;
                live.streaming = self.periodic_enabled;
            }
        }

        if self.periodic_enabled
            && self.wire_values().is_some()
            && self.last_send.elapsed()
                >= Duration::from_millis(self.layout.wire.interval_ms.max(250))
        {
            self.send_telemetry();
            self.last_send = Instant::now();
        }

        if self.window_visible {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.window_visible = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    fn poll_tray_menu(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "windows")]
        while let Ok(cmd) = self.tray_cmd_rx.try_recv() {
            use crate::tray_popup::TrayCommand;
            match cmd {
                TrayCommand::OpenMain => self.show_window(ctx),
                TrayCommand::SetTempSource(src) => {
                    self.layout.wire.temp_source = src;
                    self.persist_settings();
                }
                TrayCommand::SetFanSource(src) => {
                    self.layout.wire.fan_source = src;
                    self.persist_settings();
                }
                TrayCommand::ToggleStreaming => {
                    let next = !self.periodic_enabled;
                    self.set_periodic_streaming(next);
                }
                TrayCommand::Exit => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    self.show_window(ctx);
                }
                #[cfg(target_os = "windows")]
                TrayIconEvent::Click {
                    button: MouseButton::Right,
                    button_state: MouseButtonState::Up,
                    position,
                    ..
                } => {
                    let tr = self.tr();
                    let temp_text = match self.selected_temp_c() {
                        Some(t) => format!("{t:.0}°C"),
                        None => "--".to_owned(),
                    };
                    let rpm_text = match self.selected_fan_rpm() {
                        Some(r) => format!("{r:.0} RPM"),
                        None => "-- RPM".to_owned(),
                    };
                    if let Ok(mut live) = self.tray_live.lock() {
                        live.accent_rgb = self.accent_rgb;
                        live.rainbow_mode = self.layout.rainbow_mode;
                        live.rainbow_speed = self.layout.rainbow_speed.clamp(0.2, 4.0);
                        live.rainbow_hue = self.rainbow_hue;
                        live.temp_text = temp_text;
                        live.rpm_text = rpm_text;
                        live.temp_source = self.layout.wire.temp_source;
                        live.fan_source = self.layout.wire.fan_source;
                        live.streaming = self.periodic_enabled;
                    }
                    let state = crate::tray_popup::TrayPopupState {
                        x: position.x as i32,
                        y: position.y as i32,
                        live: Arc::clone(&self.tray_live),
                        temp_label: tr.temp_source_label.to_owned(),
                        cpu_temp_btn: tr.cpu_temp_source.to_owned(),
                        gpu_temp_btn: tr.gpu_temp_source.to_owned(),
                        rpm_label: tr.rpm_source_short_label.to_owned(),
                        cpu_rpm_btn: tr.cpu_cooler_source.to_owned(),
                        gpu_rpm_btn: tr.gpu_fan_source.to_owned(),
                        keep_lcd_label: tr.keep_lcd_active.to_owned(),
                        open_btn: tr.tray_open.to_owned(),
                        exit_btn: tr.tray_exit.to_owned(),
                    };
                    crate::tray_popup::show(state, self.tray_cmd_tx.clone());
                }
                _ => {}
            }
        }
    }

    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !self.allow_close && ctx.input(|input| input.viewport().close_requested()) {
            self.window_visible = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.status = self.tr().status_in_tray.to_owned();
            self.status_error = false;
            trim_working_set();
        }
    }

    fn refresh_ports(&mut self) {
        match list_ports() {
            Ok(ports) => {
                let previous_selection = self.selected_port.clone();
                self.ports = ports;
                if !self.selected_port.is_empty()
                    && !self
                        .ports
                        .iter()
                        .any(|port| port.port_name == self.selected_port)
                {
                    self.selected_port.clear();
                }
                if self.selected_port.is_empty() {
                    self.selected_port = select_supported_port(&self.ports)
                        .map(|port| port.port_name.clone())
                        .unwrap_or_default();
                }
                if self.selected_port != previous_selection {
                    self.reset_transport();
                }
                self.status = match self.language {
                    Language::En => format!("Found {} serial port(s)", self.ports.len()),
                    Language::Es => format!("Se encontraron {} puerto(s) serie", self.ports.len()),
                };
                self.status_error = false;
            }
            Err(error) => self.set_error(format!("Could not scan serial ports: {error:#}")),
        }
    }

    fn reset_transport(&mut self) {
        self.transport = TelemetryTransport::new(
            (!self.selected_port.is_empty()).then(|| self.selected_port.clone()),
        );
    }

    fn selected_temp_c(&self) -> Option<f64> {
        match self.layout.wire.temp_source {
            TempSource::Cpu => self.snapshot.cpu_temperature_c,
            TempSource::Gpu => self.snapshot.gpu_temperature_c,
        }
    }

    fn selected_fan_rpm(&self) -> Option<f64> {
        match self.layout.wire.fan_source {
            FanSource::CpuCooler => self.snapshot.fan_rpm,
            FanSource::Gpu => self.snapshot.gpu_fan_rpm,
        }
    }

    fn selected_fan_label(&self) -> &'static str {
        let tr = self.tr();
        match self.layout.wire.fan_source {
            FanSource::CpuCooler => tr.cpu_cooler_source,
            FanSource::Gpu => tr.gpu_fan_source,
        }
    }

    fn wire_values(&self) -> Option<(u16, u16)> {
        let temperature = if self.temperature_override {
            Some(self.raw_temperature)
        } else {
            self.layout.wire.temperature_raw.or_else(|| {
                self.selected_temp_c()
                    .filter(|value| (0.0..=255.0).contains(value))
                    .map(|value| value.round() as u16)
            })
        };
        let fan = if self.fan_override {
            Some(self.raw_fan)
        } else {
            self.layout.wire.fan_raw.or_else(|| {
                self.selected_fan_rpm()
                    .filter(|value| (0.0..=65535.0).contains(value))
                    .map(|value| value.round() as u16)
            })
        };
        temperature.map(|temperature| (temperature, fan.unwrap_or(0)))
    }

    fn send_telemetry(&mut self) {
        let tr = self.tr();
        let Some((temperature, fan)) = self.wire_values() else {
            self.set_error(tr.err_no_temp_send.to_owned());
            return;
        };
        let packet = match self.layout.wire.protocol {
            WireProtocol::SmartMonitor => encode_telemetry(temperature, fan).to_vec(),
            WireProtocol::TempDisp => {
                encode_temp_disp_telemetry(&self.snapshot, Some(temperature), Some(fan)).to_vec()
            }
        };
        match self.transport.send_frame(&packet) {
            Ok(()) => {
                let target = self.transport.connected_name().unwrap_or("USB");
                self.status = format!("{} ({target})", tr.cooler_link_ready);
                self.status_error = false;
            }
            Err(error) => self.set_error(format!("Serial update failed: {error:#}")),
        }
    }

    fn set_error(&mut self, message: String) {
        self.status = message;
        self.status_error = true;
    }

    fn is_rpm_reader_active(&self) -> bool {
        self.snapshot.rpm_broker_status.contains("available")
            && !self.snapshot.rpm_broker_status.contains("unavailable")
    }

    fn start_bg_action(
        &mut self,
        ok_message: String,
        action: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
    ) {
        if self.bg_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.status = self.tr().setup_busy_msg.to_owned();
        self.status_error = false;
        let busy = Arc::clone(&self.bg_busy);
        let result = Arc::clone(&self.bg_result);
        std::thread::spawn(move || {
            let outcome = action()
                .map(|()| ok_message)
                .map_err(|error| format!("{error:#}"));
            if let Ok(mut guard) = result.lock() {
                *guard = Some(outcome);
            }
            busy.store(false, Ordering::SeqCst);
        });
    }

    fn set_periodic_streaming(&mut self, enabled: bool) {
        let tr = self.tr();
        let values_available = self.wire_values().is_some();
        if enabled && !values_available {
            self.periodic_enabled = false;
            self.set_error(tr.err_no_temp_periodic.to_owned());
            return;
        }
        let was_enabled = self.periodic_enabled;
        self.periodic_enabled = enabled;
        self.layout.wire.enabled = enabled;
        if was_enabled && !enabled {
            self.reset_transport();
            self.status = tr.status_port_closed.to_owned();
            self.status_error = false;
        }
        self.persist_settings();
    }

    fn nav_button(&mut self, ui: &mut egui::Ui, page: Page, name: &str, hint: &str) {
        let pal = self.palette();
        let selected = self.page == page;
        let t = ui.input(|i| i.time) as f32;
        let button_rect = ui.available_rect_before_wrap();
        let hovered = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| {
                Rect::from_min_size(button_rect.min, Vec2::new(ui.available_width(), 60.0))
                    .contains(p)
            });

        let fill = if selected {
            Color32::from_rgba_unmultiplied(
                pal.panel_light.r(),
                pal.panel_light.g(),
                pal.panel_light.b(),
                235,
            )
        } else if hovered {
            Color32::from_rgba_unmultiplied(
                pal.panel_light.r(),
                pal.panel_light.g(),
                pal.panel_light.b(),
                135,
            )
        } else {
            Color32::TRANSPARENT
        };
        let stroke = if selected {
            let glow = (110.0 + 45.0 * (t * 2.5).sin()) as u8;
            Stroke::new(
                1.2,
                Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), glow),
            )
        } else if hovered {
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 95),
            )
        } else {
            Stroke::NONE
        };
        let text_color = if selected || hovered { TEXT } else { MUTED };
        let icon_color = if selected || hovered { pal.accent } else { MUTED };
        let response = ui.add_sized(
            [ui.available_width(), 60.0],
            egui::Button::new(
                egui::RichText::new(format!("       {name}\n       {hint}"))
                    .color(text_color)
                    .size(13.0),
            )
            .fill(fill)
            .corner_radius(CornerRadius::same(13))
            .stroke(stroke),
        );
        if response.clicked() {
            self.page = page;
        }
        paint_pointer_glow(ui, response.rect, CornerRadius::same(13), pal.accent, 0.9);
        let p = ui.painter();
        let icon_center = Pos2::new(response.rect.left() + 24.0, response.rect.center().y - 6.0);
        match page {
            Page::Overview => {
                p.circle_stroke(icon_center, 6.5, Stroke::new(1.5, icon_color));
                p.circle_filled(icon_center, 2.4, icon_color);
            }
            Page::Controller => {
                p.circle_stroke(icon_center, 5.2, Stroke::new(1.6, icon_color));
                for k in 0..6 {
                    let a = k as f32 * (TAU / 6.0);
                    let p1 = Pos2::new(icon_center.x + 5.2 * a.cos(), icon_center.y + 5.2 * a.sin());
                    let p2 = Pos2::new(icon_center.x + 7.6 * a.cos(), icon_center.y + 7.6 * a.sin());
                    p.line_segment([p1, p2], Stroke::new(1.6, icon_color));
                }
            }
        }
        if selected {
            p.rect_filled(
                Rect::from_min_size(
                    response.rect.left_top() + Vec2::new(3.0, 10.0),
                    Vec2::new(4.0, response.rect.height() - 20.0),
                ),
                CornerRadius::same(2),
                pal.accent,
            );
        }
    }

    fn show_header(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        let pal = self.palette();
        egui::Panel::top("header")
            .frame(
                Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 55),
                    ))
                    .inner_margin(Margin::symmetric(20, 12)),
            )
            .show(ui, |ui| {
                paint_header_effect(ui, pal);
                ui.horizontal_wrapped(|ui| {
                    let (btn_rect, btn_resp) =
                        ui.allocate_exact_size(Vec2::new(34.0, 26.0), egui::Sense::click());
                    let hovered = btn_resp.hovered();
                    let p = ui.painter();
                    let glow_alpha = if hovered { 190 } else { 90 };
                    let fill_col = if hovered {
                        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 36)
                    } else {
                        pal.dark_box
                    };
                    p.rect(
                        btn_rect,
                        CornerRadius::same(8),
                        fill_col,
                        Stroke::new(
                            1.2,
                            Color32::from_rgba_unmultiplied(
                                pal.accent.r(),
                                pal.accent.g(),
                                pal.accent.b(),
                                glow_alpha,
                            ),
                        ),
                        egui::StrokeKind::Inside,
                    );
                    let c = btn_rect.center();
                    let icon_col = if hovered { pal.accent } else { TEXT };
                    let box_rect = Rect::from_center_size(Pos2::new(c.x - 4.0, c.y), Vec2::new(14.0, 12.0));
                    p.rect_stroke(
                        box_rect,
                        CornerRadius::same(3),
                        Stroke::new(1.3, icon_col),
                        egui::StrokeKind::Inside,
                    );
                    let split_x = box_rect.left() + 5.0;
                    if self.sidebar_open {
                        let pane_rect = Rect::from_min_max(
                            Pos2::new(box_rect.left() + 1.5, box_rect.top() + 1.5),
                            Pos2::new(split_x - 0.5, box_rect.bottom() - 1.5),
                        );
                        p.rect_filled(
                            pane_rect,
                            CornerRadius::same(1),
                            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 150),
                        );
                    }
                    p.line_segment(
                        [Pos2::new(split_x, box_rect.top() + 1.0), Pos2::new(split_x, box_rect.bottom() - 1.0)],
                        Stroke::new(1.2, icon_col),
                    );
                    let dir = if self.sidebar_open { -1.0_f32 } else { 1.0_f32 };
                    let cx = c.x + 8.0;
                    let tip_x = cx + 2.5 * dir;
                    let base_x = cx - 1.5 * dir;
                    p.line_segment(
                        [Pos2::new(base_x, c.y - 3.5), Pos2::new(tip_x, c.y)],
                        Stroke::new(1.6, icon_col),
                    );
                    p.line_segment(
                        [Pos2::new(tip_x, c.y), Pos2::new(base_x, c.y + 3.5)],
                        Stroke::new(1.6, icon_col),
                    );
                    if btn_resp.clicked() {
                        self.sidebar_open = !self.sidebar_open;
                    }
                    let min_subtitle_space = if self.layout.rainbow_mode { 760.0 } else { 520.0 };
                    if ui.available_width() >= min_subtitle_space {
                        ui.label(
                            RichText::new(tr.app_subtitle)
                                .size(11.0)
                                .strong()
                                .color(MUTED),
                        );
                    }

                    ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                        Frame::new()
                            .fill(pal.dark_box)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if ui
                                        .selectable_label(
                                            self.language == Language::Es,
                                            RichText::new("ES").size(11.0).strong(),
                                        )
                                        .clicked()
                                    {
                                        self.set_language(Language::Es);
                                    }
                                    if ui
                                        .selectable_label(
                                            self.language == Language::En,
                                            RichText::new("EN").size(11.0).strong(),
                                        )
                                        .clicked()
                                    {
                                        self.set_language(Language::En);
                                    }
                                    ui.label(
                                        RichText::new(tr.language_label)
                                            .size(11.0)
                                            .color(MUTED),
                                    );
                                });
                            });

                        ui.add_space(6.0);
                        Frame::new()
                            .fill(pal.dark_box)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let can_reset =
                                        self.accent_rgb != DEFAULT_ACCENT || self.layout.rainbow_mode;
                                    if ui
                                        .add_enabled(
                                            can_reset,
                                            egui::Button::new(
                                                RichText::new(tr.color_reset_btn).size(10.0),
                                            ),
                                        )
                                        .on_hover_text(tr.color_reset_tooltip)
                                        .clicked()
                                    {
                                        self.layout.rainbow_mode = false;
                                        self.accent_rgb = DEFAULT_ACCENT;
                                        self.layout.accent_color = None;
                                        apply_style(ui.ctx(), self.palette());
                                        self.persist_settings();
                                    }
                                    if self.layout.rainbow_mode {
                                        ui.spacing_mut().slider_width = 62.0;
                                        if ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut self.layout.rainbow_speed,
                                                    0.2..=4.0,
                                                )
                                                .step_by(0.1)
                                                .suffix("x")
                                                .text(tr.rainbow_speed_label),
                                            )
                                            .changed()
                                        {
                                            self.color_dirty_since = Some(Instant::now());
                                        }
                                    }
                                    let mut rainbow = self.layout.rainbow_mode;
                                    if ui.checkbox(&mut rainbow, tr.rainbow_label).changed() {
                                        self.layout.rainbow_mode = rainbow;
                                        if !rainbow {
                                            self.accent_rgb =
                                                self.layout.accent_color.unwrap_or(DEFAULT_ACCENT);
                                            apply_style(ui.ctx(), self.palette());
                                        }
                                        self.persist_settings();
                                    }
                                    let swatch_resp = ui
                                        .add_enabled_ui(!self.layout.rainbow_mode, |ui| {
                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(36.0, 18.0),
                                                egui::Sense::click(),
                                            );
                                            let c32 = Color32::from_rgb(
                                                self.accent_rgb[0],
                                                self.accent_rgb[1],
                                                self.accent_rgb[2],
                                            );
                                            ui.painter().rect(
                                                rect,
                                                CornerRadius::same(6),
                                                c32,
                                                Stroke::new(
                                                    if resp.hovered() { 1.6 } else { 1.0 },
                                                    if resp.hovered() { TEXT } else { pal.border },
                                                ),
                                                egui::StrokeKind::Inside,
                                            );
                                            resp
                                        })
                                        .inner;
                                    egui::Popup::from_toggle_button_response(&swatch_resp)
                                        .close_behavior(
                                            egui::PopupCloseBehavior::CloseOnClickOutside,
                                        )
                                        .show(|ui| {
                                            ui.spacing_mut().slider_width = 256.0;
                                            let mut c32 = Color32::from_rgb(
                                                self.accent_rgb[0],
                                                self.accent_rgb[1],
                                                self.accent_rgb[2],
                                            );
                                            if egui::color_picker::color_picker_color32(
                                                ui,
                                                &mut c32,
                                                egui::color_picker::Alpha::Opaque,
                                            ) {
                                                self.accent_rgb = [c32.r(), c32.g(), c32.b()];
                                                self.layout.accent_color = Some(self.accent_rgb);
                                                apply_style(ui.ctx(), self.palette());
                                                self.color_dirty_since = Some(Instant::now());
                                            }
                                            ui.add_space(6.0);
                                            ui.separator();
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new(tr.saved_colors_label)
                                                    .size(10.0)
                                                    .color(MUTED),
                                            );
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                for idx in 0..self.layout.saved_colors.len() {
                                                    let slot = config::parse_hex_rgb(
                                                        &self.layout.saved_colors[idx],
                                                    );
                                                    let (rect, resp) = ui.allocate_exact_size(
                                                        Vec2::splat(26.0),
                                                        egui::Sense::click(),
                                                    );
                                                    let p = ui.painter();
                                                    match slot {
                                                        Some(rgb) => {
                                                            let fill = Color32::from_rgb(
                                                                rgb[0], rgb[1], rgb[2],
                                                            );
                                                            let is_current =
                                                                rgb == self.accent_rgb;
                                                            let border_col = if is_current {
                                                                Color32::WHITE
                                                            } else if resp.hovered() {
                                                                TEXT
                                                            } else {
                                                                pal.border
                                                            };
                                                            p.rect(
                                                                rect,
                                                                CornerRadius::same(5),
                                                                fill,
                                                                Stroke::new(
                                                                    if is_current { 2.0 } else { 1.2 },
                                                                    border_col,
                                                                ),
                                                                egui::StrokeKind::Inside,
                                                            );
                                                            let resp = resp.on_hover_text(
                                                                tr.saved_color_filled_tip,
                                                            );
                                                            if resp.clicked() {
                                                                self.accent_rgb = rgb;
                                                                self.layout.accent_color =
                                                                    Some(rgb);
                                                                apply_style(
                                                                    ui.ctx(),
                                                                    self.palette(),
                                                                );
                                                                self.persist_settings();
                                                            } else if resp.secondary_clicked() {
                                                                self.layout.saved_colors[idx]
                                                                    .clear();
                                                                self.persist_settings();
                                                            }
                                                        }
                                                        None => {
                                                            let empty_fill = if resp.hovered() {
                                                                Color32::from_rgb(64, 74, 86)
                                                            } else {
                                                                Color32::from_rgb(42, 48, 56)
                                                            };
                                                            p.rect(
                                                                rect,
                                                                CornerRadius::same(5),
                                                                empty_fill,
                                                                Stroke::new(
                                                                    1.0,
                                                                    if resp.hovered() {
                                                                        pal.accent
                                                                    } else {
                                                                        Color32::from_rgb(
                                                                            78, 88, 100,
                                                                        )
                                                                    },
                                                                ),
                                                                egui::StrokeKind::Inside,
                                                            );
                                                            let c = rect.center();
                                                            let plus_col = if resp.hovered() {
                                                                TEXT
                                                            } else {
                                                                MUTED
                                                            };
                                                            p.line_segment(
                                                                [
                                                                    Pos2::new(c.x - 4.0, c.y),
                                                                    Pos2::new(c.x + 4.0, c.y),
                                                                ],
                                                                Stroke::new(1.4, plus_col),
                                                            );
                                                            p.line_segment(
                                                                [
                                                                    Pos2::new(c.x, c.y - 4.0),
                                                                    Pos2::new(c.x, c.y + 4.0),
                                                                ],
                                                                Stroke::new(1.4, plus_col),
                                                            );
                                                            if resp
                                                                .on_hover_text(
                                                                    tr.saved_color_empty_tip,
                                                                )
                                                                .clicked()
                                                            {
                                                                self.layout.saved_colors[idx] =
                                                                    config::format_hex_rgb(
                                                                        self.accent_rgb,
                                                                    );
                                                                self.persist_settings();
                                                            }
                                                        }
                                                    }
                                                }
                                            });
                                        });
                                    ui.label(
                                        RichText::new(tr.color_label)
                                            .size(11.0)
                                            .color(MUTED),
                                    );
                                });
                            });
                    });
                });
            });
    }

    fn show_sidebar(&mut self, ui: &mut egui::Ui) {
        if !self.sidebar_open && self.sidebar_anim < 0.02 {
            return;
        }
        let tr = self.tr();
        let pal = self.palette();
        let t = ui.input(|i| i.time) as f32;
        let width = (236.0 * self.sidebar_anim).max(1.0);
        egui::Panel::left("navigation")
            .exact_size(width)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 55),
                    ))
                    .inner_margin(Margin::symmetric((14.0 * self.sidebar_anim) as i8, 18)),
            )
            .show(ui, |ui| {
                ui.set_clip_rect(ui.max_rect());
                paint_sidebar_effect(ui, pal);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
                    let c = rect.center();
                    let p = ui.painter();
                    let ripple = (t * 0.9).fract();
                    p.circle_stroke(
                        c,
                        12.0 + ripple * 10.0,
                        Stroke::new(
                            1.4,
                            Color32::from_rgba_unmultiplied(
                                pal.accent.r(),
                                pal.accent.g(),
                                pal.accent.b(),
                                ((1.0 - ripple) * 160.0) as u8,
                            ),
                        ),
                    );
                    p.circle_filled(c, 18.0, pal.panel_light);
                    p.circle_stroke(c, 18.0, Stroke::new(1.5, pal.accent));
                    paint_arc_stroke(p, c, 13.0, t * 1.8, t * 1.8 + 2.4, 2.0, pal.secondary);
                    p.circle_filled(c, 5.5, pal.accent);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("AQUA").size(17.0).strong().color(TEXT));
                        ui.label(RichText::new("CONTROL").size(10.0).strong().color(pal.accent));
                    });
                });
                ui.add_space(24.0);
                ui.label(RichText::new(tr.workspace_section).size(10.0).strong().color(MUTED));
                ui.add_space(6.0);
                self.nav_button(ui, Page::Overview, tr.nav_overview, tr.nav_overview_hint);
                self.nav_button(ui, Page::Controller, tr.nav_cooler, tr.nav_cooler_hint);
            });
    }

    fn show_page(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(6.0);
                match self.page {
                    Page::Overview => self.show_overview(ui),
                    Page::Controller => self.show_controller(ui),
                }
                ui.add_space(24.0);
            });
    }

    fn show_overview(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        page_heading(ui, tr.overview_title, tr.overview_subtitle);
        ui.add_space(16.0);

        if ui.available_width() >= 780.0 {
            ui.columns(2, |columns| {
                self.hydro_core_card(&mut columns[0]);
                columns[1].vertical(|ui| {
                    self.overview_right_column(ui);
                });
            });
        } else {
            self.hydro_core_card(ui);
            ui.add_space(12.0);
            self.overview_right_column(ui);
        }
    }

    fn overview_right_column(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        let pal = self.palette();
        ui.columns(2, |metrics| {
            metric_tile(
                &mut metrics[0],
                pal,
                tr.cpu_load_tile,
                &format!("{:.0}%", self.snapshot.cpu_usage_pct),
                tr.cpu_load_detail,
                pal.accent,
                Some(self.snapshot.cpu_usage_pct / 100.0),
            );
            metric_tile(
                &mut metrics[1],
                pal,
                tr.cpu_temp_tile,
                &format_metric(&self.snapshot, "cpu_temperature_c"),
                self.snapshot
                    .cpu_temperature_source
                    .as_deref()
                    .unwrap_or(tr.cpu_temp_missing_hint),
                ORANGE,
                self.snapshot.cpu_temperature_c.map(|v| v / 100.0),
            );
        });
        ui.add_space(12.0);
        ui.columns(2, |metrics| {
            let gpu_detail = self
                .snapshot
                .gpu_usage_pct
                .map(|v| format!("{v:.0}%"))
                .unwrap_or_else(|| tr.gpu_unavailable_hint.to_owned());
            metric_tile(
                &mut metrics[0],
                pal,
                tr.gpu_temp_tile,
                &format_metric(&self.snapshot, "gpu_temperature_c"),
                &gpu_detail,
                pal.secondary,
                self.snapshot.gpu_usage_pct.map(|v| v / 100.0),
            );
            let mem_detail = match self.language {
                Language::En => format!(
                    "of {:.1} GiB · {:.0}%",
                    self.snapshot.memory_total_gib, self.snapshot.memory_percent
                ),
                Language::Es => format!(
                    "de {:.1} GiB · {:.0}%",
                    self.snapshot.memory_total_gib, self.snapshot.memory_percent
                ),
            };
            metric_tile(
                &mut metrics[1],
                pal,
                tr.memory_tile,
                &format!("{:.1} GiB", self.snapshot.memory_used_gib),
                &mem_detail,
                VIOLET,
                Some(self.snapshot.memory_percent / 100.0),
            );
        });
        ui.add_space(12.0);

        card(ui, pal, |ui| {
            section_title(ui, tr.cooling_rpm_title);
            ui.label(RichText::new(tr.cooling_rpm_subtitle).size(11.0).color(MUTED));
            ui.add_space(10.0);

            ui.horizontal_wrapped(|ui| {
                let cpu_rpm = format_metric(&self.snapshot, "fan_rpm");
                let gpu_rpm = format_metric(&self.snapshot, "gpu_fan_rpm");
                sensor_pill(
                    ui,
                    pal,
                    self.snapshot
                        .fan_rpm_source
                        .as_deref()
                        .unwrap_or(tr.cpu_cooler_source),
                    &cpu_rpm,
                    pal.accent,
                );
                sensor_pill(ui, pal, tr.gpu_fan_source, &gpu_rpm, pal.secondary);
            });
            ui.add_space(10.0);

            // Temperature source selector (CPU vs GPU)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr.temp_source_label).size(11.0).color(MUTED));
                let mut temp_changed = false;
                temp_changed |= ui
                    .selectable_value(
                        &mut self.layout.wire.temp_source,
                        TempSource::Cpu,
                        tr.cpu_temp_source,
                    )
                    .clicked();
                temp_changed |= ui
                    .selectable_value(
                        &mut self.layout.wire.temp_source,
                        TempSource::Gpu,
                        tr.gpu_temp_source,
                    )
                    .clicked();
                if temp_changed {
                    self.persist_settings();
                }
            });

            // Fan speed source selector (CPU Cooler vs GPU Fan)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr.rpm_source_short_label).size(11.0).color(MUTED));
                let mut source_changed = false;
                source_changed |= ui
                    .selectable_value(
                        &mut self.layout.wire.fan_source,
                        FanSource::CpuCooler,
                        tr.cpu_cooler_source,
                    )
                    .clicked();
                source_changed |= ui
                    .selectable_value(
                        &mut self.layout.wire.fan_source,
                        FanSource::Gpu,
                        tr.gpu_fan_source,
                    )
                    .clicked();
                if source_changed {
                    self.persist_settings();
                }
            });

            if self.selected_fan_rpm().is_none() {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr.rpm_missing_tip).size(10.0).color(ORANGE));
                    if ui.button(tr.open_setup_btn).clicked() {
                        self.page = Page::Controller;
                    }
                });
            }
        });

        ui.add_space(12.0);
        card(ui, pal, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    section_title(ui, tr.cooler_link_title);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        status_dot(
                            ui,
                            if self.transport.connected_name().is_some() {
                                pal.accent
                            } else {
                                pal.secondary
                            },
                        );
                        let text = self
                            .transport
                            .connected_name()
                            .map(|port| format!("{} ({port})", tr.cooler_link_ready))
                            .unwrap_or_else(|| tr.cooler_link_waiting.to_owned());
                        ui.label(RichText::new(text).size(11.0).color(TEXT));
                    });
                });
                ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr.configure_btn).clicked() {
                        self.page = Page::Controller;
                    }
                });
            });
        });

        ui.add_space(12.0);
        card(ui, pal, |ui| {
            section_title(ui, tr.startup_title);
            ui.add_space(4.0);
            let mut requested = self.start_with_windows;
            if ui.checkbox(&mut requested, tr.start_with_windows).changed() {
                match crate::startup::set_enabled(requested) {
                    Ok(()) => {
                        self.start_with_windows = requested;
                        self.status = if requested {
                            tr.startup_enabled_status.to_owned()
                        } else {
                            tr.startup_disabled_status.to_owned()
                        };
                        self.status_error = false;
                    }
                    Err(error) => {
                        self.set_error(format!("Could not update Windows startup: {error:#}"));
                    }
                }
            }
            ui.label(RichText::new(tr.startup_hint).size(10.0).color(MUTED));
        });
    }

    fn hydro_core_card(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        let pal = self.palette();
        let streaming = self.periodic_enabled && self.wire_values().is_some();
        card(ui, pal, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, tr.hydro_core_title);
                ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                    status_pill(
                        ui,
                        if streaming {
                            tr.hydro_core_streaming
                        } else {
                            tr.hydro_core_paused
                        },
                        if streaming { pal.accent } else { pal.secondary },
                    );
                    let effective_mode = if self.layout.hydro_core_mode == HydroCoreMode::Single
                        && self.layout.dual_hydro_core
                    {
                        HydroCoreMode::DualCompact
                    } else {
                        self.layout.hydro_core_mode
                    };
                    let mode_label = match effective_mode {
                        HydroCoreMode::Single => tr.single_core_btn,
                        HydroCoreMode::DualCompact => tr.dual_core_btn,
                        HydroCoreMode::DualStacked => tr.dual_stacked_btn,
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(mode_label).size(10.0))
                                .fill(pal.dark_box)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(CornerRadius::same(10)),
                        )
                        .clicked()
                    {
                        self.layout.hydro_core_mode = match effective_mode {
                            HydroCoreMode::Single => HydroCoreMode::DualCompact,
                            HydroCoreMode::DualCompact => HydroCoreMode::DualStacked,
                            HydroCoreMode::DualStacked => HydroCoreMode::Single,
                        };
                        self.layout.dual_hydro_core =
                            self.layout.hydro_core_mode != HydroCoreMode::Single;
                        self.persist_settings();
                    }
                });
            });
            ui.label(RichText::new(tr.hydro_core_subtitle).size(10.0).color(MUTED));
            ui.add_space(12.0);
            let effective_mode = if self.layout.hydro_core_mode == HydroCoreMode::Single
                && self.layout.dual_hydro_core
            {
                HydroCoreMode::DualCompact
            } else {
                self.layout.hydro_core_mode
            };
            match effective_mode {
                HydroCoreMode::DualCompact => {
                    let avail = ui.available_width();
                    let orb_size = ((avail - 16.0) * 0.5).clamp(150.0, 250.0);
                    let cpu_label = format!(
                        "{} · {:.0}%",
                        tr.cpu_temp_source, self.snapshot.cpu_usage_pct
                    );
                    let gpu_label = match self.snapshot.gpu_usage_pct {
                        Some(u) => format!("{} · {u:.0}%", tr.gpu_temp_source),
                        None => tr.gpu_temp_source.to_owned(),
                    };
                    ui.columns(2, |cols| {
                        cols[0].vertical_centered(|ui| {
                            self.paint_hydro_core_for(
                                ui,
                                orb_size,
                                streaming,
                                &cpu_label,
                                self.snapshot.cpu_temperature_c,
                                self.snapshot.cpu_usage_pct as f32 / 100.0,
                                self.snapshot.fan_rpm,
                            );
                        });
                        cols[1].vertical_centered(|ui| {
                            self.paint_hydro_core_for(
                                ui,
                                orb_size,
                                streaming,
                                &gpu_label,
                                self.snapshot.gpu_temperature_c,
                                self.snapshot.gpu_usage_pct.unwrap_or(0.0) as f32 / 100.0,
                                self.snapshot.gpu_fan_rpm,
                            );
                        });
                    });
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(&self.snapshot.clock)
                                .size(12.0)
                                .monospace()
                                .color(MUTED),
                        );
                    });
                }
                HydroCoreMode::DualStacked => {
                    let orb_size = ui.available_width().clamp(200.0, 340.0);
                    let cpu_label = format!(
                        "{} · {:.0}%",
                        tr.cpu_temp_source, self.snapshot.cpu_usage_pct
                    );
                    let gpu_label = match self.snapshot.gpu_usage_pct {
                        Some(u) => format!("{} · {u:.0}%", tr.gpu_temp_source),
                        None => tr.gpu_temp_source.to_owned(),
                    };
                    ui.vertical_centered(|ui| {
                        self.paint_hydro_core_for(
                            ui,
                            orb_size,
                            streaming,
                            &cpu_label,
                            self.snapshot.cpu_temperature_c,
                            self.snapshot.cpu_usage_pct as f32 / 100.0,
                            self.snapshot.fan_rpm,
                        );
                        ui.add_space(16.0);
                        self.paint_hydro_core_for(
                            ui,
                            orb_size,
                            streaming,
                            &gpu_label,
                            self.snapshot.gpu_temperature_c,
                            self.snapshot.gpu_usage_pct.unwrap_or(0.0) as f32 / 100.0,
                            self.snapshot.gpu_fan_rpm,
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(&self.snapshot.clock)
                                .size(12.0)
                                .monospace()
                                .color(MUTED),
                        );
                    });
                }
                HydroCoreMode::Single => {
                    let orb_size = ui.available_width().clamp(200.0, 372.0);
                    let temp_label = match self.layout.wire.temp_source {
                        TempSource::Cpu => {
                            format!("{} · {:.0}%", tr.cpu_temp_source, self.snapshot.cpu_usage_pct)
                        }
                        TempSource::Gpu => tr.gpu_temp_source.to_owned(),
                    };
                    let load_frac = match self.layout.wire.temp_source {
                        TempSource::Cpu => self.snapshot.cpu_usage_pct as f32 / 100.0,
                        TempSource::Gpu => self.snapshot.gpu_usage_pct.unwrap_or(0.0) as f32 / 100.0,
                    };
                    ui.vertical_centered(|ui| {
                        self.paint_hydro_core_for(
                            ui,
                            orb_size,
                            streaming,
                            &temp_label,
                            self.selected_temp_c(),
                            load_frac,
                            self.selected_fan_rpm(),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(&self.snapshot.clock)
                                .size(12.0)
                                .monospace()
                                .color(MUTED),
                        );
                    });
                }
            }

            ui.add_space(12.0);
            Frame::new()
                .fill(pal.dark_box)
                .stroke(Stroke::new(
                    1.0,
                    if streaming {
                        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 110)
                    } else {
                        pal.border
                    },
                ))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut desired = self.periodic_enabled;
                    let values_available = self.wire_values().is_some();
                    ui.add_enabled_ui(values_available || self.periodic_enabled, |ui| {
                        if ui.checkbox(&mut desired, tr.keep_lcd_active).changed() {
                            self.set_periodic_streaming(desired);
                        }
                    });
                    let hint = if !values_available {
                        tr.periodic_waiting_temp
                    } else {
                        tr.keep_lcd_active_hint
                    };
                    ui.label(
                        RichText::new(hint)
                            .size(10.0)
                            .color(if !values_available { ORANGE } else { MUTED }),
                    );
                });
        });
    }

    /// Renders an animated liquid-cooling reactor orb reacting to the supplied
    /// temperature, load fraction, and fan RPM.
    fn paint_hydro_core_for(
        &self,
        ui: &mut egui::Ui,
        diameter: f32,
        streaming: bool,
        top_label: &str,
        temp_opt: Option<f64>,
        load_frac_in: f32,
        rpm_opt: Option<f64>,
    ) {
        let time = ui.input(|i| i.time) as f32;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(diameter), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let center = rect.center();
        let radius = diameter * 0.37;

        let temp_c = temp_opt.unwrap_or(40.0) as f32;
        let temp_frac = ((temp_c - 25.0) / 65.0).clamp(0.18, 0.92);
        let load_frac = load_frac_in.clamp(0.0, 1.0);

        let pal = self.palette();
        let core_accent = if temp_c >= 80.0 {
            RED
        } else if temp_c >= 68.0 {
            ORANGE
        } else {
            pal.accent
        };

        // 1. Expanding sonar water ripples
        let ripple_count = if streaming { 3 } else { 1 };
        let ripple_speed = if streaming { 0.65 + load_frac * 0.35 } else { 0.25 };
        for i in 0..ripple_count {
            let phase = (time * ripple_speed + i as f32 / ripple_count as f32).fract();
            let r = radius + 8.0 + phase * (diameter * 0.11);
            let alpha = ((1.0 - phase).powf(1.4) * if streaming { 145.0 } else { 55.0 }) as u8;
            painter.circle_stroke(
                center,
                r,
                Stroke::new(
                    2.0,
                    Color32::from_rgba_unmultiplied(
                        core_accent.r(),
                        core_accent.g(),
                        core_accent.b(),
                        alpha,
                    ),
                ),
            );
        }

        // 2. Multi-layer bioluminescent aura
        let pulse = 0.5 + 0.5 * (time * 2.6).sin();
        for (expand, base_a) in [(22.0, 12.0), (13.0, 24.0), (5.5, 40.0)] {
            let a = (base_a + pulse * 14.0) as u8;
            painter.circle_filled(
                center,
                radius + expand,
                Color32::from_rgba_unmultiplied(
                    core_accent.r(),
                    core_accent.g(),
                    core_accent.b(),
                    a,
                ),
            );
        }

        // 3. Orbiting arcs
        paint_arc_stroke(
            &painter,
            center,
            radius + 7.0,
            self.orbit_angle,
            self.orbit_angle + 1.6,
            2.8,
            core_accent,
        );
        paint_arc_stroke(
            &painter,
            center,
            radius + 7.0,
            self.orbit_angle + std::f32::consts::PI,
            self.orbit_angle + std::f32::consts::PI + 1.3,
            2.4,
            pal.secondary,
        );

        // 4. Deep glass sphere interior
        let inner_r = radius - 8.0;
        painter.circle_filled(center, radius, pal.bg);

        // 5. Spinning 6-blade pump impeller inside the core
        for b in 0..6 {
            let a = self.impeller_angle + b as f32 * (TAU / 6.0);
            let p1 = Pos2::new(center.x + 16.0 * a.cos(), center.y + 16.0 * a.sin());
            let p2 = Pos2::new(
                center.x + (inner_r - 10.0) * (a + 0.28).cos(),
                center.y + (inner_r - 10.0) * (a + 0.28).sin(),
            );
            painter.line_segment(
                [p1, p2],
                Stroke::new(
                    3.2,
                    Color32::from_rgba_unmultiplied(pal.secondary.r(), pal.secondary.g(), pal.secondary.b(), 36),
                ),
            );
        }

        // 6. Clipped liquid wave mesh inside the orb
        let surface_y = center.y + inner_r - (inner_r * 2.0 * temp_frac);
        let wave_amp = 4.5 + load_frac * 7.0;
        let slices = 52usize;
        let mut wave_mesh = Mesh::default();
        let mut crest_pts = Vec::with_capacity(slices + 1);
        let liquid_color = Color32::from_rgba_unmultiplied(
            core_accent.r(),
            core_accent.g(),
            core_accent.b(),
            64,
        );
        for i in 0..=slices {
            let frac = i as f32 / slices as f32;
            let x = center.x - inner_r + (inner_r * 2.0) * frac;
            let dx = x - center.x;
            let max_dy = (inner_r * inner_r - dx * dx).max(0.0).sqrt();
            let raw_y = surface_y
                + (dx * 0.045 + time * 2.8).sin() * wave_amp
                + (dx * 0.08 - time * 1.9).cos() * (wave_amp * 0.45);
            let top_y = raw_y.clamp(center.y - max_dy, center.y + max_dy);
            let bot_y = center.y + max_dy;
            crest_pts.push(Pos2::new(x, top_y));
            wave_mesh.colored_vertex(Pos2::new(x, top_y), liquid_color);
            wave_mesh.colored_vertex(Pos2::new(x, bot_y), liquid_color);
            if i > 0 {
                let idx = (i as u32) * 2;
                wave_mesh.add_triangle(idx - 2, idx - 1, idx);
                wave_mesh.add_triangle(idx - 1, idx + 1, idx);
            }
        }
        painter.add(Shape::mesh(wave_mesh));
        painter.add(Shape::line(
            crest_pts,
            Stroke::new(
                2.0,
                Color32::from_rgba_unmultiplied(
                    core_accent.r(),
                    core_accent.g(),
                    core_accent.b(),
                    175,
                ),
            ),
        ));

        // 7. Rising micro-bubbles inside the orb
        for i in 0..10 {
            let seed = i as f32 * 7.13;
            let p_prog = (time * (0.28 + (i % 3) as f32 * 0.09) + (seed * 0.21).fract()).fract();
            let bx = center.x + ((seed * 0.618).fract() - 0.5) * inner_r * 1.3
                + (time * 2.2 + seed).sin() * 5.0;
            let by = (center.y + inner_r * 0.85) - p_prog * (inner_r * 1.5);
            if Pos2::new(bx, by).distance(center) < inner_r - 6.0 {
                let a = ((p_prog * std::f32::consts::PI).sin().max(0.0) * 140.0) as u8;
                painter.circle_stroke(
                    Pos2::new(bx, by),
                    2.0 + (i % 3) as f32,
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(180, 255, 250, a)),
                );
            }
        }

        // 8. Outer glass ring
        painter.circle_stroke(center, radius, Stroke::new(5.5, pal.panel_light));
        painter.circle_stroke(
            center,
            radius - 3.5,
            Stroke::new(
                1.6,
                Color32::from_rgba_unmultiplied(
                    core_accent.r(),
                    core_accent.g(),
                    core_accent.b(),
                    195,
                ),
            ),
        );

        // 9. Live telemetry centered inside the orb
        let temp_text = match temp_opt {
            Some(v) => format!("{v:.0}°C"),
            None => "--".to_owned(),
        };
        let rpm_text = match rpm_opt {
            Some(rpm) => format!("{rpm:.0} RPM"),
            None => "-- RPM".to_owned(),
        };

        let scale = (diameter / 372.0).clamp(0.55, 1.0);
        painter.text(
            Pos2::new(center.x, center.y - 34.0 * scale),
            egui::Align2::CENTER_CENTER,
            top_label,
            FontId::proportional((13.0 * scale).max(10.0)),
            MUTED,
        );
        painter.text(
            Pos2::new(center.x, center.y + 4.0 * scale),
            egui::Align2::CENTER_CENTER,
            temp_text,
            FontId::proportional(44.0 * scale),
            TEXT,
        );
        painter.text(
            Pos2::new(center.x, center.y + 42.0 * scale),
            egui::Align2::CENTER_CENTER,
            rpm_text,
            FontId::proportional(15.0 * scale),
            core_accent,
        );
    }

    fn show_controller(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        let pal = self.palette();
        page_heading(ui, tr.cooler_title, tr.cooler_subtitle);
        ui.add_space(16.0);

        let mut raw_values_changed = false;
        let mut protocol_changed = false;
        let mut fan_source_changed = false;

        if ui.available_width() >= 760.0 {
            ui.columns(2, |columns| {
                self.controller_connection_card(&mut columns[0], &mut fan_source_changed);
                self.controller_sensor_card(&mut columns[1]);
            });
        } else {
            self.controller_connection_card(ui, &mut fan_source_changed);
            ui.add_space(12.0);
            self.controller_sensor_card(ui);
        }

        ui.add_space(14.0);

        let fan_fallback = !self.fan_override
            && self.layout.wire.fan_raw.is_none()
            && self.selected_fan_rpm().is_none();

        // Full-width Collapsible Advanced Settings
        card(ui, pal, |ui| {
            egui::CollapsingHeader::new(RichText::new(tr.advanced_title).size(14.0).strong().color(TEXT))
                .default_open(false)
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    let mut port_changed = false;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(tr.port_label).color(MUTED));
                        egui::ComboBox::from_id_salt("serial_port")
                            .width(240.0)
                            .selected_text(if self.selected_port.is_empty() {
                                tr.auto_detect_port.to_owned()
                            } else {
                                self.selected_port.clone()
                            })
                            .show_ui(ui, |ui| {
                                port_changed |= ui
                                    .selectable_value(
                                        &mut self.selected_port,
                                        String::new(),
                                        tr.auto_detect_port,
                                    )
                                    .clicked();
                                let ports: Vec<(String, String)> = self
                                    .ports
                                    .iter()
                                    .map(|port| (port.port_name.clone(), describe_port(port)))
                                    .collect();
                                for (name, description) in ports {
                                    port_changed |= ui
                                        .selectable_value(
                                            &mut self.selected_port,
                                            name,
                                            description,
                                        )
                                        .clicked();
                                }
                            });
                    });
                    if port_changed {
                        self.reset_transport();
                    }

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(tr.frame_profile_label).color(MUTED));
                        egui::ComboBox::from_id_salt("wire_protocol")
                            .selected_text(match self.layout.wire.protocol {
                                WireProtocol::SmartMonitor => "SmartMonitor · 5 bytes",
                                WireProtocol::TempDisp => "Temp-DISP · 23 bytes",
                            })
                            .show_ui(ui, |ui| {
                                protocol_changed |= ui
                                    .selectable_value(
                                        &mut self.layout.wire.protocol,
                                        WireProtocol::SmartMonitor,
                                        "SmartMonitor · 5 bytes",
                                    )
                                    .clicked();
                                protocol_changed |= ui
                                    .selectable_value(
                                        &mut self.layout.wire.protocol,
                                        WireProtocol::TempDisp,
                                        "Temp-DISP · 23 bytes",
                                    )
                                    .clicked();
                            });
                        ui.label(RichText::new(tr.interval_label).color(MUTED));
                        if ui
                            .add(
                                DragValue::new(&mut self.layout.wire.interval_ms)
                                    .range(250..=60000)
                                    .suffix(" ms"),
                            )
                            .changed()
                        {
                            self.persist_settings();
                        }
                    });
                    ui.label(RichText::new(tr.frame_profile_note).size(10.0).color(MUTED));

                    ui.add_space(10.0);
                    section_title(ui, tr.hwinfo_title);
                    ui.label(RichText::new(tr.hwinfo_desc).size(10.0).color(MUTED));
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.hwinfo_url_text)
                                .desired_width(360.0)
                                .hint_text("http://127.0.0.1:<port>/<sensor JSON endpoint>"),
                        );
                        if ui.button(tr.connect_save_btn).clicked() {
                            let url = self.hwinfo_url_text.trim().to_owned();
                            match self.telemetry.set_hwinfo_sensor_url(&url) {
                                Ok(()) => {
                                    self.layout.hwinfo.sensor_url = url;
                                    self.persist_settings();
                                    if !self.status_error {
                                        self.status = tr.status_hwinfo_saved.to_owned();
                                    }
                                }
                                Err(error) => {
                                    self.set_error(format!("HWiNFO URL rejected: {error}"))
                                }
                            }
                        }
                    });
                    ui.label(
                        RichText::new(format!(
                            "HWiNFO: {} · MSI Afterburner: {}",
                            self.snapshot.hwinfo_status, self.snapshot.afterburner_status
                        ))
                        .size(10.0)
                        .color(MUTED),
                    );

                    ui.add_space(10.0);
                    section_title(ui, tr.manual_overrides_title);
                    ui.label(RichText::new(tr.manual_overrides_desc).size(10.0).color(MUTED));
                    ui.horizontal_wrapped(|ui| {
                        raw_values_changed |= ui
                            .checkbox(&mut self.temperature_override, tr.temp_override_label)
                            .changed();
                        raw_values_changed |= ui
                            .add(DragValue::new(&mut self.raw_temperature).range(0..=65535))
                            .changed();
                        raw_values_changed |=
                            ui.checkbox(&mut self.fan_override, tr.fan_override_label).changed();
                        raw_values_changed |= ui
                            .add(DragValue::new(&mut self.raw_fan).range(0..=65535))
                            .changed();
                    });

                    ui.add_space(10.0);
                    if ui.button(tr.uninstall_rpm_reader_btn).clicked() {
                        self.start_bg_action(tr.status_admin_rpm_uninstall.to_owned(), || {
                            aio_lcd_rs::sensor_broker::launch_uninstall()
                        });
                    }

                    ui.add_space(12.0);
                    section_title(ui, tr.live_telemetry_title);
                    telemetry_row(
                        ui,
                        tr.metric_cpu_load,
                        &format!("{:.0}%", self.snapshot.cpu_usage_pct),
                        pal.accent,
                    );
                    telemetry_row(
                        ui,
                        tr.metric_cpu_temp,
                        &format_metric(&self.snapshot, "cpu_temperature_c"),
                        ORANGE,
                    );
                    telemetry_row(
                        ui,
                        tr.metric_cpu_freq,
                        &format_metric(&self.snapshot, "cpu_frequency_mhz"),
                        pal.secondary,
                    );
                    telemetry_row(
                        ui,
                        tr.metric_gpu_temp,
                        &format_metric(&self.snapshot, "gpu_temperature_c"),
                        pal.secondary,
                    );
                    telemetry_row(
                        ui,
                        tr.metric_gpu_load,
                        &format_metric(&self.snapshot, "gpu_usage_pct"),
                        pal.secondary,
                    );
                    telemetry_row(
                        ui,
                        tr.metric_fan_rpm,
                        &format_metric(&self.snapshot, "fan_rpm"),
                        pal.accent,
                    );
                    telemetry_row(
                        ui,
                        tr.metric_gpu_fan_rpm,
                        &format_metric(&self.snapshot, "gpu_fan_rpm"),
                        pal.secondary,
                    );
                    if fan_fallback {
                        ui.label(RichText::new(tr.fan_fallback_warning).size(10.0).color(ORANGE));
                    }

                    ui.add_space(10.0);
                    section_title(ui, tr.wire_format_title);
                    ui.label(
                        RichText::new(match self.layout.wire.protocol {
                            WireProtocol::SmartMonitor => {
                                "5B: 74 00 temp fan_hi fan_lo (bytes 2.. XOR 02) · 1,000,000 baud"
                            }
                            WireProtocol::TempDisp => {
                                "23B: 74 connected + CPU/GPU/RAM metrics (bytes 2.. XOR 02) · 1,000,000 baud"
                            }
                        })
                        .monospace()
                        .size(11.0)
                        .color(pal.accent),
                    );
                    ui.label(RichText::new(tr.wire_format_note).size(10.0).color(MUTED));
                });
        });

        if protocol_changed || fan_source_changed {
            self.persist_settings();
        }
        if raw_values_changed {
            self.layout.wire.temperature_raw =
                self.temperature_override.then_some(self.raw_temperature);
            self.layout.wire.fan_raw = self.fan_override.then_some(self.raw_fan);
            self.persist_settings();
        }
    }

    fn controller_connection_card(&mut self, ui: &mut egui::Ui, fan_source_changed: &mut bool) {
        let tr = self.tr();
        let pal = self.palette();
        let values_available = self.wire_values().is_some();
        let fan_fallback = !self.fan_override
            && self.layout.wire.fan_raw.is_none()
            && self.selected_fan_rpm().is_none();

        card(ui, pal, |ui| {
            section_title(ui, tr.connection_card_title);
            ui.label(RichText::new(tr.connection_card_desc).size(11.0).color(MUTED));
            ui.add_space(12.0);

            let connection = self
                .transport
                .connected_name()
                .map(|name| format!("{} · {name}", tr.cooler_link_ready))
                .unwrap_or_else(|| tr.port_closed_label.to_owned());
            ui.horizontal(|ui| {
                status_dot(
                    ui,
                    if self.transport.connected_name().is_some() {
                        pal.accent
                    } else {
                        MUTED
                    },
                );
                ui.label(RichText::new(connection).color(TEXT));
            });
            ui.add_space(10.0);

            let mut desired = self.periodic_enabled;
            ui.add_enabled_ui(values_available || self.periodic_enabled, |ui| {
                if ui.checkbox(&mut desired, tr.keep_lcd_active).changed() {
                    self.set_periodic_streaming(desired);
                }
            });
            if self.periodic_enabled {
                let msg = if !values_available {
                    tr.periodic_waiting_temp
                } else if fan_fallback {
                    tr.periodic_sending_fallback
                } else {
                    tr.periodic_sending_ok
                };
                ui.label(
                    RichText::new(msg)
                        .size(10.0)
                        .color(if values_available && !fan_fallback {
                            pal.accent
                        } else {
                            ORANGE
                        }),
                );
            } else {
                ui.label(RichText::new(tr.periodic_disabled_hint).size(10.0).color(MUTED));
            }

            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr.rpm_source_label).color(MUTED));
                egui::ComboBox::from_id_salt("lcd_rpm_source")
                    .selected_text(self.selected_fan_label())
                    .show_ui(ui, |ui| {
                        *fan_source_changed |= ui
                            .selectable_value(
                                &mut self.layout.wire.fan_source,
                                FanSource::CpuCooler,
                                tr.cpu_cooler_source,
                            )
                            .clicked();
                        *fan_source_changed |= ui
                            .selectable_value(
                                &mut self.layout.wire.fan_source,
                                FanSource::Gpu,
                                tr.gpu_fan_source,
                            )
                            .clicked();
                    });
            });
            ui.label(RichText::new(tr.rpm_source_hint).size(10.0).color(MUTED));

            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        values_available,
                        egui::Button::new(
                            RichText::new(tr.send_update_btn)
                                .color(if values_available {
                                    contrast_fg(pal.accent)
                                } else {
                                    MUTED
                                })
                                .strong(),
                        )
                        .fill(if values_available { pal.accent } else { pal.panel_light }),
                    )
                    .clicked()
                {
                    self.send_telemetry();
                }
                if ui.button(tr.scan_cooler_btn).clicked() {
                    self.refresh_ports();
                }
                if self.transport.connected_name().is_some()
                    && ui.button(tr.disconnect_btn).clicked()
                {
                    self.periodic_enabled = false;
                    self.layout.wire.enabled = false;
                    self.reset_transport();
                    self.persist_settings();
                    self.status = tr.status_port_closed.to_owned();
                    self.status_error = false;
                }
            });

            if !values_available {
                ui.add_space(8.0);
                ui.label(RichText::new(tr.missing_temp_warning).size(10.0).color(ORANGE));
            }
        });
    }

    fn controller_sensor_card(&mut self, ui: &mut egui::Ui) {
        let tr = self.tr();
        let pal = self.palette();
        let rpm_active = self.is_rpm_reader_active();
        let busy = self.bg_busy.load(Ordering::SeqCst);
        card(ui, pal, |ui| {
            section_title(ui, tr.sensor_health_title);
            ui.label(RichText::new(tr.sensor_health_desc).size(11.0).color(MUTED));
            ui.add_space(12.0);

            if self.snapshot.cpu_temperature_c.is_some() {
                let src = self
                    .snapshot
                    .cpu_temperature_source
                    .as_deref()
                    .unwrap_or("Active");
                ui.horizontal(|ui| {
                    paint_check_icon(ui, pal.accent);
                    ui.label(
                        RichText::new(format!("{} ({src})", tr.cpu_temp_status_ok))
                            .size(11.0)
                            .color(pal.accent),
                    );
                });
            } else {
                ui.label(
                    RichText::new(tr.cpu_temp_status_missing)
                        .size(11.0)
                        .color(ORANGE),
                );
            }

            ui.add_space(6.0);
            if rpm_active {
                let src = self
                    .snapshot
                    .fan_rpm_source
                    .as_deref()
                    .unwrap_or("Active");
                ui.horizontal(|ui| {
                    paint_check_icon(ui, pal.accent);
                    ui.label(
                        RichText::new(format!("{} ({src})", tr.rpm_reader_active))
                            .size(11.0)
                            .color(pal.accent),
                    );
                });
            } else {
                ui.label(
                    RichText::new(tr.rpm_reader_inactive)
                        .size(11.0)
                        .color(MUTED),
                );
            }

            ui.add_space(12.0);
            let rpm_btn_label = if rpm_active {
                tr.repair_rpm_reader_btn
            } else {
                tr.install_rpm_reader_btn
            };
            if admin_action_button(ui, rpm_btn_label, tr.admin_badge, !busy) {
                self.start_bg_action(tr.status_admin_rpm_install.to_owned(), || {
                    aio_lcd_rs::sensor_broker::launch_install()
                });
            }

            if !self.snapshot.local_sensor_driver_installed {
                ui.add_space(6.0);
                if admin_action_button(ui, tr.enable_local_sensors_btn, tr.admin_badge, !busy) {
                    self.start_bg_action(tr.status_admin_pawnio.to_owned(), || {
                        sensor_setup::launch_install()
                    });
                }
            }

            if busy {
                ui.add_space(6.0);
                ui.label(RichText::new(tr.setup_busy_msg).size(10.0).color(pal.secondary));
            }

            ui.add_space(10.0);
            ui.label(RichText::new(tr.external_tools_label).size(10.0).color(MUTED));
            let afterburner_ready = self.afterburner_installed
                || self
                    .snapshot
                    .afterburner_status
                    .starts_with("CPU temperature available");
            let hwinfo_ready =
                self.hwinfo_installed || self.snapshot.hwinfo_status.starts_with("Connected");
            ui.horizontal_wrapped(|ui| {
                if self.snapshot.local_sensor_driver_installed {
                    paint_check_icon(ui, pal.accent);
                }
                if ui.button("PawnIO").clicked() {
                    let _ = sensor_setup::open_url("https://pawnio.eu/");
                }
                if hwinfo_ready {
                    paint_check_icon(ui, pal.accent);
                }
                if ui.button("HWiNFO").clicked() {
                    let _ = sensor_setup::open_url("https://www.hwinfo.com/download/");
                }
                if afterburner_ready {
                    paint_check_icon(ui, pal.accent);
                }
                if ui.button("MSI Afterburner").clicked() {
                    let _ = sensor_setup::open_url(
                        "https://www.msi.com/Landing/afterburner/graphics-cards",
                    );
                }
                if ui.button(tr.setup_run_again_btn).clicked() {
                    self.afterburner_installed = sensor_setup::is_afterburner_installed();
                    self.hwinfo_installed = sensor_setup::is_hwinfo_installed();
                    self.show_setup_wizard = true;
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new(tr.rpm_reader_note).size(10.0).color(MUTED));
        });
    }

    fn show_first_run_modal(&mut self, ctx: &egui::Context) {
        if !self.show_setup_wizard {
            return;
        }
        let tr = self.tr();
        let pal = self.palette();
        let rpm_active = self.is_rpm_reader_active();
        let temp_active = self.snapshot.cpu_temperature_c.is_some();
        let afterburner_active = self.afterburner_installed
            || self
                .snapshot
                .afterburner_status
                .starts_with("CPU temperature available");
        let hwinfo_active =
            self.hwinfo_installed || self.snapshot.hwinfo_status.starts_with("Connected");
        let busy = self.bg_busy.load(Ordering::SeqCst);
        let screen_size = ctx.content_rect().size();
        let max_modal = Vec2::new(
            (screen_size.x - 32.0).max(360.0).min(760.0),
            (screen_size.y - 32.0).max(320.0),
        );
        let two_cols = max_modal.x >= 600.0;
        let needs_scroll = max_modal.y < 520.0;

        egui::Window::new(tr.setup_title)
            .collapsible(false)
            .resizable(false)
            .constrain(true)
            .default_width(max_modal.x)
            .max_size(max_modal)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(
                        1.5,
                        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 130),
                    ))
                    .corner_radius(CornerRadius::same(18))
                    .inner_margin(Margin::same(18)),
            )
            .show(ctx, |ui| {
                let mut render_body = |ui: &mut egui::Ui| {
                    ui.label(RichText::new(tr.setup_subtitle).size(12.0).color(MUTED));
                    ui.add_space(12.0);

                    let render_rpm_card = |ui: &mut egui::Ui, app: &mut StudioApp| {
                        Frame::new()
                            .fill(pal.panel)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if two_cols {
                                    ui.set_min_height(145.0);
                                }
                                ui.horizontal(|ui| {
                                    if rpm_active {
                                        paint_check_icon(ui, pal.accent);
                                    }
                                    ui.label(
                                        RichText::new(tr.setup_rpm_title)
                                            .size(13.0)
                                            .strong()
                                            .color(TEXT),
                                    );
                                });
                                ui.add_space(4.0);
                                if rpm_active {
                                    status_pill(ui, tr.setup_already_working, pal.accent);
                                } else {
                                    status_pill(ui, tr.setup_recommended_badge, pal.secondary);
                                }
                                ui.add_space(6.0);
                                ui.label(RichText::new(tr.setup_rpm_desc).size(11.0).color(MUTED));
                                ui.add_space(10.0);
                                let btn_label = if rpm_active {
                                    tr.repair_rpm_reader_btn
                                } else {
                                    tr.install_rpm_reader_btn
                                };
                                if admin_action_button(ui, btn_label, tr.admin_badge, !busy) {
                                    app.start_bg_action(tr.status_admin_rpm_install.to_owned(), || {
                                        aio_lcd_rs::sensor_broker::launch_install()
                                    });
                                }
                            });
                    };

                    let render_pawnio_card = |ui: &mut egui::Ui, app: &mut StudioApp| {
                        Frame::new()
                            .fill(pal.panel)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if two_cols {
                                    ui.set_min_height(145.0);
                                }
                                ui.horizontal(|ui| {
                                    if temp_active || app.snapshot.local_sensor_driver_installed {
                                        paint_check_icon(ui, pal.accent);
                                    }
                                    ui.label(
                                        RichText::new(tr.setup_pawnio_title)
                                            .size(13.0)
                                            .strong()
                                            .color(TEXT),
                                    );
                                });
                                ui.add_space(4.0);
                                if temp_active || app.snapshot.local_sensor_driver_installed {
                                    status_pill(ui, tr.setup_already_working, pal.accent);
                                } else {
                                    status_pill(ui, tr.setup_recommended_badge, pal.secondary);
                                }
                                ui.add_space(6.0);
                                ui.label(RichText::new(tr.setup_pawnio_desc).size(11.0).color(MUTED));
                                ui.add_space(10.0);
                                if !app.snapshot.local_sensor_driver_installed {
                                    if admin_action_button(
                                        ui,
                                        tr.enable_local_sensors_btn,
                                        tr.admin_badge,
                                        !busy,
                                    ) {
                                        app.start_bg_action(
                                            tr.status_admin_pawnio.to_owned(),
                                            || sensor_setup::launch_install(),
                                        );
                                    }
                                } else {
                                    ui.horizontal(|ui| {
                                        paint_check_icon(ui, pal.accent);
                                        ui.label(
                                            RichText::new(tr.cpu_temp_status_ok)
                                                .size(11.0)
                                                .color(pal.accent),
                                        );
                                    });
                                }
                            });
                    };

                    if two_cols {
                        ui.columns(2, |cols| {
                            render_rpm_card(&mut cols[0], self);
                            render_pawnio_card(&mut cols[1], self);
                        });
                    } else {
                        render_rpm_card(ui, self);
                        ui.add_space(10.0);
                        render_pawnio_card(ui, self);
                    }

                    ui.add_space(12.0);

                    let render_alts_card = |ui: &mut egui::Ui| {
                        Frame::new()
                            .fill(pal.panel)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if two_cols {
                                    ui.set_min_height(155.0);
                                }
                                ui.label(
                                    RichText::new(tr.setup_alts_title)
                                        .size(13.0)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if afterburner_active {
                                        paint_check_icon(ui, pal.accent);
                                    }
                                    if ui
                                        .button(format!("MSI Afterburner · {}", tr.setup_open_site_btn))
                                        .clicked()
                                    {
                                        let _ = sensor_setup::open_url(
                                            "https://www.msi.com/Landing/afterburner/graphics-cards",
                                        );
                                    }
                                });
                                ui.label(RichText::new(tr.setup_afterburner_desc).size(10.0).color(MUTED));
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if hwinfo_active {
                                        paint_check_icon(ui, pal.accent);
                                    }
                                    if ui
                                        .button(format!("HWiNFO · {}", tr.setup_open_site_btn))
                                        .clicked()
                                    {
                                        let _ = sensor_setup::open_url("https://www.hwinfo.com/download/");
                                    }
                                });
                                ui.label(RichText::new(tr.setup_hwinfo_desc).size(10.0).color(MUTED));
                            });
                    };

                    let render_startup_card = |ui: &mut egui::Ui, app: &mut StudioApp| {
                        Frame::new()
                            .fill(pal.panel)
                            .stroke(Stroke::new(1.0, pal.border))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if two_cols {
                                    ui.set_min_height(155.0);
                                }
                                ui.label(
                                    RichText::new(tr.setup_startup_title)
                                        .size(13.0)
                                        .strong()
                                        .color(pal.accent),
                                );
                                ui.add_space(8.0);
                                let mut requested = app.start_with_windows;
                                if ui.checkbox(&mut requested, tr.start_with_windows).changed() {
                                    match crate::startup::set_enabled(requested) {
                                        Ok(()) => app.start_with_windows = requested,
                                        Err(error) => app.set_error(format!("{error:#}")),
                                    }
                                }
                                ui.add_space(4.0);
                                ui.label(RichText::new(tr.startup_hint).size(10.0).color(MUTED));
                                ui.add_space(12.0);
                                ui.label(RichText::new(tr.setup_later_note).size(10.0).color(MUTED));
                            });
                    };

                    if two_cols {
                        ui.columns(2, |cols| {
                            render_alts_card(&mut cols[0]);
                            render_startup_card(&mut cols[1], self);
                        });
                    } else {
                        render_alts_card(ui);
                        ui.add_space(10.0);
                        render_startup_card(ui, self);
                    }

                    if busy {
                        ui.add_space(8.0);
                        ui.label(RichText::new(tr.setup_busy_msg).size(11.0).color(pal.secondary));
                    }

                    ui.add_space(12.0);
                    ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(tr.setup_finish_btn)
                                        .color(contrast_fg(pal.accent))
                                        .strong(),
                                )
                                .fill(pal.accent)
                                .corner_radius(CornerRadius::same(10)),
                            )
                            .clicked()
                        {
                            self.show_setup_wizard = false;
                            self.layout.first_run_completed = true;
                            self.persist_settings();
                        }
                    });
                };

                if needs_scroll {
                    egui::ScrollArea::vertical()
                        .max_height(max_modal.y - 60.0)
                        .show(ui, |ui| render_body(ui));
                } else {
                    render_body(ui);
                }
            });
    }
}

impl App for StudioApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic_tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.window_visible {
            return;
        }
        let pal = self.palette();
        self.show_header(ui);
        self.show_sidebar(ui);
        egui::Panel::bottom("status_bar")
            .frame(
                Frame::new()
                    .fill(pal.surface)
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 55),
                    ))
                    .inner_margin(Margin::symmetric(18, 7)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if self.status_error {
                        status_dot(ui, RED);
                        ui.label(RichText::new(&self.status).size(10.0).color(RED));
                    } else {
                        status_dot(ui, pal.accent);
                        ui.label(RichText::new(self.tr().status_ready).size(10.0).color(MUTED));
                    }
                    ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(&self.snapshot.clock).size(10.0).color(MUTED));
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(pal.bg)
                    .inner_margin(Margin::symmetric(20, 18)),
            )
            .show(ui, |ui| {
                paint_water_backdrop(ui, pal);
                self.show_page(ui);
            });
        self.show_first_run_modal(&ctx);
    }
}

/// Paints a subtle flowing caustic wave, soft glow, and micro-bubbles across the top header bar.
fn paint_header_effect(ui: &egui::Ui, pal: ThemePalette) {
    let rect = ui.max_rect();
    if rect.width() < 120.0 || rect.height() < 20.0 {
        return;
    }
    let painter = ui.painter_at(rect);
    let t = ui.input(|i| i.time) as f32;

    // Drifting ambient caustic bloom along the center of the header
    let bloom_x = rect.center().x + (t * 0.32).sin() * (rect.width() * 0.18);
    let bloom_c = Pos2::new(bloom_x, rect.center().y);
    for ring in 1..=4 {
        let frac = ring as f32 / 4.0;
        let r = 90.0 * frac;
        let alpha = ((1.0 - frac * 0.72) * 10.0) as u8;
        painter.circle_filled(
            bloom_c,
            r,
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), alpha),
        );
    }

    // Subtle flowing wave ribbon across the header
    let steps = 48usize;
    let mut pts_a = Vec::with_capacity(steps + 1);
    let mut pts_b = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let x = rect.left() + u * rect.width();
        let ya = rect.center().y + (x * 0.015 + t * 1.1).sin() * 6.0;
        let yb = rect.center().y + (x * 0.021 - t * 0.85).cos() * 4.5;
        pts_a.push(Pos2::new(x, ya));
        pts_b.push(Pos2::new(x, yb));
    }
    painter.add(egui::Shape::line(
        pts_a,
        Stroke::new(
            1.1,
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 28),
        ),
    ));
    painter.add(egui::Shape::line(
        pts_b,
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(pal.secondary.r(), pal.secondary.g(), pal.secondary.b(), 20),
        ),
    ));

    // Tiny drifting micro-bubbles across the header
    for i in 0..14 {
        let fi = i as f32;
        let phase = (t * (0.045 + (fi * 0.007) % 0.04) + fi * 0.19) % 1.0;
        let x = rect.left() + phase * rect.width();
        let y = rect.center().y + (t * 1.4 + fi * 1.7).sin() * (rect.height() * 0.28);
        let r = 1.4 + (fi % 3.0) * 0.7;
        let fade = (phase * 4.0).min(1.0) * ((1.0 - phase) * 4.0).min(1.0);
        let alpha = (fade * 52.0) as u8;
        if alpha > 2 {
            painter.circle_stroke(
                Pos2::new(x, y),
                r,
                Stroke::new(
                    0.9,
                    Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), alpha),
                ),
            );
        }
    }
}

/// Paints a dynamic animated caustic glow, dual counter-moving ocean waves,
/// and rising bioluminescent bubbles with specular highlights across the sidebar's open area.
fn paint_sidebar_effect(ui: &egui::Ui, pal: ThemePalette) {
    let rect = ui.max_rect();
    if rect.width() < 24.0 || rect.height() < 40.0 {
        return;
    }
    let painter = ui.painter_at(rect);
    let t = ui.input(|i| i.time) as f32;
    let empty_top = (rect.top() + 245.0).min(rect.bottom() - 80.0);
    let span_h = (rect.bottom() - empty_top).max(80.0);

    // Three drifting caustic blooms distributed across the empty vertical space
    let glow_a = Pos2::new(
        rect.center().x + (t * 0.55).sin() * (rect.width() * 0.22),
        empty_top + span_h * 0.28 + (t * 0.42).cos() * 18.0,
    );
    let glow_b = Pos2::new(
        rect.center().x - (t * 0.38).cos() * (rect.width() * 0.20),
        empty_top + span_h * 0.58 + (t * 0.51).sin() * 16.0,
    );
    let glow_c = Pos2::new(
        rect.center().x + (t * 0.31).cos() * (rect.width() * 0.16),
        rect.bottom() - span_h * 0.18 + (t * 0.47).sin() * 12.0,
    );
    for (center, col, max_a) in [
        (glow_a, pal.secondary, 10.0_f32),
        (glow_b, pal.accent, 14.0_f32),
        (glow_c, pal.accent, 12.0_f32),
    ] {
        for ring in 1..=5 {
            let frac = ring as f32 / 5.0;
            let r = (rect.width() * 0.72) * frac;
            let alpha = ((1.0 - frac * 0.72) * max_a) as u8;
            painter.circle_filled(
                center,
                r,
                Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha),
            );
        }
    }

    // Dual counter-moving wave bands along the bottom of the sidebar
    let steps = 30usize;
    let wave_layers = [
        (
            rect.bottom() - (span_h * 0.22_f32).min(96.0),
            1.25_f32,
            9.0_f32,
            0.028_f32,
            Color32::from_rgba_unmultiplied(pal.secondary.r(), pal.secondary.g(), pal.secondary.b(), 18),
            Color32::from_rgba_unmultiplied(pal.secondary.r(), pal.secondary.g(), pal.secondary.b(), 52),
        ),
        (
            rect.bottom() - (span_h * 0.12).min(56.0),
            -1.75_f32,
            7.0_f32,
            0.036_f32,
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 26),
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 78),
        ),
    ];
    for (base_y, speed, amp, freq, fill_col, crest_col) in wave_layers {
        let mut mesh = egui::Mesh::default();
        let mut crest_pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let u = i as f32 / steps as f32;
            let x = rect.left() + u * rect.width();
            let y = base_y
                + (x * freq + t * speed).sin() * amp
                + (x * freq * 0.55 - t * speed * 0.7).cos() * (amp * 0.45);
            crest_pts.push(Pos2::new(x, y));
            mesh.colored_vertex(Pos2::new(x, y), fill_col);
            mesh.colored_vertex(Pos2::new(x, rect.bottom()), fill_col);
        }
        for i in 0..steps {
            let idx = (i * 2) as u32;
            mesh.add_triangle(idx, idx + 1, idx + 2);
            mesh.add_triangle(idx + 1, idx + 3, idx + 2);
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.add(egui::Shape::line(crest_pts, Stroke::new(1.3, crest_col)));
    }

    // Lively rising bubbles spanning the full empty area below the nav buttons
    for i in 0..18 {
        let fi = i as f32;
        let phase = (t * (0.09 + (fi * 0.017) % 0.08) + fi * 0.13) % 1.0;
        let y = rect.bottom() - phase * span_h;
        let x_base = rect.left() + 14.0 + ((fi * 43.0) % (rect.width() - 28.0).max(1.0));
        let x = x_base + (t * 1.9 + fi * 1.4).sin() * 8.0;
        let r = 1.8 + (fi % 4.0) * 1.05;
        let fade = (1.0 - phase).clamp(0.0, 1.0) * (phase * 4.0).min(1.0);
        let alpha = (fade * 72.0) as u8;
        if alpha > 3 {
            let center = Pos2::new(x, y);
            painter.circle_filled(
                center,
                r,
                Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), alpha / 4),
            );
            painter.circle_stroke(
                center,
                r,
                Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), alpha),
                ),
            );
            painter.circle_filled(
                Pos2::new(x - r * 0.3, y - r * 0.3),
                (r * 0.28).max(0.8),
                Color32::from_rgba_unmultiplied(235, 250, 255, alpha),
            );
        }
    }
}

/// Paints rich, dynamic ocean waves, soft multi-ring caustic light blooms, and
/// rising bioluminescent bubbles across the central workspace using the active palette.
fn paint_water_backdrop(ui: &egui::Ui, pal: ThemePalette) {
    let rect = ui.max_rect();
    let painter = ui.painter_at(rect);
    let t = ui.input(|i| i.time) as f32;

    let c1 = Pos2::new(
        rect.right() - rect.width() * 0.20 + (t * 0.35).sin() * 35.0,
        rect.top() + rect.height() * 0.22 + (t * 0.27).cos() * 25.0,
    );
    let c2 = Pos2::new(
        rect.left() + rect.width() * 0.28 + (t * 0.28).cos() * 40.0,
        rect.bottom() - rect.height() * 0.25 + (t * 0.33).sin() * 25.0,
    );
    for (center, max_r, col) in [(c1, 320.0_f32, pal.secondary), (c2, 360.0_f32, pal.accent)] {
        for ring in 1..=6 {
            let frac = ring as f32 / 6.0;
            let r = max_r * frac;
            let alpha = ((1.0 - frac * 0.72) * 8.0) as u8;
            painter.circle_filled(
                center,
                r,
                Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha),
            );
        }
    }

    let layers = [
        (
            0.90_f32,
            28.0_f32,
            0.0045_f32,
            0.28_f32,
            Color32::from_rgba_unmultiplied(pal.secondary.r(), pal.secondary.g(), pal.secondary.b(), 24),
            Some(Color32::from_rgba_unmultiplied(pal.secondary.r(), pal.secondary.g(), pal.secondary.b(), 52)),
        ),
        (
            1.35_f32,
            22.0_f32,
            0.0062_f32,
            0.20_f32,
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 26),
            Some(Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 64)),
        ),
        (
            1.85_f32,
            16.0_f32,
            0.0085_f32,
            0.12_f32,
            Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 32),
            Some(Color32::from_rgba_unmultiplied(
                pal.accent.r().saturating_add(40),
                pal.accent.g().saturating_add(40),
                pal.accent.b().saturating_add(40),
                75,
            )),
        ),
    ];
    let steps = 64usize;
    for (speed, amp, freq, height_frac, fill, crest_color) in layers {
        let mut mesh = Mesh::default();
        let mut crest = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let frac = i as f32 / steps as f32;
            let x = rect.left() + rect.width() * frac;
            let wave = (x * freq + t * speed).sin() * amp
                + (x * (freq * 1.8) - t * speed * 0.7).cos() * (amp * 0.45);
            let y = rect.bottom() - rect.height() * height_frac + wave;
            let pt = Pos2::new(x, y);
            crest.push(pt);
            mesh.colored_vertex(pt, fill);
            mesh.colored_vertex(Pos2::new(x, rect.bottom()), fill);
            if i > 0 {
                let idx = (i as u32) * 2;
                mesh.add_triangle(idx - 2, idx - 1, idx);
                mesh.add_triangle(idx - 1, idx + 1, idx);
            }
        }
        painter.add(Shape::mesh(mesh));
        if let Some(c) = crest_color {
            painter.add(Shape::line(crest, Stroke::new(1.5, c)));
        }
    }

    for i in 0..28 {
        let seed = i as f32 * 13.37;
        let speed = 0.045 + (i % 5) as f32 * 0.015;
        let progress = (t * speed + (seed * 0.17).fract()).fract();
        let x_base = rect.left() + ((seed * 0.618).fract()) * rect.width();
        let wobble = (t * 1.4 + seed).sin() * 14.0;
        let x = x_base + wobble;
        let y = rect.bottom() - progress * rect.height();
        let radius = 2.0 + (i % 4) as f32 * 1.6;
        let fade = (progress * std::f32::consts::PI).sin().max(0.0);
        let alpha = (fade * 85.0) as u8;
        painter.circle_stroke(
            Pos2::new(x, y),
            radius,
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(
                    pal.accent.r().saturating_add(50),
                    pal.accent.g().saturating_add(50),
                    pal.accent.b().saturating_add(50),
                    alpha,
                ),
            ),
        );
        painter.circle_filled(
            Pos2::new(x - radius * 0.3, y - radius * 0.3),
            (radius * 0.3).max(0.8),
            Color32::from_rgba_unmultiplied(235, 250, 255, alpha),
        );
    }
}

fn paint_arc_stroke(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    width: f32,
    color: Color32,
) {
    let steps = 28usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = start_angle + (end_angle - start_angle) * (i as f32 / steps as f32);
        pts.push(Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin()));
    }
    painter.add(Shape::line(pts, Stroke::new(width, color)));
}

fn app_config_path() -> anyhow::Result<PathBuf> {
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .ok_or_else(|| anyhow::anyhow!("could not find a per-user configuration directory"))?;
    let directory = root.join("AquaControlStudio");
    std::fs::create_dir_all(&directory)?;
    Ok(directory.join("layout.toml"))
}

/// Trims unused pages from the Windows working set when minimizing to the tray
/// so idle RAM footprint drops noticeably.
fn trim_working_set() {
    #[cfg(target_os = "windows")]
    unsafe {
        use windows::Win32::System::{
            ProcessStatus::K32EmptyWorkingSet,
            Threading::GetCurrentProcess,
        };
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let i = (h * 6.0).floor() as i32;
    let f = h * 6.0 - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    ]
}

fn install_symbol_fallback_font(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\seguisym.ttf",
        r"C:\Windows\Fonts\seguiemj.ttf",
    ];
    for (idx, path) in candidates.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(path) {
            let name = format!("win_sym_{idx}");
            fonts
                .font_data
                .insert(name.clone(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push(name.clone());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push(name);
        }
    }
    ctx.set_fonts(fonts);
}

fn contrast_fg(bg: Color32) -> Color32 {
    let luma = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if luma > 135.0 {
        Color32::from_rgb(8, 18, 28)
    } else {
        Color32::from_rgb(242, 248, 255)
    }
}

fn apply_style(ctx: &egui::Context, pal: ThemePalette) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = pal.surface;
    visuals.panel_fill = pal.bg;
    visuals.extreme_bg_color = pal.dark_box;
    visuals.faint_bg_color = pal.surface;
    visuals.widgets.noninteractive.bg_fill = pal.panel;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.bg_fill = pal.panel_light;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(
        pal.panel_light.r().saturating_add(16),
        pal.panel_light.g().saturating_add(16),
        pal.panel_light.b().saturating_add(16),
    );
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.bg_fill = Color32::from_rgba_unmultiplied(
        pal.accent.r(),
        pal.accent.g(),
        pal.accent.b(),
        90,
    );
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(
        pal.accent.r(),
        pal.accent.g(),
        pal.accent.b(),
        75,
    );
    visuals.selection.stroke = Stroke::new(1.0, pal.accent);
    visuals.hyperlink_color = pal.accent;
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(9.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 7.0);
        style
            .text_styles
            .insert(egui::TextStyle::Heading, FontId::proportional(24.0));
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(12.0));
        style
            .text_styles
            .insert(egui::TextStyle::Small, FontId::proportional(10.0));
    });
}

fn page_heading(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(26.0).strong().color(TEXT));
    ui.label(RichText::new(subtitle).size(12.0).color(MUTED));
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
}

/// Paints a Fluent-style pointer-tracking radial spotlight & subtle border glow
/// inside `rect` when the cursor is hovering over or near it.
fn paint_pointer_glow(
    ui: &egui::Ui,
    rect: Rect,
    corner_radius: CornerRadius,
    color: Color32,
    strength: f32,
) {
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    if !rect.expand(16.0).contains(pos) {
        return;
    }
    let painter = ui.painter_at(rect);
    let inside = rect.contains(pos);
    let boost = if inside { 1.0 } else { 0.35 } * strength;

    for (r, base_a) in [(68.0_f32, 4.0), (44.0, 7.0), (24.0, 10.0), (12.0, 12.0)] {
        let alpha = (base_a * boost) as u8;
        painter.circle_filled(
            pos,
            r,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha),
        );
    }

    if inside {
        painter.rect_stroke(
            rect,
            corner_radius,
            Stroke::new(
                1.2,
                Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 145),
            ),
            egui::StrokeKind::Inside,
        );
    }
}

fn card(ui: &mut egui::Ui, pal: ThemePalette, add_contents: impl FnOnce(&mut egui::Ui)) {
    let resp = Frame::new()
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui);
        });
    paint_pointer_glow(ui, resp.response.rect, CornerRadius::same(16), pal.accent, 0.85);
}

fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32) {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(
            color.r(),
            color.g(),
            color.b(),
            28,
        ))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 115),
        ))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(9.0).strong().color(color));
        });
}

fn status_dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn metric_tile(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    title: &str,
    value: &str,
    detail: &str,
    color: Color32,
    progress: Option<f64>,
) {
    let resp = Frame::new()
        .fill(pal.panel)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(15))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(title).size(10.0).strong().color(MUTED));
            ui.add_space(6.0);
            ui.label(RichText::new(value).size(28.0).strong().color(TEXT));
            ui.label(RichText::new(detail).size(10.0).color(MUTED));
            ui.add_space(9.0);
            liquid_bar(ui, pal.dark_box, progress.unwrap_or(0.0) as f32, color);
        });
    paint_pointer_glow(ui, resp.response.rect, CornerRadius::same(16), color, 1.15);
}

fn liquid_bar(ui: &mut egui::Ui, track_bg: Color32, progress: f32, color: Color32) {
    let height = 10.0;
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let t = ui.input(|i| i.time) as f32;

    painter.rect_filled(rect, CornerRadius::same(5), track_bg);
    let clamped = progress.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let fill_w = (rect.width() * clamped).max(8.0);
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(
            fill_rect,
            CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 205),
        );
        let shimmer_frac = ((t * 0.55).fract() * TAU).sin() * 0.5 + 0.5;
        let shimmer_x = fill_rect.left() + fill_rect.width() * shimmer_frac;
        painter.circle_filled(
            Pos2::new(shimmer_x, fill_rect.center().y),
            6.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 55),
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 70),
        ),
        egui::StrokeKind::Inside,
    );
}

fn sensor_pill(ui: &mut egui::Ui, pal: ThemePalette, name: &str, value: &str, accent: Color32) {
    let resp = Frame::new()
        .fill(pal.dark_box)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(11))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(name).size(9.0).strong().color(MUTED));
                ui.label(RichText::new(value).size(16.0).strong().color(accent));
            });
        });
    paint_pointer_glow(ui, resp.response.rect, CornerRadius::same(11), accent, 1.0);
}

fn paint_check_icon(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let p1 = Pos2::new(rect.left() + 2.5, rect.center().y + 0.5);
    let p2 = Pos2::new(rect.left() + 5.5, rect.bottom() - 3.0);
    let p3 = Pos2::new(rect.right() - 2.0, rect.top() + 3.0);
    p.line_segment([p1, p2], Stroke::new(2.0, color));
    p.line_segment([p2, p3], Stroke::new(2.0, color));
}

fn paint_admin_shield(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(14.0, 16.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let cx = rect.center().x;
    let top = rect.top() + 1.0;
    let mid_y = rect.center().y;
    let bot = rect.bottom() - 1.0;
    let left = rect.left() + 1.5;
    let right = rect.right() - 1.5;

    // Classic 4-quadrant Windows UAC-style shield (Blue / Gold / Teal-Green / Sky)
    p.add(Shape::convex_polygon(
        vec![Pos2::new(left, top), Pos2::new(cx, top), Pos2::new(cx, mid_y), Pos2::new(left, mid_y)],
        Color32::from_rgb(44, 148, 240),
        Stroke::NONE,
    ));
    p.add(Shape::convex_polygon(
        vec![Pos2::new(cx, top), Pos2::new(right, top), Pos2::new(right, mid_y), Pos2::new(cx, mid_y)],
        Color32::from_rgb(245, 190, 55),
        Stroke::NONE,
    ));
    p.add(Shape::convex_polygon(
        vec![Pos2::new(left, mid_y), Pos2::new(cx, mid_y), Pos2::new(cx, bot)],
        Color32::from_rgb(48, 210, 175),
        Stroke::NONE,
    ));
    p.add(Shape::convex_polygon(
        vec![Pos2::new(cx, mid_y), Pos2::new(right, mid_y), Pos2::new(cx, bot)],
        Color32::from_rgb(72, 186, 255),
        Stroke::NONE,
    ));
    p.add(Shape::closed_line(
        vec![
            Pos2::new(left, top),
            Pos2::new(right, top),
            Pos2::new(right, mid_y),
            Pos2::new(cx, bot),
            Pos2::new(left, mid_y),
        ],
        Stroke::new(1.0, Color32::from_rgb(220, 240, 255)),
    ));
}

fn admin_action_button(ui: &mut egui::Ui, label: &str, admin_text: &str, enabled: bool) -> bool {
    let mut clicked = false;
    ui.horizontal_wrapped(|ui| {
        clicked = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
        paint_admin_shield(ui);
        ui.label(RichText::new(admin_text).size(10.0).color(MUTED));
    });
    clicked
}

fn telemetry_row(ui: &mut egui::Ui, name: &str, value: &str, accent: Color32) {
    ui.horizontal(|ui| {
        status_dot(ui, accent);
        ui.label(RichText::new(name).size(11.0).color(MUTED));
        ui.with_layout(UiLayout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(11.0).strong().color(TEXT));
        });
    });
    ui.add_space(3.0);
}
