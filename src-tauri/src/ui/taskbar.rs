use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{
    SHAppBarMessage, SHQueryUserNotificationState, APPBARDATA, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT,
    ABE_TOP, ABM_GETTASKBARPOS, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GetClassNameW, GetMessageW, GetSystemMetrics, GetWindow, GetWindowRect, IsWindowVisible,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetWindowPos,
    SystemParametersInfoW, TranslateMessage, CW_USEDEFAULT, GW_HWNDPREV, HWND_TOPMOST, MSG,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
    SPI_SETWORKAREA, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_POWERBROADCAST, WM_SETTINGCHANGE, WNDCLASSW, WS_OVERLAPPED,
};

static SYSTEM_LISTENER_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static REPOSITION_GEN: AtomicU64 = AtomicU64::new(0);
static REPOSITION_CALLBACK: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();
static THEME_CHANGE_CALLBACK: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WidgetBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub edge: u32,
}

pub fn logical_to_physical(logical: i32, scale_factor: f64) -> i32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        return logical;
    }
    ((logical as f64) * scale_factor).round() as i32
}

fn compute_dock_position(taskbar_rect: RECT, width: i32, height: i32, edge: u32) -> (i32, i32) {
    let taskbar_h = taskbar_rect.bottom - taskbar_rect.top;
    match edge {
        ABE_LEFT => (taskbar_rect.left + 4, taskbar_rect.top + 100),
        ABE_RIGHT => (taskbar_rect.right - width - 4, taskbar_rect.top + 100),
        ABE_TOP => (
            taskbar_rect.left + 8,
            taskbar_rect.top + ((taskbar_h - height) / 2),
        ),
        _ => (
            taskbar_rect.left + 8,
            taskbar_rect.top + ((taskbar_h - height) / 2),
        ),
    }
}

fn rects_overlap(a: &RECT, b: &RECT) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

fn schedule_reposition() {
    let my_gen = REPOSITION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        if REPOSITION_GEN.load(Ordering::SeqCst) == my_gen {
            if let Some(cb) = REPOSITION_CALLBACK.get() {
                cb();
            }
        }
    });
}

unsafe extern "system" fn system_event_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    let is_taskbar_created = taskbar_created != 0 && msg == taskbar_created;
    let is_workarea_change = msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETWORKAREA.0 as usize;
    let is_theme_change = msg == WM_SETTINGCHANGE && lparam.0 != 0 && {
        let ptr = lparam.0 as *const u16;
        let mut len = 0usize;
        while len < 64 && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        String::from_utf16_lossy(slice) == "ImmersiveColorSet"
    };
    let is_power_resume = msg == WM_POWERBROADCAST
        && (wparam.0 == PBT_APMRESUMEAUTOMATIC as usize
            || wparam.0 == PBT_APMRESUMESUSPEND as usize);

    if is_theme_change {
        if let Some(cb) = THEME_CHANGE_CALLBACK.get() {
            cb();
        }
    }

    if is_taskbar_created || msg == WM_DISPLAYCHANGE || is_workarea_change || is_power_resume {
        schedule_reposition();
    } else if msg == WM_CLOSE {
        let _ = DestroyWindow(hwnd);
        return LRESULT(0);
    } else if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub struct TaskbarManager;

impl TaskbarManager {
    pub fn is_light_taskbar() -> bool {
        let mut value: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("SystemUsesLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut std::ffi::c_void),
                Some(&mut size),
            )
        };
        status.is_ok() && value == 1
    }

    pub fn is_fullscreen_active() -> bool {
        match unsafe { SHQueryUserNotificationState() } {
            Ok(state) => {
                state == QUNS_BUSY
                    || state == QUNS_RUNNING_D3D_FULL_SCREEN
                    || state == QUNS_PRESENTATION_MODE
            }
            Err(_) => false,
        }
    }

    pub fn taskbar_window() -> Option<HWND> {
        let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }.ok()?;
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }

    pub fn taskbar_scale_factor() -> f64 {
        if let Some(hwnd) = Self::taskbar_window() {
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            if dpi > 0 {
                return dpi as f64 / 96.0;
            }
        }
        1.0
    }

    fn is_under_taskbar(window: HWND) -> bool {
        let mut window_rect = RECT::default();
        if unsafe { GetWindowRect(window, &mut window_rect).is_err() }
            || window_rect.right <= window_rect.left
            || window_rect.bottom <= window_rect.top
        {
            return false;
        }

        let mut current = unsafe { GetWindow(window, GW_HWNDPREV) };
        while let Ok(cur_hwnd) = current {
            if cur_hwnd.0.is_null() {
                break;
            }
            if unsafe { IsWindowVisible(cur_hwnd).as_bool() } {
                let mut rect = RECT::default();
                if unsafe { GetWindowRect(cur_hwnd, &mut rect).is_ok() }
                    && rects_overlap(&window_rect, &rect)
                {
                    let mut class_name = [0u16; 256];
                    let len = unsafe { GetClassNameW(cur_hwnd, &mut class_name) };
                    let name = String::from_utf16_lossy(&class_name[..len as usize]);
                    if matches!(name.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                        return true;
                    }
                }
            }
            current = unsafe { GetWindow(cur_hwnd, GW_HWNDPREV) };
        }
        false
    }

    pub fn ensure_topmost(window: HWND, always_on_top: bool) {
        if !always_on_top {
            return;
        }
        if Self::is_under_taskbar(window) {
            unsafe {
                let _ = SetWindowPos(
                    window,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    }

    pub fn widget_bounds(logical_width: i32, logical_height: i32) -> WidgetBounds {
        let scale = Self::taskbar_scale_factor();
        let width = logical_to_physical(logical_width, scale);
        let height = logical_to_physical(logical_height, scale);

        let mut app_bar = APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };

        let mut got_app_bar = unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut app_bar) != 0 };
        let mut taskbar_rect = app_bar.rc;
        let mut edge = app_bar.uEdge;

        // Fallback to FindWindow if needed
        if !got_app_bar
            || (taskbar_rect.right <= taskbar_rect.left)
            || (taskbar_rect.bottom <= taskbar_rect.top)
        {
            if let Some(taskbar_hwnd) = Self::taskbar_window() {
                let mut rect = RECT::default();
                if unsafe { GetWindowRect(taskbar_hwnd, &mut rect).is_ok() }
                    && rect.right > rect.left
                    && rect.bottom > rect.top
                {
                    taskbar_rect = rect;
                    let monitor = unsafe {
                        MonitorFromWindow(taskbar_hwnd, MONITOR_DEFAULTTOPRIMARY)
                    };
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if unsafe { GetMonitorInfoW(monitor, &mut mi).as_bool() } {
                        if taskbar_rect.top <= mi.rcMonitor.top
                            && taskbar_rect.bottom < mi.rcMonitor.bottom
                        {
                            edge = ABE_TOP;
                        } else if taskbar_rect.bottom >= mi.rcMonitor.bottom
                            && taskbar_rect.top > mi.rcMonitor.top
                        {
                            edge = ABE_BOTTOM;
                        } else if taskbar_rect.left <= mi.rcMonitor.left
                            && taskbar_rect.right < mi.rcMonitor.right
                        {
                            edge = ABE_LEFT;
                        } else {
                            edge = ABE_RIGHT;
                        }
                        got_app_bar = true;
                    }
                }
            }
        }

        // Final fallback: Work area vs screen metrics
        if !got_app_bar
            || (taskbar_rect.right <= taskbar_rect.left)
            || (taskbar_rect.bottom <= taskbar_rect.top)
        {
            let mut work_area = RECT::default();
            let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
            let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
            let spi_ok = unsafe {
                SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some(&mut work_area as *mut _ as *mut _),
                    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
            };

            if spi_ok.is_ok()
                && work_area.right > work_area.left
                && work_area.bottom > work_area.top
            {
                if work_area.bottom < screen_h {
                    taskbar_rect = RECT {
                        left: 0,
                        top: work_area.bottom,
                        right: screen_w,
                        bottom: screen_h,
                    };
                    edge = ABE_BOTTOM;
                } else if work_area.top > 0 {
                    taskbar_rect = RECT {
                        left: 0,
                        top: 0,
                        right: screen_w,
                        bottom: work_area.top,
                    };
                    edge = ABE_TOP;
                } else if work_area.right < screen_w {
                    taskbar_rect = RECT {
                        left: work_area.right,
                        top: 0,
                        right: screen_w,
                        bottom: screen_h,
                    };
                    edge = ABE_RIGHT;
                } else if work_area.left > 0 {
                    taskbar_rect = RECT {
                        left: 0,
                        top: 0,
                        right: work_area.left,
                        bottom: screen_h,
                    };
                    edge = ABE_LEFT;
                } else {
                    taskbar_rect = RECT {
                        left: 0,
                        top: screen_h - logical_to_physical(48, scale),
                        right: screen_w,
                        bottom: screen_h,
                    };
                    edge = ABE_BOTTOM;
                }
            }
        }

        let (x, y) = compute_dock_position(taskbar_rect, width, height, edge);

        WidgetBounds {
            x,
            y,
            width,
            height,
            edge,
        }
    }

    pub fn start_system_event_listener<F, T>(on_reposition: F, on_theme_change: T)
    where
        F: Fn() + Send + Sync + 'static,
        T: Fn() + Send + Sync + 'static,
    {
        let _ = REPOSITION_CALLBACK.set(Arc::new(on_reposition));
        let _ = THEME_CHANGE_CALLBACK.set(Arc::new(on_theme_change));

        std::thread::spawn(|| unsafe {
            let registered = RegisterWindowMessageW(w!("TaskbarCreated"));
            TASKBAR_CREATED_MSG.store(registered, Ordering::Relaxed);

            let hinstance = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("TaskbarLyricsSystemEventWnd");

            let wc = WNDCLASSW {
                lpfnWndProc: Some(system_event_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!(""),
                WS_OVERLAPPED,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                0,
                0,
                None,
                None,
                hinstance,
                None,
            );

            let Ok(hwnd) = hwnd else {
                return;
            };
            if hwnd.0.is_null() {
                return;
            }

            SYSTEM_LISTENER_HWND.store(hwnd.0 as isize, Ordering::Release);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            SYSTEM_LISTENER_HWND.store(0, Ordering::Release);
        });
    }

    pub fn stop_system_event_listener() {
        let raw = SYSTEM_LISTENER_HWND.swap(0, Ordering::AcqRel);
        if raw != 0 {
            let hwnd = HWND(raw as *mut _);
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_to_physical_scales_accurately() {
        assert_eq!(logical_to_physical(400, 1.0), 400);
        assert_eq!(logical_to_physical(42, 1.5), 63);
        assert_eq!(logical_to_physical(42, 1.25), 53);
        assert_eq!(logical_to_physical(400, 0.0), 400);
    }

    #[test]
    fn compute_dock_position_centers_vertically_at_scaled_dpi() {
        // 150% DPI: 48dp taskbar = 72px physical, 42dp overlay = 63px physical
        let taskbar = RECT {
            left: 0,
            top: 1008,
            right: 1920,
            bottom: 1080,
        };
        let phys_w = logical_to_physical(400, 1.5);
        let phys_h = logical_to_physical(42, 1.5);
        let (x, y) = compute_dock_position(taskbar, phys_w, phys_h, ABE_BOTTOM);
        assert_eq!(x, 8);
        assert_eq!(y, 1008 + ((72 - 63) / 2));
    }
}
