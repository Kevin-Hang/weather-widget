//! On-demand screenshot editor and pinned images. All HWNDs live on the widget's UI thread.
use crate::{ffi::*, gdiplus::Gp, render::Canvas, w};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    rc::Rc,
};
mod features;
mod io;
mod jobs;
mod model;
mod ocr;
mod paint;
mod pin;
mod scroll;
mod stitch;
mod tiny;
pub const TINY_TIMER: usize = 22;
pub fn tiny_worker() {
    let _ = tiny::worker();
}
pub unsafe fn tiny_idle() {
    check_tiny();
    if tiny::expired() {
        drop(tiny::take());
    }
}
fn check_tiny() {
    if SETTINGS.get().tiny && !tiny::installed() {
        set_tiny(false);
    }
}
fn set_tiny(enabled: bool) {
    let mut cfg = SETTINGS.get();
    cfg.tiny = enabled;
    SETTINGS.set(cfg);
    if !enabled {
        drop(tiny::take());
    }
    if !cfg.save() {
        alert(
            OWNER.get(),
            "截图设置未保存，本次更改仅在当前运行期间生效。",
        );
    }
    unsafe {
        if !OWNER.get().is_null() {
            features::keys();
        }
        features::update_menu();
    }
}
use features::refresh_ocr_key;
pub const LONG: usize = 810;
pub const OCR: usize = 811;
pub const JOB_TIMER: usize = jobs::TIMER;
use model::*;

const WM_PAINT: UINT = 15;
pub const WM_HOTKEY: UINT = 0x312;
pub const HOT_ID: usize = 809;
pub const CAPTURE_TIMER: usize = 20;
const CLASS: &str = "WeatherWidget_Capture";
const SHORTCUTS: [(&str, u32, u32); 4] = [
    ("Shift+Alt+A", 5, 65),
    ("Ctrl+Alt+A", 3, 65),
    ("Ctrl+Shift+S", 6, 83),
    ("Alt+X", 1, 88),
];

#[repr(C)]
struct PaintStruct {
    dc: HDC,
    erase: i32,
    rect: RECT,
    restore: i32,
    inc: i32,
    reserved: [u8; 32],
}
#[link(name = "user32")]
extern "system" {
    fn RegisterHotKey(hwnd: HWND, id: i32, mods: u32, key: u32) -> BOOL;
    fn UnregisterHotKey(hwnd: HWND, id: i32) -> BOOL;
    fn InvalidateRect(hwnd: HWND, r: *const RECT, erase: BOOL) -> BOOL;
    fn BeginPaint(hwnd: HWND, ps: *mut PaintStruct) -> HDC;
    fn EndPaint(hwnd: HWND, ps: *const PaintStruct) -> BOOL;
    fn GetClientRect(hwnd: HWND, r: *mut RECT) -> BOOL;
    fn MessageBoxW(hwnd: HWND, msg: LPCWSTR, title: LPCWSTR, style: UINT) -> i32;

    fn GetKeyState(key: i32) -> i16;
    fn GetForegroundWindow() -> HWND;
}
#[link(name = "gdi32")]
extern "system" {
    fn GdiFlush() -> BOOL;
    fn GetStockObject(id: i32) -> HANDLE;
    fn StretchBlt(
        dst: HDC,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        src: HDC,
        sx: i32,
        sy: i32,
        sw: i32,
        sh: i32,
        rop: DWORD,
    ) -> BOOL;
    fn SetStretchBltMode(hdc: HDC, mode: i32) -> i32;
}
fn alert(hwnd: HWND, msg: &str) {
    unsafe {
        MessageBoxW(
            hwnd,
            w(msg).as_ptr(),
            w("天气组件 · 截图").as_ptr(),
            0x40030,
        );
    }
}
fn invalidate(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    if hwnd == ACTIVE.get() {
        modify(|e| e.dirty = None);
    }
    unsafe {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}
#[derive(Clone, Copy)]
struct Settings {
    key: usize,
    bound: bool,
    auto: bool,
    ocr: bool,
    long: bool,
    tiny: bool,
}
impl Settings {
    fn path() -> std::path::PathBuf {
        std::path::PathBuf::from(crate::config::path()).with_file_name("capture.ini")
    }
    fn load() -> Self {
        let mut cfg = Self {
            key: 0,
            bound: false,
            auto: true,
            ocr: true,
            long: true,
            tiny: false,
        };
        for line in std::fs::read_to_string(Self::path())
            .unwrap_or_default()
            .lines()
        {
            if let Some(v) = line.strip_prefix("key=") {
                cfg.key = v.parse::<usize>().unwrap_or(0).min(SHORTCUTS.len());
            }
            if let Some(v) = line.strip_prefix("long=") {
                cfg.long = v == "1";
            }
            if let Some(v) = line.strip_prefix("ocr=") {
                cfg.ocr = v == "1";
            }
            if let Some(v) = line.strip_prefix("tiny=") {
                cfg.tiny = v == "1";
            }
            if let Some(v) = line.strip_prefix("auto=") {
                cfg.auto = v == "1";
            }
        }
        cfg
    }
    fn save(self) -> bool {
        std::fs::write(
            Self::path(),
            format!(
                "key={}\nauto={}\nlong={}\nocr={}\ntiny={}\n",
                self.key, self.auto as u8, self.long as u8, self.ocr as u8, self.tiny as u8
            ),
        )
        .is_ok()
    }
    unsafe fn register(&mut self, h: HWND) {
        if self.bound {
            UnregisterHotKey(h, HOT_ID as i32);
        }
        self.bound = SHORTCUTS.get(self.key).is_some_and(|&(_, mods, key)| {
            RegisterHotKey(h, HOT_ID as i32, mods | 0x4000, key) != 0
        });
    }
}
thread_local! {
    static SETTINGS:Cell<Settings>=const{Cell::new(Settings{key:0,bound:false,auto:true,ocr:true,long:true,tiny:false})};
    static OWNER:Cell<HWND>=const{Cell::new(NULL)};
    static MODE:Cell<usize>=const{Cell::new(0)};
    static ACTIVE:Cell<HWND>=const{Cell::new(NULL)};
    static INFO:RefCell<Option<Editor>>=const{RefCell::new(None)};
    static EDIT:Cell<HWND>=const{Cell::new(NULL)};
    static BUSY:Cell<bool>=const{Cell::new(false)};
}
pub fn update_blocked()->bool{
    active() || BUSY.get() || pin::any() || jobs::pending()
}
pub fn active() -> bool {
    !ACTIVE.get().is_null() || scroll::active()
}
unsafe fn register_class(name: &str, proc: WNDPROC, cursor: usize) {
    let name = w(name);
    let mut wc: WNDCLASSEXW = std::mem::zeroed();
    wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
    wc.style = CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = proc;
    wc.hInstance = GetModuleHandleW(std::ptr::null());
    wc.hCursor = LoadCursorW(NULL, cursor as LPCWSTR);
    wc.lpszClassName = name.as_ptr();
    RegisterClassExW(&wc);
}
pub unsafe fn init(h: HWND) -> bool {
    OWNER.set(h);
    register_class(CLASS, Some(proc), 32515);
    register_class(pin::CLASS, Some(pin::proc), 32646);
    let mut cfg = Settings::load();
    cfg.register(h);
    SETTINGS.set(cfg);
    check_tiny();
    features::keys();
    cfg.bound || cfg.key == SHORTCUTS.len()
}
pub unsafe fn shutdown(h: HWND) {
    KillTimer(h, CAPTURE_TIMER);
    if SETTINGS.get().bound {
        UnregisterHotKey(h, HOT_ID as i32);
    }
    features::release(h);
    scroll::close();
    if !ACTIVE.get().is_null() {
        DestroyWindow(ACTIVE.get());
    }
    pin::close_all();
    jobs::poll(true);
    drop(tiny::take());
    OWNER.set(NULL);
}
pub unsafe fn menu(m: HMENU) {
    check_tiny();
    let cfg = SETTINGS.get();
    let key = SHORTCUTS.get(cfg.key).map_or("已关闭", |s| s.0);
    let extra = if !cfg.bound && cfg.key < SHORTCUTS.len() {
        "（占用）"
    } else {
        ""
    };
    AppendMenuW(m, 0, 3100, w(&format!("截图\t{key}{extra}")).as_ptr());
    let sub = CreatePopupMenu();
    features::append(m, sub);
    for (i, (label, _, _)) in SHORTCUTS
        .iter()
        .chain([("关闭快捷键", 0, 0)].iter())
        .enumerate()
    {
        AppendMenuW(
            sub,
            if cfg.key == i { MF_CHECKED } else { 0 },
            3110 + i,
            w(label).as_ptr(),
        );
    }
    if !extra.is_empty() {
        AppendMenuW(sub, 0, 3103, w("重新注册快捷键").as_ptr());
    }
    AppendMenuW(sub, MF_SEPARATOR, 0, std::ptr::null());
    AppendMenuW(
        sub,
        if cfg.auto { MF_CHECKED } else { 0 },
        3101,
        w("复制时自动保存 PNG").as_ptr(),
    );
    AppendMenuW(m, MF_POPUP, sub as usize, w("截图设置").as_ptr());
    AppendMenuW(m, 0, 3102, w("打开截图目录").as_ptr());
    if pin::any() {
        AppendMenuW(m, 0, 3104, w("关闭全部贴图").as_ptr());
    }
    AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
}
pub unsafe fn submenu(m: HMENU) {
    features::populate(m);
}
pub fn dismiss_menu() {
    features::dismiss();
}
pub fn close_menu() {
    features::forget();
}
pub unsafe fn poll() {
    jobs::poll(false);
}
pub unsafe fn command(hwnd: HWND, id: usize) {
    let mut cfg = SETTINGS.get();
    match id {
        3115 if !jobs::reading() && !jobs::installing() => {
            set_tiny(false);
            jobs::probe(true);
            return;
        }
        3116 if !jobs::reading() && !jobs::installing() => {
            jobs::install(hwnd);
            return;
        }
        3120..=3129 => return features::open(hwnd, id),
        3107 => cfg.long = !cfg.long,
        3108 => cfg.ocr = !cfg.ocr,
        3109 => {
            scroll::retry();
            jobs::probe(true);
            cfg.register(hwnd);
        }
        3100 | 3105 | 3106 => {
            MODE.set(match id {
                3105 => LONG,
                3106 => OCR,
                _ => 0,
            });
            SetTimer(hwnd, CAPTURE_TIMER, 180, NULL);
            return;
        }
        3102 => return io::open_folder(hwnd),
        3104 => return pin::close_all(),
        3101 => cfg.auto = !cfg.auto,
        3103 | 3110..=3114 => {
            if id >= 3110 {
                cfg.key = id - 3110;
            }
            cfg.register(hwnd);
            if cfg.key < SHORTCUTS.len() && !cfg.bound {
                alert(
                    hwnd,
                    "快捷键已被占用。仍可从托盘截图，或关闭冲突程序后重新注册。",
                );
            }
        }
        _ => return,
    }
    SETTINGS.set(cfg);
    features::keys();
    if !cfg.save() {
        alert(hwnd, "无法写入截图设置，本次更改仅在当前运行期间生效。");
    }
}
struct Editor {
    gp: Rc<Gp>,
    src: Canvas,
    mode: usize,
    locked: bool,
    dirty: Option<Area>,
    bar: Option<Area>,
    frame: Canvas,
    origin: Pt,
    viewport: Area,
    scale: f32,
    model: Model,
    buttons: Vec<(Area, usize)>,
    text_at: Pt,
    hide_bar: bool,
    previous: HWND,
}
impl Editor {
    fn from_image(gp: Rc<Gp>, src: Canvas, origin: Pt) -> Option<Self> {
        let (w, h) = (src.w, src.h);
        let frame = Canvas::new(&gp, w, h)?;
        let input =
            unsafe { std::slice::from_raw_parts_mut(src.bits.cast::<u32>(), (w * h) as usize) };
        for pixel in input {
            *pixel |= 0xff000000;
        }
        Some(Self {
            gp,
            src,
            mode: 0,
            locked: false,
            dirty: None,
            bar: None,
            frame,
            origin,
            viewport: Area(0, 0, w, h),
            scale: 1.,
            model: Model::new(w, h),
            buttons: vec![],
            text_at: Pt(0, 0),
            hide_bar: false,
            previous: NULL,
        })
    }
    unsafe fn screen(gp: Rc<Gp>) -> Option<Self> {
        let (x, y) = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        );
        let (w, h) = (
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        );
        if w <= 0 || h <= 0 || w > 32767 || h > 32767 || w as i64 * h as i64 > 90_000_000 {
            return None;
        }
        let src = Canvas::new(&gp, w, h)?;
        let screen = GetDC(NULL);
        if screen.is_null() {
            return None;
        }
        let ok = BitBlt(src.hdc, 0, 0, w, h, screen, x, y, SRCCOPY | 0x40000000);
        ReleaseDC(NULL, screen);
        if ok == 0 || GdiFlush() == 0 {
            return None;
        }
        Self::from_image(gp, src, Pt(x, y))
    }
    unsafe fn monitor(&mut self, p: Pt, hwnd: HWND) {
        let pos = POINT {
            x: p.0 + self.origin.0,
            y: p.1 + self.origin.1,
        };
        let mon = MonitorFromPoint(pos, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut info) != 0 {
            let r = info.rcMonitor;
            self.viewport = Area(
                r.left - self.origin.0,
                r.top - self.origin.1,
                r.right - r.left,
                r.bottom - r.top,
            );
        }
        self.scale = (GetDpiForWindow(hwnd) as f32 / 96.)
            .clamp(1., 3.)
            .min(((self.viewport.2 - 16) as f32 / 632.).max(0.5));
    }
    fn hit(&self, p: Pt) -> Option<usize> {
        self.buttons.iter().find(|(a, _)| a.inside(p)).map(|v| v.1)
    }
}
fn read<T>(f: impl FnOnce(&Editor) -> T) -> Option<T> {
    INFO.with(|s| s.try_borrow().ok()?.as_ref().map(f))
}
fn modify<T>(f: impl FnOnce(&mut Editor) -> T) -> Option<T> {
    INFO.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}
pub unsafe fn start(parent: HWND, gp: Rc<Gp>, key: usize) {
    let pending = MODE.replace(0);
    let mode = if key == 0 {
        pending
    } else if key == HOT_ID {
        0
    } else {
        key
    };
    KillTimer(parent, CAPTURE_TIMER);
    if active() || BUSY.get() {
        return;
    }
    if mode == LONG && scroll::disabled().is_some() {
        alert(parent, "长截图不可用，请从截图设置重新检测。");
        return;
    }
    check_tiny();
    if mode == OCR && matches!(jobs::state(), jobs::Capability::Off(_)) {
        alert(parent, "OCR 不可用，请从截图设置重新检测。");
        return;
    }
    jobs::probe(false);
    let Some(mut e) = Editor::screen(gp) else {
        alert(parent, "无法获取屏幕图像，请检查显示器状态和可用内存。");
        return;
    };
    e.mode = mode;
    e.previous = GetForegroundWindow();
    let Pt(x, y) = e.origin;
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w(CLASS).as_ptr(),
        w("天气组件 · 截图").as_ptr(),
        WS_POPUP | 0x02000000,
        x,
        y,
        e.src.w,
        e.src.h,
        NULL,
        NULL,
        GetModuleHandleW(std::ptr::null()),
        NULL,
    );
    if h.is_null() {
        alert(parent, "无法打开截图窗口。");
        return;
    }
    let mut cursor = POINT::default();
    GetCursorPos(&mut cursor);
    e.model.cursor = Pt(cursor.x - x, cursor.y - y);
    e.monitor(e.model.cursor, h);
    ACTIVE.set(h);
    INFO.replace(Some(e));
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
    invalidate(h);
}
unsafe fn text_input(hwnd: HWND, p: Pt) {
    let Some((x, y, wid, hei)) = modify(|e| {
        e.text_at = p;
        let v = e.viewport;
        let wid = (290. * e.scale) as i32;
        let hei = (34. * e.scale) as i32;
        (
            p.0.min(v.right() - wid),
            p.1.min(v.bottom() - hei),
            wid,
            hei,
        )
    }) else {
        return;
    };
    let edit = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        w("EDIT").as_ptr(),
        w("").as_ptr(),
        WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL,
        x,
        y,
        wid,
        hei,
        hwnd,
        501 as HMENU,
        GetModuleHandleW(std::ptr::null()),
        NULL,
    );
    if !edit.is_null() {
        EDIT.set(edit);
        SendMessageW(edit, 0x30, GetStockObject(17) as usize, 1);
        SendMessageW(edit, 0xc5, 2048, 0);
        SetFocus(edit);
    }
}
unsafe fn end_text(hwnd: HWND, commit: bool) {
    let edit = EDIT.replace(NULL);
    if edit.is_null() {
        return;
    }
    if commit {
        let mut buf = [0u16; 2049];
        let n = GetWindowTextW(edit, buf.as_mut_ptr(), 2049);
        if n > 0 {
            modify(|e| {
                let mut m = e.model.marker(e.text_at, e.scale);
                m.text = String::from_utf16_lossy(&buf[..n as usize]);
                e.model.marks.push(m);
            });
        }
    }
    DestroyWindow(edit);
    SetFocus(hwnd);
    invalidate(hwnd);
}
pub unsafe fn filter(msg: &MSG) -> bool {
    if !msg.hwnd.is_null()
        && msg.hwnd == EDIT.get()
        && msg.message == WM_KEYDOWN
        && matches!(msg.wParam, 13 | 27)
    {
        end_text(ACTIVE.get(), msg.wParam == 13);
        return true;
    }
    false
}

unsafe fn output_image(hwnd: HWND, id: usize, image: &Canvas) -> bool {
    if id == 12 {
        match io::dialog(hwnd) {
            Ok(Some(path)) => jobs::save(hwnd, image, Some(path)),
            Ok(None) => false,
            Err(e) => {
                alert(hwnd, e);
                false
            }
        }
    } else if !io::copy(hwnd, image) {
        alert(hwnd, "剪贴板暂时不可用。请稍后重试，或按 S 保存。");
        false
    } else {
        !SETTINGS.get().auto || jobs::save(hwnd, image, None)
    }
}
unsafe fn output(hwnd: HWND, id: usize) {
    if BUSY.replace(true) {
        return;
    }
    let done = match read(|e| Some((e.result()?, e.origin, e.model.area?))).flatten() {
        Some((image, origin, a)) if id == 11 => {
            let ok = pin::open(image, Pt(origin.0 + a.0, origin.1 + a.1));
            if !ok {
                alert(hwnd, "无法创建贴图。");
            }
            ok
        }
        Some((image, _, _)) => output_image(hwnd, id, &image),
        None => {
            alert(hwnd, "无法生成选区图像。请尝试较小的选区。");
            false
        }
    };
    BUSY.set(false);
    if done {
        finish(hwnd, id != 11);
    } else {
        invalidate(hwnd);
    }
}
unsafe fn finish(hwnd: HWND, restore: bool) {
    let previous = read(|e| e.previous).unwrap_or(NULL);
    let should_restore =
        restore && GetForegroundWindow() == hwnd && !previous.is_null() && IsWindow(previous) != 0;
    DestroyWindow(hwnd);
    if should_restore {
        SetForegroundWindow(previous);
    }
}
unsafe fn action(hwnd: HWND, id: usize) {
    if BUSY.get() {
        return;
    }
    if id == 13 {
        finish(hwnd, true);
        return;
    }
    if read(|e| e.locked || e.model.drag.is_some()).unwrap_or(true) {
        return;
    }
    if matches!(id, LONG | OCR) {
        let Some((area, why)) = read(|e| {
            (
                e.model.area,
                if id == OCR {
                    jobs::reason(e.model.area)
                } else {
                    scroll::reason(e)
                },
            )
        }) else {
            return;
        };
        if let Some(reason) = why {
            if id == OCR && jobs::state() == jobs::Capability::Checking {
                modify(|e| e.mode = OCR);
                invalidate(hwnd);
                return;
            }
            modify(|e| e.mode = 0);
            alert(hwnd, &format!("功能暂不可用，{reason}。"));
            invalidate(hwnd);
            return;
        }
        if area.is_none() {
            modify(|e| e.mode = id);
            invalidate(hwnd);
            return;
        }
        modify(|e| e.mode = 0);
        if id == OCR {
            jobs::recognize(hwnd);
        } else {
            scroll::begin(hwnd);
        }
        return;
    }
    if matches!(id, 11 | 12 | 14) {
        if read(|e| e.model.area.is_some()) == Some(true) {
            output(hwnd, id);
        }
        return;
    }
    modify(|e| {
        let m = &mut e.model;
        match id {
            0..=9 => m.tool = if id == m.tool { 0 } else { id },
            10 => m.undo(),
            20..=25 => m.color = id - 20,
            30 => m.width = (m.width - 1).max(1),
            31 => m.width = (m.width + 1).min(12),
            32 => m.area = Some(m.bounds),
            _ => {}
        }
    });
    invalidate(hwnd);
}
unsafe fn down(hwnd: HWND, p: Pt) {
    if read(|e| e.locked) == Some(true) {
        if read(|e| e.hit(p)) == Some(Some(13)) {
            action(hwnd, 13);
        }
        return;
    }
    end_text(hwnd, true);
    let Some((hit, tool, inside)) = modify(|e| {
        e.model.cursor = p;
        (
            e.hit(p),
            e.model.tool,
            e.model.area.is_some_and(|a| a.inside(p)),
        )
    }) else {
        return;
    };
    if let Some(id) = hit {
        if (id == LONG && read(|e| scroll::reason(e).is_some()) == Some(true))
            || (id == OCR && read(|e| jobs::reason(e.model.area).is_some()) == Some(true))
        {
            return;
        }
        action(hwnd, id);
        return;
    }
    if tool == 9 {
        if let Some(c) = read(Editor::rgb) {
            if io::copy_color(hwnd, c) {
                finish(hwnd, true);
            } else {
                alert(hwnd, "剪贴板暂时不可用，请重试。");
            }
        }
        return;
    }
    if tool == 6 && inside {
        text_input(hwnd, p);
        return;
    }
    if modify(|e| {
        e.model.down(p, e.scale);
        e.model.drag.is_some()
    }) == Some(true)
    {
        SetCapture(hwnd);
    }
    invalidate(hwnd);
}
unsafe extern "system" fn proc(h: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pt = crate::mouse_point(lp);
    let p = Pt(pt.x, pt.y);
    match msg {
        WM_PAINT => {
            let mut ps: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            modify(|e| {
                let r = ps.rect;
                if r.left == 0 && r.top == 0 && r.right >= e.frame.w && r.bottom >= e.frame.h {
                    e.dirty = None;
                }
                e.paint();
                BitBlt(
                    dc,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    e.frame.hdc,
                    r.left,
                    r.top,
                    SRCCOPY,
                );
            });
            EndPaint(h, &ps);
        }
        20 => return 1,
        WM_LBUTTONDOWN => down(h, p),
        WM_LBUTTONDBLCLK if read(|e| e.locked) == Some(true) => {}
        WM_LBUTTONDBLCLK => {
            if read(|e| {
                e.model.tool == 0 && e.hit(p).is_none() && e.model.area.is_some_and(|a| a.inside(p))
            }) == Some(true)
            {
                action(h, 14);
            } else {
                down(h, p);
            }
        }
        WM_MOUSEMOVE => {
            let repaint = modify(|e| {
                let old = e.model.cursor;
                let old_area = e.model.area;
                let prior = e.hit(e.model.cursor);
                let was = e.viewport;
                if e.model.area.is_none() || e.model.drag.is_some() || e.model.tool == 9 {
                    e.monitor(p, h);
                }
                e.model.update(p);
                let changed = was != e.viewport
                    || e.model.drag.is_some()
                    || e.model.tool == 9
                    || prior != e.hit(p);
                if changed {
                    e.motion_damage(old, old_area, was);
                }
                changed
            });
            if repaint == Some(true) {
                if let Some(a) = read(|e| e.dirty).flatten() {
                    let r = RECT {
                        left: a.0,
                        top: a.1,
                        right: a.right(),
                        bottom: a.bottom(),
                    };
                    InvalidateRect(h, &r, 0);
                } else {
                    invalidate(h);
                }
            }
        }
        WM_SETCURSOR if (lp & 65535) == 1 => {
            let cursor = read(|e| {
                let p = e.model.cursor;
                if e.hit(p).is_some() {
                    if (e.hit(p) == Some(OCR) && jobs::reason(e.model.area).is_some())
                        || (e.hit(p) == Some(LONG) && scroll::reason(e).is_some())
                    {
                        return 32648;
                    }
                    return IDC_HAND;
                }
                if let Some(a) = e.model.area {
                    if e.model.tool == 0 {
                        if let Some(i) = a.handle(p, (6. * e.scale) as i32) {
                            return [IDC_SIZENWSE, 32645, IDC_SIZENESW, 32644][i % 4];
                        }
                        if a.inside(p) {
                            return 32646;
                        }
                    }
                    if e.model.tool == 6 {
                        return 32513;
                    }
                }
                32515
            })
            .unwrap_or(32515);
            SetCursor(LoadCursorW(NULL, cursor as LPCWSTR));
            return 1;
        }
        WM_LBUTTONUP => {
            if modify(|e| {
                if e.model.drag.is_none() {
                    return false;
                }
                e.monitor(p, h);
                e.model.up(p);
                true
            }) == Some(true)
            {
                ReleaseCapture();
                invalidate(h);
                if let Some(mode @ (OCR | LONG)) =
                    read(|e| if e.model.area.is_some() { e.mode } else { 0 })
                {
                    action(h, mode);
                }
            }
        }
        WM_CANCELMODE | WM_CAPTURECHANGED => {
            if modify(|e| e.model.drag.take().is_some()) == Some(true) {
                invalidate(h);
            }
        }
        WM_RBUTTONUP => action(h, 13),
        WM_MOUSEWHEEL => action(h, if (wp >> 16) as i16 > 0 { 31 } else { 30 }),
        WM_KEYDOWN => {
            let ctrl = GetKeyState(17) < 0;
            match wp {
                9 if lp & (1 << 30) == 0 => {
                    modify(|e| e.hide_bar = !e.hide_bar);
                    invalidate(h);
                }
                27 => action(h, 13),
                13 => action(h, 14),
                67 if ctrl => action(h, 14),
                67 => action(h, LONG),
                84 => action(h, OCR),
                83 => action(h, 12),
                82 => action(h, 11),
                65 if ctrl => action(h, 32),
                90 if ctrl => action(h, 10),
                8 => action(h, 10),
                48..=57 => action(h, wp - 48),
                96..=105 => action(h, wp - 96),
                187 | 107 => action(h, 31),
                189 | 109 => action(h, 30),
                _ => {}
            }
        }
        0x1c if wp == 0 && !BUSY.get() && EDIT.get().is_null() => {
            // A frozen topmost desktop must not obscure the app selected by Alt+Tab.
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        WM_DISPLAYCHANGE | WM_CLOSE => {
            DestroyWindow(h);
        }
        WM_DESTROY => {
            jobs::cancel();
            ACTIVE.set(NULL);
            EDIT.set(NULL);
            INFO.replace(None);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}

pub unsafe fn already_running() -> bool {
    if FindWindowExW(NULL, NULL, w("WeatherWidgetWnd").as_ptr(), std::ptr::null()).is_null() {
        return false;
    }
    alert(
        NULL,
        "天气组件已运行。请先从旧版托盘菜单退出，再启动新版，避免同时写入城市配置。",
    );
    true
}

#[cfg(test)]
mod tests;
