use aio_lcd_rs::{
    config::{self, load, LoadedLayout, WireProtocol},
    protocol::{encode_telemetry, encode_temp_disp_telemetry},
    render::Renderer,
    telemetry::{TelemetryReader, TelemetrySnapshot},
    transport::{describe_port, list_ports, TelemetryTransport},
};
use anyhow::{bail, Context, Result};
use clap::Parser;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Command-line preview and telemetry tools for AquaControl Studio"
)]
struct Args {
    /// Layout configuration file.
    #[arg(long, default_value = "layout.toml")]
    layout: PathBuf,

    /// Write the rendered preview to this image.
    #[arg(long, default_value = "preview.png")]
    output: PathBuf,

    /// Send one telemetry update using the profile in layout.toml. This does not upload the preview image.
    #[arg(long, conflicts_with = "serve")]
    send_once: bool,

    /// Refresh the preview and, when enabled in layout.toml, send telemetry periodically.
    #[arg(long, conflicts_with = "send_once")]
    serve: bool,

    /// Use a named COM port instead of VID/PID auto-detection.
    #[arg(long)]
    port: Option<String>,

    /// List serial ports and exit without opening them.
    #[arg(long)]
    list_ports: bool,

    /// Open and immediately close a serial port without writing a packet.
    /// This checks that the current standard-user session has access to it.
    #[arg(long)]
    probe_port: Option<String>,
}

fn main() -> Result<()> {
    let args = Args::parse();
    if args.list_ports {
        for port in list_ports()? {
            println!("{}", describe_port(&port));
        }
        return Ok(());
    }
    if let Some(port) = args.probe_port {
        let mut transport = TelemetryTransport::new(Some(port));
        let name = transport.probe_access()?;
        println!("Standard-user access confirmed for {name}; no data was sent.");
        return Ok(());
    }

    let loaded = load(&args.layout)?;
    let renderer = Renderer::new(&loaded)?;
    let mut telemetry = TelemetryReader::new();
    telemetry
        .set_hwinfo_sensor_url(&loaded.layout.hwinfo.sensor_url)
        .map_err(anyhow::Error::msg)?;

    if args.serve {
        serve(&loaded, &args.output, &renderer, &mut telemetry, args.port)
    } else {
        let snapshot = telemetry.snapshot();
        write_preview(&args.output, &renderer, &snapshot)?;
        println!("Preview written to {}", args.output.display());
        if args.send_once {
            send_once(&loaded, &snapshot, args.port)?;
        }
        Ok(())
    }
}

fn serve(
    loaded: &LoadedLayout,
    output: &std::path::Path,
    renderer: &Renderer,
    telemetry: &mut TelemetryReader,
    port_name: Option<String>,
) -> Result<()> {
    let running = Arc::new(AtomicBool::new(true));
    let signal_flag = Arc::clone(&running);
    ctrlc::set_handler(move || signal_flag.store(false, Ordering::SeqCst))
        .context("could not register Ctrl+C handler")?;

    let mut transport = TelemetryTransport::new(port_name);
    let interval = Duration::from_millis(loaded.layout.wire.interval_ms);
    println!(
        "Refreshing preview at {} ms; Ctrl+C to stop",
        interval.as_millis()
    );

    while running.load(Ordering::SeqCst) {
        let snapshot = telemetry.snapshot();
        if let Err(error) = write_preview(output, renderer, &snapshot) {
            eprintln!("preview error: {error:#}");
        }

        if loaded.layout.wire.enabled {
            match wire_frame(&loaded.layout.wire, &snapshot) {
                Some(frame) => {
                    if let Err(error) = transport.send_frame(&frame) {
                        eprintln!("serial update skipped: {error:#}");
                    }
                }
                None => eprintln!(
                    "serial update skipped: CPU temperature is unavailable; missing fan RPM is sent as 0"
                ),
            }
        }
        thread::sleep(interval);
    }
    println!("Stopped; serial port closed.");
    Ok(())
}

fn write_preview(
    path: &std::path::Path,
    renderer: &Renderer,
    snapshot: &TelemetrySnapshot,
) -> Result<()> {
    renderer
        .render(snapshot)
        .save(path)
        .with_context(|| format!("could not write preview {}", path.display()))
}

fn send_once(
    loaded: &LoadedLayout,
    snapshot: &TelemetrySnapshot,
    port_name: Option<String>,
) -> Result<()> {
    let Some(frame) = wire_frame(&loaded.layout.wire, snapshot) else {
        bail!(
            "no telemetry update sent: provide a raw temperature in layout.toml or expose a CPU temperature sensor"
        );
    };
    let mut transport = TelemetryTransport::new(port_name);
    transport.send_frame(&frame)?;
    let port = transport.connected_name().unwrap_or("selected serial port");
    println!(
        "Sent one {}-byte {:?} telemetry update to {port}",
        frame.len(),
        loaded.layout.wire.protocol
    );
    Ok(())
}

fn wire_frame(wire: &config::Wire, snapshot: &TelemetrySnapshot) -> Option<Vec<u8>> {
    let (temperature, fan) = wire_values(wire, snapshot)?;
    Some(match wire.protocol {
        WireProtocol::SmartMonitor => encode_telemetry(temperature, fan).to_vec(),
        WireProtocol::TempDisp => {
            encode_temp_disp_telemetry(snapshot, Some(temperature), Some(fan)).to_vec()
        }
    })
}

fn wire_values(wire: &config::Wire, snapshot: &TelemetrySnapshot) -> Option<(u16, u16)> {
    let temperature = wire.temperature_raw.or_else(|| {
        snapshot
            .cpu_temperature_c
            .filter(|value| (0.0..=255.0).contains(value))
            .map(|value| value.round() as u16)
    });
    let selected_fan = match wire.fan_source {
        config::FanSource::CpuCooler => snapshot.fan_rpm,
        config::FanSource::Gpu => snapshot.gpu_fan_rpm,
    };
    let fan = wire.fan_raw.or_else(|| {
        selected_fan
            .filter(|value| (0.0..=65535.0).contains(value))
            .map(|value| value.round() as u16)
    });
    // Missing fan tachometers do not block LCD temperature updates.  Zero is
    // the numeric fallback; the GUI still reports the RPM sensor as missing.
    temperature.map(|temperature| (temperature, fan.unwrap_or(0)))
}
