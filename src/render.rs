// 画布（32bpp 预乘 DIB + 分层窗口）与 MSN 风格布局绘制。
use crate::ffi::*;
use crate::gdiplus::*;
use crate::theme::{families_for, has_cjk, Theme};
use crate::weather::{aqi_text, code_to_icon, code_to_text, temp_str, Icon, Weather};
use std::ffi::c_void;

pub const BASE_W: i32 = 372;
pub const BASE_H: i32 = 524;

pub struct Canvas {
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
    pub fn new(gp: &Gp, w: i32, h: i32) -> Option<Canvas> {
        unsafe {
            let screen = GetDC(NULL);
            let mut bmi = BITMAPINFO {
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
            let old = SelectObject(hdc, dib);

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

            Some(Canvas { hdc, dib, old, bits: bits as *mut u8, w, h, bitmap, graphics })
        }
    }

    pub fn clear(&self, gp: &Gp) {
        unsafe { (gp.graphics_clear)(self.graphics, 0) };
    }

    /// 预乘 alpha 后推送到分层窗口
    pub fn present(&self, hwnd: HWND, x: i32, y: i32) {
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
            let pt = POINT { x, y };
            let size = SIZE { cx: self.w, cy: self.h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };
            let ok = UpdateLayeredWindow(hwnd, NULL, &pt, &size, self.hdc, &src, 0, &blend, ULW_ALPHA);
            let _ = ok;
        }
    }

    pub fn destroy(&self, gp: &Gp) {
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
}

impl<'a> Ctx<'a> {
    fn px(&self, v: f32) -> f32 {
        v * self.s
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

        if self.theme.shadow_alpha > 0 {
            let r = self.px(self.theme.shadow_radius);
            // 多份叠加会累积不透明度，单份取 1/3 让光晕保持柔和
            let per = (self.theme.shadow_alpha / 3).max(18);
            let sc = (self.theme.shadow & 0x00FF_FFFF) | ((per as u32) << 24);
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
        match kind {
            Icon::ClearDay => self.sun(cx, cy, size, t.sun),
            Icon::ClearNight => self.moon(cx, cy, size, t.cloud),
            Icon::PartlyDay => {
                self.sun(cx - size * 0.16, cy - size * 0.16, size * 0.66, t.sun);
                self.cloud(cx + size * 0.07, cy + size * 0.12, size * 0.84, size * 0.60, t.cloud);
            }
            Icon::PartlyNight => {
                self.moon(cx - size * 0.18, cy - size * 0.18, size * 0.60, t.cloud);
                self.cloud(cx + size * 0.07, cy + size * 0.12, size * 0.84, size * 0.60, t.cloud);
            }
            Icon::Cloudy => self.cloud(cx, cy, size * 0.92, size * 0.66, t.cloud),
            Icon::Fog => {
                let pen = self.gp.pen(t.cloud, size * 0.085);
                for (i, w) in [0.78f32, 0.92, 0.66].iter().enumerate() {
                    let y = cy - size * 0.20 + (i as f32) * size * 0.20;
                    let half = size * w / 2.0;
                    unsafe { (self.gp.draw_line)(self.g, pen.raw, cx - half, y, cx + half, y) };
                }
                free_pen(self.gp, pen);
            }
            Icon::Drizzle => {
                self.cloud(cx, cy - size * 0.12, size * 0.92, size * 0.64, t.cloud);
                self.drops(cx, cy + size * 0.02, size * 0.80, t.rain, false);
            }
            Icon::Rain => {
                self.cloud(cx, cy - size * 0.14, size * 0.92, size * 0.64, t.cloud);
                self.drops(cx, cy, size, t.rain, false);
            }
            Icon::Snow => {
                self.cloud(cx, cy - size * 0.14, size * 0.92, size * 0.64, t.cloud);
                self.drops(cx, cy, size, t.cloud, true);
            }
            Icon::Thunder => {
                self.cloud(cx, cy - size * 0.16, size * 0.92, size * 0.62, t.cloud);
                self.bolt(cx, cy - size * 0.02, size, t.bolt);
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
) {
    let ctx = Ctx { gp, g: canvas.graphics, theme, s: scale };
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

    let hi = wx.days.first().map(|d| d.tmax).unwrap_or(cur.temp);
    let lo = wx.days.first().map(|d| d.tmin).unwrap_or(cur.temp);
    let line = format!(
        "体感 {}   最高 {}   最低 {}",
        temp_str(cur.feels),
        temp_str(hi),
        temp_str(lo)
    );
    ctx.text(&line, pad, ctx.px(148.0), 14.0, theme.sub, ALIGN_NEAR, false, theme.body_family);

    ctx.divider(ctx.px(176.0));

    // 逐小时
    let cols = wx.hours.len().max(1) as f32;
    let col_w = ctx.px((BASE_W - 44) as f32) / cols;
    for (i, h) in wx.hours.iter().enumerate() {
        let cx = pad + col_w * (i as f32 + 0.5);
        ctx.text(&h.label, cx, ctx.px(188.0), 13.0, theme.sub, ALIGN_CENTER, false, theme.body_family);
        ctx.icon(code_to_icon(h.code, h.is_day), cx, ctx.px(228.0), ctx.px(30.0));
        ctx.text(&temp_str(h.temp), cx, ctx.px(250.0), 15.0, theme.text, ALIGN_CENTER, false, theme.body_family);
    }

    ctx.divider(ctx.px(284.0));

    // 逐日
    for (i, d) in wx.days.iter().enumerate() {
        let y = ctx.px(296.0 + i as f32 * 36.0);
        ctx.text(&d.label, pad, y + ctx.px(5.0), 15.0, theme.text, ALIGN_NEAR, false, theme.body_family);
        ctx.icon(code_to_icon(d.code, true), ctx.px(106.0), y + ctx.px(16.0), ctx.px(26.0));
        ctx.text(&temp_str(d.tmin), ctx.px(276.0), y + ctx.px(5.0), 15.0, theme.sub, ALIGN_FAR, false, theme.body_family);
        ctx.text(&temp_str(d.tmax), right, y + ctx.px(5.0), 15.0, theme.text, ALIGN_FAR, false, theme.body_family);
    }

    ctx.divider(ctx.px(470.0));

    // 底部指标
    let wind_unit = if wx.fahrenheit { "mph" } else { "km/h" };
    let fy = ctx.px(482.0);
    ctx.text(&format!("湿度 {}%", cur.humidity.round() as i32), pad, fy, 14.0, theme.sub, ALIGN_NEAR, false, theme.body_family);
    ctx.text(&format!("风 {} {}", cur.wind.round() as i32, wind_unit), ctx.px(BASE_W as f32 / 2.0), fy, 14.0, theme.sub, ALIGN_CENTER, false, theme.body_family);
    let aqi = match wx.aqi {
        Some(v) => format!("空气 {} {}", aqi_text(v), v.round() as i32),
        None => "空气 --".to_string(),
    };
    ctx.text(&aqi, right, fy, 14.0, theme.accent, ALIGN_FAR, false, theme.body_family);
}
