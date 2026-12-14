// 画布（32bpp 预乘 DIB + 分层窗口）与 MSN 风格布局绘制。
use crate::ffi::*;
use crate::gdiplus::*;
use crate::theme::{families_for, Frost};
use crate::weather::{aqi_text, code_to_icon, code_to_text, temp_str, Icon, Weather};
use std::ffi::c_void;
use std::rc::Rc;

pub const BASE_W: i32 = 372;
pub const BASE_H: i32 = 524;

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

    /// 前景为直通 ARGB。底板最后合成，月牙图标的透明缺口不会挖穿玻璃。
    pub fn composite(&self, frost: &Frost, scale: f32) {
        let (w, h) = (self.w as usize, self.h as usize);
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, w * h * 4) };
        let radius = 23.0 * scale;
        let inset = 5.0 * scale;
        let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
        for (y, row) in pixels.chunks_exact_mut(w * 4).enumerate() {
            let v = (y as f32 + 0.5) / h as f32;
            let dy = (y as f32 + 0.5 - cy).abs() - cy + inset + radius;
            for (x, p) in row.chunks_exact_mut(4).enumerate() {
                let u = (x as f32 + 0.5) / w as f32;
                let dx = (x as f32 + 0.5 - cx).abs() - cx + inset + radius;
                // 圆角矩形的有符号距离，边缘保留一个物理像素的抗锯齿。
                let d = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt()
                    + dx.max(dy).min(0.0) - radius;
                let mask = (0.5 - d).clamp(0.0, 1.0);
                let shadow = (1.0 - d.max(0.0) / inset).max(0.0).powi(2) * 0.24;
                let rim = (0.5 + d + scale).clamp(0.0, 1.0) * (0.32 - 0.18 * v);
                let bg = frost.color(u, v);
                let glass = glass_color(bg, u, v);
                let fg = p[3] as f32 / 255.0;
                let a = mask * (fg + (1.0 - fg) * GLASS_ALPHA) + (1.0 - mask) * shadow;
                for k in 0..3 {
                    let tint = glass[k] + (255.0 - glass[k]) * rim;
                    let premul = p[k] as f32 * fg + tint * (1.0 - fg) * GLASS_ALPHA;
                    p[k] = (premul * mask).round() as u8;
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

    fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, color: u32) {
        let b = self.gp.solid(color);
        unsafe { (self.gp.fill_rectangle)(self.g, b.raw, x, y, w, h) };
        free_brush(self.gp, b);
    }

    fn divider(&self, y: f32) {
        let h = (1.0 * self.s).max(1.0);
        self.fill_rect(self.px(22.0), y, self.px((BASE_W - 44) as f32), h, 0x44FF_FFFF);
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

/// 绘制整个小组件
pub fn draw_widget(
    gp: &Gp,
    canvas: &Canvas,
    weather: Option<&Weather>,
    status: &str,
    scale: f32,
    now_label: &str,
) {
    let ctx = Ctx { gp, g: canvas.graphics, s: scale };
    canvas.clear(gp);

    let pad = ctx.px(22.0);
    let right = ctx.px((BASE_W - 22) as f32);

    // 右下角的两道短线提示可拖动，加载和离线时同样可用。
    let grip = gp.pen(0x99FF_FFFF, ctx.px(1.5).max(1.0));
    for length in [6.0, 12.0] {
        let x = ctx.px((BASE_W - 15) as f32);
        let y = ctx.px((BASE_H - 15) as f32);
        unsafe { (gp.draw_line)(ctx.g, grip.raw, x - ctx.px(length), y, x, y - ctx.px(length)) };
    }
    free_pen(gp, grip);

    // 顶部：城市 + 更新时间
    let city = weather.map(|x| x.city.as_str()).unwrap_or("天气");
    let label_font = gp.font(families_for(now_label), ctx.px(13.0), false);
    let label_width = gp.measure(ctx.g, now_label, &label_font, ctx.px(328.0), ctx.px(24.0)).0;
    let city_width = 316.0 - label_width / scale;
    let city = ctx.fitted(city, 19.0, true, city_width);
    ctx.text(&city, pad, ctx.px(18.0), 19.0, TEXT, ALIGN_NEAR, true);
    ctx.text(now_label, right, ctx.px(23.0), 13.0, SUB, ALIGN_FAR, false);

    let Some(wx) = weather else {
        let message = ctx.fitted(status, 16.0, false, 322.0);
        ctx.text(&message, ctx.px(BASE_W as f32 / 2.0), ctx.px(240.0), 16.0, SUB, ALIGN_CENTER, false);
        return;
    };

    let cur = &wx.current;
    let kind = code_to_icon(cur.code, cur.is_day);
    ctx.icon(kind, ctx.px(293.0), ctx.px(91.0), ctx.px(83.0));
    ctx.text(&temp_str(cur.temp), ctx.px(16.0), ctx.px(39.0), 68.0, TEXT, ALIGN_NEAR, false);

    let forecast_temp = |t: Option<f64>| t.map(temp_str).unwrap_or_else(|| "--".into());
    let hi = forecast_temp(wx.days.first().and_then(|d| d.tmax));
    let lo = forecast_temp(wx.days.first().and_then(|d| d.tmin));
    let condition = code_to_text(cur.code);
    let details = format!("体感 {}    ↑ {}   ↓ {}", temp_str(cur.feels), hi, lo);
    ctx.text(condition, pad, ctx.px(134.0), 17.0, TEXT, ALIGN_NEAR, true);
    ctx.text(&details, right, ctx.px(136.0), 14.0, SUB, ALIGN_FAR, false);

    ctx.divider(ctx.px(176.0));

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

    ctx.divider(ctx.px(284.0));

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

    ctx.divider(ctx.px(461.0));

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
}
