use crate::ffi::{POINT, RECT};
use crate::render::{BASE_H, BASE_W};

pub const DEFAULT_ZOOM: i32 = 85;
pub const MIN_ZOOM: i32 = 70;
pub const MAX_ZOOM: i32 = 150;

pub fn scale(dpi: u32, zoom: i32) -> f32 {
    dpi as f32 * zoom as f32 / 9600.0
}

pub fn size(scale: f32) -> (i32, i32) {
    ((BASE_W as f32 * scale).round() as i32, (BASE_H as f32 * scale).round() as i32)
}

pub fn fit_zoom(dpi: u32, zoom: i32, work: RECT) -> i32 {
    let (w, h) = (work.right - work.left, work.bottom - work.top);
    let limit = (w as f32 / BASE_W as f32).min(h as f32 / BASE_H as f32);
    let max = (limit * 9600.0 / dpi as f32).floor() as i32;
    zoom.clamp(MIN_ZOOM, max.clamp(MIN_ZOOM, MAX_ZOOM))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corner {
    pub left: bool,
    pub top: bool,
}

impl Corner {
    pub fn hit(p: POINT, scale: f32) -> Option<Self> {
        let (w, h) = size(scale);
        let zone = (32.0 * scale).round().max(22.0) as i32;
        if !(0..w).contains(&p.x) || !(0..h).contains(&p.y)
            || (zone..w - zone).contains(&p.x) || (zone..h - zone).contains(&p.y)
        {
            return None;
        }
        Some(Self { left: p.x < zone, top: p.y < zone })
    }

    // 按下时记录对角的位置，始终从它反推左上角，避免反复取整产生漂移。
    pub fn opposite(self, origin: POINT, scale: f32) -> POINT {
        let (w, h) = size(scale);
        POINT {
            x: origin.x + if self.left { w } else { 0 },
            y: origin.y + if self.top { h } else { 0 },
        }
    }

    pub fn origin(self, anchor: POINT, scale: f32) -> POINT {
        let offset = self.opposite(POINT::default(), scale);
        POINT { x: anchor.x - offset.x, y: anchor.y - offset.y }
    }
}

#[derive(Clone, Copy)]
pub enum Drag {
    Move { offset: POINT },
    Resize { corner: Corner, start: POINT, anchor: POINT, zoom: i32, dpi: u32 },
}

// 取变化较大的轴，沿水平、垂直或对角方向都能缩放。
pub fn drag_zoom(corner: Corner, start: POINT, now: POINT, zoom: i32, dpi: u32) -> i32 {
    let dx = (now.x - start.x) as f32 / BASE_W as f32 * if corner.left { -1.0 } else { 1.0 };
    let dy = (now.y - start.y) as f32 / BASE_H as f32 * if corner.top { -1.0 } else { 1.0 };
    let delta = dx.max(dy).max(0.0) + dx.min(dy).min(0.0);
    (zoom + (delta * 9600.0 / dpi as f32).round() as i32).clamp(MIN_ZOOM, MAX_ZOOM)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_resize_without_moving_the_opposite_corner() {
        let origin = POINT { x: -1000, y: 73 };
        let s = scale(144, 100);
        let (w, h) = size(s);
        for x in [25, w - 25] {
            for y in [25, h - 25] {
                let start = POINT { x, y };
                let c = Corner::hit(start, s).unwrap();
                let anchor = c.opposite(origin, s);
                let end = POINT { x: x + if c.left { 112 } else { -112 },
                                  y: y + if c.top { 157 } else { -157 } };
                assert_eq!(drag_zoom(c, start, end, 100, 144), 80);
                let small = scale(144, 80);
                let pos = c.origin(anchor, small);
                assert_eq!(pos.x, origin.x + if x == 25 { 112 } else { 0 });
                assert_eq!(pos.y, origin.y + if y == 25 { 157 } else { 0 });
                let restored = c.origin(c.opposite(pos, small), s);
                assert_eq!((restored.x, restored.y), (origin.x, origin.y));
            }
        }
        assert!(Corner::hit(POINT { x: w / 2, y: 20 }, s).is_none());
        assert!(Corner::hit(POINT { x: w / 2, y: h / 2 }, s).is_none());
    }

    #[test]
    fn single_axis_drag_limits_and_dpi() {
        let c = Corner { left: false, top: false };
        let zoom = |x, y| drag_zoom(c, POINT::default(), POINT { x, y }, 100, 96);
        assert_eq!(zoom(37, 0), 110);
        assert_eq!(zoom(0, -52), 90);
        assert_eq!(zoom(-800, -800), MIN_ZOOM);
        assert_eq!(zoom(800, 800), MAX_ZOOM);
        assert_eq!(size(scale(144, DEFAULT_ZOOM)), (474, 668));
        assert_eq!(size(scale(96, DEFAULT_ZOOM)), (316, 445));
        let work = RECT { left: -1920, top: 0, right: 0, bottom: 1040 };
        assert_eq!(fit_zoom(144, MAX_ZOOM, work), 132);
        assert_eq!(fit_zoom(144, 85, work), 85);
    }
}
