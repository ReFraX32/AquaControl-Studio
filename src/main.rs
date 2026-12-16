#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod gui;
mod startup;
#[cfg(target_os = "windows")]
mod tray_popup;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--elevated-broker-install") {
        let sid = args
            .windows(2)
            .find(|w| w[0] == "--allowed-sid")
            .map(|w| w[1].as_str());
        if aio_lcd_rs::sensor_broker::run_elevated_script_hidden(false, sid).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--elevated-broker-uninstall") {
        if aio_lcd_rs::sensor_broker::run_elevated_script_hidden(true, None).is_err() {
            std::process::exit(1);
        }
        return;
    }

    #[cfg(target_os = "windows")]
    let _single_instance = match acquire_single_instance() {
        Some(guard) => guard,
        None => return,
    };

    let start_hidden = args.iter().any(|argument| argument == "--tray");
    if let Err(error) = gui::run(start_hidden) {
        let message = format!("AquaControl Studio could not start.\n\n{error:#}");
        let _ = rfd::MessageDialog::new()
            .set_title("AquaControl Studio")
            .set_description(&message)
            .show();
    }
}

#[cfg(target_os = "windows")]
struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(target_os = "windows")]
fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    use windows::{
        core::w,
        Win32::{
            Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
            System::Threading::CreateMutexW,
            UI::WindowsAndMessaging::{
                FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
            },
        },
    };
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\AquaControlStudio.SingleInstance")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            if let Ok(hwnd) = FindWindowW(None, w!("AquaControl Studio")) {
                if !hwnd.0.is_null() {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}
