use super::*;
use crate::gdiplus::{self as gd, RectF, ALIGN_CENTER};
const WHITE: u32 = 0xfff2f7ff;
const BLUE: u32 = 0xff47c9ff;
const PANEL: u32 = 0xff182334;
const FAINT: u32 = 0xffafc4d9;
pub(super) struct Painter<'a>(pub &'a Gp, pub &'a Canvas);
impl Painter<'_> {
    fn fill(&self, Area(x, y, w, h): Area, c: u32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let brush = self.0.solid(c);
        unsafe {
            (self.0.fill_rectangle)(
                self.1.graphics,
                brush.raw,
                x as f32,
                y as f32,
                w as f32,
                h as f32,
            );
        }
        gd::free_brush(self.0, brush);
    }
    pub(super) fn round(&self, Area(x, y, w, h): Area, r: i32, c: u32) {
        let p = self.0.path();
        let d = (r * 2).min(w).min(h) as f32;
        let (x, y, w, h) = (x as f32, y as f32, w as f32, h as f32);
        p.arc(x, y, d, d, 180., 90.)
            .arc(x + w - d, y, d, d, 270., 90.)
            .arc(x + w - d, y + h - d, d, d, 0., 90.)
            .arc(x, y + h - d, d, d, 90., 90.)
            .close();
        let b = self.0.solid(c);
        unsafe {
            (self.0.fill_path)(self.1.graphics, b.raw, p.raw);
        }
        gd::free_brush(self.0, b);
    }
    pub(super) fn label(&self, a: Area, s: &str, size: f32, c: u32, bold: bool) {
        let font = self.0.font(
            &["Microsoft YaHei UI", "Microsoft YaHei", "Segoe UI"],
            size,
            bold,
        );
        self.text(a, s, &font, c);
    }
    fn text(&self, Area(x, y, w, h): Area, s: &str, font: &gd::Font, c: u32) {
        let brush = self.0.solid(c);
        self.0.draw_text(
            self.1.graphics,
            s,
            RectF {
                X: x as f32,
                Y: y as f32 - 1.,
                Width: w as f32,
                Height: h as f32,
            },
            font,
            &brush,
            ALIGN_CENTER,
            ALIGN_CENTER,
        );
        gd::free_brush(self.0, brush);
    }
    fn dot(&self, p: Pt, r: i32, color: u32) {
        let b = self.0.solid(color);
        unsafe {
            (self.0.fill_ellipse)(
                self.1.graphics,
                b.raw,
                (p.0 - r) as f32,
                (p.1 - r) as f32,
                (r * 2) as f32,
                (r * 2) as f32,
            );
        }
        gd::free_brush(self.0, b);
    }
    fn border(&self, Area(x, y, w, h): Area, thick: f32, c: u32) {
        let pen = self.0.pen(c, thick);
        unsafe {
            (self.0.draw_rectangle)(
                self.1.graphics,
                pen.raw,
                x as f32,
                y as f32,
                w as f32,
                h as f32,
            );
        }
        gd::free_pen(self.0, pen);
    }
    fn mark(&self, m: &Mark, area: Area) {
        let (gp, dst) = (self.0, self.1);
        let g = dst.graphics;
        let Pt(x, y) = m.start;
        let Pt(u, v) = m.end;
        let Area(l, t, w, h) = Area::between(m.start, m.end);
        let z = m.weight;
        let pen = gp.pen(m.color, z as f32);
        let line = |a: Pt, b: Pt| unsafe {
            (gp.draw_line)(g, pen.raw, a.0 as f32, a.1 as f32, b.0 as f32, b.1 as f32);
        };
        match m.tool {
            1 => self.border(Area(l, t, w, h), z as f32, m.color),
            2 => unsafe {
                (gp.draw_ellipse)(g, pen.raw, l as f32, t as f32, w as f32, h as f32);
            },
            3 => {
                line(m.start, m.end);
                let a = ((v - y) as f32).atan2((u - x) as f32);
                let len = ((z * 4 + 5) as f32).min(((v - y) as f32).hypot((u - x) as f32) * 0.7);
                for s in [a + 0.48, a - 0.48] {
                    line(
                        m.end,
                        Pt(u - (len * s.cos()) as i32, v - (len * s.sin()) as i32),
                    );
                }
            }
            4 => {
                if m.line.len() == 1 {
                    self.dot(m.start, (z / 2).max(1), m.color);
                }
                for pair in m.line.windows(2) {
                    line(pair[0], pair[1]);
                }
            }
            5 => {
                // Replace each block with its mean RGB. Restrict pixel access to the crop.
                let size = (z * 4).max(8);
                let (x1, y1) = (l.max(area.0), t.max(area.1));
                let (x2, y2) = (
                    (l + w + 1).min(area.right()),
                    (t + h + 1).min(area.bottom()),
                );
                let pixels = unsafe {
                    std::slice::from_raw_parts_mut(dst.bits.cast::<u32>(), (dst.w * dst.h) as usize)
                };
                for top in (y1..y2).step_by(size as usize) {
                    for left in (x1..x2).step_by(size as usize) {
                        let (bottom, right) = ((top + size).min(y2), (left + size).min(x2));
                        let n = ((right - left) * (bottom - top)) as u32;
                        let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
                        let range =
                            |j: i32| (j * dst.w + left) as usize..(j * dst.w + right) as usize;
                        for row in top..bottom {
                            for &p in &pixels[range(row)] {
                                r += (p >> 16) & 255;
                                g += (p >> 8) & 255;
                                b += p & 255;
                            }
                        }
                        let c = 0xff000000 | ((r / n) << 16) | ((g / n) << 8) | (b / n);
                        for row in top..bottom {
                            pixels[range(row)].fill(c);
                        }
                    }
                }
            }
            6 => {
                let size = (z * 4 + 10) as f32;
                let font = gp.font(&["Microsoft YaHei UI", "Microsoft YaHei"], size, true);
                let b = gp.solid(m.color);
                gp.draw_text(
                    g,
                    &m.text,
                    RectF {
                        X: x as f32,
                        Y: y as f32,
                        Width: dst.w as f32,
                        Height: size * 2.,
                    },
                    &font,
                    &b,
                    0,
                    0,
                );
                gd::free_brush(gp, b);
            }
            7 => self.fill(Area(l, t, w + 1, h + 1), 0x6affdf00),
            8 => {
                let r = 9 + z * 2;
                self.dot(m.start, r + 2, WHITE);
                self.dot(m.start, r, m.color);
                let c = if [COLORS[1], COLORS[4], COLORS[2]].contains(&m.color) {
                    PANEL
                } else {
                    WHITE
                };
                self.label(Area(x - r, y - r, 2 * r, 2 * r), &m.text, r as f32, c, true);
            }
            _ => {}
        }
        gd::free_pen(gp, pen);
    }
}
pub(super) fn blit(dst: &Canvas, src: &Canvas, Area(x, y, w, h): Area, dx: i32, dy: i32) -> bool {
    unsafe { BitBlt(dst.hdc, dx, dy, w, h, src.hdc, x, y, SRCCOPY) != 0 && GdiFlush() != 0 }
}
impl Editor {
    // Compose only the selection before drawing any UI. Export uses this same pass.
    fn content(&self) -> bool {
        let Some(a) = self.model.area else {
            return true;
        };
        if a.2 < 1 || a.3 < 1 {
            return true;
        }
        if !blit(&self.frame, &self.src, a, a.0, a.1) {
            return false;
        }
        self.gp.set_clip_rect(
            self.frame.graphics,
            a.0 as f32,
            a.1 as f32,
            a.2 as f32,
            a.3 as f32,
        );
        let p = Painter(&self.gp, &self.frame);
        for m in &self.model.marks {
            p.mark(m, a);
        }
        if let Some(Drag::Draw(m)) = &self.model.drag {
            p.mark(m, a);
        }
        self.gp.reset_clip(self.frame.graphics);
        true
    }
    pub(super) fn result(&self) -> Option<Canvas> {
        let a = self.model.area?;
        if a.2 < 1 || a.3 < 1 || !self.content() {
            return None;
        }
        let out = Canvas::new(&self.gp, a.2, a.3)?;
        blit(&out, &self.frame, a, 0, 0).then_some(out)
    }
    pub(super) fn rgb(&self) -> u32 {
        let Pt(x, y) = self.model.bounds.clamp(self.model.cursor);
        unsafe {
            *self
                .src
                .bits
                .cast::<u32>()
                .add((y * self.src.w + x) as usize)
        }
    }
    // Track invalid pixels between coalesced mouse events. Only the immutable
    // source and the current display frame are full-screen allocations.
    pub(super) fn motion_damage(&mut self, old: Pt, old_area: Option<Area>, before: Area) {
        let sc = self.scale;
        let k = |n: i32| (n as f32 * sc).ceil() as i32;
        let union = |a: Area, b: Area| {
            let l = a.0.min(b.0);
            let t = a.1.min(b.1);
            Area(
                l,
                t,
                a.right().max(b.right()) - l,
                a.bottom().max(b.bottom()) - t,
            )
        };
        let mut r = if before != self.viewport || (old_area.is_none() && self.model.area.is_some())
        {
            self.model.bounds
        } else if self.model.tool == 9 {
            let tip = |Pt(x, y): Pt| Area(x - k(216), y - k(90), k(430), k(180));
            union(tip(old), tip(self.model.cursor))
        } else if self.model.drag.is_some() {
            let a = self.model.area.unwrap_or(self.model.bounds);
            let b = union(a, old_area.unwrap_or(a));
            Area(b.0 - k(150), b.1 - k(50), b.2 + k(300), b.3 + k(110))
        } else {
            self.bar.unwrap_or(self.model.bounds)
        };
        if let Some(prev) = self.dirty {
            r = union(r, prev);
        }
        let x = r.0.max(0);
        let y = r.1.max(0);
        self.dirty = Some(Area(
            x,
            y,
            r.right().min(self.src.w) - x,
            r.bottom().min(self.src.h) - y,
        ));
    }
    fn restore(&self, damage: Area) {
        unsafe {
            GdiFlush();
            let len = (self.src.w * self.src.h) as usize;
            let input = std::slice::from_raw_parts(self.src.bits.cast::<u32>(), len);
            let output = std::slice::from_raw_parts_mut(self.frame.bits.cast::<u32>(), len);
            for row in damage.1..damage.bottom() {
                let start = (row * self.src.w + damage.0) as usize;
                let end = start + damage.2 as usize;
                for (s, d) in input[start..end].iter().zip(&mut output[start..end]) {
                    *d = 0xff04080c + ((*s & 0xfefefe) >> 1);
                }
            }
        }
    }
    pub(super) fn paint(&mut self) {
        self.buttons.clear();
        let m = &self.model;
        let a = m.area;
        let mut r = self.dirty.take().unwrap_or(m.bounds);
        self.bar = None;
        let intersects = a.is_some_and(|z| {
            z.0 < r.right() && r.0 < z.right() && z.1 < r.bottom() && r.1 < z.bottom()
        });
        if intersects {
            // If a mark crosses the damage rectangle, replay the selection
            // to preserve the order of previous strokes and mosaic blocks.
            let z = a.unwrap();
            let (l, t) = (r.0.min(z.0), r.1.min(z.1));
            r = Area(
                l,
                t,
                r.right().max(z.right()) - l,
                r.bottom().max(z.bottom()) - t,
            );
        }
        self.restore(r);
        if intersects {
            self.content();
        }
        self.gp.set_clip_rect(
            self.frame.graphics,
            r.0 as f32,
            r.1 as f32,
            r.2 as f32,
            r.3 as f32,
        );
        let p = Painter(&self.gp, &self.frame);
        let sc = self.scale;
        let k = |i: i32| (i as f32 * sc).round() as i32;
        let v = self.viewport;
        let Pt(mx, my) = m.cursor;
        let bound = |x: i32, y: i32, w: i32, h: i32| {
            Area(
                x.clamp(v.0 + 4, (v.right() - w - 4).max(v.0 + 4)),
                y.clamp(v.1 + 4, (v.bottom() - h - 4).max(v.1 + 4)),
                w,
                h,
            )
        };
        if let Some(a) = a {
            p.border(a, sc.max(1.), BLUE);
            if m.tool == 0 && m.drag.is_none() {
                for Pt(x, y) in a.handles() {
                    let r = k(4);
                    p.fill(Area(x - r, y - r, r * 2, r * 2), WHITE);
                    p.fill(Area(x - r + 1, y - r + 1, r * 2 - 2, r * 2 - 2), 0xff0098dd);
                }
            }
            let size = bound(a.0, a.1 - k(33), k(133), k(26));
            p.round(size, k(5), PANEL);
            p.label(
                size,
                &format!("{} × {} px", a.2, a.3),
                13. * sc,
                WHITE,
                true,
            );
            if m.drag.is_none() && !self.hide_bar {
                let (w, h) = (k(632), k(130));
                let y = if a.bottom() + h + k(12) < v.bottom() {
                    a.bottom() + k(10)
                } else if a.1 - h - k(43) > v.1 {
                    a.1 - h - k(40)
                } else {
                    a.bottom() - h - k(14)
                };
                let bar = bound(a.right() - w, y, w, h);
                let (x, y) = (bar.0, bar.1);
                self.bar = Some(Area(x - 3, y - 3, w + 6, h + 6));
                p.round(Area(x - 1, y - 1, w + 2, h + 2), k(12), 0xff637388);
                p.round(bar, k(11), PANEL);
                let regular =
                    self.gp
                        .font(&["Microsoft YaHei UI", "Microsoft YaHei"], 13. * sc, false);
                let small = self.gp.font(&["Segoe UI"], 11. * sc, true);
                let items = [
                    "选区",
                    "矩形",
                    "椭圆",
                    "箭头",
                    "画笔",
                    "马赛克",
                    "文字",
                    "高亮",
                    "序号",
                    "取色",
                ];
                for (i, s) in items.iter().enumerate() {
                    let b = Area(x + k(6 + 62 * i as i32), y + k(6), k(60), k(41));
                    self.buttons.push((b, i));
                    let active = m.tool == i;
                    if active || b.inside(m.cursor) {
                        p.round(b, k(6), if active { 0xff0b6896 } else { 0xff33465c });
                    }
                    p.text(
                        Area(b.0, b.1, b.2, k(17)),
                        &i.to_string(),
                        &small,
                        if active { WHITE } else { BLUE },
                    );
                    p.text(Area(b.0, b.1 + k(15), b.2, k(24)), s, &regular, WHITE);
                }
                p.fill(Area(x + k(11), y + k(51), w - k(22), 1), 0xff354356);
                let ocr = jobs::reason(Some(a));
                for (id, dx, title, reason) in [
                    (LONG, 10, "滚动长截图   C", scroll::reason(self)),
                    (OCR, 319, "提取文字   T", ocr),
                ] {
                    let b = Area(x + k(dx), y + k(93), k(302), k(29));
                    self.buttons.push((b, id));
                    let disabled = reason.is_some() || self.locked;
                    let bg = if disabled {
                        0xff202b3c
                    } else if b.inside(m.cursor) {
                        0xff215a77
                    } else {
                        0xff213d54
                    };
                    p.round(b, k(6), bg);
                    let label = if let Some(reason) = reason {
                        format!(
                            "{}  ·  {reason}",
                            title.split_whitespace().next().unwrap_or("")
                        )
                    } else {
                        title.into()
                    };
                    p.text(
                        b,
                        &label,
                        &regular,
                        if disabled { 0xff91a0b0 } else { 0xffa8e4ff },
                    );
                }
                for (i, c) in COLORS.iter().enumerate() {
                    let b = Area(x + k(9 + i as i32 * 25), y + k(59), k(24), k(26));
                    let center = Pt(b.0 + k(12), b.1 + k(13));
                    if m.color == i || b.inside(m.cursor) {
                        p.dot(center, k(11), BLUE);
                        p.dot(center, k(9), PANEL);
                    }
                    p.dot(center, k(7), *c);
                    self.buttons.push((b, 20 + i));
                }
                for (id, offset, width, title) in [
                    (30, 166, 26, "−"),
                    (31, 221, 26, "+"),
                    (10, 256, 57, "撤销"),
                    (11, 316, 69, "贴图 R"),
                    (12, 388, 69, "保存 S"),
                    (13, 461, 54, "取消"),
                    (14, 521, 102, "复制 Enter"),
                ] {
                    let b = Area(x + k(offset), y + k(57), k(width), k(30));
                    self.buttons.push((b, id));
                    let over = b.inside(m.cursor);
                    let color = match (id, over) {
                        (14, true) => 0xff70d9ff,
                        (14, false) => BLUE,
                        (_, true) => 0xff394f67,
                        _ => 0xff233247,
                    };
                    p.round(b, k(6), color);
                    p.text(b, title, &regular, if id == 14 { PANEL } else { WHITE });
                }
                p.text(
                    Area(x + k(192), y + k(57), k(29), k(30)),
                    &m.width.to_string(),
                    &regular,
                    FAINT,
                );
            }
        } else {
            let b = bound(v.0 + (v.2 - k(404)) / 2, v.1 + k(28), k(404), k(40));
            p.round(b, k(10), PANEL);
            p.label(
                b,
                match self.mode {
                    LONG => "长截图   ·   框选滚动区域，在一侧留出预览空间",
                    OCR => "提取文字   ·   框选后自动识别并复制     Esc 取消",
                    _ => "拖动框选     Ctrl+A 全屏     9 取色     Esc 取消",
                },
                14. * sc,
                WHITE,
                false,
            );
        }
        if self.locked {
            let b = bound(v.0 + (v.2 - k(320)) / 2, v.1 + k(28), k(320), k(40));
            p.round(b, k(10), PANEL);
            p.label(
                b,
                if SETTINGS.get().tiny {
                    "正在用 Tiny 识别…     Esc 取消"
                } else {
                    "正在本地识别文字…     Esc 取消"
                },
                14. * sc,
                WHITE,
                true,
            );
        }
        if m.tool == 9 {
            let c = self.rgb();
            let b = bound(
                if mx + k(210) > v.right() {
                    mx - k(205)
                } else {
                    mx + k(20)
                },
                my + k(24),
                k(183),
                k(56),
            );
            p.round(b, k(7), PANEL);
            p.round(Area(b.0 + k(9), b.1 + k(10), k(36), k(36)), k(5), c);
            let t = Area(b.0 + k(47), b.1 + k(4), k(130), k(23));
            p.label(t, &format!("#{:06X}", c & 0xffffff), 15. * sc, WHITE, true);
            p.label(
                Area(t.0, t.1 + k(22), t.2, t.3),
                &format!("RGB  {}  {}  {}", (c >> 16) & 255, (c >> 8) & 255, c & 255),
                11. * sc,
                FAINT,
                false,
            );
        }
        self.gp.reset_clip(self.frame.graphics);
    }
}
