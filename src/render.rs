use crate::config::{resolve_asset, Layout, LoadedLayout, Widget};
use crate::telemetry::{format_metric, metric_value, TelemetrySnapshot};
use ab_glyph::{FontArc, PxScale};
use anyhow::{Context, Result};
use image::codecs::gif::GifDecoder;
use image::imageops::{self, FilterType};
use image::{AnimationDecoder, Rgba, RgbaImage};
use imageproc::drawing::{
    draw_filled_circle_mut, draw_filled_rect_mut, draw_line_segment_mut, draw_text_mut,
};
use imageproc::rect::Rect;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

struct BackgroundFrames {
    frames: Vec<(RgbaImage, u64)>,
    total_ms: u64,
}

pub struct Renderer {
    layout: Layout,
    background: Option<BackgroundFrames>,
    font: Option<FontArc>,
    started: std::time::Instant,
}

impl Renderer {
    pub fn new(loaded: &LoadedLayout) -> Result<Self> {
        let background = loaded
            .layout
            .canvas
            .background_image
            .as_ref()
            .map(|path| load_background(&resolve_asset(&loaded.base_dir, path)))
            .transpose()?;

        let font_path = loaded
            .layout
            .canvas
            .font_path
            .as_ref()
            .map(|path| resolve_asset(&loaded.base_dir, path))
            .or_else(default_font_path);
        let font = font_path.and_then(|path| {
            std::fs::read(&path)
                .ok()
                .and_then(|bytes| FontArc::try_from_vec(bytes).ok())
        });

        Ok(Self {
            layout: loaded.layout.clone(),
            background,
            font,
            started: std::time::Instant::now(),
        })
    }

    pub fn render(&self, snapshot: &TelemetrySnapshot) -> RgbaImage {
        let canvas = &self.layout.canvas;
        let mut image = gradient_background(canvas);

        if let Some(background) = &self.background {
            let frame = background.frame_at(self.started.elapsed());
            let resized =
                imageops::resize(frame, canvas.width, canvas.height, FilterType::Lanczos3);
            imageops::overlay(&mut image, &resized, 0, 0);
        }

        for widget in &self.layout.widgets {
            self.draw_widget(&mut image, widget, snapshot);
        }

        image = match canvas.rotation {
            90 => imageops::rotate90(&image),
            180 => imageops::rotate180(&image),
            270 => imageops::rotate270(&image),
            _ => image,
        };
        if canvas.mask == "circle" {
            apply_circular_mask(&mut image);
        }
        image
    }

    fn draw_widget(&self, image: &mut RgbaImage, widget: &Widget, snapshot: &TelemetrySnapshot) {
        let color = parse_color(&widget.color).unwrap_or(Rgba([234, 246, 255, 255]));
        match widget.kind.as_str() {
            "text" => {
                let value = if widget.metric == "clock" {
                    snapshot.clock.clone()
                } else {
                    format_metric(snapshot, &widget.metric)
                };
                let text = if widget.label.is_empty() {
                    value
                } else {
                    format!("{} {value}", widget.label)
                };
                if let Some(font) = &self.font {
                    draw_text_mut(
                        image,
                        color,
                        widget.x,
                        widget.y,
                        PxScale::from(widget.font_size.max(6.0)),
                        font,
                        &text,
                    );
                }
            }
            "bar" => draw_bar(image, widget, snapshot, color),
            "arc" => draw_arc(image, widget, snapshot, color),
            _ => {}
        }
    }
}

impl BackgroundFrames {
    fn frame_at(&self, elapsed: Duration) -> &RgbaImage {
        let tick = elapsed.as_millis() as u64 % self.total_ms.max(1);
        let mut edge = 0;
        for (image, delay) in &self.frames {
            edge += *delay;
            if tick < edge {
                return image;
            }
        }
        &self.frames.last().expect("background contains a frame").0
    }
}

fn load_background(path: &Path) -> Result<BackgroundFrames> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "gif" {
        let file =
            File::open(path).with_context(|| format!("could not open {}", path.display()))?;
        let decoder = GifDecoder::new(BufReader::new(file))
            .with_context(|| format!("could not decode GIF {}", path.display()))?;
        let decoded = decoder
            .into_frames()
            .collect_frames()
            .with_context(|| format!("could not read GIF frames from {}", path.display()))?;
        let mut frames = Vec::with_capacity(decoded.len());
        let mut total_ms = 0_u64;
        for frame in decoded {
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let delay = if denominator == 0 {
                100
            } else {
                (u64::from(numerator) / u64::from(denominator)).max(20)
            };
            total_ms += delay;
            frames.push((frame.into_buffer(), delay));
        }
        if frames.is_empty() {
            anyhow::bail!("GIF contains no frames: {}", path.display());
        }
        return Ok(BackgroundFrames { frames, total_ms });
    }

    let image = image::open(path)
        .with_context(|| format!("could not decode background image {}", path.display()))?
        .to_rgba8();
    Ok(BackgroundFrames {
        frames: vec![(image, 1000)],
        total_ms: 1000,
    })
}

fn default_font_path() -> Option<std::path::PathBuf> {
    [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ]
    .iter()
    .map(std::path::PathBuf::from)
    .find(|path| path.is_file())
}

fn gradient_background(canvas: &crate::config::Canvas) -> RgbaImage {
    let start = canvas
        .gradient_start
        .as_deref()
        .and_then(parse_color)
        .or_else(|| parse_color(&canvas.background))
        .unwrap_or(Rgba([8, 21, 33, 255]));
    let end = canvas
        .gradient_end
        .as_deref()
        .and_then(parse_color)
        .unwrap_or(start);
    let width = canvas.width;
    let height = canvas.height;
    let angle = canvas.gradient_angle_deg.to_radians();
    let dx = angle.cos();
    let dy = angle.sin();
    let max_projection = (dx.abs() * width.saturating_sub(1) as f32
        + dy.abs() * height.saturating_sub(1) as f32)
        .max(1.0);

    RgbaImage::from_fn(width, height, |x, y| {
        let projection = (x as f32 * dx + y as f32 * dy) / max_projection;
        let t = projection.clamp(0.0, 1.0);
        let mut color = [0_u8; 4];
        for (index, channel) in color.iter_mut().enumerate() {
            *channel =
                ((f32::from(start[index]) * (1.0 - t)) + f32::from(end[index]) * t).round() as u8;
        }
        Rgba(color)
    })
}

fn draw_bar(image: &mut RgbaImage, widget: &Widget, snapshot: &TelemetrySnapshot, color: Rgba<u8>) {
    if widget.width == 0 || widget.height == 0 {
        return;
    }
    let ratio = metric_ratio(snapshot, widget);
    let track = parse_color(&widget.track_color).unwrap_or(Rgba([36, 65, 84, 255]));
    draw_filled_rect_mut(
        image,
        Rect::at(widget.x, widget.y).of_size(widget.width, widget.height),
        track,
    );
    draw_filled_rect_mut(
        image,
        Rect::at(widget.x, widget.y).of_size((widget.width as f64 * ratio) as u32, widget.height),
        color,
    );
}

fn draw_arc(image: &mut RgbaImage, widget: &Widget, snapshot: &TelemetrySnapshot, color: Rgba<u8>) {
    let radius = widget.radius as f32;
    if radius <= 0.0 {
        return;
    }
    let thickness = widget.thickness.max(1) as i32;
    let center = (widget.x as f32, widget.y as f32);
    let progress = metric_ratio(snapshot, widget);
    let track = parse_color(&widget.track_color).unwrap_or(Rgba([36, 65, 84, 255]));
    draw_arc_segment(image, center, radius, thickness, track, 270.0);
    draw_arc_segment(
        image,
        center,
        radius,
        thickness,
        color,
        270.0 * progress as f32,
    );
}

fn draw_arc_segment(
    image: &mut RgbaImage,
    center: (f32, f32),
    radius: f32,
    thickness: i32,
    color: Rgba<u8>,
    degrees: f32,
) {
    if degrees <= 0.0 {
        return;
    }
    let start = -225.0_f32;
    let steps = degrees.ceil() as usize;
    let dot_radius = thickness / 2;
    let mut previous = None;
    for step in 0..=steps {
        let angle = (start + step as f32).to_radians();
        let point = (
            center.0 + radius * angle.cos(),
            center.1 + radius * angle.sin(),
        );
        if let Some((x, y)) = previous {
            draw_line_segment_mut(image, (x, y), point, color);
        }
        draw_filled_circle_mut(
            image,
            (point.0.round() as i32, point.1.round() as i32),
            dot_radius,
            color,
        );
        previous = Some(point);
    }
}

fn metric_ratio(snapshot: &TelemetrySnapshot, widget: &Widget) -> f64 {
    let maximum = widget.max_value.max(0.0001);
    metric_value(snapshot, &widget.metric)
        .map(|value| (value / maximum).clamp(0.0, 1.0))
        .unwrap_or(0.0)
}

fn apply_circular_mask(image: &mut RgbaImage) {
    let (width, height) = image.dimensions();
    let center_x = (width as f64 - 1.0) / 2.0;
    let center_y = (height as f64 - 1.0) / 2.0;
    let radius = width.min(height) as f64 / 2.0;
    for y in 0..height {
        for x in 0..width {
            let dx = x as f64 - center_x;
            let dy = y as f64 - center_y;
            if dx * dx + dy * dy > radius * radius {
                image.get_pixel_mut(x, y).0[3] = 0;
            }
        }
    }
}

pub fn parse_color(value: &str) -> Option<Rgba<u8>> {
    let raw = value.strip_prefix('#').unwrap_or(value);
    if raw.len() != 6 && raw.len() != 8 {
        return None;
    }
    let red = u8::from_str_radix(&raw[0..2], 16).ok()?;
    let green = u8::from_str_radix(&raw[2..4], 16).ok()?;
    let blue = u8::from_str_radix(&raw[4..6], 16).ok()?;
    let alpha = if raw.len() == 8 {
        u8::from_str_radix(&raw[6..8], 16).ok()?
    } else {
        255
    };
    Some(Rgba([red, green, blue, alpha]))
}
