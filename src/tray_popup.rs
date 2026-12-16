use aio_lcd_rs::config::{FanSource, TempSource};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use windows::{
    core::w,
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
            CreatePen, CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW,
            EndPaint, FillRect, InvalidateRect, ReleaseDC, RoundRect, SelectObject, SetBkMode,
            SetTextColor, SetWindowRgn, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_QUALITY,
            DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS,
            PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
            GetSystemMetrics, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW,
            SetForegroundWindow, SetTimer, ShowWindow, TranslateMessage, CREATESTRUCTW,
            CW_USEDEFAULT, GWLP_USERDATA, IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL,
            WM_CREATE, WM_DESTROY, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONUP, WM_MOUSEMOVE,
            WM_NCCREATE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_POPUP,
        },
    },
};

pub enum TrayCommand {
    OpenMain,
    SetTempSource(TempSource),
    SetFanSource(FanSource),
    ToggleStreaming,
    Exit,
}

#[derive(Clone)]
pub struct TrayLiveData {
    pub accent_rgb: [u8; 3],
    pub rainbow_mode: bool,
    pub rainbow_speed: f32,
    pub rainbow_hue: f32,
    pub temp_text: String,
    pub rpm_text: String,
    pub temp_source: TempSource,
    pub fan_source: FanSource,
    pub streaming: bool,
}

#[derive(Clone)]
pub struct TrayPopupState {
    pub x: i32,
    pub y: i32,
    pub live: Arc<Mutex<TrayLiveData>>,
    pub temp_label: String,
    pub cpu_temp_btn: String,
    pub gpu_temp_btn: String,
    pub rpm_label: String,
    pub cpu_rpm_btn: String,
    pub gpu_rpm_btn: String,
    pub keep_lcd_label: String,
    pub open_btn: String,
    pub exit_btn: String,
}

static POPUP_OPEN: AtomicBool = AtomicBool::new(false);

const W: i32 = 276;
const H: i32 = 304;

// Button hit regions
const BTN_TEMP_CPU: RECT = RECT { left: 14, top: 112, right: 134, bottom: 140 };
const BTN_TEMP_GPU: RECT = RECT { left: 142, top: 112, right: 262, bottom: 140 };
const BTN_RPM_CPU: RECT = RECT { left: 14, top: 168, right: 134, bottom: 196 };
const BTN_RPM_GPU: RECT = RECT { left: 142, top: 168, right: 262, bottom: 196 };
const BTN_STREAM: RECT = RECT { left: 14, top: 208, right: 262, bottom: 238 };
const BTN_OPEN: RECT = RECT { left: 14, top: 252, right: 186, bottom: 288 };
const BTN_EXIT: RECT = RECT { left: 194, top: 252, right: 262, bottom: 288 };

struct WindowCtx {
    state: TrayPopupState,
    tx: Sender<TrayCommand>,
    hover_idx: i32,
    opened_at: std::time::Instant,
}

pub fn show(state: TrayPopupState, tx: Sender<TrayCommand>) {
    if POPUP_OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        unsafe { run_popup(state, tx) };
        POPUP_OPEN.store(false, Ordering::SeqCst);
    });
}

fn rgb_ref(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

fn hit_index(x: i32, y: i32) -> i32 {
    let rects = [
        BTN_TEMP_CPU,
        BTN_TEMP_GPU,
        BTN_RPM_CPU,
        BTN_RPM_GPU,
        BTN_STREAM,
        BTN_OPEN,
        BTN_EXIT,
    ];
    for (i, r) in rects.iter().enumerate() {
        if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
            return i as i32;
        }
    }
    -1
}

unsafe fn run_popup(state: TrayPopupState, tx: Sender<TrayCommand>) {
    let hinstance = HINSTANCE::default();
    let class_name = w!("AquaControlTrayPopupClass");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: class_name,
        ..Default::default()
    };
    RegisterClassW(&wc);

    let screen_w = GetSystemMetrics(SM_CXSCREEN);
    let screen_h = GetSystemMetrics(SM_CYSCREEN);
    let x = (state.x - W / 2).clamp(8, (screen_w - W - 8).max(8));
    let y = (state.y - H - 12).clamp(8, (screen_h - H - 8).max(8));

    let ctx = Box::new(WindowCtx {
        state,
        tx,
        hover_idx: -1,
        opened_at: std::time::Instant::now(),
    });
    let ctx_ptr = Box::into_raw(ctx);

    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class_name,
        w!("AquaControl Tray"),
        WS_POPUP | WS_CLIPCHILDREN,
        x,
        y,
        W,
        H,
        None,
        None,
        Some(hinstance.into()),
        Some(ctx_ptr as *const _),
    );

    let Ok(hwnd) = hwnd else {
        drop(Box::from_raw(ctx_ptr));
        return;
    };

    let rgn = CreateRoundRectRgn(0, 0, W + 1, H + 1, 16, 16);
    let _ = SetWindowRgn(hwnd, Some(rgn), true);
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    let _ = CW_USEDEFAULT;
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                cs.lpCreateParams as isize,
            );
            LRESULT(1)
        }
        WM_CREATE => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *const WindowCtx;
            let interval_ms = if !ptr.is_null() {
                let rainbow = (*ptr)
                    .state
                    .live
                    .lock()
                    .map(|l| l.rainbow_mode)
                    .unwrap_or(false);
                if rainbow { 33 } else { 250 }
            } else {
                250
            };
            let _ = SetTimer(Some(hwnd), 1, interval_ms, None);
            LRESULT(0)
        }
        WM_TIMER => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut WindowCtx;
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                let mx = (lparam.0 & 0xFFFF) as i16 as i32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let idx = hit_index(mx, my);
                if idx != ctx.hover_idx {
                    ctx.hover_idx = idx;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut WindowCtx;
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                let mx = (lparam.0 & 0xFFFF) as i16 as i32;
                let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut live = ctx.state.live.lock().unwrap_or_else(|p| p.into_inner());
                match hit_index(mx, my) {
                    0 => {
                        live.temp_source = TempSource::Cpu;
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::SetTempSource(TempSource::Cpu));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    1 => {
                        live.temp_source = TempSource::Gpu;
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::SetTempSource(TempSource::Gpu));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    2 => {
                        live.fan_source = FanSource::CpuCooler;
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::SetFanSource(FanSource::CpuCooler));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    3 => {
                        live.fan_source = FanSource::Gpu;
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::SetFanSource(FanSource::Gpu));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    4 => {
                        live.streaming = !live.streaming;
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::ToggleStreaming);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    5 => {
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::OpenMain);
                        let _ = DestroyWindow(hwnd);
                    }
                    6 => {
                        drop(live);
                        let _ = ctx.tx.send(TrayCommand::Exit);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut WindowCtx;
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !ptr.is_null() {
                paint_popup(hdc, &*ptr);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), 1);
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut WindowCtx;
            if !ptr.is_null() {
                windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let c = v * s;
    let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h6 as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    ]
}

unsafe fn paint_popup(hdc: windows::Win32::Graphics::Gdi::HDC, ctx: &WindowCtx) {
    let mem_dc = CreateCompatibleDC(Some(hdc));
    let bmp = CreateCompatibleBitmap(hdc, W, H);
    let old_bmp = SelectObject(mem_dc, bmp.into());

    let live = ctx
        .state
        .live
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();

    let [ar, ag, ab] = if live.rainbow_mode {
        let elapsed = ctx.opened_at.elapsed().as_secs_f32();
        let hue = (live.rainbow_hue + elapsed * 0.14 * live.rainbow_speed).rem_euclid(1.0);
        hsv_to_rgb(hue, 0.85, 1.0)
    } else {
        live.accent_rgb
    };
    let accent_col = rgb_ref(ar, ag, ab);
    let bg_col = rgb_ref(
        (7.0 + ar as f32 * 0.06) as u8,
        (19.0 + ag as f32 * 0.06) as u8,
        (32.0 + ab as f32 * 0.06) as u8,
    );
    let card_col = rgb_ref(
        (10.0 + ar as f32 * 0.09) as u8,
        (26.0 + ag as f32 * 0.09) as u8,
        (42.0 + ab as f32 * 0.09) as u8,
    );
    let hover_col = rgb_ref(
        (22.0 + ar as f32 * 0.16) as u8,
        (48.0 + ag as f32 * 0.16) as u8,
        (72.0 + ab as f32 * 0.16) as u8,
    );
    let text_col = rgb_ref(238, 248, 255);
    let muted_col = rgb_ref(152, 184, 208);
    let dark_fg = if (0.299 * ar as f32 + 0.587 * ag as f32 + 0.114 * ab as f32) > 135.0 {
        rgb_ref(8, 18, 28)
    } else {
        text_col
    };

    let bg_brush = CreateSolidBrush(bg_col);
    let full = RECT { left: 0, top: 0, right: W, bottom: H };
    FillRect(mem_dc, &full, bg_brush);
    let _ = DeleteObject(bg_brush.into());

    // Glowing border
    let border_pen = CreatePen(PS_SOLID, 2, accent_col);
    let null_brush = CreateSolidBrush(bg_col);
    let old_pen = SelectObject(mem_dc, border_pen.into());
    let old_br = SelectObject(mem_dc, null_brush.into());
    let _ = RoundRect(mem_dc, 1, 1, W - 1, H - 1, 16, 16);
    SelectObject(mem_dc, old_pen);
    SelectObject(mem_dc, old_br);
    let _ = DeleteObject(border_pen.into());
    let _ = DeleteObject(null_brush.into());

    let font_bold = CreateFontW(
        15, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY,
        0, w!("Segoe UI"),
    );
    let font_reg = CreateFontW(
        14, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY,
        0, w!("Segoe UI"),
    );
    let font_big = CreateFontW(
        22, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, DEFAULT_QUALITY,
        0, w!("Segoe UI"),
    );

    SetBkMode(mem_dc, TRANSPARENT);

    // Header
    SelectObject(mem_dc, font_bold.into());
    SetTextColor(mem_dc, text_col);
    draw_str(mem_dc, "AQUACONTROL STUDIO", RECT { left: 16, top: 12, right: W - 16, bottom: 34 }, DT_LEFT);

    // Telemetry summary box
    draw_round_box(mem_dc, RECT { left: 14, top: 40, right: W - 14, bottom: 84 }, card_col, accent_col);
    SelectObject(mem_dc, font_big.into());
    SetTextColor(mem_dc, accent_col);
    draw_str(mem_dc, &live.temp_text, RECT { left: 26, top: 44, right: 130, bottom: 80 }, DT_LEFT);
    SelectObject(mem_dc, font_bold.into());
    SetTextColor(mem_dc, text_col);
    draw_str(mem_dc, &live.rpm_text, RECT { left: 130, top: 46, right: W - 26, bottom: 80 }, DT_CENTER);

    // Labels & buttons
    SelectObject(mem_dc, font_reg.into());
    SetTextColor(mem_dc, muted_col);
    draw_str(mem_dc, &ctx.state.temp_label, RECT { left: 16, top: 92, right: W - 16, bottom: 110 }, DT_LEFT);

    draw_btn(mem_dc, BTN_TEMP_CPU, &ctx.state.cpu_temp_btn, live.temp_source == TempSource::Cpu, ctx.hover_idx == 0, card_col, hover_col, accent_col, text_col, dark_fg, font_reg);
    draw_btn(mem_dc, BTN_TEMP_GPU, &ctx.state.gpu_temp_btn, live.temp_source == TempSource::Gpu, ctx.hover_idx == 1, card_col, hover_col, accent_col, text_col, dark_fg, font_reg);

    SetTextColor(mem_dc, muted_col);
    draw_str(mem_dc, &ctx.state.rpm_label, RECT { left: 16, top: 148, right: W - 16, bottom: 166 }, DT_LEFT);
    draw_btn(mem_dc, BTN_RPM_CPU, &ctx.state.cpu_rpm_btn, live.fan_source == FanSource::CpuCooler, ctx.hover_idx == 2, card_col, hover_col, accent_col, text_col, dark_fg, font_reg);
    draw_btn(mem_dc, BTN_RPM_GPU, &ctx.state.gpu_rpm_btn, live.fan_source == FanSource::Gpu, ctx.hover_idx == 3, card_col, hover_col, accent_col, text_col, dark_fg, font_reg);

    // Streaming toggle
    let stream_bg = if ctx.hover_idx == 4 { hover_col } else { card_col };
    draw_round_box(mem_dc, BTN_STREAM, stream_bg, if live.streaming { accent_col } else { hover_col });
    let prefix = if live.streaming { "[ON] " } else { "[OFF] " };
    SetTextColor(mem_dc, if live.streaming { accent_col } else { muted_col });
    draw_str(mem_dc, &format!("{prefix}{}", ctx.state.keep_lcd_label), RECT { left: 22, top: 208, right: 256, bottom: 238 }, DT_LEFT);

    // Open & Exit buttons
    draw_btn(mem_dc, BTN_OPEN, &ctx.state.open_btn, true, ctx.hover_idx == 5, card_col, hover_col, accent_col, text_col, dark_fg, font_bold);
    draw_btn(mem_dc, BTN_EXIT, &ctx.state.exit_btn, false, ctx.hover_idx == 6, card_col, hover_col, accent_col, text_col, dark_fg, font_reg);

    let _ = BitBlt(hdc, 0, 0, W, H, Some(mem_dc), 0, 0, SRCCOPY);

    SelectObject(mem_dc, old_bmp);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteObject(font_bold.into());
    let _ = DeleteObject(font_reg.into());
    let _ = DeleteObject(font_big.into());
    let _ = DeleteDC(mem_dc);
    let _ = ReleaseDC(Some(HWND::default()), hdc);
}

unsafe fn draw_round_box(hdc: windows::Win32::Graphics::Gdi::HDC, r: RECT, fill: COLORREF, border: COLORREF) {
    let br = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border);
    let ob = SelectObject(hdc, br.into());
    let op = SelectObject(hdc, pen.into());
    let _ = RoundRect(hdc, r.left, r.top, r.right, r.bottom, 10, 10);
    SelectObject(hdc, ob);
    SelectObject(hdc, op);
    let _ = DeleteObject(br.into());
    let _ = DeleteObject(pen.into());
}

unsafe fn draw_btn(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    r: RECT,
    label: &str,
    active: bool,
    hovered: bool,
    card_col: COLORREF,
    hover_col: COLORREF,
    accent_col: COLORREF,
    text_col: COLORREF,
    dark_fg: COLORREF,
    font: windows::Win32::Graphics::Gdi::HFONT,
) {
    let fill = if active {
        accent_col
    } else if hovered {
        hover_col
    } else {
        card_col
    };
    let border = if active || hovered { accent_col } else { hover_col };
    draw_round_box(hdc, r, fill, border);
    SelectObject(hdc, font.into());
    SetTextColor(hdc, if active { dark_fg } else { text_col });
    draw_str(hdc, label, r, DT_CENTER);
}

unsafe fn draw_str(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    mut rect: RECT,
    align: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(hdc, &mut wide, &mut rect, align | DT_VCENTER | DT_SINGLELINE);
}
