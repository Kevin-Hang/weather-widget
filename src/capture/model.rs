#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pt(pub i32, pub i32);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area(pub i32, pub i32, pub i32, pub i32);
impl Area {
    pub fn between(Pt(x, y): Pt, Pt(u, v): Pt) -> Self {
        Self(x.min(u), y.min(v), (x - u).abs(), (y - v).abs())
    }
    pub fn right(self) -> i32 {
        self.0 + self.2
    }
    pub fn bottom(self) -> i32 {
        self.1 + self.3
    }
    pub fn inside(self, Pt(x, y): Pt) -> bool {
        x >= self.0 && x < self.right() && y >= self.1 && y < self.bottom()
    }
    pub fn clamp(self, Pt(x, y): Pt) -> Pt {
        Pt(
            x.clamp(self.0, self.right() - 1),
            y.clamp(self.1, self.bottom() - 1),
        )
    }
    pub fn handles(self) -> [Pt; 8] {
        let Self(x, y, w, h) = self;
        [
            Pt(x, y),
            Pt(x + w / 2, y),
            Pt(x + w, y),
            Pt(x + w, y + h / 2),
            Pt(x + w, y + h),
            Pt(x + w / 2, y + h),
            Pt(x, y + h),
            Pt(x, y + h / 2),
        ]
    }
    pub fn handle(self, p: Pt, r: i32) -> Option<usize> {
        self.handles()
            .iter()
            .position(|q| (q.0 - p.0).abs() <= r && (q.1 - p.1).abs() <= r)
    }
    fn resized(self, i: usize, p: Pt) -> Self {
        let mut a = Pt(self.0, self.1);
        let mut b = Pt(self.right(), self.bottom());
        match i {
            0 | 6 | 7 => a.0 = p.0.min(b.0 - 1),
            2..=4 => b.0 = p.0.max(a.0 + 1),
            _ => {}
        }
        match i {
            0..=2 => a.1 = p.1.min(b.1 - 1),
            4..=6 => b.1 = p.1.max(a.1 + 1),
            _ => {}
        }
        Self::between(a, b)
    }
}
pub const COLORS: [u32; 6] = [
    0xffff4949, 0xffffcf31, 0xff20ce8c, 0xff3192ff, 0xffffffff, 0xff141b28,
];
#[derive(Clone, Debug)]
pub struct Mark {
    pub tool: usize,
    pub start: Pt,
    pub end: Pt,
    pub line: Vec<Pt>,
    pub text: String,
    pub color: u32,
    pub weight: i32,
}
#[derive(Debug)]
pub enum Drag {
    New(Pt),
    Move(Pt, Area),
    Resize(usize, Area),
    Draw(Mark),
}
pub struct Model {
    pub bounds: Area,
    pub area: Option<Area>,
    pub drag: Option<Drag>,
    pub marks: Vec<Mark>,
    pub tool: usize,
    pub color: usize,
    pub width: i32,
    pub cursor: Pt,
}
impl Model {
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            bounds: Area(0, 0, w, h),
            area: None,
            drag: None,
            marks: vec![],
            tool: 0,
            color: 0,
            width: 3,
            cursor: Pt(0, 0),
        }
    }
    pub fn marker(&self, p: Pt, scale: f32) -> Mark {
        Mark {
            tool: self.tool,
            start: p,
            end: p,
            line: vec![p],
            text: String::new(),
            color: COLORS[self.color],
            weight: (self.width as f32 * scale).round().max(1.) as i32,
        }
    }
    pub fn down(&mut self, p: Pt, scale: f32) {
        if let Some(a) = self.area {
            if self.tool == 0 {
                if let Some(i) = a.handle(p, (6. * scale) as i32) {
                    self.drag = Some(Drag::Resize(i, a));
                    return;
                }
            }
            if a.inside(p) {
                if self.tool == 0 {
                    self.drag = Some(Drag::Move(p, a));
                    return;
                }
                let mut mark = self.marker(p, scale);
                if self.tool == 8 {
                    mark.text = (self.marks.iter().filter(|m| m.tool == 8).count() + 1).to_string();
                    self.marks.push(mark);
                } else if self.tool != 9 && self.tool != 6 {
                    self.drag = Some(Drag::Draw(mark));
                }
                return;
            }
            if !self.marks.is_empty() || self.tool != 0 {
                return;
            }
        }
        self.drag = Some(Drag::New(self.bounds.clamp(p)));
        self.area = None;
    }
    pub fn update(&mut self, p: Pt) {
        self.cursor = self.bounds.clamp(p);
        let Pt(x, y) = p;
        let Area(_, _, w, h) = self.bounds;
        match &mut self.drag {
            Some(Drag::New(start)) => {
                self.area = Some(Area::between(*start, Pt(x.clamp(0, w), y.clamp(0, h))))
            }
            Some(Drag::Move(start, Area(l, t, r, b))) => {
                self.area = Some(Area(
                    (*l + x - start.0).clamp(0, w - *r),
                    (*t + y - start.1).clamp(0, h - *b),
                    *r,
                    *b,
                ));
            }
            Some(Drag::Resize(i, a)) => {
                self.area = Some(a.resized(*i, Pt(x.clamp(0, w), y.clamp(0, h))))
            }
            Some(Drag::Draw(m)) => {
                if let Some(a) = self.area {
                    m.end = a.clamp(p);
                    if m.tool == 4 && m.line.last() != Some(&m.end) {
                        m.line.push(m.end);
                    }
                }
            }
            _ => {}
        }
    }
    pub fn up(&mut self, p: Pt) {
        self.update(p);
        if let Some(Drag::Draw(m)) = self.drag.take() {
            self.marks.push(m);
        }
        self.area = self.area.filter(|a| a.2 > 0 && a.3 > 0);
    }
    pub fn undo(&mut self) {
        self.drag = None;
        if self.marks.pop().is_none() {
            self.area = None;
            self.tool = 0;
        }
    }
}
