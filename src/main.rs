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

use config::Location;
use ffi::*;
use gdiplus::Gp;
use render::{
    draw_body, draw_chrome, draw_widget, layout_top_bar, transition_params, Backdrop, BarHit,
    Canvas, TopBarLayout, TopBarState,
};
use sizing::{Corner, Drag};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use theme::{sample, Frost};
use weather::{code_to_icon, Icon, Weather};

const WM_APP_DATA: UINT = WM_APP + 1;
const WM_APP_TRAY: UINT = WM_APP + 2;
const WM_APP_Z: UINT = WM_APP + 3;

const IDT_SMOKE: usize = 6;
const IDT_DRAG: usize = 7;
const IDT_ANIM: usize = 8;
const IDT_FETCH: usize = 2;
const IDT_BG: usize = 3;
const IDT_Z: usize = 4;
const IDT_ZFAST: usize = 5;

const IDM_REFRESH: usize = 1001;
const IDM_ADD_CITY: usize = 1002;
const IDM_UNIT: usize = 1003;
const IDM_AUTOSTART: usize = 1004;
const IDM_EXIT: usize = 1005;
const IDM_ORIGINAL_SIZE: usize = 1006;
const IDM_REMOVE_CURRENT: usize = 1007;
const IDM_CITY_BASE: usize = 1100;
const IDM_REMOVE_BASE: usize = 1200;

const DLG_EDIT_ID: usize = 2001;
const ANIM_DURATION_MS: f32 = 220.0;
const CACHE_TTL: Duration = Duration::from_secs(20 * 60);
const NOTICE_TTL: Duration = Duration::from_secs(4);

#[derive(Default, Clone)]
struct CityEntry {
    weather: Option<Weather>,
    updated: String,
    stale: bool,
    status: String,
    fetched_at: Option<Instant>,
}

struct Transition {
    started: Instant,
    duration_ms: f32,
    dir: f32,
    from_pill: Option<(f32, f32)>,
    to_pill: Option<(f32, f32)>,
    from_scroll: f32,
    to_scroll: f32,
    from_body: Vec<u8>,
    to_body: Vec<u8>,
}

impl Transition {
    fn progress(&self) -> f32 {
        (self.started.elapsed().as_secs_f32() * 1000.0 / self.duration_ms).clamp(0.0, 1.0)
    }

    fn current_pill(&self, ease: f32) -> Option<(f32, f32)> {
        match (self.from_pill, self.to_pill) {
            (Some((fx, fw)), Some((tx, tw))) => Some((lerp(fx, tx, ease), lerp(fw, tw, ease))),
            (_, to) => to,
        }
    }

    fn current_scroll(&self, ease: f32) -> f32 {
        lerp(self.from_scroll, self.to_scroll, ease)
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn step_city_index(active: usize, count: usize, delta: i32) -> Option<(usize, f32)> {
    if count <= 1 || delta == 0 {
        return None;
    }
    let next = (active as isize + delta as isize).rem_euclid(count as isize) as usize;
    let dir = if delta > 0 { 1.0 } else { -1.0 };
    Some((next, dir))
}

fn consume_wheel_delta(accum: &mut i32, delta: i32) -> i32 {
    *accum += delta;
    if *accum <= -120 {
        *accum = 0;
        1 // 向下滚 → 下一个城市
    } else if *accum >= 120 {
        *accum = 0;
        -1 // 向上滚 → 上一个城市
    } else {
        0
    }
}

enum FetchMsg {
    Initial {
        gen: u64,
        result: Result<(Location, Weather), String>,
    },
    CityWeather {
        gen: u64,
        loc: Location,
        result: Result<Weather, String>,
    },
    AddedCity {
        gen: u64,
        result: Result<(Location, Weather), String>,
    },
    BatchDone {
        gen: u64,
    },
}

struct App {
    gp: Rc<Gp>,
    hwnd: HWND,
    canvas: Option<Rc<Canvas>>,
    frost: Rc<Frost>,
    backdrop: Option<Rc<Backdrop>>,
    cfg: config::Config,
    entries: Vec<CityEntry>,
    top_bar: TopBarLayout,
    scroll_x: f32,
    hover: Option<BarHit>,
    tracking_mouse: bool,
    wheel_accum: i32,
    transition: Option<Transition>,
    notice: Option<(String, Instant)>,
    global_status: String,
    x: i32,
    y: i32,
    dpi: u32,
    dragging: Option<Drag>,
    smoke: bool,
    fetch_gen: u64,
    batch_active: bool,
    tx: mpsc::Sender<FetchMsg>,
    rx: mpsc::Receiver<FetchMsg>,
}

impl App {
    fn sync_entries(&mut self) {
        self.entries.resize_with(self.cfg.cities.len(), CityEntry::default);
    }

    fn active_entry(&self) -> Option<&CityEntry> {
        self.entries.get(self.cfg.active_city)
    }

    fn active_label(&self) -> String {
        if let Some((msg, at)) = &self.notice {
            if at.elapsed() < NOTICE_TTL {
                return msg.clone();
            }
        }
        let Some(entry) = self.active_entry() else {
            return String::new();
        };
        if entry.stale && entry.weather.is_some() {
            if entry.updated.is_empty() {
                "刷新失败".to_string()
            } else {
                format!("刷新失败 · {}", entry.updated)
            }
        } else {
            entry.updated.clone()
        }
    }

    fn active_status(&self) -> String {
        if let Some(entry) = self.active_entry() {
            if !entry.status.is_empty() {
                return entry.status.clone();
            }
            if let Some(loc) = self.cfg.current() {
                return format!("正在获取 {} 天气…", loc.city);
            }
        }
        self.global_status.clone()
    }

    fn entry_view(&self, index: usize) -> (Option<Weather>, String, String) {
        let label = if index == self.cfg.active_city {
            self.active_label()
        } else if let Some(e) = self.entries.get(index) {
            if e.stale && e.weather.is_some() {
                if e.updated.is_empty() {
                    "刷新失败".to_string()
                } else {
                    format!("刷新失败 · {}", e.updated)
                }
            } else {
                e.updated.clone()
            }
        } else {
            String::new()
        };
        let weather = self.entries.get(index).and_then(|e| e.weather.clone());
        let status = self
            .entries
            .get(index)
            .filter(|e| !e.status.is_empty())
            .map(|e| e.status.clone())
            .unwrap_or_else(|| {
                self.cfg
                    .cities
                    .get(index)
                    .map(|loc| format!("正在获取 {} 天气…", loc.city))
                    .unwrap_or_else(|| self.global_status.clone())
            });
        (weather, status, label)
    }

    fn set_notice(&mut self, msg: impl Into<String>) {
        self.notice = Some((msg.into(), Instant::now()));
    }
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

fn rebuild_backdrop() {
    let (frost, canvas, scale) = with_app(|a| {
        (a.frost.clone(), a.canvas.clone(), sizing::scale(a.dpi, a.cfg.zoom))
    });
    if let Some(c) = canvas {
        let bd = Rc::new(Backdrop::build(&frost, c.w, c.h, scale));
        with_app(|a| a.backdrop = Some(bd));
    }
}

fn relayout_top_bar(snap_scroll: bool) {
    let (gp, canvas, names, active, scale) = with_app(|a| {
        let names: Vec<String> = a.cfg.cities.iter().map(|c| c.city.clone()).collect();
        (a.gp.clone(), a.canvas.clone(), names, a.cfg.active_city, sizing::scale(a.dpi, a.cfg.zoom))
    });
    if let Some(c) = canvas {
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let layout = layout_top_bar(&gp, &c, &refs, scale);
        with_app(|a| {
            let target = layout.target_scroll(active);
            a.top_bar = layout;
            if snap_scroll {
                a.scroll_x = target;
            }
        });
    }
}

/// 把某个城市的主体单独渲染到画布并抓一份直通 ARGB 快照。
fn snapshot_body(weather: Option<&Weather>, status: &str, label: &str) -> Option<Vec<u8>> {
    let (gp, canvas, scale) = with_app(|a| {
        (a.gp.clone(), a.canvas.clone(), sizing::scale(a.dpi, a.cfg.zoom))
    });
    let c = canvas?;
    c.clear(&gp);
    draw_body(&gp, &c, weather, status, scale, label);
    Some(c.snapshot_argb())
}

fn redraw() {
    let is_anim = with_app(|a| a.transition.is_some());
    if is_anim {
        redraw_transition();
        return;
    }
    let (gp, canvas, backdrop, layout, active, scroll_x, hover, weather, status, scale, label) =
        with_app(|a| {
            let weather = a.active_entry().and_then(|e| e.weather.clone());
            let status = a.active_status();
            let label = a.active_label();
            (
                a.gp.clone(),
                a.canvas.clone(),
                a.backdrop.clone(),
                a.top_bar.clone(),
                a.cfg.active_city,
                a.scroll_x,
                a.hover,
                weather,
                status,
                sizing::scale(a.dpi, a.cfg.zoom),
                label,
            )
        });
    if let (Some(c), Some(bd)) = (canvas, backdrop) {
        let bar = TopBarState {
            layout: &layout,
            active,
            pill_span: layout.active_pill_span(active),
            scroll_x,
            hover,
            empty_label: "天气",
        };
        draw_widget(&gp, &c, &bar, weather.as_ref(), &status, scale, &label);
        c.composite_backdrop(&bd);
        present_cached();
    }
}

fn redraw_transition() {
    let frame = with_app(|a| {
        let tr = a.transition.as_ref()?;
        let progress = tr.progress();
        let ease = ease_out_cubic(progress);
        let pill = tr.current_pill(ease);
        let scroll = tr.current_scroll(ease);
        a.scroll_x = scroll;
        let scale = sizing::scale(a.dpi, a.cfg.zoom);
        let (out_dx, in_dx, out_alpha, in_alpha) = transition_params(progress, tr.dir, scale);
        Some((
            a.gp.clone(),
            a.canvas.clone()?,
            a.backdrop.clone()?,
            a.top_bar.clone(),
            a.cfg.active_city,
            pill,
            scroll,
            a.hover,
            tr.from_body.clone(),
            tr.to_body.clone(),
            out_dx,
            in_dx,
            out_alpha,
            in_alpha,
            scale,
        ))
    });
    let Some((
        gp,
        c,
        bd,
        layout,
        active,
        pill,
        scroll_x,
        hover,
        from_body,
        to_body,
        out_dx,
        in_dx,
        out_alpha,
        in_alpha,
        scale,
    )) = frame
    else {
        return;
    };

    c.clear(&gp);
    c.blend_body(&from_body, &to_body, out_dx, in_dx, out_alpha, in_alpha, scale);
    let bar = TopBarState {
        layout: &layout,
        active,
        pill_span: pill,
        scroll_x,
        hover,
        empty_label: "天气",
    };
    draw_chrome(&gp, &c, &bar, scale);
    c.composite_backdrop(&bd);
    present_cached();
}

/// 若正在动画中，抓出当前这一帧混合后的主体像素，支持连续快速切换无缝衔接。
fn capture_current_body() -> Option<(Vec<u8>, Option<(f32, f32)>, f32)> {
    let mid = with_app(|a| {
        let tr = a.transition.as_ref()?;
        let progress = tr.progress();
        let ease = ease_out_cubic(progress);
        let scale = sizing::scale(a.dpi, a.cfg.zoom);
        let (out_dx, in_dx, out_a, in_a) = transition_params(progress, tr.dir, scale);
        Some((
            a.gp.clone(),
            a.canvas.clone()?,
            tr.from_body.clone(),
            tr.to_body.clone(),
            out_dx,
            in_dx,
            out_a,
            in_a,
            tr.current_pill(ease),
            tr.current_scroll(ease),
            scale,
        ))
    });
    if let Some((gp, c, from_b, to_b, out_dx, in_dx, out_a, in_a, pill, scroll, scale)) = mid {
        c.clear(&gp);
        c.blend_body(&from_b, &to_b, out_dx, in_dx, out_a, in_a, scale);
        return Some((c.snapshot_argb(), pill, scroll));
    }

    let (active, pill, scroll, wx, status, label) = with_app(|a| {
        let idx = a.cfg.active_city;
        let (wx, status, label) = a.entry_view(idx);
        (idx, a.top_bar.active_pill_span(idx), a.scroll_x, wx, status, label)
    });
    let _ = active;
    let body = snapshot_body(wx.as_ref(), &status, &label)?;
    Some((body, pill, scroll))
}

unsafe fn start_transition_from(
    hwnd: HWND,
    from_body: Vec<u8>,
    from_pill: Option<(f32, f32)>,
    from_scroll: f32,
    dir: f32,
) {
    let (to_wx, to_status, to_label, to_pill, to_scroll) = with_app(|a| {
        let idx = a.cfg.active_city;
        let (wx, status, label) = a.entry_view(idx);
        (
            wx,
            status,
            label,
            a.top_bar.active_pill_span(idx),
            a.top_bar.target_scroll(idx),
        )
    });
    let Some(to_body) = snapshot_body(to_wx.as_ref(), &to_status, &to_label) else {
        redraw();
        return;
    };
    with_app(|a| {
        a.transition = Some(Transition {
            started: Instant::now(),
            duration_ms: ANIM_DURATION_MS,
            dir,
            from_pill,
            to_pill,
            from_scroll,
            to_scroll,
            from_body,
            to_body,
        });
    });
    SetTimer(hwnd, IDT_ANIM, 16, std::ptr::null_mut());
    redraw_transition();
}

unsafe fn tick_animation(hwnd: HWND) {
    let done = with_app(|a| match &a.transition {
        Some(tr) => tr.progress() >= 1.0,
        None => true,
    });
    if done {
        KillTimer(hwnd, IDT_ANIM);
        with_app(|a| {
            a.transition = None;
            a.scroll_x = a.top_bar.target_scroll(a.cfg.active_city);
        });
        redraw();
    } else {
        redraw_transition();
    }
}

unsafe fn cancel_animation(hwnd: HWND) {
    KillTimer(hwnd, IDT_ANIM);
    with_app(|a| {
        a.transition = None;
        a.scroll_x = a.top_bar.target_scroll(a.cfg.active_city);
    });
}

/// 动画中途若目标城市的新天气刚返回，及时刷新 to_body 让过渡末尾即呈现最新数据。
fn refresh_transition_target() {
    let active = with_app(|a| a.transition.is_some().then_some(a.cfg.active_city));
    let Some(idx) = active else { return };
    let (wx, status, label) = with_app(|a| a.entry_view(idx));
    if let Some(to_body) = snapshot_body(wx.as_ref(), &status, &label) {
        with_app(|a| {
            if let Some(tr) = a.transition.as_mut() {
                tr.to_body = to_body;
            }
        });
    }
}

fn resample_bg() {
    let (x, y, w, h) = geometry();
    let gp = with_app(|a| a.gp.clone());
    let frost = sample(&gp, x, y, w, h);
    with_app(|a| a.frost = Rc::new(frost));
    rebuild_backdrop();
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
    let Some(gp) = with_app(|a| (a.dpi != dpi || a.cfg.zoom != zoom).then(|| a.gp.clone())) else {
        return false;
    };
    let scale = sizing::scale(dpi, zoom);
    let (w, h) = sizing::size(scale);
    let Some(canvas) = Canvas::new(&gp, w, h) else { return false };
    cancel_animation(hwnd);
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
    rebuild_backdrop();
    relayout_top_bar(true);
    true
}

/// 刷新全部已保存城市（优先拉取当前城市，其余城市在后台静默预热缓存）。
fn spawn_refresh_all(force: bool) {
    let job = with_app(|a| {
        if a.batch_active && !force {
            return None;
        }
        a.batch_active = true;
        let gen = a.fetch_gen;
        let active = a.cfg.active_city;
        let mut order = Vec::with_capacity(a.cfg.cities.len());
        if !a.cfg.cities.is_empty() {
            let idx = active.min(a.cfg.cities.len() - 1);
            order.push(a.cfg.cities[idx].clone());
            for i in 0..a.cfg.cities.len() {
                if i != idx {
                    order.push(a.cfg.cities[i].clone());
                }
            }
        }
        Some((a.hwnd as isize, a.tx.clone(), gen, a.cfg.fahrenheit, order))
    });
    let Some((hwnd, tx, gen, fahrenheit, order)) = job else { return };

    std::thread::spawn(move || {
        if order.is_empty() {
            let result = (|| {
                let (name, lat, lon) = weather::locate_by_ip().map_err(|e| format!("定位失败：{e}"))?;
                let city = weather::localize_name(&name, lat, lon).unwrap_or(name);
                let wx = weather::fetch(lat, lon, fahrenheit)
                    .map_err(|e| format!("天气获取失败：{e}"))?;
                Ok((Location { city, lat, lon }, wx))
            })();
            let _ = tx.send(FetchMsg::Initial { gen, result });
            let _ = tx.send(FetchMsg::BatchDone { gen });
            unsafe { PostMessageW(hwnd as HWND, WM_APP_DATA, 0, 0); }
            return;
        }

        for loc in order {
            let result = weather::fetch(loc.lat, loc.lon, fahrenheit)
                .map_err(|e| format!("天气获取失败：{e}"));
            let _ = tx.send(FetchMsg::CityWeather { gen, loc, result });
            unsafe { PostMessageW(hwnd as HWND, WM_APP_DATA, 0, 0); }
        }
        let _ = tx.send(FetchMsg::BatchDone { gen });
        unsafe { PostMessageW(hwnd as HWND, WM_APP_DATA, 0, 0); }
    });
}

/// 单独刷新指定城市（切换到一个尚未加载或已过期的城市时调用）。
fn spawn_fetch_city(index: usize) {
    let job = with_app(|a| {
        let loc = a.cfg.cities.get(index)?.clone();
        Some((a.hwnd as isize, a.tx.clone(), a.fetch_gen, a.cfg.fahrenheit, loc))
    });
    let Some((hwnd, tx, gen, fahrenheit, loc)) = job else { return };
    std::thread::spawn(move || {
        let result = weather::fetch(loc.lat, loc.lon, fahrenheit)
            .map_err(|e| format!("天气获取失败：{e}"));
        let _ = tx.send(FetchMsg::CityWeather { gen, loc, result });
        unsafe { PostMessageW(hwnd as HWND, WM_APP_DATA, 0, 0); }
    });
}

/// 异步地理编码并添加新城市。
fn spawn_add_city(name: String) {
    let job = with_app(|a| {
        a.set_notice(format!("正在查询 {}…", name));
        (a.hwnd as isize, a.tx.clone(), a.fetch_gen, a.cfg.fahrenheit)
    });
    redraw();
    let (hwnd, tx, gen, fahrenheit) = job;
    std::thread::spawn(move || {
        let result = (|| {
            let (city, lat, lon) = weather::geocode(&name).map_err(|e| format!("未找到：{}", e))?;
            let wx = weather::fetch(lat, lon, fahrenheit)
                .map_err(|e| format!("天气获取失败：{e}"))?;
            Ok((Location { city, lat, lon }, wx))
        })();
        let _ = tx.send(FetchMsg::AddedCity { gen, result });
        unsafe { PostMessageW(hwnd as HWND, WM_APP_DATA, 0, 0); }
    });
}

unsafe fn switch_to_city(hwnd: HWND, target: usize, forced_dir: Option<f32>) {
    let info = with_app(|a| {
        let count = a.cfg.cities.len();
        if count <= 1 || target >= count || target == a.cfg.active_city {
            return None;
        }
        let dir = forced_dir.unwrap_or_else(|| if target > a.cfg.active_city { 1.0 } else { -1.0 });
        Some(dir)
    });
    let Some(dir) = info else { return };

    let Some((from_body, from_pill, from_scroll)) = capture_current_body() else {
        return;
    };

    let (cfg, icon, need_fetch) = with_app(|a| {
        a.cfg.active_city = target;
        a.sync_entries();
        let entry = &a.entries[target];
        let icon = entry.weather.as_ref().map(|wx| code_to_icon(wx.current.code, wx.current.is_day));
        let need_fetch = entry.weather.is_none()
            || entry.stale
            || entry.fetched_at.is_none_or(|t| t.elapsed() >= CACHE_TTL);
        (a.cfg.clone(), icon, need_fetch)
    });
    config::save(&cfg);
    if let Some(ic) = icon {
        tray_update_icon(ic);
    }
    start_transition_from(hwnd, from_body, from_pill, from_scroll, dir);
    if need_fetch {
        spawn_fetch_city(target);
    }
}

unsafe fn remove_city_at(hwnd: HWND, index: usize) {
    let check = with_app(|a| {
        if a.cfg.cities.len() <= 1 || index >= a.cfg.cities.len() {
            return None;
        }
        Some((a.cfg.cities[index].city.clone(), index == a.cfg.active_city))
    });
    let Some((removed_name, was_active)) = check else { return };

    let snap = if was_active { capture_current_body() } else { None };
    let (cfg, icon) = with_app(|a| {
        a.cfg.remove_city(index);
        if index < a.entries.len() {
            a.entries.remove(index);
        }
        a.sync_entries();
        a.hover = None;
        a.set_notice(format!("已移除 {}", removed_name));
        let icon = a
            .active_entry()
            .and_then(|e| e.weather.as_ref())
            .map(|wx| code_to_icon(wx.current.code, wx.current.is_day));
        (a.cfg.clone(), icon)
    });
    config::save(&cfg);
    relayout_top_bar(!was_active);
    if let Some(ic) = icon {
        tray_update_icon(ic);
    }
    if was_active {
        if let Some((from_body, from_pill, from_scroll)) = snap {
            start_transition_from(hwnd, from_body, from_pill, from_scroll, -1.0);
            return;
        }
    }
    redraw();
}

unsafe fn receive_weather(hwnd: HWND) {
    let mut need_redraw = false;
    let mut next_timer: Option<u32> = None;

    while let Some(msg) = with_app(|a| a.rx.try_recv().ok()) {
        match msg {
            FetchMsg::BatchDone { gen } => {
                with_app(|a| {
                    if gen == a.fetch_gen {
                        a.batch_active = false;
                    }
                });
            }
            FetchMsg::Initial { gen, result } => {
                if with_app(|a| gen != a.fetch_gen) {
                    continue;
                }
                match result {
                    Ok((loc, wx)) => {
                        let icon = code_to_icon(wx.current.code, wx.current.is_day);
                        let updated = now_label();
                        let cfg = with_app(|a| {
                            a.cfg.upsert_city(loc);
                            a.sync_entries();
                            let idx = a.cfg.active_city;
                            a.entries[idx] = CityEntry {
                                weather: Some(wx),
                                updated,
                                stale: false,
                                status: String::new(),
                                fetched_at: Some(Instant::now()),
                            };
                            a.global_status.clear();
                            a.cfg.clone()
                        });
                        config::save(&cfg);
                        relayout_top_bar(true);
                        tray_update_icon(icon);
                        next_timer = Some(20 * 60_000);
                        need_redraw = true;
                    }
                    Err(e) => {
                        dbg(&e);
                        with_app(|a| a.global_status = e);
                        next_timer = Some(120_000);
                        need_redraw = true;
                    }
                }
            }
            FetchMsg::CityWeather { gen, loc, result } => {
                if with_app(|a| gen != a.fetch_gen) {
                    continue;
                }
                let updated = now_label();
                let outcome = with_app(|a| {
                    let idx = a
                        .cfg
                        .cities
                        .iter()
                        .position(|c| c.same_place(&loc) || c.city == loc.city)?;
                    a.sync_entries();
                    let is_active = idx == a.cfg.active_city;
                    match result {
                        Ok(wx) => {
                            let icon = code_to_icon(wx.current.code, wx.current.is_day);
                            a.entries[idx] = CityEntry {
                                weather: Some(wx),
                                updated,
                                stale: false,
                                status: String::new(),
                                fetched_at: Some(Instant::now()),
                            };
                            Some((is_active, Some(icon), 20 * 60_000u32))
                        }
                        Err(e) => {
                            dbg(&e);
                            a.entries[idx].stale = true;
                            a.entries[idx].status = e;
                            Some((is_active, None, 120_000u32))
                        }
                    }
                });
                if let Some((is_active, icon, delay)) = outcome {
                    if is_active {
                        if let Some(ic) = icon {
                            tray_update_icon(ic);
                        }
                        next_timer = Some(delay);
                        refresh_transition_target();
                        need_redraw = true;
                    }
                }
            }
            FetchMsg::AddedCity { gen, result } => {
                if with_app(|a| gen != a.fetch_gen) {
                    continue;
                }
                match result {
                    Ok((loc, wx)) => {
                        let had_cities = with_app(|a| !a.cfg.cities.is_empty());
                        let old_idx = with_app(|a| a.cfg.active_city);
                        let snap = if had_cities { capture_current_body() } else { None };

                        let icon = code_to_icon(wx.current.code, wx.current.is_day);
                        let updated = now_label();
                        let (cfg, new_idx) = with_app(|a| {
                            let (idx, added) = a.cfg.upsert_city(loc);
                            if added {
                                if idx == a.entries.len() {
                                    a.entries.push(CityEntry::default());
                                }
                            }
                            a.sync_entries();
                            a.entries[idx] = CityEntry {
                                weather: Some(wx),
                                updated,
                                stale: false,
                                status: String::new(),
                                fetched_at: Some(Instant::now()),
                            };
                            a.notice = None;
                            (a.cfg.clone(), idx)
                        });
                        config::save(&cfg);
                        let will_animate = snap.is_some() && new_idx != old_idx;
                        relayout_top_bar(!will_animate);
                        tray_update_icon(icon);
                        next_timer = Some(20 * 60_000);
                        if will_animate {
                            if let Some((from_body, from_pill, from_scroll)) = snap {
                                let dir = if new_idx > old_idx { 1.0 } else { -1.0 };
                                start_transition_from(hwnd, from_body, from_pill, from_scroll, dir);
                                need_redraw = false;
                                continue;
                            }
                        }
                        need_redraw = true;
                    }
                    Err(e) => {
                        dbg(&e);
                        with_app(|a| a.set_notice(e));
                        need_redraw = true;
                    }
                }
            }
        }
    }

    if let Some(delay) = next_timer {
        SetTimer(hwnd, IDT_FETCH, delay, std::ptr::null_mut());
    }
    if need_redraw {
        redraw();
    }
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

fn is_overlay_class(cls: &str) -> bool {
    matches!(cls, "CEF-OSC-WIDGET")
}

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

unsafe fn apply_show_desktop_layer(self_hwnd: HWND, initial: bool) {
    let covers = covering_windows(self_hwnd);
    let covered = !covers.is_empty();
    let want_top = !covered;
    LAYER_TICK = LAYER_TICK.wrapping_add(1);

    if initial {
        TOPMOST_ON = want_top;
    } else if want_top == TOPMOST_ON {
        LAYER_STREAK = 0;
        if LAYER_TICK % 4 != 0 {
            return;
        }
    } else {
        LAYER_STREAK = LAYER_STREAK.saturating_add(1);
        if LAYER_STREAK < 3 {
            return;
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
    let hwnd = with_app(|a| a.hwnd);
    if (IDM_CITY_BASE..IDM_CITY_BASE + config::MAX_CITIES).contains(&id) {
        switch_to_city(hwnd, id - IDM_CITY_BASE, None);
        return;
    }
    if (IDM_REMOVE_BASE..IDM_REMOVE_BASE + config::MAX_CITIES).contains(&id) {
        remove_city_at(hwnd, id - IDM_REMOVE_BASE);
        return;
    }
    match id {
        IDM_REFRESH => spawn_refresh_all(true),
        IDM_ORIGINAL_SIZE => {
            let dpi = with_app(|a| a.dpi);
            if resize(hwnd, dpi, 100, None) {
                clamp_to_screen(true);
                resample_bg();
                redraw();
            }
        }
        IDM_ADD_CITY => open_city_dialog(),
        IDM_REMOVE_CURRENT => {
            let idx = with_app(|a| a.cfg.active_city);
            remove_city_at(hwnd, idx);
        }
        IDM_UNIT => {
            let cfg = with_app(|a| {
                a.cfg.fahrenheit = !a.cfg.fahrenheit;
                a.fetch_gen = a.fetch_gen.wrapping_add(1);
                a.batch_active = false;
                for e in &mut a.entries {
                    e.stale = true;
                    e.fetched_at = None;
                }
                a.cfg.clone()
            });
            config::save(&cfg);
            spawn_refresh_all(true);
        }
        IDM_AUTOSTART => {
            let on = !autostart::is_enabled();
            let ok = autostart::set_enabled(on);
            dbg(&format!("autostart -> {} ok={}", on, ok));
            let msg = if !ok {
                "设置开机自启失败"
            } else if on {
                "已开启开机自启"
            } else {
                "已关闭开机自启"
            };
            with_app(|a| a.set_notice(msg));
            redraw();
        }
        IDM_EXIT => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe fn show_menu(clicked_city: Option<usize>) {
    let (hwnd, fahrenheit, cities, active) = with_app(|a| {
        let names: Vec<String> = a.cfg.cities.iter().map(|c| c.city.clone()).collect();
        (a.hwnd, a.cfg.fahrenheit, names, a.cfg.active_city)
    });
    let menu = CreatePopupMenu();

    if let Some(idx) = clicked_city {
        if cities.len() > 1 {
            if let Some(name) = cities.get(idx) {
                let rm = w(&format!("移除「{}」", name));
                AppendMenuW(menu, MF_STRING, IDM_REMOVE_BASE + idx, rm.as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }
        }
    }

    let t1 = w("立即刷新");
    let t2 = w("添加城市…");
    let t3 = w("使用华氏度");
    let t4 = w("开机自动启动");
    let original = w("恢复原始大小 (100%)");
    let t5 = w("退出");

    AppendMenuW(menu, MF_STRING, IDM_REFRESH, t1.as_ptr());
    AppendMenuW(menu, MF_STRING, IDM_ADD_CITY, t2.as_ptr());

    let mut sub = NULL;
    if !cities.is_empty() {
        sub = CreatePopupMenu();
        for (i, name) in cities.iter().enumerate() {
            let label = w(name);
            let flag = MF_STRING | if i == active { MF_CHECKED } else { MF_UNCHECKED };
            AppendMenuW(sub, flag, IDM_CITY_BASE + i, label.as_ptr());
        }
        if cities.len() > 1 {
            AppendMenuW(sub, MF_SEPARATOR, 0, std::ptr::null());
            let cur = cities.get(active).map(String::as_str).unwrap_or("");
            let rm_cur = w(&format!("移除当前城市（{}）", cur));
            AppendMenuW(sub, MF_STRING, IDM_REMOVE_CURRENT, rm_cur.as_ptr());
        }
        let sub_title = w(&format!("城市列表 ({})", cities.len()));
        AppendMenuW(menu, MF_POPUP, sub as usize, sub_title.as_ptr());
    }

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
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
    let _ = sub; // DestroyMenu 会递归释放子菜单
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
    if with_app(|a| a.hover.take().is_some()) {
        redraw();
    }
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
        hbrBackground: 16 as HBRUSH,
        lpszMenuName: std::ptr::null(),
        lpszClassName: cls.as_ptr(),
        hIconSm: NULL,
    };
    RegisterClassExW(&wc);

    let sw = GetSystemMetrics(SM_CXSCREEN);
    let sh = GetSystemMetrics(SM_CYSCREEN);
    let dw = 400;
    let dh = 172;
    let title = w("添加城市");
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
    let hint = w("城市或地区名称（支持中文，如：苏州 / 上海 / 东京）");
    CreateWindowExW(
        0,
        static_cls.as_ptr(),
        hint.as_ptr(),
        WS_CHILD | WS_VISIBLE,
        16,
        14,
        360,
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
        360,
        26,
        dlg,
        DLG_EDIT_ID as HMENU,
        hinst,
        std::ptr::null_mut(),
    );
    let ok = w("添加");
    let cancel = w("取消");
    CreateWindowExW(
        0,
        btn_cls.as_ptr(),
        ok.as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON,
        192,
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
        288,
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
            spawn_add_city(name);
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

fn hit_top_bar(a: &App, p: POINT) -> Option<BarHit> {
    let scale = sizing::scale(a.dpi, a.cfg.zoom);
    a.top_bar.hit(p.x as f32 / scale, p.y as f32 / scale, a.scroll_x)
}

unsafe fn primary_button_down() -> bool {
    let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
    GetAsyncKeyState(button) < 0
}

unsafe fn handle_bar_click(hwnd: HWND, hit: BarHit) {
    match hit {
        BarHit::City(i) => switch_to_city(hwnd, i, None),
        BarHit::Prev => {
            let next = with_app(|a| step_city_index(a.cfg.active_city, a.cfg.cities.len(), -1));
            if let Some((idx, dir)) = next {
                switch_to_city(hwnd, idx, Some(dir));
            }
        }
        BarHit::Next => {
            let next = with_app(|a| step_city_index(a.cfg.active_city, a.cfg.cities.len(), 1));
            if let Some((idx, dir)) = next {
                switch_to_city(hwnd, idx, Some(dir));
            }
        }
        BarHit::Add => open_city_dialog(),
    }
}

unsafe fn begin_drag(hwnd: HWND, offset: POINT, double_click: bool) {
    if let Some(hit) = with_app(|a| hit_top_bar(a, offset)) {
        handle_bar_click(hwnd, hit);
        return;
    }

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
        if primary_button_down() {
            SetTimer(hwnd, IDT_DRAG, 16, std::ptr::null_mut());
        }
    } else {
        spawn_refresh_all(true);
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
        WM_WINDOWPOSCHANGING => 0,
        WM_APP_Z => {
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
                let (bar_hit, corner) = with_app(|a| {
                    let pos = POINT { x: p.x - a.x, y: p.y - a.y };
                    let bh = hit_top_bar(a, pos);
                    let c = if bh.is_none() {
                        Corner::hit(pos, sizing::scale(a.dpi, a.cfg.zoom))
                    } else {
                        None
                    };
                    (bh, c)
                });
                if bar_hit.is_some() {
                    SetCursor(LoadCursorW(NULL, IDC_HAND as LPCWSTR));
                    return 1;
                }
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
            let pt = mouse_point(lparam);
            if wparam & MK_LBUTTON != 0 && with_app(|a| a.dragging.is_some()) {
                update_drag(hwnd, pt);
            } else {
                if with_app(|a| a.dragging.is_some()) {
                    finish_drag(hwnd, true);
                }
                let need_track = with_app(|a| {
                    if !a.tracking_mouse {
                        a.tracking_mouse = true;
                        true
                    } else {
                        false
                    }
                });
                if need_track {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as DWORD,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                }
                let changed = with_app(|a| {
                    let h = hit_top_bar(a, pt);
                    if a.hover != h {
                        a.hover = h;
                        true
                    } else {
                        false
                    }
                });
                if changed {
                    redraw();
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            let changed = with_app(|a| {
                a.tracking_mouse = false;
                a.hover.take().is_some()
            });
            if changed {
                redraw();
            }
            0
        }
        WM_LBUTTONUP => {
            if with_app(|a| a.dragging.is_some()) {
                update_drag(hwnd, mouse_point(lparam));
                finish_drag(hwnd, true);
            }
            0
        }
        WM_MBUTTONUP => {
            let hit = with_app(|a| hit_top_bar(a, mouse_point(lparam)));
            if let Some(BarHit::City(i)) = hit {
                remove_city_at(hwnd, i);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as i16) as i32;
            let next = with_app(|a| {
                let step = consume_wheel_delta(&mut a.wheel_accum, delta);
                step_city_index(a.cfg.active_city, a.cfg.cities.len(), step)
            });
            if let Some((idx, dir)) = next {
                switch_to_city(hwnd, idx, Some(dir));
            }
            0
        }
        WM_CANCELMODE | WM_CAPTURECHANGED => {
            finish_drag(hwnd, msg == WM_CANCELMODE);
            0
        }
        WM_RBUTTONUP => {
            let clicked_city = match with_app(|a| hit_top_bar(a, mouse_point(lparam))) {
                Some(BarHit::City(i)) => Some(i),
                _ => None,
            };
            show_menu(clicked_city);
            0
        }
        WM_APP_TRAY => {
            let m = lparam as UINT;
            if m == WM_RBUTTONUP || m == WM_LBUTTONUP {
                show_menu(None);
            }
            0
        }
        WM_APP_DATA => {
            receive_weather(hwnd);
            0
        }
        WM_TIMER => {
            match wparam {
                IDT_ANIM => tick_animation(hwnd),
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
                    receive_weather(hwnd);
                    let expired = with_app(|a| {
                        if a.notice.as_ref().is_some_and(|(_, t)| t.elapsed() >= NOTICE_TTL) {
                            a.notice = None;
                            true
                        } else {
                            false
                        }
                    });
                    if expired {
                        redraw();
                    }
                    self_check(hwnd, true);
                }
                IDT_ZFAST => apply_show_desktop_layer(hwnd, false),
                IDT_FETCH => spawn_refresh_all(false),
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
            KillTimer(hwnd, IDT_ANIM);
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

        if args.len() >= 3 && args[1] == "--dump-z" {
            let mut d = ZDump { lines: Vec::new() };
            EnumWindows(Some(dump_z_proc), &mut d as *mut ZDump as LPARAM);
            let _ = std::fs::write(&args[2], d.lines.join("\n"));
            return;
        }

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

        let entries = vec![CityEntry::default(); cfg.cities.len()];
        let (tx, rx) = mpsc::channel();
        APP.set(Some(App {
            gp: gp.clone(),
            hwnd: NULL,
            canvas: canvas.map(Rc::new),
            frost: Rc::new(Frost::default()),
            backdrop: None,
            cfg,
            entries,
            top_bar: TopBarLayout::default(),
            scroll_x: 0.0,
            hover: None,
            tracking_mouse: false,
            wheel_accum: 0,
            transition: None,
            notice: None,
            global_status: "正在获取天气…".to_string(),
            x,
            y,
            dpi,
            dragging: None,
            smoke,
            fetch_gen: 1,
            batch_active: false,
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
        relayout_top_bar(true);
        redraw();
        if smoke {
            SetTimer(hwnd, IDT_SMOKE, 10_000, std::ptr::null_mut());
        } else {
            spawn_refresh_all(true);
        }

        if args.iter().any(|v| v == "--selftest-minimize") {
            ShowWindow(hwnd, 6);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, NULL, 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(APP.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn city_step_wraps_in_both_directions() {
        assert_eq!(step_city_index(0, 1, 1), None);
        assert_eq!(step_city_index(0, 3, 1), Some((1, 1.0)));
        assert_eq!(step_city_index(2, 3, 1), Some((0, 1.0)));
        assert_eq!(step_city_index(0, 3, -1), Some((2, -1.0)));
    }

    #[test]
    fn wheel_delta_accumulates_to_full_detent() {
        let mut acc = 0;
        assert_eq!(consume_wheel_delta(&mut acc, -60), 0);
        assert_eq!(consume_wheel_delta(&mut acc, -60), 1);
        assert_eq!(acc, 0);
        assert_eq!(consume_wheel_delta(&mut acc, 120), -1);
    }

    #[test]
    fn easing_is_monotonic_and_bounded() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.5);
        assert_eq!(ease_out_cubic(-1.0), 0.0);
        assert_eq!(ease_out_cubic(2.0), 1.0);
    }
}
