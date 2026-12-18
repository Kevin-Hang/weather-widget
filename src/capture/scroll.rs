//! Acknowledged automatic scrolling and manual capture. The controller lives outside the selected pixels so
//! Windows 10 does not need capture-exclusion APIs or input hooks.
use super::*;
use stitch::{Step, Strip};
const NAME: &str = "WeatherWidget_LongShot";
const TIMER: usize = 1;
const NORMAL: &str = "点击自动滚动或按空格";
const RUN: &str = "自动滚动中 · 空格停止";
const ALIGN: &str = "正在重新对齐…";
const LOST: &str = "已保留上段，点击重试";
const STOPPED: &str = "已停止，可复制或继续";
const MOVING: &str = "正在滚动…";
const END: &str = "到达页尾或未滚动";
const WAIT: &str = "等待页面滚动…";
const NO_MOVE: &str = "未移动，试手动滚动";
const MANUAL: &str = "自动不可用，请手动";
const FAST: u32 = 45;
const IDLE: u32 = 90;
const RETRY: &str = "请回滚少许再慢滚";
const LIMIT: &str = "已达上限，请保存";
const FAIL: &str = "取帧失败，请保存";
thread_local! {
    static SESSION:RefCell<Option<Session>>=const{RefCell::new(None)};
    static WINDOW:Cell<HWND>=const{Cell::new(NULL)};
    static UNAVAILABLE:Cell<Option<&'static str>>=const{Cell::new(None)};
}
pub(super) fn active() -> bool {
    !WINDOW.get().is_null()
}
pub(super) fn disabled() -> Option<&'static str> {
    UNAVAILABLE.get()
}
pub(super) fn retry() {
    UNAVAILABLE.set(None);
}
pub(super) unsafe fn close() {
    if active() {
        DestroyWindow(WINDOW.get());
    }
}
fn layout(a: Area, v: Area, scale: f32) -> Option<Area> {
    let k = |i: i32| (i as f32 * scale).round() as i32;
    // Prefer a vertical filmstrip, then a horizontal panel.
    for (w, h) in [(k(178), k(340)), (178, 340)] {
        if v.3 < h + 8 {
            continue;
        }
        let y = a.1.clamp(v.1 + 4, v.bottom() - h - 4);
        if v.right() - a.right() >= w + 12 {
            return Some(Area(a.right() + 8, y, w, h));
        }
        if a.0 - v.0 >= w + 12 {
            return Some(Area(a.0 - 8 - w, y, w, h));
        }
    }
    for (w, h) in [(k(414), k(112)), (414, 112)] {
        if v.2 < w + 8 {
            continue;
        }
        let x = a.0.clamp(v.0 + 4, v.right() - w - 4);
        if v.bottom() - a.bottom() >= h + 12 {
            return Some(Area(x, a.bottom() + 8, w, h));
        }
        if a.1 - v.1 >= h + 12 {
            return Some(Area(x, a.1 - h - 8, w, h));
        }
    }
    None
}
pub(super) fn reason(e: &Editor) -> Option<&'static str> {
    if let Some(s) = disabled() {
        return Some(s);
    }
    let a = e.model.area?;
    if !e.model.marks.is_empty() {
        return Some("请先撤销标注");
    }
    if a.2 < 120 || a.3 < 160 {
        return Some("至少 120 × 160");
    }
    if a.2 as i64 * a.3 as i64 > 12_000_000 {
        return Some("请缩小选区");
    }
    if a.0 < e.viewport.0
        || a.1 < e.viewport.1
        || a.right() > e.viewport.right()
        || a.bottom() > e.viewport.bottom()
    {
        return Some("请在单屏内框选");
    }
    if layout(a, e.viewport, e.scale).is_none() {
        return Some("请留出预览空间");
    }
    None
}
#[derive(Clone, Copy)]
enum Auto {
    Seeking(std::time::Instant),
    Returning(std::time::Instant),
    Settling(std::time::Instant),
    Waiting(std::time::Instant),
}
impl Auto {
    fn elapsed_ms(self) -> u128 {
        match self {
            Self::Settling(t) | Self::Waiting(t) | Self::Seeking(t) | Self::Returning(t) => {
                t.elapsed().as_millis()
            }
        }
    }
}
struct Session {
    auto: Option<Auto>,
    frozen: bool,
    cautious: bool,
    gp: Rc<Gp>,
    region: Area,
    capture: Canvas,
    preview: Canvas,
    strip: Strip,
    status: &'static str,
    paused: bool,
    idle: usize,
    target: HWND,
    requested: Option<std::time::Instant>,
    last_wheel: Option<std::time::Instant>,
}
impl Session {
    fn new(e: &Editor) -> Option<(Self, Area)> {
        if reason(e).is_some() {
            return None;
        }
        let a = e.model.area?;
        let mut panel = layout(a, e.viewport, e.scale)?;
        let mut region = a;
        panel.0 += e.origin.0;
        panel.1 += e.origin.1;
        region.0 += e.origin.0;
        region.1 += e.origin.1;
        let capture = Canvas::new(&e.gp, a.2, a.3)?;
        let preview = Canvas::new(&e.gp, panel.2, panel.3)?;
        if !paint::blit(&capture, &e.src, a, 0, 0) {
            return None;
        }
        let mut first = Vec::new();
        let n = (a.2 * a.3) as usize;
        first.try_reserve_exact(n).ok()?;
        first.extend_from_slice(unsafe {
            std::slice::from_raw_parts(capture.bits.cast::<u32>(), n)
        });
        Some((
            Self {
                gp: e.gp.clone(),
                region,
                capture,
                preview,
                strip: Strip::new(a.2 as usize, first),
                status: NORMAL,
                auto: None,
                frozen: false,
                cautious: false,
                paused: false,
                idle: 0,
                target: NULL,
                requested: None,
                last_wheel: None,
            },
            panel,
        ))
    }
    fn center(&self) -> POINT {
        let Area(x, y, w, h) = self.region;
        POINT {
            x: x + w / 2,
            y: y + h / 2,
        }
    }
    fn can_step(&self) -> bool {
        !self.paused
            && !self.frozen
            && !self.target.is_null()
            && self.requested.is_none()
            && !matches!(self.status, MOVING | RETRY)
    }
    fn can_auto(&self) -> bool {
        self.auto.is_some()
            || (!self.paused
                && !self.target.is_null()
                && self.requested.is_none()
                && self.status != MOVING)
    }
    fn stop(&mut self, status: &'static str, freeze: bool) {
        self.auto = None;
        self.requested = None;
        self.status = status;
        self.frozen = freeze;
    }
    fn toggle(&mut self) {
        if self.auto.is_some() {
            self.stop(STOPPED, true);
        } else if self.can_auto() {
            let resume = self.frozen || self.status == RETRY;
            self.frozen = false;
            self.idle = 0;
            self.status = if resume { ALIGN } else { RUN };
            let now = std::time::Instant::now();
            self.auto = Some(if resume {
                Auto::Seeking(now)
            } else {
                Auto::Settling(now)
            });
        }
    }
    unsafe fn advance(&mut self, foreground: bool) -> Step {
        let Some(phase) = self.auto else {
            return self.tick(false);
        };
        if !foreground || GetAncestor(WindowFromPoint(self.center()), 2) != self.target {
            self.stop("窗口变化，已停止", true);
            return Step::Still;
        }
        // Ignore transitional frames while undoing one failed request.
        if matches!(phase, Auto::Returning(_)) && phase.elapsed_ms() < 320 {
            return Step::Moving;
        }
        let step = self.tick(false);
        let now = std::time::Instant::now();
        match step {
            Step::Limit => self.stop(self.status, false),
            Step::Uncertain => {
                self.status = ALIGN;
                match phase {
                    // Never send a second downward wheel event over a gap.
                    // Undo one unconfirmed full notch, then retry at half
                    // speed. A failed half-step cannot start another loop.
                    Auto::Waiting(_) if phase.elapsed_ms() >= 1200 && !self.cautious => {
                        self.requested = None;
                        if self.wheel(120) {
                            self.auto = Some(Auto::Returning(now));
                            self.cautious = true;
                        } else {
                            self.stop(MANUAL, true);
                        }
                    }
                    Auto::Seeking(_) if phase.elapsed_ms() < 6000 => {
                        self.status = "对齐中，可手动上滚";
                    }
                    _ if phase.elapsed_ms() >= 1800 => self.stop(LOST, true),
                    _ => {}
                }
            }
            Step::Moving => {
                if phase.elapsed_ms() > 6500 {
                    self.stop(LOST, true);
                } else {
                    self.status = RUN;
                }
            }
            Step::Added(_) => {
                self.auto = Some(Auto::Settling(now));
                self.status = RUN;
            }
            Step::Still => match phase {
                Auto::Waiting(_) if self.requested.is_none() => self.stop(END, false),
                Auto::Seeking(_) | Auto::Returning(_) => {
                    // Confirm the rejoin for another quiet period before
                    // requesting more content.
                    self.auto = Some(Auto::Settling(now));
                    self.status = RUN;
                }
                Auto::Settling(_) if phase.elapsed_ms() >= 165 => {
                    let bytes = std::slice::from_raw_parts(
                        self.capture.bits.cast::<u32>(),
                        (self.region.2 * self.region.3) as usize,
                    );
                    self.strip.settle(bytes);
                    if self.wheel(if self.cautious { -60 } else { -120 }) {
                        self.requested = Some(now);
                        self.auto = Some(Auto::Waiting(now));
                        self.status = RUN;
                    } else {
                        self.stop(MANUAL, false);
                    }
                }
                _ => self.status = RUN,
            },
        }
        step
    }
    unsafe fn wheel(&mut self, delta: i16) -> bool {
        let p = self.center();
        let window = WindowFromPoint(p);
        let pos = ((p.y as u16 as usize) << 16) | p.x as u16 as usize;
        let ok = !window.is_null()
            && GetAncestor(window, 2) == self.target
            && PostMessageW(
                window,
                WM_MOUSEWHEEL,
                (delta as u16 as usize) << 16,
                pos as LPARAM,
            ) != 0;
        if !ok {
            self.target = NULL;
        }
        ok
    }
    unsafe fn one_step(&mut self) {
        if !self.can_step() {
            return;
        }
        if !self.wheel(-120) {
            self.status = MANUAL;
            return;
        }
        self.idle = 0;
        self.requested = Some(std::time::Instant::now());
        self.status = WAIT;
    }
    unsafe fn tick(&mut self, flush: bool) -> Step {
        let Area(x, y, w, h) = self.region;
        let screen = GetDC(NULL);
        if screen.is_null() {
            self.status = FAIL;
            return Step::Limit;
        }
        let ok = BitBlt(
            self.capture.hdc,
            0,
            0,
            w,
            h,
            screen,
            x,
            y,
            SRCCOPY | 0x40000000,
        );
        ReleaseDC(NULL, screen);
        if ok == 0 || GdiFlush() == 0 {
            self.status = FAIL;
            return Step::Limit;
        }
        let bytes = std::slice::from_raw_parts(self.capture.bits.cast::<u32>(), (w * h) as usize);
        // Refresh the first reference after the selection overlay and
        // browser hover effects have gone, before issuing any wheel event.
        if matches!(self.auto, Some(Auto::Settling(_))) && self.strip.rows() == h as usize {
            self.strip.refresh(bytes);
        }
        let mut result = self.strip.observe(bytes, flush);
        if result == Step::Uncertain
            && matches!(self.auto, Some(Auto::Seeking(_) | Auto::Returning(_)))
            && self.strip.rejoin(bytes)
        {
            result = Step::Still;
        }
        if let Some(t) = self.requested {
            if matches!(result, Step::Still | Step::Uncertain) && t.elapsed().as_millis() < 750 {
                self.status = WAIT;
                return result;
            }
            if result != Step::Moving {
                self.requested = None;
            }
            if result == Step::Still {
                self.status = NO_MOVE;
                return result;
            }
        }
        self.status = match result {
            Step::Moving => MOVING,
            Step::Still if matches!(self.status, MANUAL | NO_MOVE | END) => self.status,
            Step::Still | Step::Added(_) if self.target.is_null() => MANUAL,
            Step::Still | Step::Added(_) => NORMAL,
            Step::Uncertain => RETRY,
            Step::Limit => LIMIT,
        };
        result
    }
    fn result(&self) -> Option<Canvas> {
        let out = Canvas::new(&self.gp, self.strip.width as i32, self.strip.rows() as i32)?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                self.strip.pixels.as_ptr(),
                out.bits.cast(),
                self.strip.pixels.len(),
            );
        }
        Some(out)
    }
    fn controls(&self) -> (f32, Area, Area, [Area; 5]) {
        let w = self.preview.w;
        let h = self.preview.h;
        let vert = w < h;
        let sc = if vert {
            w as f32 / 178.
        } else {
            w as f32 / 414.
        };
        let k = |n: i32| (n as f32 * sc).round() as i32;
        let thumb = if vert {
            Area(k(10), k(42), w - k(20), k(138))
        } else {
            Area(k(10), k(9), k(80), h - k(18))
        };
        let status = if vert {
            Area(0, k(184), w, k(25))
        } else {
            Area(k(94), k(36), w - k(218), k(25))
        };
        let b = if vert {
            [
                Area(k(9), k(255), k(77), k(34)),
                Area(k(9), k(295), k(77), k(33)),
                Area(k(92), k(295), k(77), k(33)),
                Area(k(92), k(255), k(77), k(34)),
                Area(k(9), k(215), k(160), k(34)),
            ]
        } else {
            [
                Area(k(96), k(68), k(76), k(34)),
                Area(k(253), k(68), k(69), k(34)),
                Area(k(327), k(68), k(79), k(34)),
                Area(k(177), k(68), k(71), k(34)),
                Area(k(294), k(14), k(111), k(40)),
            ]
        };
        (sc, thumb, status, b)
    }
    unsafe fn paint(&self, dc: HDC) {
        let p = paint::Painter(&self.gp, &self.preview);
        let (sc, box_, status, buttons) = self.controls();
        let c = &self.preview;
        (self.gp.graphics_clear)(c.graphics, 0xff162338);
        let text = format!("{} × {} px", self.strip.width, self.strip.rows());
        p.label(
            Area(status.0, 0, status.2, (38. * sc) as i32),
            &text,
            13. * sc,
            0xfff1f7ff,
            true,
        );
        p.label(
            status,
            self.status,
            13. * sc,
            if matches!(self.status, NORMAL | MOVING | WAIT | RUN | STOPPED) {
                0xff92dbff
            } else {
                0xffffc869
            },
            false,
        );
        for (i, a) in buttons.into_iter().enumerate() {
            p.round(
                a,
                (6. * sc) as i32,
                if i == 4 && self.auto.is_some() {
                    0xfffc8469
                } else if i == 4 && self.can_auto() {
                    0xff56cefa
                } else {
                    0xff304660
                },
            );
            p.label(
                a,
                [
                    "复制 ↵",
                    "保存 S",
                    "取消 Esc",
                    "滚一格 ↓",
                    if self.auto.is_some() {
                        "停止"
                    } else if self.status == LOST {
                        "重试对齐"
                    } else if self.frozen {
                        "继续滚动"
                    } else {
                        "自动滚动"
                    },
                ][i],
                13. * sc,
                if i == 4 && self.can_auto() {
                    0xff142435
                } else if (i == 3 && (!self.can_step() || self.auto.is_some())) || i == 4 {
                    0xff8491a1
                } else {
                    0xfff0f6ff
                },
                true,
            );
        }
        let (w, h) = (self.strip.width as i32, self.strip.rows() as i32);
        let ratio = (box_.2 as f32 / w as f32).min(box_.3 as f32 / h as f32);
        let (tw, th) = (
            ((w as f32 * ratio) as i32).max(1),
            ((h as f32 * ratio) as i32).max(1),
        );
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = 40;
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h;
        SetStretchBltMode(
            c.hdc,
            if w as i64 * h as i64 > 4_000_000 {
                3
            } else {
                4
            },
        );
        StretchDIBits(
            c.hdc,
            box_.0 + (box_.2 - tw) / 2,
            box_.1 + (box_.3 - th) / 2,
            tw,
            th,
            0,
            0,
            w,
            h,
            self.strip.pixels.as_ptr().cast(),
            &bmi,
            0,
            SRCCOPY,
        );
        BitBlt(dc, 0, 0, c.w, c.h, c.hdc, 0, 0, SRCCOPY);
        GdiFlush();
    }
}
#[link(name = "gdi32")]
extern "system" {
    fn StretchDIBits(
        dc: HDC,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        x0: i32,
        y0: i32,
        sw: i32,
        sh: i32,
        ptr: *const c_void,
        bmi: *const BITMAPINFO,
        usage: UINT,
        rop: DWORD,
    ) -> i32;
}
pub(super) unsafe fn begin(editor: HWND) {
    if active() {
        return;
    }
    let Some((session, Area(x, y, wid, hei))) = read(Session::new).flatten() else {
        UNAVAILABLE.set(Some("资源不足，请重新检测"));
        features::keys();
        invalidate(editor);
        alert(editor, "长截图不可用，请缩小选区并从设置重新检测。");
        return;
    };
    register_class(NAME, Some(proc), IDC_ARROW);
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        w(NAME).as_ptr(),
        w("滚动长截图").as_ptr(),
        WS_POPUP,
        x,
        y,
        wid,
        hei,
        NULL,
        NULL,
        GetModuleHandleW(std::ptr::null()),
        NULL,
    );
    if h.is_null() || SetTimer(h, TIMER, FAST, NULL) == 0 {
        if !h.is_null() {
            DestroyWindow(h);
        }
        UNAVAILABLE.set(Some("预览窗口不可用"));
        features::keys();
        invalidate(editor);
        alert(editor, "长截图不可用，无法创建预览窗口。");
        return;
    }
    WINDOW.set(h);
    SESSION.replace(Some(session));
    finish(editor, false);
    SESSION.with_borrow_mut(|s| {
        if let Some(s) = s {
            s.target = GetAncestor(WindowFromPoint(s.center()), 2);
            if s.target.is_null() {
                s.status = MANUAL;
            }
        }
    });
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
    invalidate(h);
}
unsafe fn command(h: HWND, id: usize) {
    if id == 3 || id == 4 {
        if !BUSY.get() {
            SESSION.with_borrow_mut(|s| {
                if let Some(s) = s {
                    if id == 4 {
                        s.toggle();
                    } else if s.auto.is_none() {
                        s.one_step();
                    }
                    if s.frozen {
                        KillTimer(h, TIMER);
                    } else if !s.paused {
                        SetTimer(h, TIMER, FAST, NULL);
                    }
                }
            });
            invalidate(h);
        }
        return;
    }
    if id == 2 {
        DestroyWindow(h);
        return;
    }
    if BUSY.replace(true) {
        return;
    }
    let image = SESSION.with_borrow_mut(|s| {
        let s = s.as_mut()?;
        s.auto = None;
        s.requested = None;
        if !s.paused && !s.frozen {
            let _ = s.tick(true);
        }
        s.paused = true;
        s.result()
    });
    let done = if let Some(image) = image {
        output_image(h, if id == 0 { 14 } else { 12 }, &image)
    } else {
        alert(h, "内存不足，无法导出长截图。");
        false
    };
    BUSY.set(false);
    if done {
        DestroyWindow(h);
    } else {
        SESSION.with_borrow_mut(|s| {
            if let Some(s) = s {
                s.paused = matches!(s.status, FAIL | LIMIT);
            }
        });
        invalidate(h);
    }
}
unsafe extern "system" fn proc(h: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp == TIMER && !BUSY.get() => {
            let result = SESSION.with_borrow_mut(|s| {
                let s = s.as_mut()?;
                if s.paused || s.frozen {
                    return None;
                }
                let prev = s.status;
                let step = s.advance(GetForegroundWindow() == h);
                if step == Step::Limit {
                    s.paused = true;
                }
                if s.status == FAIL {
                    UNAVAILABLE.set(Some("屏幕取帧失败"));
                }
                s.idle = if s.auto.is_none()
                    && s.requested.is_none()
                    && matches!(step, Step::Still | Step::Uncertain)
                {
                    s.idle.saturating_add(1)
                } else {
                    0
                };
                Some((
                    prev != s.status || matches!(step, Step::Added(_)),
                    s.idle,
                    s.paused || s.frozen,
                ))
            });
            if let Some((changed, idle, paused)) = result {
                if paused {
                    if disabled().is_some() {
                        features::keys();
                    }
                    KillTimer(h, TIMER);
                } else if idle == 5 || (idle == 0 && changed) {
                    SetTimer(h, TIMER, if idle == 5 { IDLE } else { FAST }, NULL);
                }
                if changed {
                    invalidate(h);
                }
            }
        }
        WM_PAINT => {
            let mut ps: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            SESSION.with_borrow(|s| {
                if let Some(s) = s {
                    s.paint(dc);
                }
            });
            EndPaint(h, &ps);
        }
        20 => return 1,
        WM_LBUTTONUP => {
            let p = crate::mouse_point(lp);
            let id = SESSION.with_borrow(|s| {
                s.as_ref()?
                    .controls()
                    .3
                    .iter()
                    .position(|a| a.inside(Pt(p.x, p.y)))
            });
            if let Some(i) = id {
                command(h, i);
            }
        }
        WM_KEYDOWN => match wp {
            13 => command(h, 0),
            83 => command(h, 1),
            27 => command(h, 2),
            32 if lp & (1 << 30) == 0 => command(h, 4),
            40 if lp & (1 << 30) == 0 => command(h, 3),
            _ => {}
        },
        WM_MOUSEWHEEL => {
            let p = crate::mouse_point(lp);
            let target = WindowFromPoint(p);
            // Only pace input on our own panel. Never intercept the system
            // wheel or build up a queue that keeps scrolling after release.
            if target == h && ((wp >> 16) as i16) < 0 && wp & 0xc == 0 {
                let ready = SESSION.with_borrow_mut(|s| {
                    let Some(s) = s else {
                        return false;
                    };
                    if s.auto.is_some()
                        || !s.can_step()
                        || s.last_wheel.is_some_and(|t| t.elapsed().as_millis() < 350)
                    {
                        return false;
                    }
                    s.last_wheel = Some(std::time::Instant::now());
                    true
                });
                if ready {
                    command(h, 3);
                }
                return 0;
            }
            if !target.is_null()
                && target != h
                && !SESSION.with_borrow(|s| {
                    s.as_ref().is_some_and(|s| {
                        (s.auto.is_some() && !matches!(s.auto, Some(Auto::Seeking(_))))
                            || (s.frozen && s.status != LOST)
                    })
                })
                && SESSION
                    .with_borrow(|s| s.as_ref().is_some_and(|s| s.region.inside(Pt(p.x, p.y))))
            {
                PostMessageW(target, msg, wp, lp);
            }
        }
        WM_DISPLAYCHANGE | WM_CLOSE => {
            DestroyWindow(h);
        }
        WM_DESTROY => {
            KillTimer(h, TIMER);
            WINDOW.set(NULL);
            SESSION.replace(None);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    0
}
#[test]
fn panel_never_covers_selection() {
    let v = Area(0, 0, 1920, 1080);
    for area in [
        Area(10, 10, 1200, 1000),
        Area(0, 10, 1920, 800),
        Area(500, 0, 1400, 1080),
        Area(0, 260, 1920, 820),
    ] {
        let p = layout(area, v, 1.5).unwrap();
        assert!(
            p.0 >= area.right()
                || p.1 >= area.bottom()
                || p.right() <= area.0
                || p.bottom() <= area.1
        );
        assert!(p.0 >= 0 && p.1 >= 0 && p.right() <= v.right() && p.bottom() <= v.bottom());
    }
    assert!(layout(v, v, 1.).is_none());
}

#[cfg(test)]
mod integration {
    use super::*;
    thread_local! {static PAGE:RefCell<Option<(Canvas,i32)>>=const{RefCell::new(None)};}
    unsafe extern "system" fn sample(h: HWND, msg: UINT, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_MOUSEWHEEL {
            let delta = (wp >> 16) as i16 as i32;
            PAGE.with_borrow_mut(|p| {
                if let Some((_, y)) = p {
                    *y = (*y - delta * 96 / 120).clamp(0, 480);
                }
            });
            invalidate(h);
            return 0;
        }
        if msg == WM_PAINT {
            let mut ps: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(h, &mut ps);
            PAGE.with_borrow(|p| {
                if let Some((src, y)) = p {
                    BitBlt(dc, 0, 0, 640, 480, src.hdc, 0, *y, SRCCOPY);
                }
            });
            EndPaint(h, &ps);
            return 0;
        }
        DefWindowProcW(h, msg, wp, lp)
    }
    #[link(name = "user32")]
    extern "system" {
        fn UpdateWindow(h: HWND) -> BOOL;
        fn PeekMessageW(msg: *mut MSG, h: HWND, first: UINT, last: UINT, flags: UINT) -> BOOL;
    }
    #[test]
    #[ignore = "briefly presents a synthetic document in an interactive test window"]
    fn live_capture_and_preview() {
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let gp = Rc::new(Gp::load().unwrap());
            let page = Canvas::new(&gp, 640, 960).unwrap();
            (gp.graphics_clear)(page.graphics, 0xfff2f8fe);
            let p = paint::Painter(&gp, &page);
            for i in 0..24 {
                let text = format!(
                    "Weather Widget     ·     滚动拼接测试     {:02}     ·     {:.5}",
                    i,
                    (i as f32).cos()
                );
                p.label(Area(0, i * 40, 640, 40), &text, 21., 0xff124280, true);
            }
            let expected = page.snapshot_argb();
            let start = Canvas::new(&gp, 1000, 700).unwrap();
            assert!(paint::blit(&start, &page, Area(0, 0, 640, 480), 0, 0));
            let mut editor = Editor::from_image(gp.clone(), start, Pt(90, 70)).unwrap();
            editor.model.area = Some(Area(0, 0, 640, 480));
            let (mut sess, _) = Session::new(&editor).unwrap();
            PAGE.replace(Some((page, 0)));
            let name = "WeatherWidgetSyntheticScroll";
            register_class(name, Some(sample), IDC_ARROW);
            let h = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w(name).as_ptr(),
                w("滚动拼接测试").as_ptr(),
                WS_POPUP,
                90,
                70,
                640,
                480,
                NULL,
                NULL,
                GetModuleHandleW(std::ptr::null()),
                NULL,
            );
            assert!(!h.is_null());
            ShowWindow(h, 4);
            sess.target = h;
            let mut steps = vec![];
            for offset in [0, 107, 229, 371, 480] {
                PAGE.with_borrow_mut(|p| p.as_mut().unwrap().1 = offset);
                invalidate(h);
                UpdateWindow(h);
                GdiFlush();
                Sleep(160);
                if offset == 0 {
                    sess.one_step();
                    sess.one_step();
                    assert_eq!(sess.status, WAIT);
                    let mut msg: MSG = std::mem::zeroed();
                    assert_ne!(
                        PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                        0
                    );
                    assert_eq!((msg.wParam >> 16) as i16, -120);
                    assert_eq!(
                        PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                        0
                    );
                    sess.requested =
                        Some(std::time::Instant::now() - std::time::Duration::from_millis(800));
                    assert_eq!(sess.tick(false), Step::Still);
                    assert_eq!(sess.status, NO_MOVE);
                }
                let _ = sess.tick(false);
                steps.push(sess.tick(false));
            }
            // Replay a complete automatic capture with actual WM_MOUSEWHEEL
            // delivery, idle acknowledgment, stop/resume and end-of-page.
            let (mut auto, _) = Session::new(&editor).unwrap();
            auto.target = h;
            PAGE.with_borrow_mut(|p| p.as_mut().unwrap().1 = 0);
            invalidate(h);
            UpdateWindow(h);
            GdiFlush();
            Sleep(80);
            auto.toggle();
            for n in 0..=5 {
                let past = std::time::Instant::now() - std::time::Duration::from_millis(200);
                auto.auto = Some(Auto::Settling(past));
                assert_eq!(auto.advance(true), Step::Still);
                assert!(matches!(auto.auto, Some(Auto::Waiting(_))));
                let mut msg: MSG = std::mem::zeroed();
                assert_ne!(
                    PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                    0
                );
                DispatchMessageW(&msg);
                assert_eq!(
                    PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                    0
                );
                UpdateWindow(h);
                GdiFlush();
                Sleep(90);
                if n == 5 {
                    auto.requested = Some(past - std::time::Duration::from_secs(1));
                    assert_eq!(auto.advance(true), Step::Still);
                    assert!(auto.auto.is_none());
                    assert_eq!(auto.status, END);
                    break;
                }
                assert_eq!(auto.advance(true), Step::Moving);
                assert_eq!(auto.advance(true), Step::Added(96));
                assert_eq!(auto.advance(true), Step::Still);
                assert_eq!(
                    PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                    0
                );
                if n == 1 {
                    auto.toggle();
                    assert!(auto.auto.is_none() && auto.frozen);
                    assert_eq!(auto.strip.rows(), 672);
                    auto.toggle();
                    assert!(!auto.frozen && auto.auto.is_some());
                }
            }
            assert_eq!(auto.strip.rows(), 960);
            assert!(auto.result().unwrap().snapshot_argb() == expected);
            auto.toggle();
            assert_eq!(auto.advance(false), Step::Still);
            assert!(auto.frozen && auto.auto.is_none());
            // Simulate a loading screen after a real wheel event. The
            // controller should undo that event once and reduce its step.
            let (mut retry, _) = Session::new(&editor).unwrap();
            retry.target = h;
            let backdate =
                |ms: u64| std::time::Instant::now() - std::time::Duration::from_millis(ms);
            let repaint = || {
                invalidate(h);
                UpdateWindow(h);
                GdiFlush();
                Sleep(100);
            };
            let wheel = |delta: i16| {
                let mut msg: MSG = std::mem::zeroed();
                assert_ne!(
                    PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                    0
                );
                assert_eq!((msg.wParam >> 16) as i16, delta);
                DispatchMessageW(&msg);
                assert_eq!(
                    PeekMessageW(&mut msg, h, WM_MOUSEWHEEL, WM_MOUSEWHEEL, 1),
                    0
                );
            };
            PAGE.with_borrow_mut(|p| p.as_mut().unwrap().1 = 0);
            repaint();
            retry.auto = Some(Auto::Settling(backdate(200)));
            assert_eq!(retry.advance(true), Step::Still);
            wheel(-120);
            let blank = Canvas::new(&gp, 640, 480).unwrap();
            (gp.graphics_clear)(blank.graphics, 0xffffffff);
            let real = PAGE.replace(Some((blank, 0)));
            repaint();
            assert_eq!(retry.advance(true), Step::Uncertain);
            assert!(retry.auto.is_some() && !retry.frozen);
            retry.auto = Some(Auto::Waiting(backdate(1400)));
            retry.requested = Some(backdate(1400));
            assert_eq!(retry.advance(true), Step::Uncertain);
            assert!(matches!(retry.auto, Some(Auto::Returning(_))));
            let blank = PAGE.replace(real);
            wheel(120);
            repaint();
            retry.auto = Some(Auto::Returning(backdate(450)));
            assert_eq!(retry.advance(true), Step::Still);
            retry.auto = Some(Auto::Settling(backdate(200)));
            assert_eq!(retry.advance(true), Step::Still);
            wheel(-60);
            repaint();
            assert_eq!(retry.advance(true), Step::Moving);
            assert_eq!(retry.advance(true), Step::Added(48));
            assert_eq!(retry.strip.rows(), 528);
            // A second loss cannot create an endless up/down loop.
            retry.auto = Some(Auto::Settling(backdate(200)));
            assert_eq!(retry.advance(true), Step::Still);
            wheel(-60);
            let real = PAGE.replace(blank);
            repaint();
            retry.auto = Some(Auto::Waiting(backdate(2200)));
            retry.requested = Some(backdate(2200));
            assert_eq!(retry.advance(true), Step::Uncertain);
            assert!(retry.frozen && retry.status == LOST);
            retry.toggle();
            assert_eq!(retry.advance(true), Step::Uncertain);
            assert!(matches!(retry.auto, Some(Auto::Seeking(_))));
            PAGE.replace(real);
            repaint();
            assert_eq!(retry.advance(true), Step::Moving);
            assert_eq!(retry.advance(true), Step::Added(48));
            assert_eq!(retry.strip.rows(), 576);
            // snapshot_argb returns bytes (four bytes per pixel).
            assert!(retry.result().unwrap().snapshot_argb() == expected[..640 * 576 * 4]);
            retry.auto = Some(Auto::Settling(backdate(200)));
            assert_eq!(retry.advance(true), Step::Still);
            wheel(-60);
            assert!(retry.auto.is_some());
            println!("automatic recovery, frozen retry and half-step resume OK");
            DestroyWindow(h);
            PAGE.replace(None);
            println!("real GDI viewport steps: {steps:?}");
            assert_eq!(sess.strip.rows(), 960);
            let output = sess.result().unwrap();
            assert!(output.snapshot_argb() == expected);
            // Only write a preview once all captured pixels equal the synthetic input.
            let panel = Canvas::new(&gp, sess.preview.w, sess.preview.h).unwrap();
            sess.toggle();
            sess.paint(panel.hdc);
            let name = std::path::PathBuf::from("target").join("long-preview.png");
            assert!(io::save(&panel, &name, true));
        }
    }
}
