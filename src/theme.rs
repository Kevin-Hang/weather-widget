// 背景采样 + 自适应配色/字体方案。
// 思路：取小组件所在矩形背后的桌面像素 → 统计亮度、局部对比度（"杂乱度"）与冷暖 → 决定深/浅文字、阴影强度、字重。
use crate::ffi::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug)]
pub struct BgStats {
    pub lum: f32,   // 平均亮度 0..1
    pub std: f32,   // 亮度标准差
    pub edge: f32,  // 相邻像素平均亮度差（杂乱度）
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub ok: bool,
    /// 逐行**线性相对亮度**（WCAG 口径，0..1），自上而下。
    /// 组件跨越明暗两区时，单一全局色会让一半文字看不清。
    pub rows: [f32; ROWS],
    /// 逐行亮度标准差（线性）。该行明暗混杂程度，越大越需要重描边。
    pub row_sd: [f32; ROWS],
}

pub const ROWS: usize = 24;

impl Default for BgStats {
    fn default() -> Self {
        BgStats {
            lum: 0.5,
            std: 0.1,
            edge: 0.03,
            r: 128.0,
            g: 128.0,
            b: 128.0,
            ok: false,
            rows: [0.5; ROWS],
            row_sd: [0.0; ROWS],
        }
    }
}

/// sRGB 8bit → 线性值查表（逐像素都要用，避免 powf）
fn lin_lut() -> [f32; 256] {
    let mut t = [0f32; 256];
    for (i, slot) in t.iter_mut().enumerate() {
        let c = i as f32 / 255.0;
        *slot = if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    }
    t
}

unsafe fn compute(bits: *const u8, w: i32, h: i32) -> BgStats {
    let mut s = BgStats {
        lum: 0.0,
        std: 0.0,
        edge: 0.0,
        r: 0.0,
        g: 0.0,
        b: 0.0,
        ok: true,
        rows: [0.0; ROWS],
        row_sd: [0.0; ROWS],
    };
    if bits.is_null() || w <= 0 || h <= 0 {
        return BgStats::default();
    }
    let lut = lin_lut();
    let mut row_sum = [0f32; ROWS];
    let mut row_sum2 = [0f32; ROWS];
    let mut row_n = [0f32; ROWS];
    let mut n = 0f32;
    let mut sum = 0f32;
    let mut sum2 = 0f32;
    let mut edge_sum = 0f32;
    let mut edge_n = 0f32;
    let mut max_channel = 0u8;
    let step = 2i32;
    let mut y = 0;
    while y < h {
        let mut x = 0;
        while x < w {
            let p = bits.add(((y * w + x) * 4) as usize);
            let b = *p;
            let g = *p.add(1);
            let r = *p.add(2);
            max_channel = max_channel.max(r).max(g).max(b);
            let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;
            sum += lum;
            sum2 += lum * lum;
            // 逐行统计走线性空间：文字对比度必须按 WCAG 线性亮度算，
            // 用 gamma 空间平均值会系统性误判深/浅底。
            let rl = 0.2126 * lut[r as usize] + 0.7152 * lut[g as usize] + 0.0722 * lut[b as usize];
            let ri = ((y as f32 / h as f32) * ROWS as f32) as usize;
            let ri = ri.min(ROWS - 1);
            row_sum[ri] += rl;
            row_sum2[ri] += rl * rl;
            row_n[ri] += 1.0;
            s.r += r as f32;
            s.g += g as f32;
            s.b += b as f32;
            n += 1.0;
            if x + step < w {
                let p2 = bits.add(((y * w + x + step) * 4) as usize);
                let lum2 = (0.2126 * *p2.add(2) as f32 + 0.7152 * *p2.add(1) as f32 + 0.0722 * *p2 as f32) / 255.0;
                edge_sum += (lum - lum2).abs();
                edge_n += 1.0;
            }
            x += step;
        }
        y += step;
    }
    if n < 1.0 {
        return BgStats::default();
    }
    s.lum = sum / n;
    let var = (sum2 / n) - s.lum * s.lum;
    s.std = var.max(0.0).sqrt();
    s.edge = if edge_n > 0.0 { edge_sum / edge_n } else { 0.0 };
    s.r /= n;
    s.g /= n;
    s.b /= n;
    let global_rl = rel_lum(s.r, s.g, s.b);
    for i in 0..ROWS {
        if row_n[i] > 0.0 {
            let m = row_sum[i] / row_n[i];
            s.rows[i] = m;
            s.row_sd[i] = ((row_sum2[i] / row_n[i]) - m * m).max(0.0).sqrt();
        } else {
            s.rows[i] = global_rl;
            s.row_sd[i] = 0.0;
        }
    }
    if max_channel == 0 {
        s.ok = false; // 桌面 DC 取到空白
    }
    s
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
    let style = reg_str("WallpaperStyle").and_then(|v| v.parse::<i32>().ok()).unwrap_or(10);
    Some(Wall { path, style })
}

/// 采样小组件所在矩形背后的**桌面背景（壁纸）**。
/// 直接加载系统壁纸图片并按当前显示器的实际铺放方式渲染到离屏画布，
/// 全程不读取任何窗口/屏幕 DC —— 压在上面的应用窗口完全不影响配色判定。
pub fn sample(gp: &crate::gdiplus::Gp, x: i32, y: i32, w: i32, h: i32) -> BgStats {
    unsafe {
        let (load, gw, gh, draw) = match (gp.load_image_from_file, gp.get_image_width, gp.get_image_height, gp.draw_image_rect_i) {
            (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
            _ => return BgStats::default(),
        };

        let wall = match wall_info() {
            Some(v) => v,
            None => {
                // 无壁纸：纯色桌面
                let c = GetSysColor(COLOR_DESKTOP);
                let (r, g, b) = (c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF);
                let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;
                let rl = rel_lum(r as f32, g as f32, b as f32);
                return BgStats {
                    lum,
                    std: 0.0,
                    edge: 0.0,
                    r: r as f32,
                    g: g as f32,
                    b: b as f32,
                    ok: true,
                    rows: [rl; ROWS],
                    row_sd: [0.0; ROWS],
                };
            }
        };

        let file = wide(&wall.path);
        let mut img: *mut std::ffi::c_void = std::ptr::null_mut();
        if load(file.as_ptr(), &mut img) != 0 || img.is_null() {
            crate::dbg(&format!("wallpaper load failed: {}", wall.path));
            return BgStats::default();
        }
        let mut iw: i32 = 0;
        let mut ih: i32 = 0;
        gw(img, &mut iw);
        gh(img, &mut ih);
        if iw <= 0 || ih <= 0 {
            (gp.dispose_image)(img);
            return BgStats::default();
        }

        // 离屏画布：只渲染小组件矩形
        let mut bitmap: *mut std::ffi::c_void = std::ptr::null_mut();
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
        let mut dib_bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut dib_bits, NULL, 0);
        ReleaseDC(NULL, screen);
        if dib.is_null() || dib_bits.is_null() {
            (gp.dispose_image)(img);
            return BgStats::default();
        }
        let bits = dib_bits as *mut u8;
        let st2 = (gp.create_bitmap_from_scan0)(w, h, w * 4, crate::gdiplus::PIXEL_FORMAT_32BPP_ARGB, bits, &mut bitmap);
        if st2 != 0 || bitmap.is_null() {
            DeleteObject(dib);
            (gp.dispose_image)(img);
            return BgStats::default();
        }
        let mut g: *mut std::ffi::c_void = std::ptr::null_mut();
        if (gp.get_image_graphics_context)(bitmap, &mut g) != 0 || g.is_null() {
            (gp.dispose_image)(bitmap);
            DeleteObject(dib);
            (gp.dispose_image)(img);
            return BgStats::default();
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
        let mr = mi.rcMonitor;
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
            let mut ty = dy;
            while ty < (y + h) as f32 {
                let mut tx = dx;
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
        let stats = compute(bits, w, h);
        DeleteObject(dib);
        (gp.dispose_image)(img);
        crate::dbg(&format!("wallpaper style={} {}x{} -> lum={:.3} std={:.3} edge={:.3} ok={}", wall.style, iw, ih, stats.lum, stats.std, stats.edge, stats.ok));
        stats
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark_bg: bool,
    pub busy: f32,
    pub text: u32,
    pub sub: u32,
    pub dim: u32,
    pub accent: u32,
    pub sun: u32,
    pub cloud: u32,
    pub rain: u32,
    pub bolt: u32,
    pub shadow: u32,
    pub shadow_alpha: u8,
    pub shadow_radius: f32,
    pub display_family: &'static str,
    pub body_family: &'static str,
    pub body_bold: bool,
}

fn a(a: u8, r: u8, g: u8, b: u8) -> u32 {
    crate::gdiplus::argb(a, r, g, b)
}

/// sRGB 相对亮度（WCAG 2.x 定义），用于计算真实对比度
pub fn rel_lum(r: f32, g: f32, b: f32) -> f32 {
    fn ch(v: f32) -> f32 {
        let c = v / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
}

pub fn build_theme(s: &BgStats) -> Theme {
    // 深/浅文字按「与背景的真实对比度」择优，而不是固定亮度阈值：
    // 白字 vs 深字，谁的 WCAG 对比度高就用谁（饱和暗色背景不再误判）
    let bg_l = rel_lum(s.r, s.g, s.b);
    let white_c = (1.0 + 0.05) / (bg_l + 0.05);
    let dark_c = (bg_l + 0.05) / (0.0106 + 0.05); // 深字 #10141A 的相对亮度
    let dark_bg = white_c >= dark_c;
    let s = &BgStats { lum: if dark_bg { s.lum.min(0.45) } else { s.lum.max(0.55) }, ..*s };
    // 杂乱度：综合标准差与边缘能量
    let busy = ((s.edge / 0.08) * 0.6 + (s.std / 0.22) * 0.4).clamp(0.0, 1.0);
    let warm = s.r - s.b;
    let cool = s.b - s.r;

    // 墨色全部用不透明色，层次靠灰度而不是 alpha ——
    // 半透明墨色叠在照片上等于直接削对比度，实测反馈「字不够明显」。
    let (text, sub, dim) = if dark_bg {
        (a(255, 255, 255, 255), a(255, 226, 232, 240), a(150, 255, 255, 255))
    } else {
        (a(255, 6, 8, 12), a(255, 26, 32, 42), a(140, 6, 8, 12))
    };

    let accent = if warm > 12.0 {
        if dark_bg { a(255, 122, 208, 255) } else { a(255, 0, 86, 190) }
    } else if cool > 12.0 {
        if dark_bg { a(255, 255, 198, 108) } else { a(255, 190, 84, 0) }
    } else if dark_bg {
        a(255, 140, 184, 250)
    } else {
        a(255, 0, 74, 190)
    };

    let (sun, cloud, rain, bolt) = if dark_bg {
        (a(255, 255, 200, 64), a(245, 255, 255, 255), a(255, 130, 186, 255), a(255, 255, 214, 82))
    } else {
        // 亮底：图标用高饱和深色，在浅色天空/墙面上才立得住
        (a(255, 222, 128, 0), a(255, 52, 62, 78), a(255, 16, 84, 204), a(255, 198, 110, 0))
    };

    // 背景越杂乱，阴影/光晕越强；背景干净且对比足够时完全不加
    let contrast = if dark_bg { 1.0 - s.lum } else { s.lum };
    let need_shadow = busy > 0.22 || contrast < 0.45;
    let (shadow, shadow_alpha, shadow_radius) = if !need_shadow {
        (a(0, 0, 0, 0), 0u8, 0.0f32)
    } else {
        // 强度克制：1px 左右的柔和描边，避免文字发虚
        let alpha = (50.0 + 70.0 * busy).clamp(50.0, 120.0) as u8;
        let radius = 0.8 + 0.6 * busy;
        if dark_bg { (a(255, 0, 0, 0), alpha, radius) } else { (a(255, 255, 255, 255), alpha, radius) }
    };

    // 字体方案：亮底一律用 Semibold —— 浅色照片上细体笔画太淡，
    // 实测反馈「字体不够明显」；暗底且干净时才用细体保持通透。
    let (display_family, body_family, body_bold) = if dark_bg && busy < 0.35 {
        ("Segoe UI Light", "Segoe UI", false)
    } else {
        ("Segoe UI Semibold", "Segoe UI Semibold", false)
    };

    Theme {
        dark_bg,
        busy,
        text,
        sub,
        dim,
        accent,
        sun,
        cloud,
        rain,
        bolt,
        shadow,
        shadow_alpha,
        shadow_radius,
        display_family,
        body_family,
        body_bold,
    }
}

/// 中文文本用微软雅黑（Segoe UI 无中文字形），英文/数字用 Segoe UI 变体
pub fn families_for(preferred: &str, cjk: bool) -> Vec<&'static str> {
    if cjk {
        match preferred {
            "Segoe UI Light" | "Segoe UI Semilight" => vec!["Microsoft YaHei UI Light", "Microsoft YaHei UI", "Microsoft YaHei"],
            "Segoe UI Semibold" => vec!["Microsoft YaHei UI", "Microsoft YaHei"],
            _ => vec!["Microsoft YaHei UI", "Microsoft YaHei"],
        }
    } else {
        match preferred {
            "Segoe UI Light" => vec!["Segoe UI Light", "Segoe UI"],
            "Segoe UI Semilight" => vec!["Segoe UI Semilight", "Segoe UI"],
            "Segoe UI Semibold" => vec!["Segoe UI Semibold", "Segoe UI"],
            _ => vec!["Segoe UI", "Segoe UI Variable Text", "Tahoma"],
        }
    }
}

pub fn has_cjk(s: &str) -> bool {
    s.chars().any(|c| (c as u32) > 0x2E80)
}
