use crate::ffi::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// 壁纸缩小到固定网格后做三次盒式模糊。只在壁纸、位置或 DPI 变化时重算。
const COLS: usize = 48;
const ROWS: usize = 68;
type Bgr = [f32; 3];

pub struct Frost(Vec<Bgr>);

impl Default for Frost {
    fn default() -> Self {
        Self::solid(67, 91, 121)
    }
}

impl Frost {
    fn solid(r: u8, g: u8, b: u8) -> Self {
        Self(vec![[b as f32, g as f32, r as f32]; COLS * ROWS])
    }

    // 双线性放大，避免在天空等渐变区域看见网格边界。
    pub fn color(&self, u: f32, v: f32) -> Bgr {
        let x = (u * COLS as f32 - 0.5).clamp(0.0, (COLS - 1) as f32);
        let y = (v * ROWS as f32 - 0.5).clamp(0.0, (ROWS - 1) as f32);
        let x0 = x as usize;
        let x1 = (x0 + 1).min(COLS - 1);
        let row = |j: usize| -> Bgr {
            let a: Bgr = self.0[j * COLS + x0];
            let b = self.0[j * COLS + x1];
            std::array::from_fn(|k| a[k] + (b[k] - a[k]) * x.fract())
        };
        let a = row(y as usize);
        let b = row((y as usize + 1).min(ROWS - 1));
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * y.fract())
    }
}

fn blur(pixels: &[u8], w: usize, h: usize) -> Frost {
    let mut cells = vec![[0.0; 3]; COLS * ROWS];
    let mut count = vec![0u32; cells.len()];
    for (y, row) in pixels.chunks_exact(w * 4).enumerate() {
        for (x, px) in row.chunks_exact(4).enumerate() {
            let i = (y * ROWS / h) * COLS + x * COLS / w;
            count[i] += 1;
            for k in 0..3 {
                cells[i][k] += px[k] as f32;
            }
        }
    }
    for (cell, n) in cells.iter_mut().zip(count) {
        for c in cell {
            *c /= n.max(1) as f32;
        }
    }
    let mut tmp = vec![[0.0; 3]; cells.len()];
    for _ in 0..3 {
        for (stride, length) in [(1, COLS), (COLS, ROWS)] {
            for (i, out) in tmp.iter_mut().enumerate() {
                let pos = (i / stride) % length;
                let lo = pos.saturating_sub(2);
                let hi = (pos + 2).min(length - 1);
                let start = i - pos * stride;
                for (k, channel) in out.iter_mut().enumerate() {
                    *channel = (lo..=hi).map(|j| cells[start + j * stride][k]).sum::<f32>()
                        / (hi - lo + 1) as f32;
                }
            }
            std::mem::swap(&mut tmp, &mut cells);
        }
    }
    Frost(cells)
}

unsafe fn compute(bits: *const u8, w: i32, h: i32) -> Frost {
    let pixels = std::slice::from_raw_parts(bits, w as usize * h as usize * 4);
    blur(pixels, w as usize, h as usize)
}

/// 读取注册表字符串值（HKCU\Control Panel\Desktop）
unsafe fn reg_str(name: &str) -> Option<String> {
    let sub = wide("Control Panel\\Desktop");
    let mut h: HANDLE = NULL;
    if RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut h) != 0 || h.is_null() {
        return None;
    }
    let key = wide(name);
    let mut ty: DWORD = 0;
    let mut len: DWORD = 0;
    let ok = RegQueryValueExW(h, key.as_ptr(), std::ptr::null_mut(), &mut ty, std::ptr::null_mut(), &mut len);
    if ok != 0 || len == 0 || ty != REG_SZ {
        RegCloseKey(h);
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    let ok2 = RegQueryValueExW(h, key.as_ptr(), std::ptr::null_mut(), &mut ty, buf.as_mut_ptr(), &mut len);
    RegCloseKey(h);
    if ok2 != 0 {
        return None;
    }
    let u: Vec<u16> = buf.chunks(2).take(len as usize / 2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
    let s = String::from_utf16_lossy(&u);
    let s = s.trim_end_matches('\0').to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

struct Wall {
    path: String,
    style: i32, // 0=居中 1=平铺 2=拉伸 6=适应 10=填充 22=跨屏
}

/// 读取当前壁纸路径与样式
unsafe fn wall_info() -> Option<Wall> {
    let mut buf = vec![0u16; 520];
    let n = SystemParametersInfoW(SPI_GETDESKWALLPAPER, buf.len() as UINT, buf.as_mut_ptr() as *mut std::ffi::c_void, 0);
    let mut path = if n != 0 { String::from_utf16_lossy(&buf) } else { String::new() };
    path = path.trim_end_matches('\0').to_string();
    if path.is_empty() {
        path = reg_str("WallPaper").unwrap_or_default();
    }
    if path.is_empty() {
        return None;
    }
    let style = if reg_str("TileWallpaper").as_deref() == Some("1") {
        1
    } else {
        reg_str("WallpaperStyle").and_then(|v| v.parse::<i32>().ok()).unwrap_or(10)
    };
    Some(Wall { path, style })
}

/// 采样小组件所在矩形背后的**桌面背景（壁纸）**。
/// 直接加载系统壁纸图片并按当前显示器的实际铺放方式渲染到离屏画布，
/// 全程不读取任何窗口/屏幕 DC —— 压在上面的应用窗口完全不影响配色判定。
pub fn sample(gp: &crate::gdiplus::Gp, x: i32, y: i32, w: i32, h: i32) -> Frost {
    if w <= 0 || h <= 0 {
        return Frost::default();
    }
    unsafe {
        let (load, gw, gh, draw) = match (gp.load_image_from_file, gp.get_image_width, gp.get_image_height, gp.draw_image_rect_i) {
            (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
            _ => return Frost::default(),
        };

        let wall = match wall_info() {
            Some(v) => v,
            None => {
                // 无壁纸：纯色桌面
                let c = GetSysColor(COLOR_DESKTOP);
                let (r, g, b) = (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
                return Frost::solid(r as u8, g as u8, b as u8);
            }
        };

        let file = wide(&wall.path);
        let mut img: *mut std::ffi::c_void = std::ptr::null_mut();
        if load(file.as_ptr(), &mut img) != 0 || img.is_null() {
            crate::dbg(&format!("wallpaper load failed: {}", wall.path));
            return Frost::default();
        }
        let mut iw: i32 = 0;
        let mut ih: i32 = 0;
        gw(img, &mut iw);
        gh(img, &mut ih);
        if iw <= 0 || ih <= 0 {
            (gp.dispose_image)(img);
            return Frost::default();
        }

        // 离屏画布：只渲染小组件矩形
        let mut bitmap: *mut std::ffi::c_void = std::ptr::null_mut();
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
        let mut dib_bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut dib_bits, NULL, 0);
        ReleaseDC(NULL, screen);
        if dib.is_null() || dib_bits.is_null() {
            (gp.dispose_image)(img);
            return Frost::default();
        }
        let bits = dib_bits as *mut u8;
        let st2 = (gp.create_bitmap_from_scan0)(w, h, w * 4, crate::gdiplus::PIXEL_FORMAT_32BPP_ARGB, bits, &mut bitmap);
        if st2 != 0 || bitmap.is_null() {
            DeleteObject(dib);
            (gp.dispose_image)(img);
            return Frost::default();
        }
        let mut g: *mut std::ffi::c_void = std::ptr::null_mut();
        if (gp.get_image_graphics_context)(bitmap, &mut g) != 0 || g.is_null() {
            (gp.dispose_image)(bitmap);
            DeleteObject(dib);
            (gp.dispose_image)(img);
            return Frost::default();
        }
        // 桌面底色（壁纸未铺满时的留边）
        let dc = GetSysColor(COLOR_DESKTOP);
        (gp.graphics_clear)(g, crate::gdiplus::argb(255, (dc & 0xFF) as u8, ((dc >> 8) & 0xFF) as u8, ((dc >> 16) & 0xFF) as u8));

        // 小组件所在显示器的屏幕矩形
        let mon = MonitorFromPoint(POINT { x: x + w / 2, y: y + h / 2 }, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as DWORD;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            mi.rcMonitor = RECT { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) };
        }
        let mr = if wall.style == 22 {
            let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
            RECT { left, top, right: left + GetSystemMetrics(SM_CXVIRTUALSCREEN), bottom: top + GetSystemMetrics(SM_CYVIRTUALSCREEN) }
        } else {
            mi.rcMonitor
        };
        let mw = (mr.right - mr.left) as f32;
        let mh = (mr.bottom - mr.top) as f32;
        let (fw, fh) = (iw as f32, ih as f32);

        // 按壁纸样式算出图片在屏幕上的目标矩形
        let (dx, dy, dw, dh) = match wall.style {
            2 => (mr.left as f32, mr.top as f32, mw, mh),
            6 => {
                let s = (mw / fw).min(mh / fh);
                let (dw, dh) = (fw * s, fh * s);
                (mr.left as f32 + (mw - dw) / 2.0, mr.top as f32 + (mh - dh) / 2.0, dw, dh)
            }
            0 => (mr.left as f32 + (mw - fw) / 2.0, mr.top as f32 + (mh - fh) / 2.0, fw, fh),
            1 => (mr.left as f32, mr.top as f32, fw, fh),
            _ => {
                // 10 填充 / 22 跨屏：等比放大铺满并居中裁切
                let s = (mw / fw).max(mh / fh);
                let (dw, dh) = (fw * s, fh * s);
                (mr.left as f32 + (mw - dw) / 2.0, mr.top as f32 + (mh - dh) / 2.0, dw, dh)
            }
        };

        if wall.style == 1 {
            // 平铺：铺满小组件矩形所需的全部瓦片
            let mut ty = dy + ((y as f32 - dy) / fh).floor() * fh;
            while ty < (y + h) as f32 {
                let mut tx = dx + ((x as f32 - dx) / fw).floor() * fw;
                while tx < (x + w) as f32 {
                    draw(g, img, (tx - x as f32).round() as i32, (ty - y as f32).round() as i32, iw, ih);
                    tx += fw;
                }
                ty += fh;
            }
        } else {
            draw(g, img, (dx - x as f32).round() as i32, (dy - y as f32).round() as i32, dw.round() as i32, dh.round() as i32);
        }

        (gp.delete_graphics)(g);
        (gp.dispose_image)(bitmap);
        let frost = compute(bits, w, h);
        DeleteObject(dib);
        (gp.dispose_image)(img);
        frost
    }
}

pub fn families_for(text: &str) -> &'static [&'static str] {
    if text.chars().any(|c| (c as u32) > 0x2E80) {
        &["Microsoft YaHei UI", "Microsoft YaHei"]
    } else {
        &["Segoe UI Semibold", "Segoe UI"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frost_softens_edges_but_keeps_distant_colors() {
        let mut pixels = vec![0u8; COLS * ROWS * 4];
        for row in pixels.chunks_exact_mut(COLS * 4) {
            row[COLS * 2..].fill(255);
        }
        let glass = blur(&pixels, COLS, ROWS);
        assert_eq!(glass.color(0.0, 0.0), [0.0; 3]);
        assert_eq!(glass.color(1.0, 1.0), [255.0; 3]);
        assert!((glass.color(0.5, 0.5)[0] - 127.5).abs() < 1.0);
    }
}
