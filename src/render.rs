// 画布（32bpp 预乘 DIB + 分层窗口）、磨砂底板缓存、顶部城市切换栏与 MSN 风格布局绘制。
use crate::ffi::*;
use crate::gdiplus::*;
use crate::theme::{families_for, Frost};
use crate::weather::{aqi_text, code_to_icon, code_to_text, temp_str, Icon, Weather};
use std::ffi::c_void;
use std::rc::Rc;

pub const BASE_W: i32 = 372;
pub const BASE_H: i32 = 524;
pub const BODY_TOP: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarHit {
    City(usize),
    Prev,
    Next,
    Add,
}

#[derive(Clone, Debug)]
pub struct PillRect {
    pub index: usize,
    pub label: String,
    /// 未滚动时相对 strip_left 的逻辑坐标与宽度
    pub content_x: f32,
    pub width: f32,
}

#[derive(Clone, Debug, Default)]
pub struct TopBarLayout {
    pub pills: Vec<PillRect>,
    pub total_width: f32,
    pub strip_left: f32,
    pub strip_right: f32,
    pub top: f32,
    pub bottom: f32,
    pub overflow: bool,
    pub prev_rect: Option<(f32, f32, f32, f32)>,
    pub next_rect: Option<(f32, f32, f32, f32)>,
    pub add_rect: (f32, f32, f32, f32),
}

impl TopBarLayout {
    pub fn target_scroll(&self, active: usize) -> f32 {
        let view_w = self.strip_right - self.strip_left;
        if !self.overflow || self.total_width <= view_w {
            return 0.0;
        }
        let Some(pill) = self.pills.get(active) else { return 0.0 };
        let center = pill.content_x + pill.width * 0.5;
        (center - view_w * 0.5).clamp(0.0, (self.total_width - view_w).max(0.0))
    }

    pub fn active_pill_span(&self, active: usize) -> Option<(f32, f32)> {
        self.pills.get(active).map(|p| (p.content_x, p.width))
    }

    pub fn hit(&self, lx: f32, ly: f32, scroll_x: f32) -> Option<BarHit> {
        let in_rect = |r: (f32, f32, f32, f32)| {
            lx >= r.0 - 2.0 && lx <= r.0 + r.2 + 2.0 && ly >= r.1 - 2.0 && ly <= r.1 + r.3 + 2.0
        };
        if in_rect(self.add_rect) {
            return Some(BarHit::Add);
        }
        if let Some(r) = self.prev_rect {
            if in_rect(r) {
                return Some(BarHit::Prev);
            }
        }
        if let Some(r) = self.next_rect {
            if in_rect(r) {
                return Some(BarHit::Next);
            }
        }
        if lx >= self.strip_left && lx <= self.strip_right && ly >= self.top - 2.0 && ly <= self.bottom + 2.0 {
            for p in &self.pills {
                let x0 = self.strip_left + p.content_x - scroll_x;
                let x1 = x0 + p.width;
                if lx >= x0 && lx <= x1 {
                    return Some(BarHit::City(p.index));
                }
            }
        }
        None
    }
}

/// 顶栏绘制状态（支持切换时的胶囊平滑滑动与滚动）
pub struct TopBarState<'a> {
    pub layout: &'a TopBarLayout,
    pub active: usize,
    pub pill_span: Option<(f32, f32)>, // (content_x, width)
    pub scroll_x: f32,
    pub hover: Option<BarHit>,
    pub empty_label: &'a str,
}

/// 缓存磨砂玻璃底板：仅在尺寸、缩放或壁纸变化时重算，悬停与切换动画零开销复用。
#[derive(Clone, Copy)]
struct BackdropPx {
    bg_premul: [u8; 4],
    tint: [u8; 3],
    mask: u8,
    shadow: u8,
}

pub struct Backdrop {
    pub w: i32,
    pub h: i32,
    pixels: Vec<BackdropPx>,
}

impl Backdrop {
    pub fn build(frost: &Frost, w: i32, h: i32, scale: f32) -> Self {
        let (wu, hu) = (w.max(0) as usize, h.max(0) as usize);
        let mut pixels = Vec::with_capacity(wu * hu);
        let radius = 23.0 * scale;
        let inset = 5.0 * scale;
        let (cx, cy) = (wu as f32 * 0.5, hu as f32 * 0.5);
        for y in 0..hu {
            let v = (y as f32 + 0.5) / hu as f32;
            let dy = (y as f32 + 0.5 - cy).abs() - cy + inset + radius;
            for x in 0..wu {
                let u = (x as f32 + 0.5) / wu as f32;
                let dx = (x as f32 + 0.5 - cx).abs() - cx + inset + radius;
                let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt()
                    + dx.max(dy).min(0.0) - radius;
                let mask = (0.5 - d).clamp(0.0, 1.0);
                let shadow = (1.0 - d.max(0.0) / inset).max(0.0).powi(2) * 0.24;
                let rim = (0.5 + d + scale).clamp(0.0, 1.0) * (0.32 - 0.18 * v);
                let bg = frost.color(u, v);
                let glass = glass_color(bg, u, v);
                let tint_f = std::array::from_fn::<f32, 3, _>(|k| glass[k] + (255.0 - glass[k]) * rim);
                let a0 = mask * GLASS_ALPHA + (1.0 - mask) * shadow;
                let bg_premul = [
                    (tint_f[0] * GLASS_ALPHA * mask).round() as u8,
                    (tint_f[1] * GLASS_ALPHA * mask).round() as u8,
                    (tint_f[2] * GLASS_ALPHA * mask).round() as u8,
                    (a0 * 255.0).round() as u8,
                ];
                let tint = [
                    tint_f[0].round() as u8,
                    tint_f[1].round() as u8,
                    tint_f[2].round() as u8,
                ];
                pixels.push(BackdropPx {
                    bg_premul,
                    tint,
                    mask: (mask * 255.0).round() as u8,
                    shadow: (shadow * 255.0).round() as u8,
                });
            }
        }
        Self { w, h, pixels }
    }
}

pub struct Canvas {
    gp: Rc<Gp>,
    pub hdc: HDC,
    pub dib: HGDIOBJ,
    pub old: HGDIOBJ,
    pub bits: *mut u8,
    pub w: i32,
    pub h: i32,
    pub bitmap: *mut c_void,
    pub graphics: *mut c_void,
}

impl Canvas {
    pub fn new(gp: &Rc<Gp>, w: i32, h: i32) -> Option<Canvas> {
        unsafe {
            let screen = GetDC(NULL);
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
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, NULL, 0);
            ReleaseDC(NULL, screen);
            if dib.is_null() || bits.is_null() {
                return None;
            }
            let hdc = CreateCompatibleDC(NULL);
            if hdc.is_null() {
                DeleteObject(dib);
                return None;
            }
            let old = SelectObject(hdc, dib);
            if old.is_null() {
                DeleteDC(hdc);
                DeleteObject(dib);
                return None;
            }

            let mut bitmap: *mut c_void = std::ptr::null_mut();
            let st = (gp.create_bitmap_from_scan0)(w, h, w * 4, PIXEL_FORMAT_32BPP_ARGB, bits as *mut u8, &mut bitmap);
            if st != 0 || bitmap.is_null() {
                SelectObject(hdc, old);
                DeleteDC(hdc);
                DeleteObject(dib);
                return None;
            }
            let mut graphics: *mut c_void = std::ptr::null_mut();
            let st2 = (gp.get_image_graphics_context)(bitmap, &mut graphics);
            if st2 != 0 || graphics.is_null() {
                (gp.dispose_image)(bitmap);
                SelectObject(hdc, old);
                DeleteDC(hdc);
                DeleteObject(dib);
                return None;
            }
            (gp.set_smoothing_mode)(graphics, SMOOTHING_ANTIALIAS);
            (gp.set_text_rendering_hint)(graphics, TEXT_HINT_ANTIALIAS_GRIDFIT);
            (gp.set_pixel_offset_mode)(graphics, PIXEL_OFFSET_HALF);
            (gp.set_compositing_quality)(graphics, COMPOSITING_QUALITY_HIGH);

            Some(Canvas { gp: gp.clone(), hdc, dib, old, bits: bits as *mut u8, w, h, bitmap, graphics })
        }
    }

    pub fn clear(&self, gp: &Gp) {
        unsafe { (gp.graphics_clear)(self.graphics, 0) };
    }

    /// 拷贝当前直通 ARGB 前景像素（用于动画过渡快照）。
    pub fn snapshot_argb(&self) -> Vec<u8> {
        let len = (self.w as usize) * (self.h as usize) * 4;
        unsafe { std::slice::from_raw_parts(self.bits, len).to_vec() }
    }

    /// 把旧/新两个直通 ARGB 主体快照按水平偏移和透明度平滑混合到画布主体区域。
    pub fn blend_body(
        &self,
        from: &[u8],
        to: &[u8],
        out_dx: i32,
        in_dx: i32,
        out_alpha: f32,
        in_alpha: f32,
        scale: f32,
    ) {
        let (w, h) = (self.w as usize, self.h as usize);
        let expected = w * h * 4;
        if from.len() != expected || to.len() != expected {
            return;
        }
        let y_start = ((BODY_TOP + 1.0) * scale).round().clamp(0.0, h as f32) as usize;
        let inset = (5.0 * scale).round() as usize;
        let x_min = inset.min(w);
        let x_max = w.saturating_sub(inset);
        let feather = (16.0 * scale).max(1.0);
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, expected) };

        for y in y_start..h {
            let row_off = y * w * 4;
            for x in x_min..x_max {
                let d_edge = ((x - x_min) as f32).min((x_max - 1 - x) as f32);
                let edge_fade = (d_edge / feather).clamp(0.0, 1.0);

                let sx1 = x as i32 - out_dx;
                let (b1, g1, r1, a1) = if sx1 >= x_min as i32 && sx1 < x_max as i32 {
                    let i = row_off + (sx1 as usize) * 4;
                    let a = from[i + 3];
                    if a > 0 {
                        (from[i] as f32, from[i + 1] as f32, from[i + 2] as f32, (a as f32 / 255.0) * out_alpha * edge_fade)
                    } else {
                        (0.0, 0.0, 0.0, 0.0)
                    }
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };

                let sx2 = x as i32 - in_dx;
                let (b2, g2, r2, a2) = if sx2 >= x_min as i32 && sx2 < x_max as i32 {
                    let i = row_off + (sx2 as usize) * 4;
                    let a = to[i + 3];
                    if a > 0 {
                        (to[i] as f32, to[i + 1] as f32, to[i + 2] as f32, (a as f32 / 255.0) * in_alpha * edge_fade)
                    } else {
                        (0.0, 0.0, 0.0, 0.0)
                    }
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };

                if a1 <= 0.001 && a2 <= 0.001 {
                    continue;
                }
                let out_a = a2 + a1 * (1.0 - a2);
                let inv = 1.0 / out_a;
                let k1 = a1 * (1.0 - a2);
                let di = row_off + x * 4;
                dst[di] = ((b2 * a2 + b1 * k1) * inv).round().clamp(0.0, 255.0) as u8;
                dst[di + 1] = ((g2 * a2 + g1 * k1) * inv).round().clamp(0.0, 255.0) as u8;
                dst[di + 2] = ((r2 * a2 + r1 * k1) * inv).round().clamp(0.0, 255.0) as u8;
                dst[di + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    /// 用缓存的磨砂底板把直通 ARGB 前景合成为 32bpp 预乘 ARGB。
    pub fn composite_backdrop(&self, backdrop: &Backdrop) {
        let (w, h) = (self.w as usize, self.h as usize);
        if backdrop.w != self.w || backdrop.h != self.h || backdrop.pixels.len() != w * h {
            return;
        }
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, w * h * 4) };
        for (p, bp) in pixels.chunks_exact_mut(4).zip(backdrop.pixels.iter()) {
            let fa = p[3];
            if fa == 0 || bp.mask == 0 {
                p.copy_from_slice(&bp.bg_premul);
                continue;
            }
            let fg = fa as f32 * (1.0 / 255.0);
            let inv = (1.0 - fg) * GLASS_ALPHA;
            if bp.mask == 255 {
                p[0] = (p[0] as f32 * fg + bp.tint[0] as f32 * inv).round() as u8;
                p[1] = (p[1] as f32 * fg + bp.tint[1] as f32 * inv).round() as u8;
                p[2] = (p[2] as f32 * fg + bp.tint[2] as f32 * inv).round() as u8;
                p[3] = ((fg + inv) * 255.0).round() as u8;
            } else {
                let m = bp.mask as f32 * (1.0 / 255.0);
                let sh = bp.shadow as f32 * (1.0 / 255.0);
                let a = m * (fg + inv) + (1.0 - m) * sh;
                for k in 0..3 {
                    let premul = p[k] as f32 * fg + bp.tint[k] as f32 * inv;
                    p[k] = (premul * m).round() as u8;
                }
                p[3] = (a * 255.0).round() as u8;
            }
        }
    }

    pub fn present(&self, hwnd: HWND, x: i32, y: i32) -> bool {
        unsafe {
            let pt = POINT { x, y };
            let size = SIZE { cx: self.w, cy: self.h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };
            UpdateLayeredWindow(hwnd, NULL, &pt, &size, self.hdc, &src, 0, &blend, ULW_ALPHA) != 0
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        let gp = &self.gp;
        unsafe {
            (gp.delete_graphics)(self.graphics);
            (gp.dispose_image)(self.bitmap);
            SelectObject(self.hdc, self.old);
            DeleteDC(self.hdc);
            DeleteObject(self.dib);
        }
    }
}

// 让更多真实壁纸透过底板，用少量模糊色保留玻璃质感。
// 限制浅色壁纸对底板的提亮，避免叠加后冲淡白色文字。
fn glass_color(bg: [f32; 3], u: f32, v: f32) -> [f32; 3] {
    let light = 5.0 * (1.0 - v) * (1.0 - u);
    std::array::from_fn(|k| bg[k] * 0.07 + [38.0, 20.0, 8.0][k] + light)
}

const TEXT: u32 = 0xFFFF_FFFF;
const SUB: u32 = 0xFFEA_F2FF;
const PILL_INACTIVE: u32 = 0xDEEA_F2FF;
const GLASS_ALPHA: f32 = 0.70;

struct Ctx<'a> {
    gp: &'a Gp,
    g: *mut c_void,
    s: f32,
}

impl Ctx<'_> {
    fn px(&self, v: f32) -> f32 {
        v * self.s
    }

    fn text(&self, s: &str, x: f32, y: f32, size: f32, color: u32, align: i32, bold: bool) {
        if s.is_empty() {
            return;
        }
        let gp = self.gp;
        let fams = families_for(s);
        let font = gp.font(fams, self.px(size), bold);
        let w = self.px(600.0);
        let h = self.px(size * 1.7);
        let rx = match align {
            ALIGN_CENTER => x - w / 2.0,
            ALIGN_FAR => x - w,
            _ => x,
        };
        let rect = RectF { X: rx, Y: y, Width: w, Height: h };
        let brush = gp.solid(color);
        gp.draw_text(self.g, s, rect, &font, &brush, align, ALIGN_NEAR);
        free_brush(gp, brush);
    }

    fn text_in_rect(&self, s: &str, rect: RectF, size: f32, color: u32, bold: bool) {
        if s.is_empty() {
            return;
        }
        let gp = self.gp;
        let fams = families_for(s);
        let font = gp.font(fams, self.px(size), bold);
        let brush = gp.solid(color);
        gp.draw_text(self.g, s, rect, &font, &brush, ALIGN_CENTER, ALIGN_CENTER);
        free_brush(gp, brush);
    }

    fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        let b = self.gp.solid(color);
        unsafe { (self.gp.fill_rectangle)(self.g, b.raw, x, y, w, h) };
        free_brush(self.gp, b);
    }

    fn pill_path(&self, x: f32, y: f32, w: f32, h: f32) -> Path<'_> {
        let r = h.min(w);
        let p = self.gp.path();
        p.arc(x, y, r, r, 90.0, 180.0)
            .arc(x + w - r, y, r, r, 270.0, 180.0)
            .close();
        p
    }

    fn fill_pill(&self, x: f32, y: f32, w: f32, h: f32, fill: u32, stroke: Option<u32>) {
        let p = self.pill_path(x, y, w, h);
        let b = self.gp.solid(fill);
        unsafe { (self.gp.fill_path)(self.g, b.raw, p.raw) };
        free_brush(self.gp, b);
        if let Some(sc) = stroke {
            let pen = self.gp.pen(sc, self.px(1.0).max(1.0));
            unsafe { (self.gp.draw_path)(self.g, pen.raw, p.raw) };
            free_pen(self.gp, pen);
        }
    }

    fn divider(&self, y: f32, color: u32) {
        let h = (1.0 * self.s).max(1.0);
        self.fill_rect(self.px(22.0), y, self.px((BASE_W - 44) as f32), h, color);
    }

    fn range_bar(&self, y: f32, low: f32, high: f32) {
        // 各日使用相同刻度；最短保留一个圆点。
        let start = self.px(163.0);
        let len = self.px(128.0);
        let y = y + self.px(16.0);
        let width = self.px(4.5);
        let track = self.gp.pen(0x35FF_FFFF, width);
        unsafe { (self.gp.draw_line)(self.g, track.raw, start, y, start + len, y) };
        free_pen(self.gp, track);

        let x = start + len * low;
        let span = (len * (high - low)).max(width);
        let left = (x - width / 2.0).min(start + len - span + width / 2.0);
        let rect = RectF { X: left, Y: y - width / 2.0, Width: span, Height: width };
        let brush = self.gp.line_brush(rect, 0xFF78_D8FF, 0xFFFF_D17C, GRADIENT_HORIZONTAL);
        let path = self.gp.path();
        path.arc(left, rect.Y, width, width, 90.0, 180.0)
            .arc(left + span - width, rect.Y, width, width, 270.0, 180.0).close();
        unsafe { (self.gp.fill_path)(self.g, brush.raw, path.raw) };
        free_brush(self.gp, brush);
    }

    fn fitted(&self, text: &str, size: f32, bold: bool, width: f32) -> String {
        let fams = families_for(text);
        let font = self.gp.font(fams, self.px(size), bold);
        let fits = |s: &str| self.gp.measure(self.g, s, &font, self.px(800.0), self.px(size * 2.0)).0 <= self.px(width);
        if fits(text) {
            return text.to_owned();
        }
        let mut short = text.chars().take(32).collect::<String>();
        while short.pop().is_some() {
            let candidate = format!("{short}…");
            if fits(&candidate) {
                return candidate;
            }
        }
        "…".to_owned()
    }

    // 天气图标（纯矢量，无外部资源）
    fn sun(&self, cx: f32, cy: f32, size: f32, color: u32) {
        let gp = self.gp;
        let r = size * 0.26;
        let b = gp.solid(color);
        unsafe { (gp.fill_ellipse)(self.g, b.raw, cx - r, cy - r, r * 2.0, r * 2.0) };
        free_brush(gp, b);
        let pen = gp.pen(color, size * 0.075);
        for k in 0..8 {
            let ang = (k as f32) * std::f32::consts::FRAC_PI_4;
            let (sx, sy) = (ang.cos(), ang.sin());
            unsafe {
                (gp.draw_line)(
                    self.g,
                    pen.raw,
                    cx + sx * size * 0.37,
                    cy + sy * size * 0.37,
                    cx + sx * size * 0.47,
                    cy + sy * size * 0.47,
                )
            };
        }
        free_pen(gp, pen);
    }

    fn moon(&self, cx: f32, cy: f32, size: f32, color: u32) {
        let gp = self.gp;
        let r = size * 0.30;
        let b = gp.solid(color);
        unsafe { (gp.fill_ellipse)(self.g, b.raw, cx - r, cy - r, r * 2.0, r * 2.0) };
        free_brush(gp, b);
        // 用 SourceCopy 擦出一个缺口 → 月牙
        if let Some(set_mode) = gp.set_compositing_mode {
            let er = size * 0.25;
            let clear = gp.solid(0);
            unsafe {
                set_mode(self.g, 1);
                (gp.fill_ellipse)(self.g, clear.raw, cx - er + size * 0.13, cy - er - size * 0.10, er * 2.0, er * 2.0);
                set_mode(self.g, 0);
            }
            free_brush(gp, clear);
        }
    }

    fn cloud(&self, cx: f32, cy: f32, w: f32, h: f32, color: u32) {
        let gp = self.gp;
        let x = cx - w / 2.0;
        let y = cy - h / 2.0;
        let path = gp.path();
        path.ellipse(x + 0.00 * w, y + 0.28 * h, 0.42 * w, 0.52 * h);
        path.ellipse(x + 0.24 * w, y + 0.05 * h, 0.50 * w, 0.72 * h);
        path.ellipse(x + 0.56 * w, y + 0.26 * h, 0.44 * w, 0.50 * h);
        path.rect(x + 0.08 * w, y + 0.48 * h, 0.84 * w, 0.32 * h);
        let b = gp.solid(color);
        unsafe { (gp.fill_path)(self.g, b.raw, path.raw) };
        free_brush(gp, b);
    }

    fn drops(&self, cx: f32, cy: f32, size: f32, color: u32, dots: bool) {
        let gp = self.gp;
        let pen = gp.pen(color, size * 0.07);
        let b = gp.solid(color);
        for i in 0..3 {
            let x = cx - size * 0.24 + (i as f32) * size * 0.24;
            if dots {
                let r = size * 0.045;
                unsafe { (gp.fill_ellipse)(self.g, b.raw, x - r, cy + size * 0.30 - r, r * 2.0, r * 2.0) };
            } else {
                unsafe {
                    (gp.draw_line)(self.g, pen.raw, x, cy + size * 0.22, x - size * 0.08, cy + size * 0.42)
                };
            }
        }
        free_pen(gp, pen);
        free_brush(gp, b);
    }

    fn bolt(&self, cx: f32, cy: f32, size: f32, color: u32) {
        let gp = self.gp;
        let p = gp.path();
        let s = size;
        p.poly(&[
            (cx + 0.03 * s, cy + 0.16 * s),
            (cx - 0.13 * s, cy + 0.42 * s),
            (cx - 0.02 * s, cy + 0.42 * s),
            (cx - 0.09 * s, cy + 0.64 * s),
            (cx + 0.14 * s, cy + 0.34 * s),
            (cx + 0.03 * s, cy + 0.34 * s),
            (cx + 0.11 * s, cy + 0.16 * s),
        ]);
        let b = gp.solid(color);
        unsafe { (gp.fill_path)(self.g, b.raw, p.raw) };
        free_brush(gp, b);
    }

    pub fn icon(&self, kind: Icon, cx: f32, cy: f32, size: f32) {
        let cloud = 0xFFF1_F7FF;
        let sun = 0xFFFF_CC56;
        let rain = 0xFF72_D7FF;
        match kind {
            Icon::ClearDay => self.sun(cx, cy, size, sun),
            Icon::ClearNight => self.moon(cx, cy, size, cloud),
            Icon::PartlyDay => {
                self.sun(cx - size * 0.16, cy - size * 0.16, size * 0.66, sun);
                self.cloud(cx + size * 0.07, cy + size * 0.12, size * 0.84, size * 0.60, cloud);
            }
            Icon::PartlyNight => {
                self.moon(cx - size * 0.18, cy - size * 0.18, size * 0.60, cloud);
                self.cloud(cx + size * 0.07, cy + size * 0.12, size * 0.84, size * 0.60, cloud);
            }
            Icon::Cloudy => self.cloud(cx, cy, size * 0.92, size * 0.66, cloud),
            Icon::Fog => {
                let pen = self.gp.pen(cloud, size * 0.085);
                for (i, w) in [0.78f32, 0.92, 0.66].iter().enumerate() {
                    let y = cy - size * 0.20 + (i as f32) * size * 0.20;
                    let half = size * w / 2.0;
                    unsafe { (self.gp.draw_line)(self.g, pen.raw, cx - half, y, cx + half, y) };
                }
                free_pen(self.gp, pen);
            }
            Icon::Drizzle => {
                self.cloud(cx, cy - size * 0.12, size * 0.92, size * 0.64, cloud);
                self.drops(cx, cy + size * 0.02, size * 0.80, rain, false);
            }
            Icon::Rain => {
                self.cloud(cx, cy - size * 0.14, size * 0.92, size * 0.64, cloud);
                self.drops(cx, cy, size, rain, false);
            }
            Icon::Snow => {
                self.cloud(cx, cy - size * 0.14, size * 0.92, size * 0.64, cloud);
                self.drops(cx, cy, size, cloud, true);
            }
            Icon::Thunder => {
                self.cloud(cx, cy - size * 0.11, size * 0.92, size * 0.62, cloud);
                self.bolt(cx, cy - size * 0.045, size * 0.81, sun);
            }
        }
    }
}

/// 计算顶部城市栏的精确逻辑布局（绘制与点击命中共用）。
pub fn layout_top_bar(gp: &Gp, canvas: &Canvas, cities: &[&str], scale: f32) -> TopBarLayout {
    let ctx = Ctx { gp, g: canvas.graphics, s: scale };
    let mut pills = Vec::with_capacity(cities.len());
    let mut cursor = 0.0f32;
    let gap = 5.0f32;
    let max_label_w = if cities.len() <= 1 { 260.0 } else { 96.0 };

    for (index, raw) in cities.iter().enumerate() {
        let label = ctx.fitted(raw, 13.5, true, max_label_w);
        let font = gp.font(families_for(&label), ctx.px(13.5), true);
        let tw = gp.measure(ctx.g, &label, &font, ctx.px(400.0), ctx.px(26.0)).0 / scale;
        let width = (tw + 18.0).clamp(40.0, max_label_w + 18.0);
        pills.push(PillRect { index, label, content_x: cursor, width });
        cursor += width + gap;
    }
    let total_width = if pills.is_empty() { 0.0 } else { cursor - gap };
    let add_rect = (326.0, 15.0, 24.0, 24.0);
    let overflow = total_width > 298.0;
    let (strip_left, strip_right, prev_rect, next_rect) = if overflow {
        (38.0, 302.0, Some((18.0, 15.0, 18.0, 24.0)), Some((304.0, 15.0, 18.0, 24.0)))
    } else {
        (22.0, 320.0, None, None)
    };
    TopBarLayout {
        pills,
        total_width,
        strip_left,
        strip_right,
        top: 14.0,
        bottom: 40.0,
        overflow,
        prev_rect,
        next_rect,
        add_rect,
    }
}

/// 仅绘制顶部固定城市切换栏 + 右下角缩放提示线（不清空画布，供静态和动画帧共用）。
pub fn draw_chrome(gp: &Gp, canvas: &Canvas, bar: &TopBarState<'_>, scale: f32) {
    let ctx = Ctx { gp, g: canvas.graphics, s: scale };

    // 右下角的两道短线提示可拖动，加载、离线和切换动画期间都保持稳定。
    let grip = gp.pen(0x99FF_FFFF, ctx.px(1.5).max(1.0));
    for length in [6.0, 12.0] {
        let x = ctx.px((BASE_W - 15) as f32);
        let y = ctx.px((BASE_H - 15) as f32);
        unsafe { (gp.draw_line)(ctx.g, grip.raw, x - ctx.px(length), y, x, y - ctx.px(length)) };
    }
    free_pen(gp, grip);

    let layout = bar.layout;
    let pill_y = ctx.px(15.0);
    let pill_h = ctx.px(24.0);

    // 顶部城市切换条
    if layout.pills.is_empty() {
        let label = ctx.fitted(bar.empty_label, 16.0, true, 292.0);
        ctx.text(&label, ctx.px(22.0), ctx.px(16.0), 16.0, TEXT, ALIGN_NEAR, true);
    } else {
        let clip_x = ctx.px(layout.strip_left - 1.0);
        let clip_y = ctx.px(12.0);
        let clip_w = ctx.px(layout.strip_right - layout.strip_left + 2.0);
        let clip_h = ctx.px(30.0);
        gp.set_clip_rect(ctx.g, clip_x, clip_y, clip_w, clip_h);

        // 先画平滑滑动的当前选中胶囊底色
        if let Some((px_x, px_w)) = bar.pill_span.or_else(|| layout.active_pill_span(bar.active)) {
            let x = ctx.px(layout.strip_left + px_x - bar.scroll_x);
            let w = ctx.px(px_w);
            ctx.fill_pill(x, pill_y, w, pill_h, 0x38FF_FFFF, Some(0x5EFF_FFFF));
        }

        // 画每个城市标签（悬停未选中项带柔和底光）
        for p in &layout.pills {
            let x = ctx.px(layout.strip_left + p.content_x - bar.scroll_x);
            let w = ctx.px(p.width);
            let is_active = p.index == bar.active;
            let is_hover = bar.hover == Some(BarHit::City(p.index));
            if !is_active && is_hover {
                ctx.fill_pill(x, pill_y, w, pill_h, 0x1EFF_FFFF, None);
            }
            let color = if is_active || is_hover { TEXT } else { PILL_INACTIVE };
            let rect = RectF { X: x, Y: pill_y - ctx.px(0.5), Width: w, Height: pill_h };
            ctx.text_in_rect(&p.label, rect, 13.5, color, is_active);
        }

        gp.reset_clip(ctx.g);

        // 溢出滚动时在左右可视边界做柔和渐隐，避免露出半截生硬裁切的字形。
        if layout.overflow {
            let view_w = layout.strip_right - layout.strip_left;
            let max_scroll = (layout.total_width - view_w).max(0.0);
            let fade_left = bar.scroll_x > 0.5;
            let fade_right = bar.scroll_x < max_scroll - 0.5;
            if fade_left || fade_right {
                let x0 = (layout.strip_left * scale).floor().max(0.0) as usize;
                let x1 = (layout.strip_right * scale).ceil().min(canvas.w as f32) as usize;
                let y0 = (12.0 * scale).floor().max(0.0) as usize;
                let y1 = (42.0 * scale).ceil().min(canvas.h as f32) as usize;
                let fade = (14.0 * scale).max(1.0);
                let w = canvas.w as usize;
                let pixels = unsafe {
                    std::slice::from_raw_parts_mut(canvas.bits, w * (canvas.h as usize) * 4)
                };
                for y in y0..y1 {
                    let row = y * w * 4;
                    for x in x0..x1 {
                        let mut k = 1.0f32;
                        if fade_left {
                            k = k.min(((x - x0) as f32 / fade).clamp(0.0, 1.0));
                        }
                        if fade_right {
                            k = k.min(((x1 - 1 - x) as f32 / fade).clamp(0.0, 1.0));
                        }
                        if k < 0.999 {
                            let i = row + x * 4 + 3;
                            pixels[i] = (pixels[i] as f32 * k).round() as u8;
                        }
                    }
                }
            }
        }

        // 城市较多溢出时显示左右切换箭头
        for (rect_opt, hit, dir) in [
            (layout.prev_rect, BarHit::Prev, -1.0f32),
            (layout.next_rect, BarHit::Next, 1.0f32),
        ] {
            if let Some((rx, ry, rw, rh)) = rect_opt {
                let hovered = bar.hover == Some(hit);
                if hovered {
                    ctx.fill_pill(ctx.px(rx), ctx.px(ry), ctx.px(rw), ctx.px(rh), 0x24FF_FFFF, None);
                }
                let cx = ctx.px(rx + rw * 0.5);
                let cy = ctx.px(ry + rh * 0.5);
                let dx = ctx.px(2.4) * dir;
                let dy = ctx.px(4.2);
                let pen = gp.pen(if hovered { TEXT } else { PILL_INACTIVE }, ctx.px(1.6).max(1.0));
                unsafe {
                    (gp.draw_line)(ctx.g, pen.raw, cx - dx, cy - dy, cx + dx, cy);
                    (gp.draw_line)(ctx.g, pen.raw, cx + dx, cy, cx - dx, cy + dy);
                }
                free_pen(gp, pen);
            }
        }
    }

    // 右侧「+」添加城市按钮
    let (ax, ay, aw, ah) = layout.add_rect;
    let add_hover = bar.hover == Some(BarHit::Add);
    ctx.fill_pill(
        ctx.px(ax),
        ctx.px(ay),
        ctx.px(aw),
        ctx.px(ah),
        if add_hover { 0x38FF_FFFF } else { 0x1DFF_FFFF },
        if add_hover { Some(0x66FF_FFFF) } else { Some(0x30FF_FFFF) },
    );
    let acx = ctx.px(ax + aw * 0.5);
    let acy = ctx.px(ay + ah * 0.5);
    let arm = ctx.px(4.8);
    let plus_pen = gp.pen(if add_hover { TEXT } else { SUB }, ctx.px(1.6).max(1.0));
    unsafe {
        (gp.draw_line)(ctx.g, plus_pen.raw, acx - arm, acy, acx + arm, acy);
        (gp.draw_line)(ctx.g, plus_pen.raw, acx, acy - arm, acx, acy + arm);
    }
    free_pen(gp, plus_pen);

    // 顶栏与可滑动天气主体之间的细分隔线
    ctx.divider(ctx.px(BODY_TOP), 0x28FF_FFFF);
}

/// 仅绘制天气卡片主体内容（BODY_TOP 以下，清空画布后绘制，便于单独快照做滑动过渡）。
pub fn draw_body(
    gp: &Gp,
    canvas: &Canvas,
    weather: Option<&Weather>,
    status: &str,
    scale: f32,
    now_label: &str,
) {
    let ctx = Ctx { gp, g: canvas.graphics, s: scale };
    let pad = ctx.px(22.0);
    let right = ctx.px((BASE_W - 22) as f32);

    // 右上角更新时间 / 状态提示
    if !now_label.is_empty() {
        let label = ctx.fitted(now_label, 12.0, false, 200.0);
        ctx.text(&label, right, ctx.px(52.0), 12.0, SUB, ALIGN_FAR, false);
    }

    let Some(wx) = weather else {
        let message = ctx.fitted(status, 16.0, false, 322.0);
        ctx.text(&message, ctx.px(BASE_W as f32 / 2.0), ctx.px(250.0), 16.0, SUB, ALIGN_CENTER, false);
        return;
    };

    let cur = &wx.current;
    let kind = code_to_icon(cur.code, cur.is_day);
    ctx.icon(kind, ctx.px(296.0), ctx.px(105.0), ctx.px(74.0));
    ctx.text(&temp_str(cur.temp), ctx.px(16.0), ctx.px(52.0), 62.0, TEXT, ALIGN_NEAR, false);

    let forecast_temp = |t: Option<f64>| t.map(temp_str).unwrap_or_else(|| "--".into());
    let hi = forecast_temp(wx.days.first().and_then(|d| d.tmax));
    let lo = forecast_temp(wx.days.first().and_then(|d| d.tmin));
    let condition = code_to_text(cur.code);
    let details = format!("体感 {}    ↑ {}   ↓ {}", temp_str(cur.feels), hi, lo);
    ctx.text(condition, pad, ctx.px(142.0), 16.5, TEXT, ALIGN_NEAR, true);
    ctx.text(&details, right, ctx.px(145.0), 13.5, SUB, ALIGN_FAR, false);

    ctx.divider(ctx.px(176.0), 0x44FF_FFFF);

    // 逐小时
    let cols = wx.hours.len().max(1) as f32;
    let col_w = ctx.px((BASE_W - 44) as f32) / cols;
    for (i, h) in wx.hours.iter().enumerate() {
        let cx = pad + col_w * (i as f32 + 0.5);
        ctx.text(&h.label, cx, ctx.px(188.0), 13.0, SUB, ALIGN_CENTER, false);
        if let (Some(code), Some(day)) = (h.code, h.is_day) {
            ctx.icon(code_to_icon(code, day), cx, ctx.px(228.0), ctx.px(30.0));
        }
        ctx.text(&forecast_temp(h.temp), cx, ctx.px(250.0), 15.0, TEXT, ALIGN_CENTER, false);
    }

    ctx.divider(ctx.px(284.0), 0x44FF_FFFF);

    // 逐日
    let bounds = wx.days.iter().filter_map(|d| d.tmin.zip(d.tmax))
        .filter(|(lo, hi)| lo <= hi)
        .reduce(|(a, b), (lo, hi)| (a.min(lo), b.max(hi)));
    for (i, d) in wx.days.iter().enumerate() {
        let y = ctx.px(293.0 + i as f32 * 34.0);
        ctx.text(&d.label, pad, y + ctx.px(5.0), 15.0, TEXT, ALIGN_NEAR, i == 0);
        if let Some(code) = d.code {
            ctx.icon(code_to_icon(code, true), ctx.px(90.0), y + ctx.px(16.0), ctx.px(26.0));
        }
        if let (Some((min, max)), Some(lo), Some(hi)) = (bounds, d.tmin, d.tmax) {
            if hi >= lo {
                let fraction = |t| if max > min { ((t - min) / (max - min)) as f32 } else { 0.5 };
                ctx.range_bar(y, fraction(lo), fraction(hi));
            }
        }
        ctx.text(&forecast_temp(d.tmin), ctx.px(148.0), y + ctx.px(5.0), 15.0, SUB, ALIGN_FAR, false);
        ctx.text(&forecast_temp(d.tmax), right, y + ctx.px(5.0), 15.0, TEXT, ALIGN_FAR, true);
    }

    ctx.divider(ctx.px(461.0), 0x44FF_FFFF);

    // 标签和值分行，三位数风速和较长的空气质量描述也有独立空间。
    let wind_unit = if wx.fahrenheit { "mph" } else { "km/h" };
    let humidity = format!("{}%", cur.humidity.round() as i32);
    let wind = format!("{} {}", cur.wind.round() as i32, wind_unit);
    let aqi = match wx.aqi {
        Some(v) => format!("{} {}", aqi_text(v), v.round() as i32),
        None => "--".to_string(),
    };
    for (x, label, value) in [(71.0, "湿度", humidity), (180.0, "风速", wind), (294.0, "空气质量", aqi)] {
        ctx.text(label, ctx.px(x), ctx.px(469.0), 12.0, SUB, ALIGN_CENTER, false);
        ctx.text(&value, ctx.px(x), ctx.px(486.0), 14.0, TEXT, ALIGN_CENTER, true);
    }
}

/// 城市切换的 Fluent 错峰滑入/淡出参数：(out_dx, in_dx, out_alpha, in_alpha)
pub fn transition_params(progress: f32, dir: f32, scale: f32) -> (i32, i32, f32, f32) {
    let t = progress.clamp(0.0, 1.0);
    let out_t = (t / 0.42).clamp(0.0, 1.0);
    let in_t = ((t - 0.22) / 0.78).clamp(0.0, 1.0);
    let out_ease = 1.0 - (1.0 - out_t).powi(2);
    let in_ease = 1.0 - (1.0 - in_t).powi(3);
    let out_dx = (-dir * 28.0 * scale * out_ease).round() as i32;
    let in_dx = (dir * 38.0 * scale * (1.0 - in_ease)).round() as i32;
    let out_alpha = (1.0 - out_t).powi(2);
    let in_alpha = in_ease;
    (out_dx, in_dx, out_alpha, in_alpha)
}

/// 静态完整绘制整个小组件
pub fn draw_widget(
    gp: &Gp,
    canvas: &Canvas,
    bar: &TopBarState<'_>,
    weather: Option<&Weather>,
    status: &str,
    scale: f32,
    now_label: &str,
) {
    canvas.clear(gp);
    draw_body(gp, canvas, weather, status, scale, now_label);
    draw_chrome(gp, canvas, bar, scale);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_text_is_legible_on_brightest_glass() {
        fn luminance(bgr: [f32; 3]) -> f32 {
            let [b, g, r] = bgr.map(|v| ((v / 255.0 + 0.055) / 1.055).powf(2.4));
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        let glass = glass_color([255.0; 3], 0.0, 0.0);
        let bg = glass.map(|v| (v * GLASS_ALPHA).round() + 255.0 - (255.0 * GLASS_ALPHA).round());
        let [b, g, r, _] = SUB.to_le_bytes();
        let ink = luminance([b as f32, g as f32, r as f32]);
        assert!((ink + 0.05) / (luminance(bg) + 0.05) >= 4.5);
    }

    #[test]
    fn top_bar_hit_and_scroll_centering() {
        let layout = TopBarLayout {
            pills: vec![
                PillRect { index: 0, label: "苏州".into(), content_x: 0.0, width: 60.0 },
                PillRect { index: 1, label: "上海".into(), content_x: 65.0, width: 60.0 },
                PillRect { index: 2, label: "乌鲁木齐".into(), content_x: 130.0, width: 90.0 },
                PillRect { index: 3, label: "呼和浩特".into(), content_x: 225.0, width: 90.0 },
            ],
            total_width: 315.0,
            strip_left: 38.0,
            strip_right: 302.0,
            top: 14.0,
            bottom: 40.0,
            overflow: true,
            prev_rect: Some((18.0, 15.0, 18.0, 24.0)),
            next_rect: Some((304.0, 15.0, 18.0, 24.0)),
            add_rect: (326.0, 15.0, 24.0, 24.0),
        };
        assert_eq!(layout.hit(335.0, 25.0, 0.0), Some(BarHit::Add));
        assert_eq!(layout.hit(25.0, 25.0, 0.0), Some(BarHit::Prev));
        assert_eq!(layout.hit(312.0, 25.0, 0.0), Some(BarHit::Next));
        assert_eq!(layout.hit(60.0, 25.0, 0.0), Some(BarHit::City(0)));

        let s_last = layout.target_scroll(3);
        assert!((s_last - 51.0).abs() < 0.01);
        assert_eq!(layout.hit(270.0, 25.0, s_last), Some(BarHit::City(3)));
        assert_eq!(layout.hit(200.0, 80.0, s_last), None);
    }

    #[test]
    fn renders_multicity_overflow_and_transition_without_artifacts() {
        use crate::weather::{Current, Day, Hour};
        let gp = Rc::new(Gp::load().expect("gdiplus"));
        let scale = 1.5f32;
        let w = (BASE_W as f32 * scale).round() as i32;
        let h = (BASE_H as f32 * scale).round() as i32;
        let canvas = Canvas::new(&gp, w, h).expect("canvas");
        let backdrop = Backdrop::build(&Frost::default(), w, h, scale);

        let sample_wx = |temp: f64, code: i32, is_day: bool| Weather {
            current: Current { temp, feels: temp - 1.0, humidity: 58.0, wind: 14.0, code, is_day },
            hours: vec![
                Hour { label: "14时".into(), temp: Some(temp), code: Some(code), is_day: Some(is_day) },
                Hour { label: "15时".into(), temp: Some(temp + 1.0), code: Some(2), is_day: Some(true) },
                Hour { label: "16时".into(), temp: Some(temp + 1.0), code: Some(3), is_day: Some(true) },
                Hour { label: "17时".into(), temp: Some(temp - 1.0), code: Some(61), is_day: Some(true) },
                Hour { label: "18时".into(), temp: Some(temp - 2.0), code: Some(0), is_day: Some(false) },
                Hour { label: "19时".into(), temp: Some(temp - 3.0), code: Some(2), is_day: Some(false) },
            ],
            days: vec![
                Day { label: "今天".into(), code: Some(code), tmax: Some(temp + 3.0), tmin: Some(temp - 5.0) },
                Day { label: "明天".into(), code: Some(2), tmax: Some(temp + 2.0), tmin: Some(temp - 4.0) },
                Day { label: "周六".into(), code: Some(61), tmax: Some(temp - 1.0), tmin: Some(temp - 6.0) },
                Day { label: "周日".into(), code: Some(0), tmax: Some(temp + 4.0), tmin: Some(temp - 3.0) },
                Day { label: "周一".into(), code: Some(3), tmax: Some(temp + 1.0), tmin: Some(temp - 5.0) },
            ],
            aqi: Some(42.0),
            fahrenheit: false,
        };

        let wx1 = sample_wx(22.0, 0, true);
        let wx2 = sample_wx(15.0, 61, false);

        // 1) 4 城市常规顶栏
        let layout4 = layout_top_bar(&gp, &canvas, &["苏州", "上海", "北京", "东京"], scale);
        assert!(!layout4.overflow);
        assert_eq!(layout4.pills.len(), 4);
        let bar4 = TopBarState {
            layout: &layout4,
            active: 0,
            pill_span: layout4.active_pill_span(0),
            scroll_x: 0.0,
            hover: Some(BarHit::City(1)),
            empty_label: "天气",
        };
        draw_widget(&gp, &canvas, &bar4, Some(&wx1), "", scale, "更新 14:20");
        canvas.composite_backdrop(&backdrop);
        let pixels4 = canvas.snapshot_argb();
        assert!(pixels4.chunks_exact(4).any(|p| p[3] > 200));

        // 2) 6 城市溢出顶栏 + 箭头
        let layout6 = layout_top_bar(
            &gp,
            &canvas,
            &["苏州", "上海", "北京", "杭州", "乌鲁木齐", "东京"],
            scale,
        );
        assert!(layout6.overflow);
        assert!(layout6.prev_rect.is_some() && layout6.next_rect.is_some());
        let scroll6 = layout6.target_scroll(4);
        let bar6 = TopBarState {
            layout: &layout6,
            active: 4,
            pill_span: layout6.active_pill_span(4),
            scroll_x: scroll6,
            hover: Some(BarHit::Add),
            empty_label: "天气",
        };
        draw_widget(&gp, &canvas, &bar6, Some(&wx2), "", scale, "更新 14:20");
        canvas.composite_backdrop(&backdrop);
        let pixels6 = canvas.snapshot_argb();

        // 3) 切换动画中段帧（50% 滑动 + 胶囊插值）
        canvas.clear(&gp);
        draw_body(&gp, &canvas, Some(&wx1), "", scale, "更新 14:20");
        let from_body = canvas.snapshot_argb();
        canvas.clear(&gp);
        draw_body(&gp, &canvas, Some(&wx2), "", scale, "更新 14:21");
        let to_body = canvas.snapshot_argb();
        let ease = 0.5f32;
        let p0 = layout4.active_pill_span(0).unwrap();
        let p1 = layout4.active_pill_span(1).unwrap();
        let mid_bar = TopBarState {
            layout: &layout4,
            active: 1,
            pill_span: Some((p0.0 + (p1.0 - p0.0) * ease, p0.1 + (p1.1 - p0.1) * ease)),
            scroll_x: 0.0,
            hover: None,
            empty_label: "天气",
        };
        canvas.clear(&gp);
        let (out_dx, in_dx, out_a, in_a) = transition_params(0.55, 1.0, scale);
        canvas.blend_body(&from_body, &to_body, out_dx, in_dx, out_a, in_a, scale);
        draw_chrome(&gp, &canvas, &mid_bar, scale);
        canvas.composite_backdrop(&backdrop);
        let pixels_mid = canvas.snapshot_argb();
        assert!(pixels_mid.chunks_exact(4).any(|p| p[3] > 200));
        assert!(pixels6.chunks_exact(4).any(|p| p[3] > 200));
    }
}
