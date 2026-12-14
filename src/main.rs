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
const WM_APP_Z: UINT = WM_APP + 3;

const IDT_SMOKE: usize = 6;
const IDT_CLOCK: usize = 1;
const IDT_FETCH: usize = 2;
const IDT_BG: usize = 3;
const IDT_Z: usize = 4;
const IDT_ZFAST: usize = 5;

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
static mut LAST_ANCHOR: HWND = NULL;
static mut LAST_Z_TICK: DWORD = 0;
static mut WIN_EVENT_HOOK: HANDLE = NULL;
static mut FORCE_ABOVE: HWND = NULL;
static mut TOPMOST_ON: bool = false;
/// 期望层级与当前层级不一致时，连续多少个 tick 才真正切换（防 Win+D 动画瞬态）
static mut LAYER_STREAK: u32 = 0;
/// 层级重申计数器：即使状态没变，也每隔若干 tick 重新摆一次位置（自愈）
static mut LAYER_TICK: u32 = 0;
static mut LAST_COVER: HWND = NULL;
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

/// 诊断：覆盖者窗口的细节（矩形 / 样式 / 是否分层透明 / 是否 cloaked）
unsafe fn describe(h: HWND) -> String {
    if h.is_null() {
        return "-".to_string();
    }
    let mut r: RECT = std::mem::zeroed();
    GetWindowRect(h, &mut r);
    let ex = GetWindowLongPtrW(h, -20) as DWORD; // GWL_EXSTYLE
    format!(
        "{} hwnd={:?} rect={}x{}+{}+{} ex=0x{:x} layered={} transparent={} cloaked={}",
        class_of(h),
        h,
        r.right - r.left,
        r.bottom - r.top,
        r.left,
        r.top,
        ex,
        ex & WS_EX_LAYERED != 0,
        ex & WS_EX_TRANSPARENT != 0,
        is_cloaked(h)
    )
}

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
        draw_widget(&a.gp, c, &a.theme, a.weather.as_ref(), &a.status, a.scale, &label, &a.stats.rows, &a.stats.row_sd);
        c.present(a.hwnd, a.x, a.y);
    }
}

unsafe fn resample_bg() {
    let a = app();
    let (w, h) = size_px(a);
    // a.x / a.y 与 w / h 同为物理像素（进程是 Per-Monitor-Aware-V2，
    // GetCursorPos / GetWindowRect / SM_CXSCREEN 都返回物理值），无需再乘缩放。
    let st = sample(&a.gp, a.x, a.y, w, h);
    a.stats = st;
    a.theme = build_theme(&st);
    let rs: Vec<String> = st.rows.iter().map(|v| format!("{:.3}", v)).collect();
    let sds: Vec<String> = st.row_sd.iter().map(|v| format!("{:.3}", v)).collect();
    dbg(&format!("rows[{}] at {},{} {}x{}", rs.join(" "), a.x, a.y, w, h));
    dbg(&format!("sd  [{}]", sds.join(" ")));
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

type DwmGetWindowAttributeFn = unsafe extern "system" fn(HWND, DWORD, *mut std::ffi::c_void, DWORD) -> LONG;
static mut DWM_GET_WINDOW_ATTRIBUTE: Option<DwmGetWindowAttributeFn> = None;

/// dwmapi.dll 动态加载（本机 MinGW 缺 libdwmapi.a，不能静态链接）
unsafe fn load_dwm() {
    if DWM_GET_WINDOW_ATTRIBUTE.is_some() {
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

/// 桌面层锚点：找出 Z 序最底端那一段「全是桌面层窗口」里最高的一个。
///
/// 做法：先找到**最低的非桌面窗口**（Z 序最靠下的应用/Shell 窗口），
/// 它以下的所有窗口必然都是桌面层 —— 取其中最高者作锚点，小组件插在它正上方：
/// 盖过壁纸/图标/背板，同时必然低于任何应用窗口。
/// 直接定位 Progman（桌面根窗口）。用它兜底：见 `desktop_anchor` 的说明。
unsafe fn progman_hwnd() -> HWND {
    let cls = w("Progman");
    FindWindowExW(NULL, NULL, cls.as_ptr(), std::ptr::null())
}

unsafe fn desktop_anchor(self_hwnd: HWND) -> HWND {
    let mut scan = ZScan { self_hwnd, list: Vec::with_capacity(64) };
    EnumWindows(Some(scan_z), &mut scan as *mut ZScan as LPARAM);

    // EnumWindows 自顶向下；list[0] 最靠上
    let list = &scan.list;
    let mut split = 0usize; // 最低非桌面窗口的下一个下标；0 表示没有任何非桌面窗口
    for (i, h) in list.iter().enumerate().rev() {
        let mut buf = [0u16; 64];
        let n = GetClassNameW(*h, buf.as_mut_ptr(), buf.len() as INT);
        if n <= 0 || !is_desktop_class(&String::from_utf16_lossy(&buf[..n as usize])) {
            split = i + 1;
            break;
        }
    }
    let mut anchor = if split < list.len() { list[split] } else { NULL };

    if anchor.is_null() {
        // 兜底：Z 序最底端压着非桌面窗口（搜狗输入法 SoPY_Status、NVIDIA 覆盖层等）时，
        // 上面的算法会得出 split==len → anchor=NULL，于是「显示桌面」后组件再也抬不回来。
        // 直接贴到 Progman 正上方：Progman 之下是壁纸，之上是所有应用窗口，
        // 组件夹在中间既不被壁纸吃掉、也不会盖住任何应用。
        let p = progman_hwnd();
        if !p.is_null() && p != self_hwnd {
            anchor = p;
        }
    }

    unsafe {
        if anchor != LAST_ANCHOR {
            LAST_ANCHOR = anchor;
            let tail: Vec<String> = list.iter().rev().take(10).map(|h| class_of(*h)).collect();
            dbg(&format!(
                "anchor={:?} split={}/{} bottom→up: {}",
                anchor,
                split,
                list.len(),
                tail.join(" | ")
            ));
        }
    }
    anchor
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

/// 贴在桌面层：浮在壁纸/图标之上、任何应用窗口之下。
/// 桌面露出时可见；有窗口压上来就被盖住 —— 只在纯桌面可见。
unsafe fn root_of(h: HWND) -> HWND {
    let r = GetAncestor(h, GA_ROOT);
    if r.is_null() {
        h
    } else {
        r
    }
}

/// 谁盖住了小组件：在中心与两个角做命中测试，返回覆盖者的顶层窗口；都没被盖则返回 NULL
unsafe fn covered_by(self_hwnd: HWND) -> HWND {
    let a = app();
    let (w, h) = size_px(a);
    let pts = [(a.x + w / 2, a.y + h / 2), (a.x + 12, a.y + 12), (a.x + w - 12, a.y + h - 12)];
    for (px, py) in pts {
        let hit = WindowFromPoint(POINT { x: px, y: py });
        if hit.is_null() {
            continue;
        }
        let root = root_of(hit);
        if root != self_hwnd {
            return root;
        }
    }
    NULL
}

unsafe fn apply_desktop_layer() {
    let a = app();
    if TOPMOST_ON {
        // 已置顶（桌面露出）时不要动 Z 序，否则会把组件从置顶位置拉回 Progman 之下，
        // 表现为「显示桌面后组件闪一下又消失」。
        return;
    }
    let anchor = if !FORCE_ABOVE.is_null() { FORCE_ABOVE } else { desktop_anchor(a.hwnd) };
    if anchor.is_null() {
        // 找不到安全锚点时**保持现状**。此前退回 HWND_BOTTOM 会把窗口压到壁纸层以下，
        // 结果就是「点一下桌面组件就不见了」。
        return;
    }
    SetWindowPos(a.hwnd, anchor, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
}

struct RawZ {
    list: Vec<HWND>,
}

/// 原始 Z 序（含隐藏 / 最小化 / cloaked），用于精确定位自己与桌面层的相对位置
unsafe extern "system" fn scan_raw(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let s = &mut *(lparam as *mut RawZ);
    s.list.push(hwnd);
    1
}

unsafe fn z_index(list: &[HWND], h: HWND) -> Option<usize> {
    list.iter().position(|x| *x == h)
}

/// 精确自检：直接在原始 Z 序里看「自己上方是否压着桌面类窗口」。
/// 返回（是否被桌面层压住, 状态文本, 压住自己的那个桌面窗口）
///
/// 注意：`WindowFromPoint` 对逐像素透明的分层窗口不可靠 —— 实测组件明明画在 Progman 之上、
/// 截图也可见，命中测试却返回 Progman。判定一律用 Z 序，不用命中测试。
unsafe fn z_self_check() -> (bool, String, HWND) {
    let a = app();
    let mut raw = RawZ { list: Vec::with_capacity(96) };
    EnumWindows(Some(scan_raw), &mut raw as *mut RawZ as LPARAM);

    let anchor = desktop_anchor(a.hwnd);
    let self_idx = z_index(&raw.list, a.hwnd);
    let anchor_idx = if anchor.is_null() { None } else { z_index(&raw.list, anchor) };

    let mut above: HWND = NULL;
    if let Some(si) = self_idx {
        for h in raw.list.iter().take(si) {
            if IsWindowVisible(*h) != 0
                && IsIconic(*h) == 0
                && !is_cloaked(*h)
                && !is_empty_rect(*h)
                && is_desktop_class(&class_of(*h))
            {
                above = *h;
                break;
            }
        }
    }

    let status = format!(
        "self_idx={:?}/{} anchor={:?}({:?}) above_desktop={} visible={} iconic={} cloaked={}",
        self_idx,
        raw.list.len(),
        anchor,
        anchor_idx,
        if above.is_null() { "-".to_string() } else { class_of(above) },
        IsWindowVisible(a.hwnd) != 0,
        IsIconic(a.hwnd) != 0,
        is_cloaked(a.hwnd)
    );
    (!above.is_null(), status, above)
}

/// 自检 + 自愈（每秒一次；WinEvent 触发时也会调，但不做日志/截图）
/// 1. 自己被最小化 / 隐藏 → 立即还原。
///    「返回桌面」会把所有顶层窗口最小化，组件是 WS_EX_TOOLWINDOW（无任务栏按钮），被最小化后
///    用户没有任何手段还原它 —— 这正是「点返回桌面后组件消失」的最可能原因。
/// 2. 被桌面层（壁纸/图标层）盖住 → 直接插到那个窗口上方。
/// 3. 每次重推分层内容，防 DWM 在层级变动后丢画面。
/// 高频自愈：从自己往上看，若紧邻上方是桌面类窗口（被桌面层压住），
/// 就插到「这一段连续桌面窗口里最高的那个」之上 —— 仍然低于其上方的任何应用窗口。
///
/// 「返回桌面」会让资源管理器把 Progman 抬到最上面并持续维持，单次 SetWindowPos 会被立刻压回去，
/// 所以必须高频重申（50ms）。
///
/// 注意 guard 上限：本机 Z 序里有 500+ 个窗口（输入法 / 截图工具等大量不可见窗口），
/// 组件与 Progman 之间可能隔着 200+ 个窗口。原先 64 步的上限会在走到 Progman 之前就放弃，
/// 表现为「点显示桌面后组件消失、手动最小化才出现」。这里放到 2048 并在找到桌面层后立即停止。
unsafe fn raise_above_desktop(self_hwnd: HWND) -> bool {
    if TOPMOST_ON {
        return false; // 已置顶，无需再抬
    }
    let mut top: HWND = NULL;
    let mut h = GetWindow(self_hwnd, GW_HWNDPREV);
    let mut guard = 0;
    while !h.is_null() && guard < 2048 {
        guard += 1;
        let blocks = IsWindowVisible(h) != 0 && IsIconic(h) == 0 && !is_cloaked(h) && !is_empty_rect(h);
        if blocks {
            if is_desktop_class(&class_of(h)) {
                top = h;
            } else {
                break; // 上方是真正的应用窗口：停在它下面
            }
        }
        h = GetWindow(h, GW_HWNDPREV);
    }
    if top.is_null() {
        return false;
    }
    FORCE_ABOVE = top;
    SetWindowPos(self_hwnd, top, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    true
}

/// 自己上方是否存在「会遮挡」的桌面层窗口（Progman / WorkerW 等）。
///
/// 「显示桌面」（Win+D / 点右下角）会把 Progman 从 Z 序底端直接抬到很靠上的位置，
/// 中间隔着几百个不可见窗口，且中间可能夹着全屏透明覆盖层（如 NVIDIA CEF-OSC-WIDGET）。
/// 这时 `raise_above_desktop` 会在第一个非桌面覆盖层处 break 而放弃，
/// 必须改走「桌面锚点」路径：直接插到 Progman 正上方 —— 仍然低于其上方的所有应用窗口。
unsafe fn desktop_above(self_hwnd: HWND) -> bool {
    let a = app();
    let (w, h) = size_px(a);
    let (ax0, ay0, ax1, ay1) = (a.x, a.y, a.x + w, a.y + h);
    let mut cur = GetWindow(self_hwnd, GW_HWNDPREV);
    let mut guard = 0;
    while !cur.is_null() && guard < 2048 {
        guard += 1;
        if IsWindowVisible(cur) != 0
            && IsIconic(cur) == 0
            && !is_cloaked(cur)
            && !is_empty_rect(cur)
            && is_desktop_class(&class_of(cur))
        {
            let mut r: RECT = std::mem::zeroed();
            if GetWindowRect(cur, &mut r) != 0 {
                if r.left < ax1 && r.right > ax0 && r.top < ay1 && r.bottom > ay0 {
                    return true;
                }
            }
        }
        cur = GetWindow(cur, GW_HWNDPREV);
    }
    false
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
    let a = app();
    let (w, h) = size_px(a);
    let (ax0, ay0, ax1, ay1) = (a.x, a.y, a.x + w, a.y + h);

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

unsafe fn app_covers_self(self_hwnd: HWND) -> bool {
    !covering_windows(self_hwnd).is_empty()
}

/// 层级策略（每 50ms 跑一次，**幂等 + 自愈**）。
///
/// 旧实现靠扫描 Z 序猜「桌面锚点」来摆位置，Win+D 期间 Explorer 会把 Progman 抬到顶，
/// 锚点会算到壁纸层以下 —— 这就是「连续几次 Win+D 后组件偶尔消失」的根因。
/// 同时旧实现只在状态翻转时动作一次，一旦摆错就再也没有人纠正。
///
/// 新策略完全确定，不依赖锚点猜测：
/// - 没有任何应用窗口盖住组件 → **置顶**（必然可见，盖过被抬起的 Progman）。
/// - 有应用窗口盖住 → 取消置顶，并把自己插到**最底下那个遮挡窗口的正下方**
///   （必然被所有应用盖住，但一定在壁纸之上，不会消失）。
///
/// 加迟滞：期望状态与当前状态不一致时要连续 3 个 tick（150ms）才切换，
/// 过滤 Win+D 最小化/恢复动画期间的瞬态误判。
/// 加自愈：即使状态没变，每 4 个 tick（200ms）也重新摆一次位置。
unsafe fn apply_show_desktop_layer(self_hwnd: HWND) {
    let covers = covering_windows(self_hwnd);
    let covered = !covers.is_empty();
    let want_top = !covered;
    LAYER_TICK = LAYER_TICK.wrapping_add(1);

    if want_top == TOPMOST_ON {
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

    if TOPMOST_ON {
        SetWindowPos(self_hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    } else {
        // 插到最底下那个遮挡窗口的正下方：必然被所有应用盖住，且一定在壁纸之上
        if let Some(&lowest) = covers.last() {
            FORCE_ABOVE = NULL;
            SetWindowPos(self_hwnd, lowest, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    // 分层窗口在 Z 序变动后内容会丢失，必须立刻重推画面
    redraw();
}

/// 从自己往下看：在遇到桌面层之前是否先撞见应用窗口 —— 是则说明自己跑到应用上面去了，需要降回去
unsafe fn app_below_before_desktop(self_hwnd: HWND) -> bool {
    let mut h = GetWindow(self_hwnd, GW_HWNDNEXT);
    let mut guard = 0;
    while !h.is_null() && guard < 256 {
        guard += 1;
        let blocks = IsWindowVisible(h) != 0 && IsIconic(h) == 0 && !is_cloaked(h) && !is_empty_rect(h);
        if blocks {
            return !is_desktop_class(&class_of(h));
        }
        h = GetWindow(h, GW_HWNDNEXT);
    }
    false
}

unsafe fn self_check(verbose: bool) {
    let a = app();
    if IsIconic(a.hwnd) != 0 {
        dbg("self ICONIC（被最小化）-> SW_SHOWNORMAL");
        ShowWindow(a.hwnd, SW_SHOWNORMAL);
    } else if IsWindowVisible(a.hwnd) == 0 {
        dbg("self HIDDEN -> SW_SHOW");
        ShowWindow(a.hwnd, SW_SHOW);
    }

    apply_show_desktop_layer(a.hwnd);

    if verbose {
        // 只在状态变化时写日志，避免每秒刷一行
        let key = (TOPMOST_ON as u32) | ((IsWindowVisible(a.hwnd) == 0) as u32) << 1;
        if key != LAST_STATE_KEY {
            LAST_STATE_KEY = key;
            let (_, status, _) = z_self_check();
            dbg(&format!("state {status} topmost={TOPMOST_ON}"));
        }

        // 诊断：每 tick 截图（环形覆盖，保留最近 40 张）
        if let Ok(dir) = std::env::var("WEATHER_WIDGET_SHOTS") {
            let (w, h) = size_px(a);
            let n = SHOT_N;
            SHOT_N += 1;
            let path = format!("{dir}\\tick{:03}.bmp", n % 40);
            let ok = save_screen_bmp(&path, a.x, a.y, w, h);
            if !ok {
                dbg(&format!("  shot failed {path}"));
            }
        }
    }
    redraw();
}

/// WinEvent 回调：前台切换 / 窗口显示隐藏 / Z 序重排时，立刻重新贴回桌面层。
/// 回调里不直接调 SetWindowPos（会重入），改为给自己投一条消息。
unsafe extern "system" fn win_event_proc(_hook: HWND, _event: DWORD, _hwnd: HWND, _obj: LONG, _child: LONG, _thread: DWORD, _time: DWORD) {
    let a = APP;
    if a.is_null() {
        return;
    }
    PostMessageW((*a).hwnd, WM_APP_Z, 0, 0);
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
    let h2 = SetWinEventHook(
        EVENT_OBJECT_SHOW,
        EVENT_OBJECT_REORDER,
        NULL,
        Some(win_event_proc),
        0,
        0,
        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
    );
    if h2.is_null() {
        dbg("SetWinEventHook(SHOW..REORDER) 失败");
    }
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
                self_check(false);
            }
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
                IDT_SMOKE => {
                    dbg("smoke: message loop ready");
                    DestroyWindow(hwnd);
                }
                IDT_CLOCK => redraw(),
                IDT_BG => {
                    resample_bg();
                    redraw();
                }
                IDT_Z => self_check(true),
                IDT_ZFAST => {
                    // 50ms 高频：层级唯一裁决点（幂等 + 迟滞 + 自愈，见 apply_show_desktop_layer）
                    let a = app();
                    apply_show_desktop_layer(a.hwnd);
                    // 分层窗口（UpdateLayeredWindow）在 DWM 合成变化后可能丢内容，
                    // 50ms 重推一次成本可接受，换来「任何时刻都不空白」。
                    redraw();
                }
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
            KillTimer(hwnd, IDT_ZFAST);
            if !WIN_EVENT_HOOK.is_null() {
                UnhookWinEvent(WIN_EVENT_HOOK);
                WIN_EVENT_HOOK = NULL;
            }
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
        if smoke && canvas.is_none() {
            std::process::exit(2);
        }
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
        SetTimer(hwnd, IDT_Z, 1_000, std::ptr::null_mut());
        SetTimer(hwnd, IDT_ZFAST, 50, std::ptr::null_mut());
        SetTimer(hwnd, IDT_FETCH, 20 * 60_000, std::ptr::null_mut());

        tray_add(hwnd);
        install_win_event_hook();
        ShowWindow(hwnd, SW_SHOW);
        apply_desktop_layer();
        resample_bg();
        dbg(&format!("bg lum={:.3} std={:.3} edge={:.3} ok={}", app().stats.lum, app().stats.std, app().stats.edge, app().stats.ok));
        redraw();
        if smoke {
            // Exercise the real window, tray and timers without geolocation or registry writes.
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
    }
}
