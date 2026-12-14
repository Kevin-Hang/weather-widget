// 托盘 / 窗口图标：矢量绘制成 32bpp ARGB 位图后转 HICON（无外部 .ico 资源）。
use crate::ffi::*;
use crate::gdiplus::*;
use crate::weather::Icon;
use std::ffi::c_void;

struct G {
    gp: *const Gp,
    g: *mut c_void,
    size: i32,
    s: f32,
}

impl G {
    fn fill(&self, p: &Path, c: u32) {
        let b = unsafe { (*self.gp).solid(c) };
        unsafe { ((*self.gp).fill_path)(self.g, b.raw, p.raw) };
        free_brush(unsafe { &*self.gp }, b);
    }

    fn grad(&self, p: &Path, rect: RectF, c1: u32, c2: u32) {
        let b = unsafe { (*self.gp).line_brush(rect, c1, c2, GRADIENT_VERTICAL) };
        unsafe { ((*self.gp).fill_path)(self.g, b.raw, p.raw) };
        free_brush(unsafe { &*self.gp }, b);
    }

    fn circle(&self, cx: f32, cy: f32, r: f32, c: u32) {
        let b = unsafe { (*self.gp).solid(c) };
        unsafe { ((*self.gp).fill_ellipse)(self.g, b.raw, cx - r, cy - r, r * 2.0, r * 2.0) };
        free_brush(unsafe { &*self.gp }, b);
    }

    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, w: f32, c: u32) {
        let p = unsafe { (*self.gp).pen(c, w) };
        unsafe { ((*self.gp).draw_line)(self.g, p.raw, x1, y1, x2, y2) };
        free_pen(unsafe { &*self.gp }, p);
    }

    fn rrect(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> Path<'_> {
        let gp = unsafe { &*self.gp };
        let p = gp.path();
        p.start();
        p.arc(x, y, r * 2.0, r * 2.0, 180.0, 90.0);
        p.line(x + r, y, x + w - r, y);
        p.arc(x + w - r * 2.0, y, r * 2.0, r * 2.0, 270.0, 90.0);
        p.line(x + w, y + r, x + w, y + h - r);
        p.arc(x + w - r * 2.0, y + h - r * 2.0, r * 2.0, r * 2.0, 0.0, 90.0);
        p.line(x + w - r, y + h, x + r, y + h);
        p.arc(x, y + h - r * 2.0, r * 2.0, r * 2.0, 90.0, 90.0);
        p.line(x, y + h - r, x, y + r);
        p.close();
        p
    }

    fn cloud(&self, cx: f32, cy: f32, w: f32, h: f32, top: u32, bottom: u32) {
        let gp = unsafe { &*self.gp };
        let x = cx - w / 2.0;
        let y = cy - h / 2.0;
        let p = gp.path();
        p.ellipse(x + 0.00 * w, y + 0.28 * h, 0.42 * w, 0.52 * h);
        p.ellipse(x + 0.24 * w, y + 0.04 * h, 0.50 * w, 0.74 * h);
        p.ellipse(x + 0.56 * w, y + 0.26 * h, 0.44 * w, 0.50 * h);
        p.rect(x + 0.08 * w, y + 0.48 * h, 0.84 * w, 0.32 * h);
        let rect = RectF { X: x, Y: y, Width: w, Height: h };
        self.grad(&p, rect, top, bottom);
    }

    fn sun(&self, cx: f32, cy: f32, r: f32, rays: bool) {
        // 外发光
        self.circle(cx, cy, r * 1.30, argb(64, 255, 214, 102));
        let gp = unsafe { &*self.gp };
        let p = gp.path();
        p.ellipse(cx - r, cy - r, r * 2.0, r * 2.0);
        let rect = RectF { X: cx - r, Y: cy - r, Width: r * 2.0, Height: r * 2.0 };
        self.grad(&p, rect, argb(255, 255, 236, 130), argb(255, 255, 176, 32));
        if rays {
            for k in 0..8 {
                let ang = (k as f32) * std::f32::consts::FRAC_PI_4;
                let (dx, dy) = (ang.cos(), ang.sin());
                self.line(cx + dx * r * 1.46, cy + dy * r * 1.46, cx + dx * r * 1.80, cy + dy * r * 1.80, (0.115 * r * 2.0).max(1.0), argb(255, 255, 208, 76));
            }
        }
    }

    /// 月牙：先在离屏图层画满月再用 SourceCopy 挖缺口，最后整层贴回（不会擦穿底板）
    fn moon(&self, cx: f32, cy: f32, r: f32) {
        let gp = unsafe { &*self.gp };
        let n = self.size as usize;
        let mut buf = vec![0u8; n * n * 4];
        let mut bmp: *mut c_void = std::ptr::null_mut();
        let ok = unsafe {
            (gp.create_bitmap_from_scan0)(self.size, self.size, self.size * 4, PIXEL_FORMAT_32BPP_ARGB, buf.as_mut_ptr(), &mut bmp) == 0 && !bmp.is_null()
        };
        if !ok {
            return;
        }
        let mut lg: *mut c_void = std::ptr::null_mut();
        let ok2 = unsafe { (gp.get_image_graphics_context)(bmp, &mut lg) == 0 && !lg.is_null() };
        if !ok2 {
            unsafe { (gp.dispose_image)(bmp) };
            return;
        }
        unsafe {
            (gp.set_smoothing_mode)(lg, SMOOTHING_ANTIALIAS);
            (gp.set_pixel_offset_mode)(lg, PIXEL_OFFSET_HALF);
            (gp.graphics_clear)(lg, 0);

            let b = gp.solid(argb(255, 246, 248, 255));
            (gp.fill_ellipse)(lg, b.raw, cx - r, cy - r, r * 2.0, r * 2.0);
            free_brush(gp, b);

            if let Some(set_mode) = gp.set_compositing_mode {
                let clear = gp.solid(argb(0, 0, 0, 0));
                let er = r * 0.88;
                set_mode(lg, 1);
                (gp.fill_ellipse)(lg, clear.raw, cx - er + r * 0.46, cy - er - r * 0.30, er * 2.0, er * 2.0);
                set_mode(lg, 0);
                free_brush(gp, clear);
            }

            (gp.delete_graphics)(lg);
            if let Some(draw) = gp.draw_image_rect_i {
                draw(self.g, bmp, 0, 0, self.size, self.size);
            }
            (gp.dispose_image)(bmp);
        }
    }
}

fn draw(g: &G, kind: Icon) {
    let s = g.s;
    let m = s * 0.055; // 边距

    // 圆角徽标底：天空蓝渐变，任何任务栏配色下都清晰
    let badge = g.rrect(m, m, s - m * 2.0, s - m * 2.0, s * 0.235);
    let rect = RectF { X: m, Y: m, Width: s - m * 2.0, Height: s - m * 2.0 };
    let (c1, c2) = match kind {
        Icon::ClearNight | Icon::PartlyNight => (argb(255, 52, 66, 128), argb(255, 24, 32, 74)),
        Icon::Thunder => (argb(255, 72, 82, 110), argb(255, 38, 44, 66)),
        Icon::Rain | Icon::Drizzle | Icon::Snow => (argb(255, 78, 128, 196), argb(255, 40, 78, 148)),
        _ => (argb(255, 86, 176, 255), argb(255, 34, 110, 226)),
    };
    g.grad(&badge, rect, c1, c2);

    // 顶部柔和高光
    let gp = unsafe { &*g.gp };
    let hl = gp.path();
    hl.ellipse(s * 0.10, -s * 0.30, s * 0.80, s * 0.62);
    g.fill(&hl, argb(38, 255, 255, 255));

    let white_top = argb(255, 255, 255, 255);
    let white_bot = argb(255, 214, 228, 246);
    let rain = argb(255, 190, 228, 255);
    let bolt = argb(255, 255, 214, 64);

    match kind {
        Icon::ClearDay => {
            g.sun(s * 0.50, s * 0.50, s * 0.205, true);
        }
        Icon::ClearNight => {
            g.moon(s * 0.50, s * 0.50, s * 0.235);
            g.circle(s * 0.74, s * 0.28, s * 0.022, argb(230, 255, 255, 255));
            g.circle(s * 0.26, s * 0.32, s * 0.016, argb(200, 255, 255, 255));
        }
        Icon::PartlyDay => {
            g.sun(s * 0.385, s * 0.375, s * 0.150, true);
            g.cloud(s * 0.545, s * 0.615, s * 0.64, s * 0.45, white_top, white_bot);
        }
        Icon::PartlyNight => {
            g.moon(s * 0.365, s * 0.355, s * 0.165);
            g.cloud(s * 0.545, s * 0.615, s * 0.64, s * 0.45, white_top, white_bot);
        }
        Icon::Cloudy => {
            g.cloud(s * 0.545, s * 0.445, s * 0.56, s * 0.40, argb(150, 255, 255, 255), argb(130, 220, 232, 248));
            g.cloud(s * 0.475, s * 0.585, s * 0.66, s * 0.46, white_top, white_bot);
        }
        Icon::Fog => {
            g.cloud(s * 0.475, s * 0.415, s * 0.66, s * 0.44, white_top, white_bot);
            let w = (s * 0.075).max(1.0);
            g.line(s * 0.22, s * 0.695, s * 0.74, s * 0.695, w, argb(235, 255, 255, 255));
            g.line(s * 0.29, s * 0.805, s * 0.66, s * 0.805, w, argb(200, 255, 255, 255));
        }
        Icon::Drizzle | Icon::Rain => {
            g.cloud(s * 0.475, s * 0.385, s * 0.66, s * 0.44, white_top, white_bot);
            let w = (s * 0.072).max(1.0);
            let n = if matches!(kind, Icon::Rain) { 3 } else { 2 };
            for i in 0..n {
                let x = s * (0.31 + i as f32 * 0.165);
                g.line(x, s * 0.655, x - s * 0.055, s * 0.825, w, rain);
            }
        }
        Icon::Snow => {
            g.cloud(s * 0.475, s * 0.385, s * 0.66, s * 0.44, white_top, white_bot);
            for i in 0..3 {
                let x = s * (0.31 + i as f32 * 0.165);
                g.circle(x, s * 0.735, s * 0.045, argb(245, 255, 255, 255));
            }
        }
        Icon::Thunder => {
            g.cloud(s * 0.475, s * 0.375, s * 0.66, s * 0.44, white_top, white_bot);
            let gp2 = unsafe { &*g.gp };
            let p = gp2.path();
            let (cx, cy, k) = (s * 0.475, s * 0.60, s);
            p.poly(&[
                (cx + 0.10 * k, cy - 0.02 * k),
                (cx - 0.12 * k, cy + 0.17 * k),
                (cx + 0.01 * k, cy + 0.17 * k),
                (cx - 0.08 * k, cy + 0.32 * k),
                (cx + 0.15 * k, cy + 0.10 * k),
                (cx + 0.02 * k, cy + 0.10 * k),
            ]);
            g.fill(&p, bolt);
        }
    }
}

/// 生成 HICON（尺寸取系统小图标尺寸，矢量绘制保证清晰）
pub unsafe fn make_icon(gp: &Gp, kind: Icon, size: i32) -> HICON {
    let size = size.clamp(16, 256);
    let screen = GetDC(NULL);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
            biWidth: size,
            biHeight: -size,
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
        return NULL;
    }

    let mut bitmap: *mut c_void = std::ptr::null_mut();
    if (gp.create_bitmap_from_scan0)(size, size, size * 4, PIXEL_FORMAT_32BPP_ARGB, bits as *mut u8, &mut bitmap) != 0 || bitmap.is_null() {
        DeleteObject(dib);
        return NULL;
    }
    let mut graphics: *mut c_void = std::ptr::null_mut();
    if (gp.get_image_graphics_context)(bitmap, &mut graphics) != 0 || graphics.is_null() {
        (gp.dispose_image)(bitmap);
        DeleteObject(dib);
        return NULL;
    }
    (gp.set_smoothing_mode)(graphics, SMOOTHING_ANTIALIAS);
    (gp.set_pixel_offset_mode)(graphics, PIXEL_OFFSET_HALF);
    (gp.set_compositing_quality)(graphics, COMPOSITING_QUALITY_HIGH);
    (gp.graphics_clear)(graphics, 0);

    let g = G { gp, g: graphics, size, s: size as f32 };
    draw(&g, kind);

    (gp.delete_graphics)(graphics);
    (gp.dispose_image)(bitmap);

    // 1bpp 掩码（32bpp ARGB 图标仍需提供，置 0 即可）
    let mbmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 1,
            biCompression: 0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrReserved: 0,
        },
        bmiColors: [0; 3],
    };
    let mut mbits: *mut c_void = std::ptr::null_mut();
    let mask = CreateDIBSection(NULL, &mbmi, DIB_RGB_COLORS, &mut mbits, NULL, 0);
    if mask.is_null() || mbits.is_null() {
        DeleteObject(dib);
        return NULL;
    }
    std::ptr::write_bytes(mbits as *mut u8, 0, ((size + 31) / 32 * 4 * size) as usize);

    let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: dib };
    let icon = CreateIconIndirect(&info);
    DeleteObject(mask);
    DeleteObject(dib);
    icon
}

/// 调试用：把图标渲染成 24bpp BMP（棋盘格底，便于观察透明度）
pub unsafe fn dump_icon_bmp(gp: &Gp, kind: Icon, size: i32, path: &str) {
    let size = size.clamp(16, 512);
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
            biWidth: size,
            biHeight: -size,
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
    let dib = CreateDIBSection(NULL, &bmi, DIB_RGB_COLORS, &mut bits, NULL, 0);
    if dib.is_null() || bits.is_null() {
        return;
    }
    let mut bitmap: *mut c_void = std::ptr::null_mut();
    if (gp.create_bitmap_from_scan0)(size, size, size * 4, PIXEL_FORMAT_32BPP_ARGB, bits as *mut u8, &mut bitmap) != 0 || bitmap.is_null() {
        DeleteObject(dib);
        return;
    }
    let mut graphics: *mut c_void = std::ptr::null_mut();
    if (gp.get_image_graphics_context)(bitmap, &mut graphics) != 0 || graphics.is_null() {
        (gp.dispose_image)(bitmap);
        DeleteObject(dib);
        return;
    }
    (gp.set_smoothing_mode)(graphics, SMOOTHING_ANTIALIAS);
    (gp.set_pixel_offset_mode)(graphics, PIXEL_OFFSET_HALF);
    (gp.set_compositing_quality)(graphics, COMPOSITING_QUALITY_HIGH);
    (gp.graphics_clear)(graphics, 0);
    let g = G { gp, g: graphics, size, s: size as f32 };
    draw(&g, kind);
    (gp.delete_graphics)(graphics);
    (gp.dispose_image)(bitmap);

    // 合成到棋盘格底
    let src = bits as *const u8;
    let row = ((size * 3 + 3) / 4) * 4;
    let mut out = vec![0u8; (row * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let p = src.add(((y * size + x) * 4) as usize);
            let (b, gg, r, al) = (*p as u32, *p.add(1) as u32, *p.add(2) as u32, *p.add(3) as u32);
            let chk = if ((x / 8) + (y / 8)) % 2 == 0 { 60u32 } else { 90u32 };
            let o = ((size - 1 - y) * row + x * 3) as usize;
            out[o] = ((b * al + chk * (255 - al)) / 255) as u8;
            out[o + 1] = ((gg * al + chk * (255 - al)) / 255) as u8;
            out[o + 2] = ((r * al + chk * (255 - al)) / 255) as u8;
        }
    }
    let mut f = Vec::new();
    f.extend_from_slice(b"BM");
    f.extend_from_slice(&(54u32 + out.len() as u32).to_le_bytes());
    f.extend_from_slice(&0u32.to_le_bytes());
    f.extend_from_slice(&54u32.to_le_bytes());
    f.extend_from_slice(&40u32.to_le_bytes());
    f.extend_from_slice(&size.to_le_bytes());
    f.extend_from_slice(&size.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&24u16.to_le_bytes());
    f.extend_from_slice(&0u32.to_le_bytes());
    f.extend_from_slice(&(out.len() as u32).to_le_bytes());
    f.extend_from_slice(&[0u8; 16]);
    f.extend_from_slice(&out);
    let _ = std::fs::write(path, f);
    DeleteObject(dib);
}

/// 托盘小图标边长
pub unsafe fn small_icon_size() -> i32 {
    let v = GetSystemMetrics(SM_CXSMICON);
    if v <= 0 {
        16
    } else {
        v
    }
}
