#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod ffi;
mod gdiplus;
mod json;
mod net;
mod render;
mod theme;
mod trayicon;
mod weather;

use ffi::*;
use gdiplus::Gp;
use render::{draw_widget, Canvas, BASE_H, BASE_W};
use std::sync::Arc;
use theme::{build_theme, sample, BgStats, Theme};
use weather::{code_to_icon, Icon, Weather};

const WM_APP_DATA: UINT = WM_APP + 1;
const WM_APP_TRAY: UINT = WM_APP + 2;

const IDT_CLOCK: usize = 1;
const IDT_FETCH: usize = 2;
const IDT_BG: usize = 3;
const IDT_Z: usize = 4;

const IDM_REFRESH: usize = 1001;
const IDM_CITY: usize = 1002;
const IDM_UNIT: usize = 1003;
const IDM_AUTOSTART: usize = 1004;
const IDM_EXIT: usize = 1005;

const DLG_EDIT_ID: usize = 2001;

struct FetchResult {
    weather: Option<Weather>,
    error: Option<String>,
    city: String,
    lat: f64,
    lon: f64,
    has_loc: bool,
}

struct App {
    gp: Arc<Gp>,
    hwnd: HWND,
    canvas: Option<Canvas>,
    theme: Theme,
    stats: BgStats,
    weather: Option<Weather>,
    status: String,
    cfg: config::Config,
    x: i32,
    y: i32,
    scale: f32,
    dragging: Option<(i32, i32)>,
    fetching: bool,
}

static mut APP: *mut App = std::ptr::null_mut();
static mut DLG_EDIT: HWND = NULL;
static mut DLG_RESULT: Option<String> = None;

fn app() -> &'static mut App {
    unsafe { &mut *APP }
}

fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn dbg(msg: &str) {
    use std::io::Write;
    let path = match std::env::var("WEATHER_WIDGET_LOG") {
        Ok(p) => p,
        Err(_) => return,
    };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{msg}");
    }
}

unsafe fn now_label() -> String {
    let mut st = SYSTEMTIME::default();
    GetLocalTime(&mut st);
    format!("更新 {}:{:02}", st.wHour, st.wMinute)
}

unsafe fn size_px(a: &App) -> (i32, i32) {
    (
        (BASE_W as f32 * a.scale).round() as i32,
        (BASE_H as f32 * a.scale).round() as i32,
    )
}

unsafe fn redraw() {
    let a = app();
    if let Some(c) = &a.canvas {
        let label = now_label();
        draw_widget(&a.gp, c, &a.theme, a.weather.as_ref(), &a.status, a.scale, &label);
        c.present(a.hwnd, a.x, a.y);
    }
}

unsafe fn resample_bg() {
    let a = app();
    let (w, h) = size_px(a);
    let st = sample(&a.gp, a.x, a.y, w, h);
    a.stats = st;
    a.theme = build_theme(&st);
}

unsafe fn rebuild_canvas() {
    let a = app();
    if let Some(c) = a.canvas.take() {
        c.destroy(&a.gp);
    }
    let (w, h) = size_px(a);
    a.canvas = Canvas::new(&a.gp, w, h);
}

unsafe fn post(hwnd: HWND, res: FetchResult) {
    let b = Box::into_raw(Box::new(res));
    PostMessageW(hwnd, WM_APP_DATA, 0, b as LPARAM);
}

unsafe fn spawn_fetch() {
    let a = app();
    if a.fetching {
        return;
    }
    a.fetching = true;
    let hwnd = a.hwnd as isize;
    let city = a.cfg.city.clone();
    let lat = a.cfg.lat;
    let lon = a.cfg.lon;
    let has_loc = a.cfg.has_loc;
    let f = a.cfg.fahrenheit;
    std::thread::spawn(move || {
        let hwnd = hwnd as HWND;
        let mut res = FetchResult { weather: None, error: None, city: city.clone(), lat, lon, has_loc };
        let located = if has_loc {
            Ok((city.clone(), lat, lon))
        } else {
            weather::locate_by_ip()
        };
        match located {
            Ok((c, la, lo)) => {
                let city = weather::localize_name(&c, la, lo).unwrap_or(c);
                res.city = city.clone();
                res.lat = la;
                res.lon = lo;
                res.has_loc = true;
                match weather::fetch(la, lo, &city, f) {
                    Ok(wx) => res.weather = Some(wx),
                    Err(e) => res.error = Some(format!("天气获取失败：{e}")),
                }
            }
            Err(e) => res.error = Some(format!("定位失败：{e}")),
        }
        post(hwnd, res);
    });
}

unsafe fn spawn_geocode(hwnd: HWND, name: String, f: bool) {
    let hwnd = hwnd as isize;
    std::thread::spawn(move || {
        let hwnd = hwnd as HWND;
        let mut res = FetchResult { weather: None, error: None, city: String::new(), lat: 0.0, lon: 0.0, has_loc: false };
        match weather::geocode(&name) {
            Ok((c, la, lo)) => {
                res.city = c.clone();
                res.lat = la;
                res.lon = lo;
                res.has_loc = true;
                match weather::fetch(la, lo, &c, f) {
                    Ok(wx) => res.weather = Some(wx),
                    Err(e) => res.error = Some(format!("天气获取失败：{e}")),
                }
            }
            Err(e) => res.error = Some(format!("未找到该城市：{e}")),
        }
        post(hwnd, res);
    });
}

/// 桌面层窗口类名（壁纸 / 桌面图标 / 系统背板）。小组件要浮在它们之上、其它应用窗口之下。
fn is_desktop_class(cls: &str) -> bool {
    matches!(
        cls,
        "Progman"
            | "WorkerW"
            | "LockScreenBackdropFrame"
            | "LockScreenBackstopFrame"
            | "ThumbnailDeviceHelperWnd"
            | "DummyDWMListenerWindow"
            | "XamlExplorerHostIslandWindow_WASDK"
            | "Xaml_WindowedPopupClass"
    )
}

struct ZScan {
    self_hwnd: HWND,
    list: Vec<HWND>,
}

unsafe extern "system" fn scan_z(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let s = &mut *(lparam as *mut ZScan);
    if hwnd == s.self_hwnd || IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    s.list.push(hwnd);
    1
}

/// 桌面层锚点：从 Z 序最底端向上，找出「连续的一整块桌面层窗口」中最高的那一个。
/// 小组件插在它正上方 —— 于是盖过壁纸/图标/背板，但必然低于任何应用窗口。
/// （之前取"Z 序最高的桌面类窗口"是错的：背板/Shell 窗口有时会排在应用窗口之上。）
unsafe fn desktop_anchor(self_hwnd: HWND) -> HWND {
    let mut scan = ZScan { self_hwnd, list: Vec::with_capacity(64) };
    EnumWindows(Some(scan_z), &mut scan as *mut ZScan as LPARAM);

    // EnumWindows 自顶向下；倒序即自底向上
    let mut anchor = NULL;
    for h in scan.list.iter().rev() {
        let mut buf = [0u16; 64];
        let n = GetClassNameW(*h, buf.as_mut_ptr(), buf.len() as INT);
        if n <= 0 {
            break;
        }
        let name = String::from_utf16_lossy(&buf[..n as usize]);
        if !is_desktop_class(&name) {
            break;
        }
        anchor = *h;
    }
    if anchor.is_null() {
        // 兜底：Z 序最底端不是桌面层（异常环境），退而取最靠下的桌面类窗口
        for h in scan.list.iter().rev() {
            let mut buf = [0u16; 64];
            let n = GetClassNameW(*h, buf.as_mut_ptr(), buf.len() as INT);
            if n > 0 && is_desktop_class(&String::from_utf16_lossy(&buf[..n as usize])) {
                anchor = *h;
                break;
            }
        }
    }
    dbg(&format!("desktop anchor={:?} of {} windows", anchor, scan.list.len()));
    anchor
}

/// 贴在桌面层：浮在壁纸/图标之上、任何应用窗口之下。
/// 桌面露出时可见；有窗口压上来就被盖住 —— 只在纯桌面可见。
unsafe fn apply_desktop_layer() {
    let a = app();
    let anchor = desktop_anchor(a.hwnd);
    let after = if anchor.is_null() { HWND_BOTTOM } else { anchor };
    SetWindowPos(a.hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

/// 启动/改分辨率后：把窗口整个夹回所在显示器的工作区，避免一半在屏外
unsafe fn clamp_to_screen() {
    let a = app();
    let (w, h) = size_px(a);
    let pt = POINT { x: a.x + w / 2, y: a.y + h / 2 };
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as DWORD;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        return;
    }
    let r = mi.rcWork;
    let max_x = (r.right - w).max(r.left);
    let max_y = (r.bottom - h).max(r.top);
    let nx = a.x.clamp(r.left, max_x);
    let ny = a.y.clamp(r.top, max_y);
    if nx != a.x || ny != a.y {
        a.x = nx;
        a.y = ny;
        a.cfg.x = nx;
        a.cfg.y = ny;
        a.cfg.has_pos = true;
        config::save(&a.cfg);
        dbg(&format!("clamp to {},{}", nx, ny));
    }
}

unsafe fn snap_to_edges() {
    let a = app();
    let mon = MonitorFromWindow(a.hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as DWORD;
    if GetMonitorInfoW(mon, &mut mi) != 0 {
        let (w, h) = size_px(a);
        let m = 14;
        if (a.x - mi.rcWork.left).abs() < m {
            a.x = mi.rcWork.left;
        }
        if (a.y - mi.rcWork.top).abs() < m {
            a.y = mi.rcWork.top;
        }
        if (a.x + w - mi.rcWork.right).abs() < m {
            a.x = mi.rcWork.right - w;
        }
        if (a.y + h - mi.rcWork.bottom).abs() < m {
            a.y = mi.rcWork.bottom - h;
        }
    }
}

unsafe fn handle_cmd(id: usize) {
    let a = app();
    match id {
        IDM_REFRESH => spawn_fetch(),
        IDM_CITY => open_city_dialog(),
        IDM_UNIT => {
            a.cfg.fahrenheit = !a.cfg.fahrenheit;
            config::save(&a.cfg);
            spawn_fetch();
        }
        IDM_AUTOSTART => {
            let on = !autostart::is_enabled();
            let ok = autostart::set_enabled(on);
            dbg(&format!("autostart -> {} ok={}", on, ok));
            a.status = if !ok {
                "设置开机自启失败".to_string()
            } else if on {
                "已开启开机自启".to_string()
            } else {
                "已关闭开机自启".to_string()
            };
            redraw();
        }
        IDM_EXIT => {
            DestroyWindow(a.hwnd);
        }
        _ => {}
    }
}

unsafe fn show_menu() {
    let a = app();
    let menu = CreatePopupMenu();
    let t1 = w("立即刷新");
    let t2 = w("切换城市…");
    let t3 = w("使用华氏度");
    let t4 = w("开机自动启动");
    let t5 = w("退出");
    AppendMenuW(menu, MF_STRING, IDM_REFRESH, t1.as_ptr());
    AppendMenuW(menu, MF_STRING, IDM_CITY, t2.as_ptr());
    AppendMenuW(
        menu,
        MF_STRING | if a.cfg.fahrenheit { MF_CHECKED } else { MF_UNCHECKED },
        IDM_UNIT,
        t3.as_ptr(),
    );
    AppendMenuW(
        menu,
        MF_STRING | if autostart::is_enabled() { MF_CHECKED } else { MF_UNCHECKED },
        IDM_AUTOSTART,
        t4.as_ptr(),
    );
    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(menu, MF_STRING, IDM_EXIT, t5.as_ptr());

    let mut pt = POINT::default();
    GetCursorPos(&mut pt);
    SetForegroundWindow(a.hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, a.hwnd, std::ptr::null());
    DestroyMenu(menu);
    if cmd != 0 {
        handle_cmd(cmd as usize);
    }
}

unsafe fn tray_add(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as DWORD;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    let icon = trayicon::make_icon(&app().gp, Icon::PartlyDay, trayicon::small_icon_size());
    nid.hIcon = if icon.is_null() { LoadIconW(NULL, IDI_APPLICATION as LPCWSTR) } else { icon };
    let tip = w("天气小组件（右键菜单）");
    for (i, c) in tip.iter().enumerate() {
        if i < nid.szTip.len() {
            nid.szTip[i] = *c;
        }
    }
    Shell_NotifyIconW(NIM_ADD, &mut nid);
    if !icon.is_null() {
        DestroyIcon(icon);
    }
}

/// 天气变化后刷新托盘图标
unsafe fn tray_update_icon(kind: Icon) {
    let a = app();
    let icon = trayicon::make_icon(&a.gp, kind, trayicon::small_icon_size());
    if icon.is_null() {
        return;
    }
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as DWORD;
    nid.hWnd = a.hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_ICON;
    nid.hIcon = icon;
    Shell_NotifyIconW(NIM_MODIFY, &mut nid);
    DestroyIcon(icon);
}

unsafe fn tray_remove(hwnd: HWND) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as DWORD;
    nid.hWnd = hwnd;
    nid.uID = 1;
    Shell_NotifyIconW(NIM_DELETE, &mut nid);
}

unsafe extern "system" fn dlg_proc(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = wparam & 0xFFFF;
            if id == 1 {
                let len = GetWindowTextLengthW(DLG_EDIT);
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    GetWindowTextW(DLG_EDIT, buf.as_mut_ptr(), len + 1);
                    DLG_RESULT = Some(String::from_utf16_lossy(&buf[..len as usize]));
                }
                DestroyWindow(hwnd);
            } else if id == 2 {
                DLG_RESULT = None;
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DLG_RESULT = None;
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn open_city_dialog() {
    let a = app();
    let hinst = GetModuleHandleW(std::ptr::null());
    let cls = w("WxCityDlg");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as UINT,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(dlg_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: LoadIconW(NULL, IDI_APPLICATION as LPCWSTR),
        hCursor: LoadCursorW(NULL, IDC_ARROW as LPCWSTR),
        hbrBackground: 16 as HBRUSH, // COLOR_BTNFACE + 1
        lpszMenuName: std::ptr::null(),
        lpszClassName: cls.as_ptr(),
        hIconSm: NULL,
    };
    RegisterClassExW(&wc);

    let sw = GetSystemMetrics(SM_CXSCREEN);
    let sh = GetSystemMetrics(SM_CYSCREEN);
    let dw = 380;
    let dh = 170;
    let title = w("切换城市");
    let dlg = CreateWindowExW(
        WS_EX_TOPMOST,
        cls.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_CAPTION | WS_SYSMENU,
        (sw - dw) / 2,
        (sh - dh) / 2,
        dw,
        dh,
        a.hwnd,
        NULL,
        hinst,
        std::ptr::null_mut(),
    );
    if dlg.is_null() {
        return;
    }

    let static_cls = w("STATIC");
    let edit_cls = w("EDIT");
    let btn_cls = w("BUTTON");
    let hint = w("城市名称（支持中文，如：苏州 / 上海）");
    CreateWindowExW(
        0,
        static_cls.as_ptr(),
        hint.as_ptr(),
        WS_CHILD | WS_VISIBLE,
        16,
        14,
        340,
        20,
        dlg,
        NULL,
        hinst,
        std::ptr::null_mut(),
    );
    let empty = w("");
    DLG_EDIT = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        edit_cls.as_ptr(),
        empty.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL,
        16,
        42,
        340,
        26,
        dlg,
        DLG_EDIT_ID as HMENU,
        hinst,
        std::ptr::null_mut(),
    );
    let ok = w("确定");
    let cancel = w("取消");
    CreateWindowExW(
        0,
        btn_cls.as_ptr(),
        ok.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        172,
        88,
        88,
        30,
        dlg,
        1 as HMENU,
        hinst,
        std::ptr::null_mut(),
    );
    CreateWindowExW(
        0,
        btn_cls.as_ptr(),
        cancel.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON,
        268,
        88,
        88,
        30,
        dlg,
        2 as HMENU,
        hinst,
        std::ptr::null_mut(),
    );

    DLG_RESULT = None;
    ShowWindow(dlg, SW_SHOW);
    SetForegroundWindow(dlg);
    SetFocus(DLG_EDIT);

    let mut msg: MSG = std::mem::zeroed();
    loop {
        if IsWindow(dlg) == 0 {
            break;
        }
        let r = GetMessageW(&mut msg, NULL, 0, 0);
        if r <= 0 {
            PostMessageW(a.hwnd, WM_CLOSE, 0, 0);
            break;
        }
        if IsDialogMessageW(dlg, &msg) != 0 {
            continue;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    if let Some(name) = DLG_RESULT.take() {
        let name = name.trim().to_string();
        if !name.is_empty() {
            a.status = format!("正在查询 {}…", name);
            redraw();
            spawn_geocode(a.hwnd, name, a.cfg.fahrenheit);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE,
        WM_WINDOWPOSCHANGING => {
            // 始终压在桌面层：任何把小组件提到应用窗口之上的请求都改回桌面锚点
            let p = &mut *(lparam as *mut WINDOWPOS);
            let anchor = desktop_anchor(hwnd);
            p.hwndInsertAfter = if anchor.is_null() { HWND_BOTTOM } else { anchor };
            p.flags &= !SWP_NOZORDER;
            0
        }
        WM_LBUTTONDOWN => {
            let a = app();
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            a.dragging = Some((p.x - a.x, p.y - a.y));
            SetCapture(hwnd);
            0
        }
        WM_MOUSEMOVE => {
            let a = app();
            if let Some((dx, dy)) = a.dragging {
                let mut p = POINT::default();
                GetCursorPos(&mut p);
                a.x = p.x - dx;
                a.y = p.y - dy;
                redraw();
            }
            0
        }
        WM_LBUTTONUP => {
            let a = app();
            if a.dragging.take().is_some() {
                ReleaseCapture();
                snap_to_edges();
                a.cfg.x = a.x;
                a.cfg.y = a.y;
                a.cfg.has_pos = true;
                config::save(&a.cfg);
                resample_bg();
                redraw();
            }
            0
        }
        WM_LBUTTONDBLCLK => {
            spawn_fetch();
            0
        }
        WM_RBUTTONUP => {
            show_menu();
            0
        }
        WM_APP_TRAY => {
            let m = lparam as UINT;
            if m == WM_RBUTTONUP || m == WM_LBUTTONUP {
                show_menu();
            }
            0
        }
        WM_APP_DATA => {
            let b = Box::from_raw(lparam as *mut FetchResult);
            let a = app();
            a.fetching = false;
            if b.has_loc {
                a.cfg.city = b.city.clone();
                a.cfg.lat = b.lat;
                a.cfg.lon = b.lon;
                a.cfg.has_loc = true;
            }
            if let Some(wx) = b.weather {
                dbg(&format!("天气获取成功 city={} temp={}", wx.city, wx.current.temp));
                tray_update_icon(code_to_icon(wx.current.code, wx.current.is_day));
                a.weather = Some(wx);
                a.status.clear();
                config::save(&a.cfg);
                SetTimer(a.hwnd, IDT_FETCH, 20 * 60_000, std::ptr::null_mut());
            } else if let Some(e) = b.error {
                dbg(&format!("天气获取失败: {e}"));
                a.status = e;
                // 失败后 2 分钟重试，避免等到下一个 20 分钟周期
                SetTimer(a.hwnd, IDT_FETCH, 120_000, std::ptr::null_mut());
            }
            redraw();
            0
        }
        WM_TIMER => {
            let a = app();
            match wparam {
                IDT_CLOCK => redraw(),
                IDT_BG => {
                    apply_desktop_layer();
                    resample_bg();
                    redraw();
                }
                IDT_Z => apply_desktop_layer(),
                IDT_FETCH => spawn_fetch(),
                _ => {}
            }
            let _ = a;
            0
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_DISPLAYCHANGE => {
            clamp_to_screen();
            resample_bg();
            redraw();
            0
        }
        WM_DPICHANGED => {
            let a = app();
            let dpi = GetDpiForWindow(hwnd);
            if dpi > 0 {
                let s = dpi as f32 / 96.0;
                if (s - a.scale).abs() > 0.01 {
                    a.scale = s;
                    rebuild_canvas();
                    resample_bg();
                    redraw();
                }
            }
            0
        }
        WM_DESTROY => {
            let a = app();
            KillTimer(hwnd, IDT_CLOCK);
            KillTimer(hwnd, IDT_FETCH);
            KillTimer(hwnd, IDT_BG);
            KillTimer(hwnd, IDT_Z);
            tray_remove(hwnd);
            if let Some(c) = a.canvas.take() {
                c.destroy(&a.gp);
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let gp = match Gp::load() {
            Some(g) => Arc::new(g),
            None => {
                dbg("GDI+ 加载失败");
                return;
            }
        };
        dbg("GDI+ 加载成功");

        // 调试：导出所有托盘图标为 BMP（--dump-icons <目录>）
        let args: Vec<String> = std::env::args().collect();
        if args.len() >= 3 && args[1] == "--dump-icons" {
            let dump_size = args.get(3).and_then(|v| v.parse::<i32>().ok()).unwrap_or(128);
            let kinds = [
                Icon::ClearDay,
                Icon::ClearNight,
                Icon::PartlyDay,
                Icon::PartlyNight,
                Icon::Cloudy,
                Icon::Fog,
                Icon::Drizzle,
                Icon::Rain,
                Icon::Snow,
                Icon::Thunder,
            ];
            for (i, k) in kinds.iter().enumerate() {
                trayicon::dump_icon_bmp(&gp, *k, dump_size, &format!("{}\\icon{}.bmp", args[2], i));
            }
            return;
        }

        // 调试：开关开机自启（--autostart 1|0），结果写入日志
        if args.len() >= 2 && args[1] == "--autostart" {
            let on = args.get(2).map(|v| v == "1").unwrap_or(false);
            let ok = autostart::set_enabled(on);
            dbg(&format!("autostart set={} ok={} enabled={}", on, ok, autostart::is_enabled()));
            return;
        }

        let cfg = config::load();
        autostart::sync_path();
        let screen = GetDC(NULL);
        let dpi = GetDeviceCaps(screen, LOGPIXELSX).max(96);
        ReleaseDC(NULL, screen);
        let scale = dpi as f32 / 96.0;

        let wpx = (BASE_W as f32 * scale).round() as i32;
        let hpx = (BASE_H as f32 * scale).round() as i32;
        let (x, y) = if cfg.has_pos {
            (cfg.x, cfg.y)
        } else {
            (
                GetSystemMetrics(SM_CXSCREEN) - wpx - (40.0 * scale) as i32,
                (80.0 * scale) as i32,
            )
        };

        let canvas = Canvas::new(&gp, wpx, hpx);
        dbg(&format!("canvas ok={} {}x{} scale={} dpi={}", canvas.is_some(), wpx, hpx, scale, dpi));
        let stats = BgStats::default();
        let theme = build_theme(&stats);

        let app_box = Box::new(App {
            gp: gp.clone(),
            hwnd: NULL,
            canvas,
            theme,
            stats,
            weather: None,
            status: "正在获取天气…".to_string(),
            cfg,
            x,
            y,
            scale,
            dragging: None,
            fetching: false,
        });
        APP = Box::into_raw(app_box);

        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = w("WeatherWidgetWnd");
        let cls_icon = trayicon::make_icon(&gp, Icon::PartlyDay, GetSystemMetrics(SM_CXICON).clamp(32, 256));
        let cls_icon_sm = trayicon::make_icon(&gp, Icon::PartlyDay, trayicon::small_icon_size());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: cls_icon,
            hCursor: LoadCursorW(NULL, IDC_ARROW as LPCWSTR),
            hbrBackground: NULL,
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls.as_ptr(),
            hIconSm: cls_icon_sm,
        };
        RegisterClassExW(&wc);

        let title = w("天气小组件");
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            wpx,
            hpx,
            NULL,
            NULL,
            hinst,
            std::ptr::null_mut(),
        );
        if hwnd.is_null() {
            return;
        }
        app().hwnd = hwnd;
        clamp_to_screen();

        SetTimer(hwnd, IDT_CLOCK, 30_000, std::ptr::null_mut());
        SetTimer(hwnd, IDT_BG, 60_000, std::ptr::null_mut());
        SetTimer(hwnd, IDT_Z, 2_000, std::ptr::null_mut());
        SetTimer(hwnd, IDT_FETCH, 20 * 60_000, std::ptr::null_mut());

        tray_add(hwnd);
        ShowWindow(hwnd, SW_SHOW);
        apply_desktop_layer();
        resample_bg();
        dbg(&format!("bg lum={:.3} std={:.3} edge={:.3} ok={}", app().stats.lum, app().stats.std, app().stats.edge, app().stats.ok));
        redraw();
        spawn_fetch();

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, NULL, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
