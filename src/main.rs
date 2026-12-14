#![windows_subsystem = "windows"]

mod autostart;
mod config;
mod ffi;
mod gdiplus;
mod json;
mod net;
mod render;
mod sizing;
mod theme;
mod trayicon;
mod weather;

use ffi::*;
use gdiplus::Gp;
use render::{draw_widget, Canvas};
use sizing::{Corner, Drag};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use theme::{sample, Frost};
use weather::{code_to_icon, Icon, Weather};

const WM_APP_DATA: UINT = WM_APP + 1;
const WM_APP_TRAY: UINT = WM_APP + 2;
const WM_APP_Z: UINT = WM_APP + 3;

const IDT_SMOKE: usize = 6;
const IDT_DRAG: usize = 7;
const IDT_FETCH: usize = 2;
const IDT_BG: usize = 3;
const IDT_Z: usize = 4;
const IDT_ZFAST: usize = 5;

const IDM_REFRESH: usize = 1001;
const IDM_CITY: usize = 1002;
const IDM_UNIT: usize = 1003;
const IDM_AUTOSTART: usize = 1004;
const IDM_EXIT: usize = 1005;
const IDM_ORIGINAL_SIZE: usize = 1006;

const DLG_EDIT_ID: usize = 2001;

// 最多运行一个请求。设置变化时合并为最新意图，保留正在查询的城市。
#[derive(Default)]
struct Requests {
    active: bool,
    queued: bool,
    city: Option<String>,
}

impl Requests {
    fn begin(&mut self, city: Option<String>, changed: bool) -> bool {
        if city.is_some() {
            self.city = city;
        }
        if self.active {
            self.queued |= changed;
            return false;
        }
        self.active = true;
        true
    }

    fn finish(&mut self) -> bool {
        self.active = false;
        if std::mem::take(&mut self.queued) {
            return false;
        }
        self.city = None;
        true
    }
}

type FetchResult = Result<Weather, String>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_city_survives_unit_change_and_old_result_is_discarded() {
        let mut req = Requests::default();
        assert!(req.begin(None, false));
        assert!(!req.begin(Some("苏州".into()), true));
        assert!(!req.begin(Some("上海".into()), true));
        assert!(!req.begin(None, true));
        assert!(!req.finish());
        assert!(req.begin(None, false));
        assert_eq!(req.city.as_deref(), Some("上海"));
        assert!(!req.begin(None, false));
        assert!(req.finish());
        assert!(req.city.is_none());
    }
}

struct App {
    gp: Rc<Gp>,
    hwnd: HWND,
    canvas: Option<Rc<Canvas>>,
    frost: Rc<Frost>,
    weather: Option<Weather>,
    status: String,
    cfg: config::Config,
    x: i32,
    y: i32,
    dpi: u32,
    dragging: Option<Drag>,
    updated: String,
    smoke: bool,
    stale: bool,
    requests: Requests,
    tx: mpsc::Sender<FetchResult>,
    rx: mpsc::Receiver<FetchResult>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static DLG_RESULT: RefCell<Option<String>> = const { RefCell::new(None) };
}
static mut DLG_EDIT: HWND = NULL;
static mut LAST_Z_TICK: DWORD = 0;
static mut WIN_EVENT_HOOK: HANDLE = NULL;
static mut OBJECT_HOOK: HANDLE = NULL;
static mut TOPMOST_ON: bool = false;
/// 期望层级与当前层级不一致时，连续多少个 tick 才真正切换（防 Win+D 动画瞬态）
static mut LAYER_STREAK: u32 = 0;
/// 层级重申计数器：即使状态没变，也每隔若干 tick 重新摆一次位置（自愈）
static mut LAYER_TICK: u32 = 0;
static mut SHOT_N: u32 = 0;
static mut LAST_STATE_KEY: u32 = u32::MAX;

/// 诊断：把屏幕上某块区域（用户实际看到的内容）存成 24bpp BMP
unsafe fn save_screen_bmp(path: &str, x: i32, y: i32, w: i32, h: i32) -> bool {
    if w <= 0 || h <= 0 {
        return false;
    }
    let screen = GetDC(NULL);
    if screen.is_null() {
        return false;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrReserved: 0,
        },
        bmiColors: [0; 3],
    };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, NULL, 0);
    let hdc = CreateCompatibleDC(screen);
    if dib.is_null() || hdc.is_null() || bits.is_null() {
        if !hdc.is_null() {
            DeleteDC(hdc);
        }
        if !dib.is_null() {
            DeleteObject(dib);
        }
        ReleaseDC(NULL, screen);
        return false;
    }
    let old = SelectObject(hdc, dib);
    BitBlt(hdc, 0, 0, w, h, screen, x, y, SRCCOPY);

    let row = ((w * 3 + 3) / 4) * 4;
    let mut data = vec![0u8; (row * h) as usize];
    let p = bits as *const u8;
    for yy in 0..h {
        let src = (yy * w * 4) as usize;
        let dst = ((h - 1 - yy) * row) as usize;
        for xx in 0..w {
            let s = src + (xx * 4) as usize;
            let d = dst + (xx * 3) as usize;
            *data.get_mut(d).unwrap_or(&mut 0) = *p.add(s + 2);
            *data.get_mut(d + 1).unwrap_or(&mut 0) = *p.add(s + 1);
            *data.get_mut(d + 2).unwrap_or(&mut 0) = *p.add(s);
        }
    }

    SelectObject(hdc, old);
    DeleteDC(hdc);
    DeleteObject(dib);
    ReleaseDC(NULL, screen);

    use std::io::Write;
    let mut f = match std::fs::File::create(path) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let file_size = 14 + 40 + data.len() as u32;
    let mut head: Vec<u8> = Vec::with_capacity(54);
    head.extend_from_slice(b"BM");
    head.extend_from_slice(&file_size.to_le_bytes());
    head.extend_from_slice(&0u32.to_le_bytes());
    head.extend_from_slice(&54u32.to_le_bytes());
    head.extend_from_slice(&40u32.to_le_bytes());
    head.extend_from_slice(&w.to_le_bytes());
    head.extend_from_slice(&h.to_le_bytes());
    head.extend_from_slice(&1u16.to_le_bytes());
    head.extend_from_slice(&24u16.to_le_bytes());
    head.extend_from_slice(&0u32.to_le_bytes());
    head.extend_from_slice(&(data.len() as u32).to_le_bytes());
    head.extend_from_slice(&0i32.to_le_bytes());
    head.extend_from_slice(&0i32.to_le_bytes());
    head.extend_from_slice(&0u32.to_le_bytes());
    head.extend_from_slice(&0u32.to_le_bytes());
    let _ = f.write_all(&head);
    let _ = f.write_all(&data);
    true
}

// 只在 UI 线程短暂借用。不要在闭包内分派消息或调用可能重入窗口过程的 API。
fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> T {
    APP.with_borrow_mut(|slot| f(slot.as_mut().expect("UI initialized")))
}

fn geometry() -> (i32, i32, i32, i32) {
    with_app(|a| {
        let (w, h) = size_px(a);
        (a.x, a.y, w, h)
    })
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
    format!("更新 {:02}:{:02}", st.wHour, st.wMinute)
}

fn size_px(a: &App) -> (i32, i32) {
    sizing::size(sizing::scale(a.dpi, a.cfg.zoom))
}

fn present_cached() -> bool {
    let (canvas, hwnd, x, y) = with_app(|a| (a.canvas.clone(), a.hwnd, a.x, a.y));
    canvas.is_some_and(|c| c.present(hwnd, x, y))
}

fn redraw() {
    let (gp, canvas, frost, weather, status, scale, label) = with_app(|a| {
        let label = if a.stale && a.weather.is_some() {
            format!("刷新失败 · {}", a.updated)
        } else {
            a.updated.clone()
        };
        (a.gp.clone(), a.canvas.clone(), a.frost.clone(), a.weather.clone(),
         a.status.clone(), sizing::scale(a.dpi, a.cfg.zoom), label)
    });
    if let Some(c) = canvas {
        draw_widget(&gp, &c, weather.as_ref(), &status, scale, &label);
        c.composite(&frost, scale);
        present_cached();
    }
}

fn resample_bg() {
    let (x, y, w, h) = geometry();
    let gp = with_app(|a| a.gp.clone());
    let frost = sample(&gp, x, y, w, h);
    with_app(|a| a.frost = Rc::new(frost));
}

// 先创建新画布，失败时保留原尺寸。缩放过程中复用壁纸颜色网格。
unsafe fn resize(hwnd: HWND, dpi: u32, zoom: i32, fixed: Option<(Corner, POINT)>) -> bool {
    if dpi == 0 {
        return false;
    }
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as DWORD;
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let zoom = if GetMonitorInfoW(mon, &mut mi) != 0 {
        sizing::fit_zoom(dpi, zoom, mi.rcWork)
    } else {
        zoom
    };
    let Some(gp) = with_app(|a| {
        (a.dpi != dpi || a.cfg.zoom != zoom).then(|| a.gp.clone())
    }) else { return false };
    let scale = sizing::scale(dpi, zoom);
    let (w, h) = sizing::size(scale);
    let Some(canvas) = Canvas::new(&gp, w, h) else { return false };
    let old = with_app(|a| {
        a.dpi = dpi;
        a.cfg.zoom = zoom;
        if let Some((corner, anchor)) = fixed {
            let pos = corner.origin(anchor, scale);
            a.x = pos.x;
            a.y = pos.y;
        }
        a.canvas.replace(Rc::new(canvas))
    });
    drop(old);
    true
}

fn spawn_fetch() {
    request_weather(None, false);
}

fn request_weather(city: Option<String>, changed: bool) {
    let job = with_app(|a| {
        if !a.requests.begin(city, changed) {
            return None;
        }
        Some((a.hwnd as isize, a.tx.clone(), a.cfg.clone(), a.requests.city.clone()))
    });
    let Some((hwnd, tx, cfg, city)) = job else { return };
    std::thread::spawn(move || {
        let result = fetch_weather(&cfg, city);
        if tx.send(result).is_ok() {
            // 消息仅作唤醒，不经 LPARAM 传递或解引用堆指针。
            unsafe { PostMessageW(hwnd as HWND, WM_APP_DATA, 0, 0); }
        }
    });
}

fn fetch_weather(cfg: &config::Config, city: Option<String>) -> FetchResult {
    let (name, lat, lon) = if let Some(name) = city {
        weather::geocode(&name).map_err(|e| format!("未找到该城市：{e}"))?
    } else if cfg.has_loc {
        (cfg.city.clone(), cfg.lat, cfg.lon)
    } else {
        let (name, lat, lon) = weather::locate_by_ip().map_err(|e| format!("定位失败：{e}"))?;
        (weather::localize_name(&name, lat, lon).unwrap_or(name), lat, lon)
    };
    weather::fetch(lat, lon, &name, cfg.fahrenheit).map_err(|e| format!("天气获取失败：{e}"))
}

unsafe fn receive_weather(hwnd: HWND) {
    let Some(result) = with_app(|a| a.rx.try_recv().ok()) else { return };
    if !with_app(|a| a.requests.finish()) {
        spawn_fetch();
        return;
    }
    let delay = match result {
        Ok(wx) => {
            let icon = code_to_icon(wx.current.code, wx.current.is_day);
            let updated = now_label();
            let cfg = with_app(|a| {
                a.cfg.city = wx.city.clone();
                a.cfg.lat = wx.lat;
                a.cfg.lon = wx.lon;
                a.cfg.has_loc = true;
                a.weather = Some(wx);
                a.updated = updated;
                a.stale = false;
                a.status.clear();
                a.cfg.clone()
            });
            config::save(&cfg);
            tray_update_icon(icon);
            20 * 60_000
        }
        Err(e) => {
            dbg(&e);
            with_app(|a| {
                a.stale = true;
                a.status = e;
            });
            120_000
        }
    };
    SetTimer(hwnd, IDT_FETCH, delay, std::ptr::null_mut());
    redraw();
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

type DwmGetWindowAttributeFn = unsafe extern "system" fn(HWND, DWORD, *mut std::ffi::c_void, DWORD) -> LONG;
static mut DWM_GET_WINDOW_ATTRIBUTE: Option<DwmGetWindowAttributeFn> = None;

/// dwmapi.dll 动态加载（本机 MinGW 缺 libdwmapi.a，不能静态链接）
unsafe fn load_dwm() {
    if matches!(DWM_GET_WINDOW_ATTRIBUTE, Some(_)) {
        return;
    }
    let name = w("dwmapi.dll");
    let h = LoadLibraryW(name.as_ptr());
    if h.is_null() {
        dbg("dwmapi.dll 加载失败，cloaked 检测降级");
        return;
    }
    let p = GetProcAddress(h, b"DwmGetWindowAttribute\0".as_ptr());
    if !p.is_null() {
        DWM_GET_WINDOW_ATTRIBUTE = Some(std::mem::transmute::<*mut std::ffi::c_void, DwmGetWindowAttributeFn>(p));
    }
}

/// 窗口是否被 DWM 隐藏（UWP 挂起窗口、虚拟桌面外的窗口等）：API 仍报可见，但根本不渲染
unsafe fn is_cloaked(hwnd: HWND) -> bool {
    load_dwm();
    match DWM_GET_WINDOW_ATTRIBUTE {
        Some(f) => {
            let mut v: DWORD = 0;
            let hr = f(hwnd, DWMWA_CLOAKED, &mut v as *mut DWORD as *mut std::ffi::c_void, std::mem::size_of::<DWORD>() as DWORD);
            hr == 0 && v != 0
        }
        None => false,
    }
}

unsafe fn is_empty_rect(hwnd: HWND) -> bool {
    let mut r: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut r) == 0 {
        return true;
    }
    r.right - r.left <= 0 || r.bottom - r.top <= 0
}

/// 只收集「真正会盖住桌面」的窗口：可见、未最小化、未被 DWM 隐藏、有面积。
/// 最小化 / cloaked / 零尺寸窗口虽然 IsWindowVisible 为真，但不会遮挡任何东西，
/// 若把它们算进 Z 序会打断桌面层判定，导致小组件被压到壁纸下面。
unsafe extern "system" fn scan_z(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let s = &mut *(lparam as *mut ZScan);
    if hwnd == s.self_hwnd || IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    if IsIconic(hwnd) != 0 || is_cloaked(hwnd) || is_empty_rect(hwnd) {
        return 1;
    }
    s.list.push(hwnd);
    1
}

unsafe fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as INT);
    if n <= 0 {
        "?".to_string()
    } else {
        String::from_utf16_lossy(&buf[..n as usize])
    }
}

struct ZDump {
    lines: Vec<String>,
}

/// 诊断用：把当前所有可见顶层窗口按 Z 序（自顶向下）连同标志位写到文件
unsafe extern "system" fn dump_z_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let d = &mut *(lparam as *mut ZDump);
    if IsWindowVisible(hwnd) == 0 {
        return 1;
    }
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(hwnd, &mut r);
    let cls = class_of(hwnd);
    d.lines.push(format!(
        "{}\t{}\t{}x{}+{}+{}\ticonic={}\tcloaked={}\tempty={}\tdesktop={}",
        hwnd as isize,
        cls,
        r.right - r.left,
        r.bottom - r.top,
        r.left,
        r.top,
        IsIconic(hwnd) != 0,
        is_cloaked(hwnd),
        is_empty_rect(hwnd),
        is_desktop_class(&cls)
    ));
    1
}

/// 覆盖层类名：全屏但视觉透明/点击穿透，不真正遮挡组件。
///
/// `CEF-OSC-WIDGET`（NVIDIA GeForce Overlay）实测 rect 覆盖整个屏幕，
/// 若按矩形相交判定会永远认为「组件被盖住」，导致置顶永远不生效。
fn is_overlay_class(cls: &str) -> bool {
    matches!(
        cls,
        "CEF-OSC-WIDGET" // NVIDIA GeForce Overlay / ShadowPlay
    )
}

/// 找出所有**真正盖住组件**的应用窗口，按 Z 序自顶向下返回。
///
/// 判定必须看矩形是否相交：任务栏 Shell_TrayWnd、
/// 截图/同步工具的 15x15 占位窗口等虽然常驻在 Z 序上方，但根本不覆盖组件区域。
///
/// **必须扫整个 Z 序而不是只扫自己上方**：置顶后组件排在所有窗口之上，
/// 新打开的应用窗口会落在组件**下方**，只看上方会漏判，
/// 表现为「置顶后组件反过来盖住新开的窗口」。
///
/// 不用 `WindowFromPoint`：逐像素透明的分层窗口命中测试不可靠（会穿透到 Progman）。
unsafe fn covering_windows(self_hwnd: HWND) -> Vec<HWND> {
    let (ax0, ay0, w, h) = geometry();
    let (ax1, ay1) = (ax0 + w, ay0 + h);

    let mut scan = ZScan { self_hwnd, list: Vec::with_capacity(96) };
    EnumWindows(Some(scan_z), &mut scan as *mut ZScan as LPARAM);

    let mut out = Vec::new();
    for cur in scan.list {
        let c = class_of(cur);
        if is_desktop_class(&c) || is_overlay_class(&c) {
            continue;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(cur, &mut r) != 0
            && r.left < ax1 && r.right > ax0 && r.top < ay1 && r.bottom > ay0
        {
            out.push(cur);
        }
    }
    out
}

/// 桌面露出时临时置顶，存在遮挡时降到最下方的遮挡应用之后。
/// 连续三次检测一致才切换，避免 Win+D 动画期间反复跳动。
/// 每四次检查重申位置，只提交缓存，不重新排版或预乘像素。
unsafe fn apply_show_desktop_layer(self_hwnd: HWND, initial: bool) {
    let covers = covering_windows(self_hwnd);
    let covered = !covers.is_empty();
    let want_top = !covered;
    LAYER_TICK = LAYER_TICK.wrapping_add(1);

    if initial {
        TOPMOST_ON = want_top;
    } else if want_top == TOPMOST_ON {
        LAYER_STREAK = 0;
        // 状态已对：低频重申，防别的窗口把组件挤下去
        if LAYER_TICK % 4 != 0 {
            return;
        }
    } else {
        LAYER_STREAK = LAYER_STREAK.saturating_add(1);
        if LAYER_STREAK < 3 {
            return; // 瞬态，等它稳定
        }
        LAYER_STREAK = 0;
        TOPMOST_ON = want_top;
        dbg(&format!(
            "layer -> {} (covers={})",
            if want_top { "TOPMOST" } else { "BELOW_APPS" },
            covers.len()
        ));
    }

    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    if TOPMOST_ON {
        SetWindowPos(self_hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
    } else if let Some(&lowest) = covers.last() {
        // hWndInsertAfter 位于组件上方。不能传入桌面窗口，否则组件会落到壁纸下。
        if GetWindowLongPtrW(self_hwnd, -20) as DWORD & WS_EX_TOPMOST != 0 {
            SetWindowPos(self_hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);
        }
        if GetWindowLongPtrW(lowest, -20) as DWORD & WS_EX_TOPMOST == 0 {
            SetWindowPos(self_hwnd, lowest, 0, 0, 0, 0, flags);
        } else {
            SetWindowPos(self_hwnd, NULL, 0, 0, 0, 0, flags);
        }
    }
    present_cached();
}

unsafe fn self_check(hwnd: HWND, verbose: bool) {
    if IsIconic(hwnd) != 0 {
        ShowWindow(hwnd, SW_SHOWNORMAL);
    } else if IsWindowVisible(hwnd) == 0 {
        ShowWindow(hwnd, SW_SHOW);
    }

    apply_show_desktop_layer(hwnd, false);

    if verbose {
        let key = (TOPMOST_ON as u32) | ((IsWindowVisible(hwnd) == 0) as u32) << 1;
        if key != LAST_STATE_KEY {
            LAST_STATE_KEY = key;
            dbg(&format!("state topmost={} visible={}", key & 1, key & 2 == 0));
        }
        if let Ok(dir) = std::env::var("WEATHER_WIDGET_SHOTS") {
            let (x, y, w, h) = geometry();
            let n = SHOT_N;
            SHOT_N = n.wrapping_add(1);
            let path = format!("{dir}\\tick{:03}.bmp", n % 40);
            if !save_screen_bmp(&path, x, y, w, h) {
                dbg(&format!("shot failed {path}"));
            }
        }
    }
}

/// WinEvent 回调：前台切换 / 窗口显示隐藏 / Z 序重排时，立刻重新贴回桌面层。
/// 回调里不直接调 SetWindowPos（会重入），改为给自己投一条消息。
unsafe extern "system" fn win_event_proc(_hook: HWND, _event: DWORD, _hwnd: HWND, _obj: LONG, _child: LONG, _thread: DWORD, _time: DWORD) {
    let hwnd = APP.with_borrow(|slot| slot.as_ref().map(|a| a.hwnd));
    if let Some(hwnd) = hwnd {
        PostMessageW(hwnd, WM_APP_Z, 0, 0);
    }
}

unsafe fn install_win_event_hook() {
    WIN_EVENT_HOOK = SetWinEventHook(
        EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_FOREGROUND,
        NULL,
        Some(win_event_proc),
        0,
        0,
        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
    );
    if WIN_EVENT_HOOK.is_null() {
        dbg("SetWinEventHook(FOREGROUND) 失败");
    }
    OBJECT_HOOK = SetWinEventHook(
        EVENT_OBJECT_SHOW,
        EVENT_OBJECT_REORDER,
        NULL,
        Some(win_event_proc),
        0,
        0,
        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
    );
    if OBJECT_HOOK.is_null() {
        dbg("SetWinEventHook(SHOW..REORDER) 失败");
    }
}

/// 启动/改分辨率后：把窗口整个夹回所在显示器的工作区，避免一半在屏外
unsafe fn clamp_to_screen(save_always: bool) {
    let (x, y, w, h) = geometry();
    let pt = POINT { x: x.saturating_add(w / 2), y: y.saturating_add(h / 2) };
    let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as DWORD;
    if GetMonitorInfoW(mon, &mut mi) == 0 {
        if save_always {
            save_geometry();
        }
        return;
    }
    let r = mi.rcWork;
    let max_x = (r.right - w).max(r.left);
    let max_y = (r.bottom - h).max(r.top);
    let nx = x.clamp(r.left, max_x);
    let ny = y.clamp(r.top, max_y);
    if nx != x || ny != y || save_always {
        with_app(|a| {
            a.x = nx;
            a.y = ny;
        });
        save_geometry();
    }
}

fn save_geometry() {
    let cfg = with_app(|a| {
        a.cfg.x = a.x;
        a.cfg.y = a.y;
        a.cfg.has_pos = true;
        a.cfg.clone()
    });
    config::save(&cfg);
}

unsafe fn snap_to_edges(hwnd: HWND) {
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as DWORD;
    if GetMonitorInfoW(mon, &mut mi) != 0 {
        with_app(|a| {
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
        });
    }
}

unsafe fn handle_cmd(id: usize) {
    match id {
        IDM_REFRESH => spawn_fetch(),
        IDM_ORIGINAL_SIZE => {
            let (hwnd, dpi) = with_app(|a| (a.hwnd, a.dpi));
            if resize(hwnd, dpi, 100, None) {
                clamp_to_screen(true);
                resample_bg();
                redraw();
            }
        }
        IDM_CITY => open_city_dialog(),
        IDM_UNIT => {
            let cfg = with_app(|a| {
                a.cfg.fahrenheit = !a.cfg.fahrenheit;
                a.cfg.clone()
            });
            config::save(&cfg);
            request_weather(None, true);
        }
        IDM_AUTOSTART => {
            let on = !autostart::is_enabled();
            let ok = autostart::set_enabled(on);
            dbg(&format!("autostart -> {} ok={}", on, ok));
            let status = if !ok {
                "设置开机自启失败".to_string()
            } else if on {
                "已开启开机自启".to_string()
            } else {
                "已关闭开机自启".to_string()
            };
            with_app(|a| a.status = status);
            redraw();
        }
        IDM_EXIT => {
            DestroyWindow(with_app(|a| a.hwnd));
        }
        _ => {}
    }
}

unsafe fn show_menu() {
    let (hwnd, fahrenheit) = with_app(|a| (a.hwnd, a.cfg.fahrenheit));
    let menu = CreatePopupMenu();
    let t1 = w("立即刷新");
    let t2 = w("切换城市…");
    let t3 = w("使用华氏度");
    let t4 = w("开机自动启动");
    let original = w("恢复原始大小 (100%)");
    let t5 = w("退出");
    AppendMenuW(menu, MF_STRING, IDM_REFRESH, t1.as_ptr());
    AppendMenuW(menu, MF_STRING, IDM_CITY, t2.as_ptr());
    AppendMenuW(menu, MF_STRING, IDM_ORIGINAL_SIZE, original.as_ptr());
    AppendMenuW(
        menu,
        MF_STRING | if fahrenheit { MF_CHECKED } else { MF_UNCHECKED },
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
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, std::ptr::null());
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
    let gp = with_app(|a| a.gp.clone());
    let icon = trayicon::make_icon(&gp, Icon::PartlyDay, trayicon::small_icon_size());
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
    let (hwnd, gp) = with_app(|a| (a.hwnd, a.gp.clone()));
    let icon = trayicon::make_icon(&gp, kind, trayicon::small_icon_size());
    if icon.is_null() {
        return;
    }
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as DWORD;
    nid.hWnd = hwnd;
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
                    DLG_RESULT.set(Some(String::from_utf16_lossy(&buf[..len as usize])));
                }
                DestroyWindow(hwnd);
            } else if id == 2 {
                DLG_RESULT.set(None);
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DLG_RESULT.set(None);
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => 0,
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn open_city_dialog() {
    let owner = with_app(|a| a.hwnd);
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
        owner,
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

    DLG_RESULT.set(None);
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
            PostQuitMessage(msg.wParam as i32);
            return;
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
            with_app(|a| a.status = format!("正在查询 {}…", name));
            redraw();
            request_weather(Some(name), true);
        }
    }
}

// 无边框分层窗口的客户区原点就是窗口原点。捕获后坐标可能为负。
fn mouse_point(lparam: LPARAM) -> POINT {
    POINT { x: lparam as i16 as i32, y: (lparam >> 16) as i16 as i32 }
}

fn screen_point(a: &App, p: POINT) -> POINT {
    POINT { x: a.x + p.x, y: a.y + p.y }
}

unsafe fn primary_button_down() -> bool {
    let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
    GetAsyncKeyState(button) < 0
}

unsafe fn begin_drag(hwnd: HWND, offset: POINT, double_click: bool) {
    let drag = with_app(|a| {
        let scale = sizing::scale(a.dpi, a.cfg.zoom);
        if let Some(corner) = Corner::hit(offset, scale) {
            let anchor = corner.opposite(POINT { x: a.x, y: a.y }, scale);
            Some(Drag::Resize {
                corner, start: screen_point(a, offset), anchor, zoom: a.cfg.zoom, dpi: a.dpi,
            })
        } else if double_click {
            None
        } else {
            Some(Drag::Move { offset })
        }
    });
    if let Some(drag) = drag {
        with_app(|a| a.dragging = Some(drag));
        SetCapture(hwnd);
        // 不激活的桌面窗口在光标离开时可能收不到鼠标消息，仅在实际按住期间补采样。
        if primary_button_down() {
            SetTimer(hwnd, IDT_DRAG, 16, std::ptr::null_mut());
        }
    } else {
        spawn_fetch();
    }
}

unsafe fn update_drag(hwnd: HWND, point: POINT) {
    let (drag, now) = with_app(|a| (a.dragging, screen_point(a, point)));
    match drag {
        Some(Drag::Move { offset }) => {
            with_app(|a| {
                a.x = now.x - offset.x;
                a.y = now.y - offset.y;
            });
            present_cached();
        }
        Some(Drag::Resize { corner, start, anchor, zoom, dpi }) => {
            let requested = sizing::drag_zoom(corner, start, now, zoom, dpi);
            let current_dpi = with_app(|a| a.dpi);
            if resize(hwnd, current_dpi, requested, Some((corner, anchor))) {
                redraw();
            }
        }
        None => {}
    }
}

unsafe fn finish_drag(hwnd: HWND, release: bool) {
    // ReleaseCapture 会同步发送 WM_CAPTURECHANGED，先清空状态避免重复处理。
    let Some(drag) = with_app(|a| a.dragging.take()) else { return };
    KillTimer(hwnd, IDT_DRAG);
    if release {
        ReleaseCapture();
    }
    if matches!(drag, Drag::Move { .. }) {
        snap_to_edges(hwnd);
    }
    clamp_to_screen(true);
    resample_bg();
    redraw();
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE,
        WM_WINDOWPOSCHANGING => {
            // 层级完全由 IDT_ZFAST（50ms）统一裁决，这里不再改写 Z 序 ——
            // 旧实现在这里把 hwndInsertAfter 改回「桌面锚点」，而锚点靠扫 Z 序猜，
            // Win+D 期间会算到壁纸层以下，正是「组件偶尔消失」的根因。
            0
        }
        WM_APP_Z => {
            // WinEvent 触发的即时重申；60ms 内合并，避免事件风暴
            let now = GetTickCount();
            if now.wrapping_sub(LAST_Z_TICK) >= 60 {
                LAST_Z_TICK = now;
                self_check(hwnd, false);
            }
            0
        }
        WM_SETCURSOR => {
            let mut p = POINT::default();
            if GetCursorPos(&mut p) != 0 {
                let corner = with_app(|a| {
                    let pos = POINT { x: p.x - a.x, y: p.y - a.y };
                    Corner::hit(pos, sizing::scale(a.dpi, a.cfg.zoom))
                });
                if let Some(c) = corner {
                    let id = if c.left == c.top { IDC_SIZENWSE } else { IDC_SIZENESW };
                    SetCursor(LoadCursorW(NULL, id as LPCWSTR));
                    return 1;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            begin_drag(hwnd, mouse_point(lparam), msg == WM_LBUTTONDBLCLK);
            0
        }
        WM_MOUSEMOVE => {
            if wparam & MK_LBUTTON != 0 {
                update_drag(hwnd, mouse_point(lparam));
            } else {
                finish_drag(hwnd, true);
            }
            0
        }
        WM_LBUTTONUP => {
            update_drag(hwnd, mouse_point(lparam));
            finish_drag(hwnd, true);
            0
        }
        WM_CANCELMODE | WM_CAPTURECHANGED => {
            finish_drag(hwnd, msg == WM_CANCELMODE);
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
            receive_weather(hwnd);
            0
        }
        WM_TIMER => {
            match wparam {
                IDT_DRAG if with_app(|a| a.dragging.is_some()) => {
                    if !primary_button_down() {
                        finish_drag(hwnd, true);
                    } else {
                        let mut p = POINT::default();
                        if GetCursorPos(&mut p) != 0 {
                            let (x, y, w, h) = geometry();
                            let point = POINT { x: p.x - x, y: p.y - y };
                            if !(0..w).contains(&point.x) || !(0..h).contains(&point.y) {
                                update_drag(hwnd, point);
                            }
                        }
                    }
                }
                IDT_SMOKE if with_app(|a| a.smoke) => {
                    if IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && present_cached() {
                        dbg("smoke: message loop ready");
                    } else {
                        dbg("smoke: window or layered bitmap unavailable");
                        std::process::exit(3);
                    }
                    DestroyWindow(hwnd);
                }
                IDT_BG if with_app(|a| a.dragging.is_none()) => {
                    resample_bg();
                    redraw();
                }
                IDT_Z => {
                    receive_weather(hwnd); // 如果工作线程的唤醒消息投递失败，在这里补收。
                    self_check(hwnd, true);
                }
                IDT_ZFAST => apply_show_desktop_layer(hwnd, false),
                IDT_FETCH => spawn_fetch(),
                _ => {}
            }
            0
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_DISPLAYCHANGE => {
            let (dpi, zoom) = with_app(|a| (a.dpi, a.cfg.zoom));
            resize(hwnd, dpi, zoom, None);
            clamp_to_screen(false);
            resample_bg();
            redraw();
            0
        }
        WM_DPICHANGED => {
            let dpi = (wparam & 0xffff) as u32;
            let zoom = with_app(|a| a.cfg.zoom);
            if resize(hwnd, dpi, zoom, None) {
                if with_app(|a| a.dragging.is_none()) {
                    clamp_to_screen(false);
                    resample_bg();
                }
                redraw();
            }
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, IDT_DRAG);
            KillTimer(hwnd, IDT_SMOKE);
            KillTimer(hwnd, IDT_FETCH);
            KillTimer(hwnd, IDT_BG);
            KillTimer(hwnd, IDT_Z);
            KillTimer(hwnd, IDT_ZFAST);
            if !WIN_EVENT_HOOK.is_null() {
                UnhookWinEvent(WIN_EVENT_HOOK);
                WIN_EVENT_HOOK = NULL;
            }
            if !OBJECT_HOOK.is_null() {
                UnhookWinEvent(OBJECT_HOOK);
                OBJECT_HOOK = NULL;
            }
            tray_remove(hwnd);
            drop(with_app(|a| a.canvas.take()));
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
            Some(g) => Rc::new(g),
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

        // 调试：导出当前 Z 序（--dump-z <文件>）
        if args.len() >= 3 && args[1] == "--dump-z" {
            let mut d = ZDump { lines: Vec::new() };
            EnumWindows(Some(dump_z_proc), &mut d as *mut ZDump as LPARAM);
            let _ = std::fs::write(&args[2], d.lines.join("\n"));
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
        let smoke = args.iter().any(|v| v == "--smoke-test");
        if !smoke {
            autostart::sync_path();
        }
        let screen = GetDC(NULL);
        let dpi = GetDeviceCaps(screen, LOGPIXELSX).max(96) as u32;
        ReleaseDC(NULL, screen);
        let scale = sizing::scale(dpi, cfg.zoom);
        let (wpx, hpx) = sizing::size(scale);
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
        if smoke && canvas.is_none() {
            std::process::exit(2);
        }

        let (tx, rx) = mpsc::channel();
        APP.set(Some(App {
            gp: gp.clone(),
            hwnd: NULL,
            canvas: canvas.map(Rc::new),
            frost: Rc::new(Frost::default()),
            weather: None,
            status: "正在获取天气…".to_string(),
            cfg,
            x,
            y,
            dpi,
            dragging: None,
            updated: String::new(),
            smoke,
            stale: false,
            requests: Requests::default(),
            tx,
            rx,
        }));

        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = w("WeatherWidgetWnd");
        let cls_icon = trayicon::make_icon(&gp, Icon::PartlyDay, GetSystemMetrics(SM_CXICON).clamp(32, 256));
        let cls_icon_sm = trayicon::make_icon(&gp, Icon::PartlyDay, trayicon::small_icon_size());
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as UINT,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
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
        with_app(|a| a.hwnd = hwnd);
        let zoom = with_app(|a| a.cfg.zoom);
        resize(hwnd, GetDpiForWindow(hwnd), zoom, None);
        clamp_to_screen(false);

        SetTimer(hwnd, IDT_BG, 60_000, std::ptr::null_mut());
        SetTimer(hwnd, IDT_Z, 1_000, std::ptr::null_mut());
        SetTimer(hwnd, IDT_ZFAST, 50, std::ptr::null_mut());
        SetTimer(hwnd, IDT_FETCH, 20 * 60_000, std::ptr::null_mut());

        tray_add(hwnd);
        install_win_event_hook();
        ShowWindow(hwnd, SW_SHOW);
        apply_show_desktop_layer(hwnd, true);
        resample_bg();
        redraw();
        if smoke {
            // 使用真实窗口、托盘和定时器，跳过 IP 定位及自启动路径同步。
            SetTimer(hwnd, IDT_SMOKE, 10_000, std::ptr::null_mut());
        } else {
            spawn_fetch();
        }

        // 调试：启动后把自己最小化，验证自检能还原（--selftest-minimize）
        if args.iter().any(|v| v == "--selftest-minimize") {
            ShowWindow(hwnd, 6); // SW_MINIMIZE
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, NULL, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(APP.take());
    }
}
