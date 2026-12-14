// 画布（32bpp 预乘 DIB + 分层窗口）与 MSN 风格布局绘制。
use crate::ffi::*;
use crate::gdiplus::*;
use crate::theme::{families_for, has_cjk, rel_lum, Theme};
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

    /// 每次绘制后仅预乘一次，层级变化和拖动直接复用像素。
    pub fn premultiply(&self) {
        unsafe {
            let n = (self.w * self.h) as usize;
            let p = self.bits;
            for i in 0..n {
                let px = p.add(i * 4);
                let al = *px.add(3) as u32;
                if al == 255 {
                    continue;
                }
                *px = ((*px as u32 * al) / 255) as u8;
                *px.add(1) = ((*px.add(1) as u32 * al) / 255) as u8;
                *px.add(2) = ((*px.add(2) as u32 * al) / 255) as u8;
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

pub struct Ctx<'a> {
    pub gp: &'a Gp,
    pub g: *mut c_void,
    pub theme: &'a Theme,
    pub s: f32,
    /// 逐行线性相对亮度（0..1），按 BASE_H 等分。空表示只有全局主题。
    pub rows: &'a [f32],
    /// 逐行亮度标准差（线性）。空表示未知。
    pub row_sd: &'a [f32],
}

/// WCAG 对比度：L1 为较亮者，L2 为较暗者
fn contrast(l1: f32, l2: f32) -> f32 {
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// 目标对比度：正文 4.5:1，大字号（≥24px 或 ≥19px 粗体）3:1
fn target_contrast(size: f32, bold: bool) -> f32 {
    if size >= 24.0 || (bold && size >= 19.0) {
        3.0
    } else {
        4.5
    }
}

impl<'a> Ctx<'a> {
    fn px(&self, v: f32) -> f32 {
        v * self.s
    }

    /// 取 y 所在行的背景线性亮度；没有逐行数据时回退到全局主题亮度。
    fn row_lum(&self, y: f32) -> f32 {
        if self.rows.is_empty() {
            return if self.theme.dark_bg { 0.06 } else { 0.42 };
        }
        let idx = ((y / self.px(BASE_H as f32)) * self.rows.len() as f32) as usize;
        self.rows[idx.min(self.rows.len() - 1)]
    }

    /// 该行明暗混杂程度 0..1（标准差归一化）。越高说明该行背景越花，描边要越重。
    fn row_busy(&self, y: f32) -> f32 {
        if self.row_sd.is_empty() {
            return self.theme.busy;
        }
        let idx = ((y / self.px(BASE_H as f32)) * self.row_sd.len() as f32) as usize;
        let sd = self.row_sd[idx.min(self.row_sd.len() - 1)];
        (sd / 0.16).clamp(0.0, 1.0)
    }

    /// 按所在行背景重写前景色：先按原色算对比度，不达标就沿「白↔深」方向推到达标。
    /// 不做二值翻转 —— 翻转会把整行统一成纯白/纯黑，丢掉主题色的层次。
    fn adapt(&self, y: f32, color: u32, size: f32, bold: bool) -> u32 {
        let a = (color >> 24) & 0xFF;
        let r = (color >> 16) & 0xFF;
        let g = (color >> 8) & 0xFF;
        let b = color & 0xFF;
        let bg = self.row_lum(y);
        let ink_l = rel_lum(r as f32, g as f32, b as f32);
        let need = target_contrast(size, bold);
        let cur = contrast(ink_l, bg);
        // 已达标且不是过淡的半透明色：原样保留
        if cur >= need && a >= 150 {
            return color;
        }
        // 往哪个方向推取决于背景：亮底往深推，暗底往白推
        let to_white = bg < 0.18;
        let (tr, tg, tb) = if to_white { (255u32, 255u32, 255u32) } else { (0u32, 0u32, 0u32) };
        // 二分/步进找到刚好达标的混合比例，保留原色相
        let mut best = (tr, tg, tb);
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            let nr = (r as f32 + (tr as f32 - r as f32) * t).round() as u32;
            let ng = (g as f32 + (tg as f32 - g as f32) * t).round() as u32;
            let nb = (b as f32 + (tb as f32 - b as f32) * t).round() as u32;
            best = (nr, ng, nb);
            if contrast(rel_lum(nr as f32, ng as f32, nb as f32), bg) >= need {
                break;
            }
        }
        // 透明度一律拉满：半透明墨色在照片背景上等于直接降低对比度，
        // 层次感改由字号/字重/灰度承担，不再靠 alpha。
        let na = a.max(240);
        (na << 24) | (best.0 << 16) | (best.1 << 8) | best.2
    }

    /// 该行文字用的描边色与强度。
    ///
    /// 亮底**一律不加描边**：白色光晕会把深色笔画「泡」进亮背景里，
    /// 视觉上反而更糊（实测反馈「带白色边框的字看不清」）。
    /// 墨色本身已由 `adapt` 保证 WCAG 对比度，不需要再靠描边补。
    /// 暗底 + 亮字则始终带深色描边 —— 亮背景上白字没有深边压不住。
    fn row_shadow(&self, y: f32) -> (u32, u8, f32) {
        let bg = self.row_lum(y);
        if bg >= 0.18 {
            return (0, 0, 0.0); // 亮底：不描边
        }
        let busy = self.row_busy(y);
        let alpha = (130.0 + 90.0 * busy).clamp(130.0, 220.0) as u8;
        let radius = (1.2 + 1.0 * busy).max(1.2);
        (0xFF00_0000, alpha, radius)
    }

    /// 绘制带自适应阴影/光晕的文字。x 为左/中/右锚点，y 为顶部。
    pub fn text(&self, s: &str, x: f32, y: f32, size: f32, color: u32, align: i32, bold: bool, family: &str) {
        if s.is_empty() {
            return;
        }
        let gp = self.gp;
        let fams = families_for(family, has_cjk(s));
        let font = gp.font(&fams, self.px(size), bold);
        let w = self.px(600.0);
        let h = self.px(size * 1.7);
        let rx = match align {
            ALIGN_CENTER => x - w / 2.0,
            ALIGN_FAR => x - w,
            _ => x,
        };
        let rect = RectF { X: rx, Y: y, Width: w, Height: h };
        // 用文字视觉中线取样，避免顶部/底部落在不同行导致选色跳变
        let yc = y + h * 0.42;
        let color = self.adapt(yc, color, size, bold);
        let (shadow_rgb, shadow_alpha, shadow_radius) = self.row_shadow(yc);

        if shadow_alpha > 0 {
            let r = self.px(shadow_radius);
            // 多份叠加会累积不透明度，单份取 1/3 让光晕保持柔和
            let per = (shadow_alpha / 3).max(18);
            let sc = (shadow_rgb & 0x00FF_FFFF) | ((per as u32) << 24);
            let brush = gp.solid(sc);
            let offs: [(f32, f32); 8] = [
                (1.0, 0.0),
                (-1.0, 0.0),
                (0.0, 1.0),
                (0.0, -1.0),
                (0.7, 0.7),
                (-0.7, 0.7),
                (0.7, -0.7),
                (-0.7, -0.7),
            ];
            for (dx, dy) in offs {
                let sr = RectF { X: rect.X + dx * r, Y: rect.Y + dy * r, ..rect };
                gp.draw_text(self.g, s, sr, &font, &brush, align, ALIGN_NEAR);
            }
            free_brush(gp, brush);
        }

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
        self.fill_rect(self.px(22.0), y, self.px((BASE_W - 44) as f32), h, self.theme.dim);
    }

    // ---------- 天气图标（纯矢量，无外部资源） ----------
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
        let t = self.theme;
        // 图标按所在行背景重算：对比度不达标就沿白/深方向推，保留色相
        let cloud = self.adapt(cy, t.cloud, 24.0, false);
        let sun = self.adapt(cy, t.sun, 24.0, false);
        let rain = self.adapt(cy, t.rain, 24.0, false);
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
                self.cloud(cx, cy - size * 0.16, size * 0.92, size * 0.62, cloud);
                self.bolt(cx, cy - size * 0.02, size, self.adapt(cy, t.bolt, 24.0, false));
            }
        }
    }
}

/// 绘制整个小组件
pub fn draw_widget(
    gp: &Gp,
    canvas: &Canvas,
    theme: &Theme,
    weather: Option<&Weather>,
    status: &str,
    scale: f32,
    now_label: &str,
    rows: &[f32],
    row_sd: &[f32],
) {
    let ctx = Ctx { gp, g: canvas.graphics, theme, s: scale, rows, row_sd };
    canvas.clear(gp);

    // 极低不透明度的底：让整块区域可点击/可拖动，同时视觉上完全透明
    ctx.fill_rect(0.0, 0.0, ctx.px(BASE_W as f32), ctx.px(BASE_H as f32), argb(1, 0, 0, 0));

    let w = weather;
    let pad = ctx.px(22.0);
    let right = ctx.px((BASE_W - 22) as f32);

    // 顶部：城市 + 更新时间
    let city = w.map(|x| x.city.as_str()).unwrap_or("天气");
    ctx.text(city, pad, ctx.px(14.0), 18.0, theme.text, ALIGN_NEAR, true, theme.body_family);
    ctx.text(now_label, right, ctx.px(19.0), 13.0, theme.sub, ALIGN_FAR, false, theme.body_family);

    if w.is_none() {
        ctx.text(status, ctx.px(BASE_W as f32 / 2.0), ctx.px(200.0), 16.0, theme.sub, ALIGN_CENTER, false, theme.body_family);
        return;
    }
    let wx = w.unwrap();

    // 当前天气
    let cur = &wx.current;
    let kind = code_to_icon(cur.code, cur.is_day);
    ctx.icon(kind, ctx.px(62.0), ctx.px(94.0), ctx.px(88.0));
    ctx.text(&temp_str(cur.temp), ctx.px(124.0), ctx.px(34.0), 60.0, theme.text, ALIGN_NEAR, false, theme.display_family);
    ctx.text(code_to_text(cur.code), ctx.px(126.0), ctx.px(110.0), 16.0, theme.sub, ALIGN_NEAR, false, theme.body_family);

    let forecast_temp = |t: Option<f64>| t.map(temp_str).unwrap_or_else(|| "--".into());
    let hi = wx.days.first().and_then(|d| d.tmax);
    let lo = wx.days.first().and_then(|d| d.tmin);
    let line = format!(
        "体感 {}   最高 {}   最低 {}",
        temp_str(cur.feels),
        forecast_temp(hi),
        forecast_temp(lo)
    );
    ctx.text(&line, pad, ctx.px(148.0), 14.0, theme.sub, ALIGN_NEAR, false, theme.body_family);

    ctx.divider(ctx.px(176.0));

    // 逐小时
    let cols = wx.hours.len().max(1) as f32;
    let col_w = ctx.px((BASE_W - 44) as f32) / cols;
    for (i, h) in wx.hours.iter().enumerate() {
        let cx = pad + col_w * (i as f32 + 0.5);
        ctx.text(&h.label, cx, ctx.px(188.0), 13.0, theme.sub, ALIGN_CENTER, false, theme.body_family);
        if let (Some(code), Some(day)) = (h.code, h.is_day) {
            ctx.icon(code_to_icon(code, day), cx, ctx.px(228.0), ctx.px(30.0));
        }
        ctx.text(&forecast_temp(h.temp), cx, ctx.px(250.0), 15.0, theme.text, ALIGN_CENTER, false, theme.body_family);
    }

    ctx.divider(ctx.px(284.0));

    // 逐日
    for (i, d) in wx.days.iter().enumerate() {
        let y = ctx.px(296.0 + i as f32 * 36.0);
        ctx.text(&d.label, pad, y + ctx.px(5.0), 15.0, theme.text, ALIGN_NEAR, true, theme.body_family);
        if let Some(code) = d.code {
            ctx.icon(code_to_icon(code, true), ctx.px(106.0), y + ctx.px(16.0), ctx.px(26.0));
        }
        ctx.text(&forecast_temp(d.tmin), ctx.px(276.0), y + ctx.px(5.0), 15.0, theme.sub, ALIGN_FAR, false, theme.body_family);
        ctx.text(&forecast_temp(d.tmax), right, y + ctx.px(5.0), 15.0, theme.text, ALIGN_FAR, true, theme.body_family);
    }

    ctx.divider(ctx.px(470.0));

    // 底部指标
    let wind_unit = if wx.fahrenheit { "mph" } else { "km/h" };
    let fy = ctx.px(482.0);
    ctx.text(&format!("湿度 {}%", cur.humidity.round() as i32), pad, fy, 14.0, theme.sub, ALIGN_NEAR, true, theme.body_family);
    ctx.text(&format!("风 {} {}", cur.wind.round() as i32, wind_unit), ctx.px(BASE_W as f32 / 2.0), fy, 14.0, theme.sub, ALIGN_CENTER, true, theme.body_family);
    let aqi = match wx.aqi {
        Some(v) => format!("空气 {} {}", aqi_text(v), v.round() as i32),
        None => "空气 --".to_string(),
    };
    ctx.text(&aqi, right, fy, 14.0, theme.accent, ALIGN_FAR, true, theme.body_family);
}
