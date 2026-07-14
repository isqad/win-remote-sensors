#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;

#[cfg(not(windows))]
fn main() {
    eprintln!("remote-sensors-client is intended for Windows 11");
}

#[cfg(windows)]
mod windows_app {
    use super::config::Config;
    use anyhow::{Context, Result};
    use remote_sensors_protocol::MetricsSnapshot;
    use std::{
        path::PathBuf,
        sync::{Mutex, OnceLock},
        time::SystemTime,
    };
    use windows::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
            System::LibraryLoader::GetModuleHandleW,
            UI::{
                Shell::{
                    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
                    NIM_MODIFY, NOTIFYICONDATAW,
                },
                WindowsAndMessaging::{
                    CreateIcon, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
                    DispatchMessageW, GetMessageW, LoadCursorW, MessageBoxW, PostMessageW,
                    PostQuitMessage, RegisterClassW, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
                    CW_USEDEFAULT, HICON, IDC_ARROW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION,
                    MB_OK, MB_YESNO, MSG, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_DESTROY,
                    WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW, WS_OVERLAPPED,
                },
            },
        },
    };

    const TRAY_ID: u32 = 1;
    const WM_TRAY: u32 = WM_APP + 1;
    const WM_METRICS: u32 = WM_APP + 2;

    #[derive(Default)]
    struct ClientState {
        latest: Option<MetricsSnapshot>,
        error: Option<String>,
        // Win32 handles are !Send in windows-rs. Only the UI thread dereferences
        // this value; storing its address keeps the shared metrics state Send.
        icon: Option<usize>,
        updated_at: Option<SystemTime>,
    }

    static STATE: OnceLock<Mutex<ClientState>> = OnceLock::new();

    pub fn run() -> Result<()> {
        let config_path = config_path()?;
        let config = Config::load_or_create(&config_path)?;
        STATE.set(Mutex::new(ClientState::default())).ok();

        unsafe {
            let instance = GetModuleHandleW(None).context("GetModuleHandleW failed")?;
            let class_name = w!("RemoteSensorsTrayWindow");
            let window_class = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(window_proc),
                hInstance: HINSTANCE(instance.0),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: class_name,
                ..Default::default()
            };
            anyhow::ensure!(RegisterClassW(&window_class) != 0, "RegisterClassW failed");
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class_name,
                w!("Remote Sensors"),
                WS_OVERLAPPED,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                None,
                None,
                instance,
                None,
            )?;
            update_tray(window, true);
            start_polling(window.0 as usize, config);

            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        Ok(())
    }

    fn config_path() -> Result<PathBuf> {
        let appdata = std::env::var_os("APPDATA").context("APPDATA is not set")?;
        Ok(PathBuf::from(appdata)
            .join("RemoteSensors")
            .join("client.toml"))
    }

    fn start_polling(window_address: usize, config: Config) {
        std::thread::spawn(move || {
            let client = match reqwest::blocking::Client::builder()
                .timeout(config.request_timeout())
                .build()
            {
                Ok(client) => client,
                Err(error) => {
                    set_error(format!("HTTP client: {error}"));
                    unsafe {
                        let window = HWND(window_address as *mut _);
                        let _ = PostMessageW(window, WM_METRICS, WPARAM(0), LPARAM(0));
                    }
                    return;
                }
            };
            loop {
                let mut request = client.get(config.metrics_url());
                if !config.auth_token.is_empty() {
                    request = request.bearer_auth(&config.auth_token);
                }
                match request
                    .send()
                    .and_then(|response| response.error_for_status())
                {
                    Ok(response) => match response.json::<MetricsSnapshot>() {
                        Ok(metrics) => {
                            if let Some(state) = STATE.get() {
                                let mut state = state.lock().unwrap_or_else(|p| p.into_inner());
                                state.latest = Some(metrics);
                                state.error = None;
                                state.updated_at = Some(SystemTime::now());
                            }
                        }
                        Err(error) => set_error(format!("invalid response: {error}")),
                    },
                    Err(error) => set_error(format!("connection failed: {error}")),
                }
                unsafe {
                    let window = HWND(window_address as *mut _);
                    let _ = PostMessageW(window, WM_METRICS, WPARAM(0), LPARAM(0));
                }
                std::thread::sleep(config.poll_interval());
            }
        });
    }

    fn set_error(error: String) {
        if let Some(state) = STATE.get() {
            let mut state = state.lock().unwrap_or_else(|p| p.into_inner());
            state.error = Some(error);
        }
    }

    unsafe extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_METRICS => {
                update_tray(window, false);
                LRESULT(0)
            }
            WM_TRAY => {
                match lparam.0 as u32 {
                    WM_LBUTTONUP => show_details(window),
                    WM_RBUTTONUP => {
                        let answer = MessageBoxW(
                            window,
                            w!("Exit Remote Sensors?"),
                            w!("Remote Sensors"),
                            MB_YESNO | MB_ICONQUESTION,
                        );
                        if answer == IDYES {
                            let _ = DestroyWindow(window);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(window);
                LRESULT(0)
            }
            WM_DESTROY => {
                remove_tray(window);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(window, message, wparam, lparam),
        }
    }

    unsafe fn update_tray(window: HWND, add: bool) {
        let Some(state_lock) = STATE.get() else {
            return;
        };
        let mut state = state_lock.lock().unwrap_or_else(|p| p.into_inner());
        let offline = state.error.is_some();
        let usage = state
            .latest
            .as_ref()
            .map(|m| m.cpu.usage_percent)
            .unwrap_or(0.0);
        let icon = make_icon(usage, offline);
        let tooltip = tooltip(&state);
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: TRAY_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: icon,
            ..Default::default()
        };
        copy_wide(&tooltip, &mut data.szTip);
        let operation = if add { NIM_ADD } else { NIM_MODIFY };
        let _ = Shell_NotifyIconW(operation, &data);
        if let Some(old_icon) = state.icon.replace(icon.0 as usize) {
            let _ = DestroyIcon(HICON(old_icon as *mut _));
        }
    }

    unsafe fn remove_tray(window: HWND) {
        let data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: TRAY_ID,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        if let Some(state) = STATE.get() {
            if let Some(icon) = state.lock().unwrap_or_else(|p| p.into_inner()).icon.take() {
                let _ = DestroyIcon(HICON(icon as *mut _));
            }
        }
    }

    unsafe fn show_details(window: HWND) {
        let text = STATE
            .get()
            .map(|state| {
                let state = state.lock().unwrap_or_else(|p| p.into_inner());
                details(&state)
            })
            .unwrap_or_else(|| "No data".into());
        let wide = to_wide(&text);
        let _ = MessageBoxW(
            window,
            PCWSTR(wide.as_ptr()),
            w!("Remote Sensors"),
            MB_OK | MB_ICONINFORMATION,
        );
    }

    fn tooltip(state: &ClientState) -> String {
        if let Some(error) = &state.error {
            return format!("Remote Sensors: offline ({error})");
        }
        let Some(metrics) = &state.latest else {
            return "Remote Sensors: connecting...".into();
        };
        let gpu = metrics
            .gpus
            .first()
            .and_then(|gpu| gpu.usage_percent)
            .map(|usage| format!(" GPU {usage:.0}%"))
            .unwrap_or_default();
        let temperature = metrics
            .hottest_temperature()
            .map(|value| format!(" Temp {value:.0} C"))
            .unwrap_or_default();
        format!(
            "{} | CPU {:.0}%{gpu}{temperature}",
            metrics.hostname, metrics.cpu.usage_percent
        )
    }

    fn details(state: &ClientState) -> String {
        let Some(metrics) = &state.latest else {
            return state
                .error
                .clone()
                .unwrap_or_else(|| "Connecting...".into());
        };
        let mut lines = vec![
            format!("Host: {}", metrics.hostname),
            format!(
                "CPU: {:.1}% ({} cores)",
                metrics.cpu.usage_percent, metrics.cpu.logical_cores
            ),
            format!("RAM: {:.1}%", metrics.memory.usage_percent),
        ];
        for gpu in &metrics.gpus {
            let usage = gpu
                .usage_percent
                .map(|v| format!("{v:.1}%"))
                .unwrap_or_else(|| "n/a".into());
            let temp = gpu
                .temperature_celsius
                .map(|v| format!("{v:.0} C"))
                .unwrap_or_else(|| "n/a".into());
            lines.push(format!("GPU {}: {usage}, {temp}", gpu.name));
        }
        if let Some(value) = metrics.hottest_temperature() {
            lines.push(format!("Hottest sensor: {value:.1} C"));
        }
        if let Some(error) = &state.error {
            lines.push(format!("Last refresh failed: {error}"));
        }
        lines.join("\r\n")
    }

    unsafe fn make_icon(usage: f32, offline: bool) -> HICON {
        const SIZE: usize = 16;
        let and_mask = [0u8; SIZE * SIZE / 8];
        let mut pixels = [0u8; SIZE * SIZE * 4];
        let active_rows = ((usage.clamp(0.0, 100.0) / 100.0) * SIZE as f32).round() as usize;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let offset = (y * SIZE + x) * 4;
                let active = y >= SIZE.saturating_sub(active_rows);
                let (red, green, blue) = if offline {
                    (210, 45, 45)
                } else if active {
                    if usage >= 85.0 {
                        (235, 70, 55)
                    } else if usage >= 60.0 {
                        (240, 175, 40)
                    } else {
                        (55, 200, 100)
                    }
                } else {
                    (45, 55, 65)
                };
                pixels[offset] = blue;
                pixels[offset + 1] = green;
                pixels[offset + 2] = red;
                pixels[offset + 3] = 255;
            }
        }
        CreateIcon(
            None,
            SIZE as i32,
            SIZE as i32,
            1,
            32,
            and_mask.as_ptr(),
            pixels.as_ptr(),
        )
        .unwrap_or_default()
    }

    fn to_wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_wide<const N: usize>(value: &str, target: &mut [u16; N]) {
        let encoded = value.encode_utf16().take(N.saturating_sub(1));
        for (destination, source) in target.iter_mut().zip(encoded) {
            *destination = source;
        }
    }
}

#[cfg(windows)]
fn main() {
    if let Err(error) = windows_app::run() {
        eprintln!("Remote Sensors failed: {error:#}");
    }
}
