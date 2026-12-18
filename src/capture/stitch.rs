//! Match the old viewport against a downward scroll. Keep the bottom viewport
//! intact until a confident match, so scrolling back can recover from a jump.
const SAMPLES: usize = 160;
pub(super) const MAX_PIXELS: usize = 32_000_000;
pub(super) const MAX_HEIGHT: usize = 30000;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Still,
    Moving,
    Added(usize),
    Uncertain,
    Limit,
}
type Row = [u8; SAMPLES];
fn signature(frame: &[u32], width: usize) -> Vec<Row> {
    frame
        .chunks_exact(width)
        .map(|line| {
            std::array::from_fn(|i| {
                let p = line[width / 64 + (width * 62 * (2 * i + 1)) / (128 * SAMPLES)];
                ((29 * (p & 255) + 150 * ((p >> 8) & 255) + 77 * ((p >> 16) & 255)) >> 8) as u8
            })
        })
        .collect()
}
// A video or a newly loaded thumbnail can change while the document is
// stationary. Track distinct patches, including votes for ZERO displacement.
// A patch must occur only once at this horizontal position in the old view.
#[derive(Clone, Copy, Default)]
struct Votes {
    count: usize,
    columns: u32,
    bands: u16,
}
impl Votes {
    fn spread(self) -> bool {
        self.count >= 10 && self.columns.count_ones() >= 3 && self.bands.count_ones() >= 3
    }
}
fn anchors(a: &[Row], b: &[Row]) -> Option<Step> {
    const BLOCK: usize = 8;
    const DEPTH: usize = 13;
    let h = a.len();
    if h < 100 {
        return None;
    }
    let limit = h * 2 / 3;
    let mut votes = vec![Votes::default(); 2 * limit + 1];
    let mut index = std::collections::HashMap::with_capacity(h / 10 + 1);
    // Take a sparse set in the new image and probe all integer offsets
    // against it. Ignore flat areas, fixed edges and repeated decorations.
    for col in 0..SAMPLES / BLOCK {
        let x = col * BLOCK;
        let patch = |frame: &[Row], y: usize| {
            let line = |i: usize| u64::from_ne_bytes(frame[i][x..x + BLOCK].try_into().unwrap());
            [line(y), line(y + 5), line(y + DEPTH)]
        };
        index.clear();
        for y in (h / 16..h - h / 16 - DEPTH).step_by((h / 96).max(9)) {
            let key = patch(b, y);
            if key[0] == key[1] && key[1] == key[2] {
                continue;
            }
            // Textured in the vertical direction, not just compression noise.
            if !(x..x + BLOCK).any(|i| {
                b[y][i].abs_diff(b[y + 5][i]) > 12 || b[y][i].abs_diff(b[y + DEPTH][i]) > 12
            }) {
                continue;
            }
            index
                .entry(key)
                .and_modify(|p: &mut (usize, usize)| p.0 = h)
                .or_insert((y, h));
        }
        if index.is_empty() {
            continue;
        }
        for y in 0..h - DEPTH {
            let key = patch(a, y);
            if key[0] == key[1] && key[1] == key[2] {
                continue;
            }
            if let Some((_, found)) = index.get_mut(&key) {
                *found = if *found == h { y } else { h + 1 };
            }
        }
        for &(new, old) in index.values() {
            if old >= h || new >= h || old.abs_diff(new) > limit {
                continue;
            }
            let v = &mut votes[limit + old - new];
            v.count += 1;
            v.columns |= 1 << col;
            v.bands |= 1 << (new * 12 / h);
        }
    }
    let stationary = votes[limit];
    votes[limit] = Votes::default();
    let (at, &best) = votes.iter().enumerate().max_by_key(|p| p.1.count)?;
    // Require agreement across the centre of the page. A changing tile
    // must not move the whole document, even if its own content scrolls.
    let stable = stationary.spread()
        && (stationary.columns & 0x0fff0).count_ones() >= 5
        && stationary.bands.count_ones() >= 4;
    if stable && stationary.count >= best.count * 2 {
        return Some(Step::Still);
    }
    if !best.spread() {
        return None;
    }
    votes[at] = Votes::default();
    let runner = votes.iter().map(|v| v.count).max().unwrap_or(0);
    if best.count < runner * 2 || (stable && best.count <= stationary.count) {
        return None; // Let the dense, tolerant comparison decide close votes.
    }
    if at < limit {
        return Some(Step::Uncertain);
    }
    Some(Step::Added(at - limit))
}

// Only compare columns with vertical motion. A pinned sidebar otherwise
// votes against every possible offset. Trim static rows at both ends too.
fn displacement(a: &[Row], b: &[Row]) -> Step {
    let h = a.len();
    let mut cols = [0usize; SAMPLES];
    let (mut top, mut bottom) = (h, 0usize);
    let mut changed = 0;
    for y in 0..h {
        if a[y] == b[y] {
            continue;
        }
        let mut moving = false;
        for (x, n) in cols.iter_mut().enumerate() {
            if a[y][x].abs_diff(b[y][x]) > 12 {
                *n += 1;
                moving = true;
            }
        }
        if moving {
            top = top.min(y);
            bottom = y + 1;
            changed += 1;
        }
    }
    if changed < 5 {
        return Step::Still;
    }
    if let Some(step) = anchors(a, b) {
        return step;
    }
    let active: Vec<_> = (0..SAMPLES).filter(|&x| cols[x] >= 4).collect();
    if active.len() < 2 {
        return Step::Uncertain;
    }
    // Encode four luminance thresholds in bitsets. Comparing a candidate
    // then needs just XORs and popcounts per sampled row, even on 4K.
    let n = active.len().min(64);
    let mut masks = vec![([0u64; 4], [0u64; 4], 0u64); h];
    for y in top..bottom {
        let (old, new, changed) = &mut masks[y];
        for i in 0..n {
            let x = active[i * active.len() / n];
            for (k, level) in [48, 112, 176, 232].into_iter().enumerate() {
                old[k] |= u64::from(a[y][x] >= level) << i;
                new[k] |= u64::from(b[y][x] >= level) << i;
            }
            *changed |= u64::from(a[y][x].abs_diff(b[y][x]) > 14) << i;
        }
    }
    let stride = (h / 400).max(1);
    let mut best = (0usize, 0usize);
    let mut next = 0;
    for d in 1..=(h * 2 / 3).min((bottom - top).saturating_sub(8)) {
        let (mut hits, mut misses, mut rows) = (0usize, 0usize, 0usize);
        for y in (top..bottom - d).step_by(stride) {
            let (old, _, left) = &masks[y + d];
            let (_, new, right) = &masks[y];
            // Only score moving pixels. Constant backgrounds contribute
            // nothing even on a mostly empty page.
            let moving = left | right;
            let mut diff = 0;
            for k in 0..4 {
                diff |= old[k] ^ new[k];
            }
            let matched = moving & !diff;
            hits += matched.count_ones() as usize;
            misses += diff.count_ones() as usize;
            rows += usize::from(matched != 0);
        }
        if hits < 16 || rows < 5 {
            continue;
        }
        let score = 10000 * hits / (hits + misses);
        if score > best.0 {
            next = best.0;
            best = (score, d);
        } else {
            next = next.max(score);
        }
    }
    if best.0 < 7200 || best.0 < next + (if best.0 == 10000 { 20 } else { 180 }) {
        return Step::Uncertain;
    }
    // Reject a coincidental match in the coarse luminance masks.
    let d = best.1;
    let (mut good, mut bad) = (0usize, 0usize);
    for y in top..bottom - d {
        for &x in &active {
            if a[y + d][x].abs_diff(b[y][x]) > 18 {
                bad += 1;
            } else if a[y][x].abs_diff(b[y][x]) > 18 || b[y + d][x].abs_diff(a[y + d][x]) > 18 {
                good += 1;
            }
        }
    }
    if good < 16 || bad * 3 > good {
        return Step::Uncertain;
    }
    Step::Added(best.1)
}
pub(super) struct Strip {
    pub width: usize,
    height: usize,
    pub pixels: Vec<u32>,
    prev: Vec<Row>,
    older: Option<(Vec<Row>, usize)>,
    last_seam: usize,
    // Pixels already saved below the current view after a confirmed rewind.
    covered: usize,
    #[cfg(test)]
    pub frames: usize,
    pending: Option<usize>,
}
impl Strip {
    pub fn new(width: usize, pixels: Vec<u32>) -> Self {
        Self {
            prev: signature(&pixels, width),
            older: None,
            last_seam: 0,
            covered: 0,
            width,
            height: pixels.len() / width,
            pixels,
            #[cfg(test)]
            frames: 1,
            pending: None,
        }
    }
    pub fn refresh(&mut self, pixels: &[u32]) {
        if self.pixels.len() != pixels.len() || self.rows() != self.height {
            return;
        }
        self.pixels.copy_from_slice(pixels);
        self.prev = signature(pixels, self.width);
        self.pending = None;
    }
    // A freshly loaded card may erase the last match. Keep one more
    // signature (not another full screenshot) to bridge this transition.
    fn compare(&self, next: &[Row]) -> Step {
        let direct = displacement(&self.prev, next);
        if direct != Step::Uncertain {
            return direct;
        }
        if let Some((ref older, offset)) = self.older {
            if let Some(Step::Added(total)) = anchors(older, next) {
                if total == offset {
                    return Step::Still;
                }
                if total > offset {
                    return Step::Added(total - offset);
                }
            }
        }
        direct
    }
    // On resume the browser may be slightly above the last saved position.
    // Accept only a distinct reverse match; leave the exported image intact.
    pub fn rejoin(&mut self, pixels: &[u32]) -> bool {
        if pixels.len() != self.width * self.height || self.rows() == self.height {
            return false;
        }
        let next = signature(pixels, self.width);
        let Some(Step::Added(back)) = anchors(&next, &self.prev) else {
            return false;
        };
        if self.covered + back > (self.rows() - self.height).min(self.height / 2) {
            return false;
        }
        self.covered += back;
        self.older = None;
        self.prev = next;
        self.pending = None;
        true
    }
    // Keep the cut away from moving thumbnails. Rows unchanged across
    // both views are preferred, with a tie broken towards the middle.
    fn seam(&self, next: &[Row], d: usize) -> usize {
        let overlap = self.height - d;
        let mid = overlap / 2;
        if overlap < 12 {
            return mid;
        }
        let cost = |y: usize| {
            let mut error = 0u32;
            for i in y - 2..=y + 2 {
                error += self.prev[i + d]
                    .iter()
                    .zip(&next[i])
                    .map(|(a, b)| a.abs_diff(*b) as u32)
                    .sum::<u32>();
            }
            (error, y.abs_diff(mid))
        };
        if cost(mid).0 == 0 {
            return mid;
        }
        (overlap / 4..=overlap * 3 / 4)
            .min_by_key(|&y| cost(y))
            .unwrap_or(mid)
    }
    // Accept loaded images in the most recent, already aligned viewport.
    // Never overwrite the old top or change the height on a zero shift.
    pub fn settle(&mut self, pixels: &[u32]) {
        if pixels.len() != self.width * self.height {
            return;
        }
        if self.covered > 0 {
            return;
        }
        let skip = self.last_seam * self.width;
        let start = self.pixels.len() - pixels.len() + skip;
        for (dst, src) in self.pixels[start..].iter_mut().zip(&pixels[skip..]) {
            *dst = *src | 0xff000000;
        }
        self.prev = signature(pixels, self.width);
        self.pending = None;
    }
    pub fn rows(&self) -> usize {
        self.pixels.len() / self.width
    }
    #[cfg(test)]
    pub fn push(&mut self, pixels: &[u32]) -> Step {
        self.observe(pixels, true)
    }
    pub fn observe(&mut self, pixels: &[u32], flush: bool) -> Step {
        let previous = self.pending.take();
        if pixels.len() != self.width * self.height {
            return Step::Uncertain;
        }
        let next = signature(pixels, self.width);
        let matched = self.compare(&next);
        let Step::Added(d) = matched else {
            return matched;
        };
        // Coalesce animation frames, but checkpoint long, uninterrupted
        // rolls before we lose the overlap needed for matching.
        if !flush && d < self.height / 3 && previous != Some(d) {
            self.pending = Some(d);
            return Step::Moving;
        }
        // A wheel event can make progress without adding new rows when
        // returning through an already captured section.
        if d <= self.covered {
            self.covered -= d;
            self.older = Some((std::mem::replace(&mut self.prev, next), d));
            return Step::Added(0);
        }
        let fresh = d - self.covered;
        let height = self.rows() + fresh;
        if height > MAX_HEIGHT || height * self.width > MAX_PIXELS {
            return Step::Limit;
        }
        let add = fresh * self.width;
        // Grow in chunks while keeping the allocation bounded.
        if self.pixels.capacity() - self.pixels.len() < add {
            let reserve = add
                .max(self.pixels.len() / 4)
                .min(MAX_PIXELS - self.pixels.len());
            if self.pixels.try_reserve_exact(reserve).is_err() {
                return Step::Limit;
            }
        }
        let seam = self.seam(&next, d);
        self.covered = 0;
        self.last_seam = seam;
        self.pixels
            .truncate((height - self.height + seam) * self.width);
        self.pixels
            .extend(pixels[seam * self.width..].iter().map(|p| *p | 0xff000000));
        self.older = Some((std::mem::replace(&mut self.prev, next), d));
        #[cfg(test)]
        {
            self.frames += 1;
        }
        Step::Added(fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: usize = 420;
    const H: usize = 400;
    fn frame(d: usize, period: usize) -> Vec<u32> {
        (0..W * H)
            .map(|i| {
                let x = i % W;
                let y = i / W;
                let row = if y < 30 || y >= H - 20 {
                    y
                } else {
                    (y + d) % period
                };
                if row % 26 < 8 || x < 35 || x > 370 {
                    0xffffffff
                } else {
                    let t = ((row as u32 * 217 + x as u32).wrapping_mul(0x96175a3b)).rotate_left(9);
                    if t % 3 == 0 {
                        0xff182734
                    } else {
                        0xffffffff
                    }
                }
            })
            .collect()
    }
    #[test]
    fn seams_fixed_header_footer_and_failed_match() {
        let mut s = Strip::new(W, frame(0, 100000));
        assert_eq!(s.push(&frame(0, 100000)), Step::Still);
        assert_eq!(s.push(&frame(112, 100000)), Step::Added(112));
        let previous = s.pixels.clone();
        assert_eq!(s.push(&frame(518, 100000)), Step::Uncertain);
        assert!(s.pixels == previous);
        assert_eq!(s.push(&frame(301, 100000)), Step::Added(189));
        assert_eq!(s.rows(), H + 301);
        let mut expected = frame(0, 100000);
        expected.truncate(350 * W);
        expected.extend_from_slice(&frame(301, 100000)[49 * W..]);
        assert!(expected == s.pixels);
    }
    #[test]
    fn smooth_scroll_checkpoints_and_flush() {
        let mut s = Strip::new(W, frame(0, 100000));
        for y in [1, 7, 23, 50, 76, 85, 88] {
            assert_eq!(s.observe(&frame(y, 100000), false), Step::Moving);
        }
        assert_eq!(s.frames, 1);
        assert_eq!(s.observe(&frame(88, 100000), false), Step::Added(88));
        for y in [250, 410, 569] {
            assert!(matches!(
                s.observe(&frame(y, 100000), false),
                Step::Added(_)
            ));
        }
        assert_eq!(s.observe(&frame(590, 100000), true), Step::Added(21));
        assert_eq!(s.rows(), H + 590);
        assert_eq!(s.observe(&frame(450, 100000), false), Step::Uncertain);
        assert_eq!(s.rows(), H + 590);
    }
    #[test]
    fn short_lines_with_fixed_sidebar() {
        let page = |offset| {
            let mut f = frame(offset, 100000);
            for (y, line) in f.chunks_exact_mut(W).enumerate() {
                line[62..].fill(0xffffffff);
                if y % 17 < 8 {
                    line[300..].fill(0xff144266);
                }
            }
            f
        };
        let mut s = Strip::new(W, page(0));
        for n in 1..=9 {
            assert_eq!(s.push(&page(n * 97)), Step::Added(97));
        }
    }

    fn cards(scroll: usize, animate: usize) -> Vec<u32> {
        (0..W * H)
            .map(|p| {
                let (x, y) = (p % W, p / W);
                if y < 42 {
                    return 0xffe0e0e0;
                }
                let row = y + scroll;
                if row % 150 >= 120 || x % (W / 5) < 6 {
                    return 0xffffffff;
                }
                let motion = if x >= W * 3 / 5 { animate } else { 0 };
                let mut n = ((row + motion) * W + x) as u32;
                n = (n ^ (n >> 13)).wrapping_mul(0x91e10da5);
                n = (n ^ (n >> 11)).wrapping_mul(0x73a34f37);
                0xff000000 | (n >> 8)
            })
            .collect()
    }
    #[test]
    fn changing_thumbnails_do_not_scroll_the_document() {
        let mut s = Strip::new(W, cards(0, 0));
        for n in 1..=35 {
            let y = 75 * n;
            // Two video columns pan independently even during a still hold.
            assert_eq!(s.observe(&cards(y - 75, 13 * n), false), Step::Still);
            assert_eq!(s.observe(&cards(y, 13 * n + 3), false), Step::Moving);
            assert_eq!(s.observe(&cards(y, 13 * n + 8), false), Step::Added(75));
            let frame = cards(y, 13 * n + 14);
            assert_eq!(s.observe(&frame, false), Step::Still);
            s.settle(&frame);
            assert_eq!(s.rows(), H + y);
        }
        // The three static columns must be pixel-perfect across all seams.
        for first in (0..s.rows()).step_by(150) {
            let f = cards(first.saturating_sub(60), 0);
            let start = first.min(60);
            for i in 0..150.min(s.rows() - first) {
                let a = (first + i) * W;
                let b = (start + i) * W;
                assert!(
                    s.pixels[a..a + W * 3 / 5] == f[b..b + W * 3 / 5],
                    "row {}",
                    first + i
                );
            }
        }
    }
    #[test]
    fn can_bridge_one_stale_reference_without_appending_twice() {
        let mut s = Strip::new(W, cards(0, 0));
        assert_eq!(s.push(&cards(75, 0)), Step::Added(75));
        s.prev.fill([255; SAMPLES]); // transient loading placeholder
        assert_eq!(s.push(&cards(75, 200)), Step::Still);
        assert_eq!(s.rows(), H + 75);
        assert_eq!(s.push(&cards(150, 450)), Step::Added(75));
        assert_eq!(s.rows(), H + 150);
        let saved = s.pixels.clone();
        assert_eq!(s.push(&vec![0xff808080; W * H]), Step::Uncertain);
        assert!(s.pixels == saved);
    }
    #[test]
    fn resume_after_rewind_preserves_every_row() {
        let mut s = Strip::new(W, cards(0, 0));
        assert_eq!(s.push(&cards(130, 0)), Step::Added(130));
        let saved = s.pixels.clone();
        assert!(!s.rejoin(&vec![0xffffffff; W * H]));
        assert!(s.rejoin(&cards(44, 0)));
        s.settle(&cards(44, 0));
        assert_eq!(s.push(&cards(94, 0)), Step::Added(0));
        assert!(s.pixels == saved);
        assert_eq!(s.push(&cards(144, 0)), Step::Added(14));
        assert_eq!(s.rows(), H + 144);
        let mut control = Strip::new(W, cards(0, 0));
        assert_eq!(control.push(&cards(144, 0)), Step::Added(144));
        assert!(control.pixels == s.pixels);
    }
    #[test]
    fn no_guess_on_repetition_or_blank() {
        let mut s = Strip::new(W, frame(0, 52));
        assert_eq!(s.push(&frame(69, 52)), Step::Uncertain);
        assert_eq!(s.push(&vec![0xffffffff; W * H]), Step::Uncertain);
        assert_eq!(s.frames, 1);
    }
}
