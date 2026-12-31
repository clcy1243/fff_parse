//! FlexTouch processing in linear 16-bit scanner space.
//! Detect high-contrast outliers, link directional marks and repair the mask.
// Mask values: 0 clean, 1 isolated scratch candidate, 2..=5 directions
// (vertical, horizontal, down-right, down-left), 8 dust, 9 adjacent dust.
// Scratch scores use red. A dust seed must pass the test in all channels.
struct Film<'a> {
    src: &'a mut [[u16; 3]],
    mask: Vec<u8>,
    w: usize,
    h: usize,
    radius: usize,
    limit: f64,
    shift: u32,
    edge: Vec<[u16; 3]>,
    top: usize,
    bottom: usize,
    stats: (usize, usize, f64, f64, f64),
}

fn axis(w: usize, kind: u8) -> usize {
    match kind {
        2 => w,
        3 => 1,
        4 => w + 1,
        5 => w - 1,
        _ => unreachable!(),
    }
}
impl Film<'_> {
    fn line(&self, p: usize, kind: u8, shift: u32) -> i32 {
        let w = self.w;
        let point = |q: usize| {
            i32::from(
                (if shift != 0 && q < self.top * w {
                    self.edge[self.edge.len() - w + q % w][0]
                } else {
                    self.src[q][0]
                }) >> shift,
            )
        };
        let d = axis(w, kind);
        let a = point(p - d) + point(p) + point(p + d);
        let total = [w - 1, w, w + 1, 1]
            .iter()
            .map(|&i| point(p - i) + point(p + i))
            .sum::<i32>()
            + point(p);
        a - (total - a) / 3
    }

    // The scanner repairs 51 rows per block at radius four. The seven
    // lookahead rows are detected again in the next block. Statistics
    // include original rows across the seam, not their repaired values.
    fn detect(&mut self) {
        let r = self.radius;
        let mut top = 0;
        while top + (2 * r + 1).max(r + 2) < self.h {
            self.top = top;
            self.bottom = (top + 2 * r + 50).min(self.h);
            let end = self.bottom - r - 3;
            self.mask[top * self.w..self.bottom * self.w].fill(0);
            self.seeds();
            self.link();
            self.edge = self.src[end.saturating_sub(r) * self.w..end * self.w].to_vec();
            self.repair(top, end);
            top = end;
            if self.bottom == self.h {
                break;
            }
        }
        self.mask[top * self.w..].fill(0);
    }
    fn seeds(&mut self) {
        let (w, r) = (self.w, self.radius);
        let span = 2 * r + 1;
        let n = (span * span) as f64;
        let factor = self.limit * self.limit / (n - 1.);
        let mut sums = vec![[0i64; 6]; w];
        let mut columns = vec![(0., 0u8); w];
        let add = |sums: &mut [[i64; 6]], y: usize, dir: i64| {
            let row = if y < self.top {
                &self.edge[(y + r - self.top) * w..]
            } else {
                &self.src[y * w..]
            };
            for (s, px) in sums.iter_mut().zip(row) {
                for c in 0..3 {
                    let v = i64::from(px[c] >> self.shift);
                    s[c] += dir * v;
                    s[c + 3] += dir * v * v;
                }
            }
        };
        // The first three scores in each overlap reuse the same window.
        let first = if self.top == 0 { r + 1 } else { self.top + 2 };
        for y in first - r..=first + r {
            add(&mut sums, y, 1);
        }
        for y in (r + 1).max(self.top)..self.bottom - r {
            if y > first {
                add(&mut sums, y - r - 1, -1);
                add(&mut sums, y + r, 1);
            }
            let mut a = [0i64; 6];
            let mut prev = (0., 0u8);
            for col in &sums[..span - 1] {
                for j in 0..6 {
                    a[j] += col[j];
                }
            }
            for x in r..w - r {
                for j in 0..6 {
                    a[j] += sums[x + r][j];
                }
                let p = y * w + x;
                let mean = |c: usize| a[c] as f64 / n;
                let threshold = |c: usize| (a[c + 3] as f64 - mean(c) * mean(c) * n) * factor;
                let spot = (0..3).all(|c| {
                    // With radius one the three-row ring has wrapped at the
                    // first row of an overlap. It holds row y + 3 in that slot.
                    let center = if r == 1 && y == self.top {
                        p + 3 * w
                    } else {
                        p
                    };
                    let v = mean(c) - f64::from(self.src[center][c] >> self.shift);
                    v > 0. && v.trunc().powi(2) > threshold(c)
                });
                let hor = r >= 4 && y % 3 == 0;
                let ver = r >= 4 && x % 3 == 0;
                if spot {
                    self.mask[p] = 8;
                }
                if hor || ver {
                    let mut best = (0., 0);
                    if !spot {
                        for kind in 2..=5 {
                            if (kind == 2 && !hor) || (kind == 3 && !ver) {
                                continue;
                            }
                            let d = mean(0) - f64::from(self.line(p, kind, self.shift));
                            let v = d.trunc().powi(2);
                            if d > 0. && v > threshold(0) && v > best.0 {
                                best = (v, kind);
                            }
                        }
                    }
                    let mut peak = |last: &mut (f64, u8), off| {
                        if best.1 > 0 && best.0 <= last.0 {
                            self.mask[p - off] = last.1;
                            *last = (0., 0);
                        } else {
                            *last = best;
                        }
                    };
                    if hor {
                        peak(&mut prev, 1usize);
                    }
                    if ver {
                        peak(&mut columns[x], w);
                    }
                }
                for j in 0..6 {
                    a[j] -= sums[x - r][j];
                }
            }
        }
    }
    // Recalculate local statistics using clean pixels only.
    fn dark(&mut self, p: usize, value: i32) -> bool {
        let (w, r) = (self.w, self.radius);
        let (x, y) = (p % w, p / w);
        let (ox, oy, mut n, mut s, mut ss) = self.stats;
        let sliding = x.abs_diff(ox) < r && y.abs_diff(oy) < r;
        let xr = |x: usize| x.saturating_sub(r)..(x + r + 1).min(w);
        let yr = |y: usize| y.saturating_sub(r).max(self.top)..(y + r + 1).min(self.bottom);
        if !sliding {
            (n, s, ss) = (0., 0., 0.);
        }
        let mut sample = |col: usize, row: usize, weight: f64| {
            let q = row * w + col;
            if self.mask[q] != 0 {
                return;
            }
            let v = f64::from(self.src[q][0]);
            n += weight;
            s += weight * v;
            ss += weight * v * v;
        };
        if sliding {
            for col in xr(ox).filter(|x0| !xr(x).contains(x0)) {
                for row in yr(oy) {
                    sample(col, row, -1.);
                }
            }
            for col in xr(x).filter(|x0| !xr(ox).contains(x0)) {
                for row in yr(y) {
                    sample(col, row, 1.);
                }
            }
            // The legacy vertical slide addresses the current row on both sides.
            let weight = yr(y).len() as f64 - yr(oy).len() as f64;
            if weight != 0. {
                for col in xr(x).filter(|x0| xr(ox).contains(x0)) {
                    sample(col, y, weight);
                }
            }
        } else {
            for row in yr(y) {
                for col in xr(x) {
                    sample(col, row, 1.);
                }
            }
        }
        self.stats = (x, y, n, s, ss);
        if n <= 1. {
            return false;
        }
        let avg = s / n;
        let delta = avg - f64::from(value);
        delta > 0. && delta * delta > self.limit * self.limit * ((ss - avg * avg * n) / (n - 1.))
    }
    fn extend(&mut self, p: usize, dir: isize, kind: u8) {
        let mut p = p as isize;
        let w = self.w as isize;
        let side = match kind {
            2 => 1,
            3 => w,
            4 => 1 - w,
            5 => w + 1,
            _ => return,
        };
        let mut miss = 0;
        for _ in 0..(self.w + self.h) * 3 {
            if p < (self.top as isize + 1) * w
                || p >= (self.bottom as isize - 1) * w
                || p % w <= 0
                || p % w >= w - 1
            {
                return;
            }
            let q = p as usize;
            if self.mask[q] > 1 {
                return;
            }
            let v = self.line(q, kind, 0).clamp(0, 65535);
            if self.dark(q, v) {
                self.mask[q] = kind;
                p += dir;
                miss = 0;
            } else {
                match miss {
                    0 => p -= side,
                    1 => p += side * 2,
                    _ => return,
                }
                miss += 1;
            }
        }
    }

    fn near(&self, p: usize, kind: u8, sign: isize) -> Option<usize> {
        let w = self.w as isize;
        let (x, y) = (p % self.w, p / self.w);
        let base = p as isize + sign * 3 * axis(self.w, kind) as isize;
        let candidates: [(isize, u8); 5] = match kind {
            2 => [
                (0, 3),
                (-1, if sign < 0 { 5 } else { 4 }),
                (1, if sign < 0 { 4 } else { 5 }),
                (0, 0),
                (0, 0),
            ],
            3 => [
                (0, 2),
                (-w, if sign < 0 { 5 } else { 4 }),
                (w, if sign < 0 { 4 } else { 5 }),
                (0, 0),
                (0, 0),
            ],
            _ => {
                let reject = 9 - kind;
                [
                    (0, reject),
                    (-w, if x % 3 == 0 { reject } else { 0 }),
                    (w, if x % 3 == 0 { reject } else { 0 }),
                    (-1, if x % 3 != 0 || y % 3 == 0 { reject } else { 0 }),
                    (1, if x % 3 != 0 || y % 3 == 0 { reject } else { 0 }),
                ]
            }
        };
        for (offset, skip) in candidates {
            let q = (base + offset) as usize;
            let other = self.mask[q];
            let perpendicular = kind < 4 && other == 5 - kind;
            if skip != 0 && !perpendicular && other != 0 && other != skip {
                return Some(q);
            }
        }
        None
    }
    fn link(&mut self) {
        let w = self.w;
        self.stats.1 = usize::MAX;
        if self.radius >= 4 {
            for y in self.top + 4..self.bottom - 4 {
                for x in 4..w - 4 {
                    let p = w * y + x;
                    let k = self.mask[p];
                    if !(2..=5).contains(&k) {
                        continue;
                    }
                    let (Some(a), Some(b)) = (self.near(p, k, -1), self.near(p, k, 1)) else {
                        self.mask[p] = 1;
                        continue;
                    };
                    if self.mask[a] == 1 {
                        self.extend(a.wrapping_sub(axis(w, k)), -(axis(w, k) as isize), k);
                    }
                    let (a, b) =
                        if (a % w).abs_diff(b % w) >= (a / w).abs_diff(b / w) && a % w > b % w {
                            (b, a)
                        } else {
                            (a, b)
                        };
                    let (ax, ay, bx, by) = (
                        (a % w) as isize,
                        (a / w) as isize,
                        (b % w) as isize,
                        (b / w) as isize,
                    );
                    let len = (bx - ax).abs().max((by - ay).abs());
                    for i in 0..=len {
                        let xx = (ax * 2 + 1 + 2 * (bx - ax) * i / len) / 2;
                        let yy = (ay * 2 + 1 + 2 * (by - ay) * i / len) / 2;
                        let q = yy as usize * w + xx as usize;
                        if self.mask[q] <= 1 {
                            self.mask[q] = k;
                        }
                    }
                }
            }
        }
        self.stats.1 = usize::MAX;
        for pass in 0..3 {
            for y in self.top + 1..self.bottom - 1 {
                for x in 1..w - 1 {
                    let p = y * w + x;
                    if self.mask[p] > 1 {
                        continue;
                    }
                    let q = [p - 1, p + 1, p - w, p + w];
                    if pass == 0 {
                        if q.iter().any(|&i| self.mask[i] == 8)
                            && self.dark(p, i32::from(self.src[p][0]))
                        {
                            self.mask[p] = 9;
                        }
                    } else if pass == 1 {
                        if q.iter().filter(|&&i| self.mask[i] >= 8).count() > 2 {
                            self.mask[p] = 9;
                        }
                    } else if self.mask[p] == 0 && self.radius >= 4 {
                        let k = self.mask[p - 1];
                        if (2..=5).contains(&k) {
                            self.extend(p, if k == 3 { 1 } else { -(w as isize) }, k);
                        }
                        if self.mask[p - w - 1] == 4 {
                            self.extend(p, w as isize + 1, 4);
                        }
                        let k = self.mask[p - w];
                        if (2..=5).contains(&k) {
                            self.extend(p, if k == 2 { w as isize } else { -1 }, k);
                        }
                        if self.mask[p - w + 1] == 5 {
                            self.extend(p, w as isize - 1, 5);
                        }
                    }
                }
            }
        }
    }

    fn brightest(&mut self, p: usize, done: &[bool], lo: usize, hi: usize) -> bool {
        let w = self.w;
        let mut best = [(-1, [0u16; 3]); 2];
        for (q, valid) in [
            (p.wrapping_sub(w), p >= lo + w),
            (p + w, p + w < hi),
            (p.wrapping_sub(1), p % w != 0),
            (p + 1, p % w + 1 < w),
        ] {
            if !valid || (self.mask[q] != 0 && (done.is_empty() || !done[q - lo])) {
                continue;
            }
            let rgb = self.src[q];
            let s = rgb.map(i32::from).iter().sum::<i32>();
            if s > best[0].0 {
                best[1] = best[0];
                best[0] = (s, rgb);
            } else if s > best[1].0 {
                best[1] = (s, rgb);
            }
        }
        if best[1].0 < 0 {
            return false;
        }
        self.src[p] = std::array::from_fn(|i| best[0].1[i].midpoint(best[1].1[i]));
        true
    }
    fn repair(&mut self, top: usize, bottom: usize) {
        let w = self.w;
        let (lo, hi) = (top * w, bottom * w);
        let mut done = vec![false; hi - lo];

        let mut todo = Vec::new();
        for p in lo..hi {
            if self.mask[p] == 0 {
                continue;
            }
            if matches!(self.mask[p], 1 | 8 | 9) && self.brightest(p, &[], lo, hi) {
                done[p - lo] = true;
            } else {
                todo.push(p);
            }
        }
        // A run too close to the upper edge has no usable residual pair.
        // In that case the observed writer retains its previous interpolation.
        let mut last = [0; 3];
        for &p in &todo {
            if done[p - lo] {
                continue;
            }
            // Find two clean ends across the shortest marked run. Horizontal
            // wins ties. The mask remains unchanged throughout interpolation.
            let mut length = usize::MAX;
            let mut span = None;
            for delta in [1, w] {
                let mut a = p;
                let mut b = p;
                let (first, last) = if delta == 1 {
                    (p - p % w, p - p % w + w)
                } else {
                    (lo, hi - w)
                };
                while a >= first + delta && self.mask[a] != 0 {
                    a -= delta;
                }
                while b + delta < last && self.mask[b] != 0 {
                    b += delta;
                }
                if self.mask[a] != 0 || self.mask[b] != 0 {
                    continue;
                }
                let d = (b - a) / delta;
                if d < length {
                    length = d;
                    span = Some((a, b, delta));
                }
            }
            let Some((a, b, step)) = span else {
                continue;
            };
            // Recover up to eight samples of vertical texture above the anchor.
            let period = (a / w).saturating_sub(1).clamp(1, 8);
            let noise: [[i32; 3]; 8] = std::array::from_fn(|i| {
                if a / w < i + 2 {
                    return [0; 3];
                }
                let t = a - (i + 1) * w;
                std::array::from_fn(|c| {
                    i32::from(self.src[t][c])
                        - (i32::from(self.src[t + w][c])
                            + i32::from(self.src[t][c])
                            + i32::from(self.src[t - w][c]))
                            / 3
                })
            });
            for j in 1..length {
                let q = a + j * step;
                if done[q - lo] {
                    continue;
                }
                let ratio = j as f64 / length as f64;
                if period > 1 {
                    last = std::array::from_fn(|c| {
                        let start = f64::from(self.src[a][c]);
                        let end = f64::from(self.src[b][c]);
                        (start + (end - start) * ratio + f64::from(noise[j % period][c])) as u16
                    });
                }
                self.src[q] = last;
                done[q - lo] = true;
            }
        }
        for _ in 0..4 {
            let mut more = false;
            for &p in &todo {
                if done[p - lo] {
                    continue;
                }
                done[p - lo] = self.brightest(p, &done, lo, hi);
                more |= !done[p - lo];
            }
            if !more {
                break;
            }
        }
    }
}
fn film(src: &mut [[u16; 3]], w: usize, level: i64, radius: usize) -> Film<'_> {
    let len = src.len();
    let limit = f64::from((1.0 - level.clamp(0, 100) as f32 / 100.) * 4.);
    Film {
        edge: Vec::new(),
        top: 0,
        bottom: len / w,
        stats: (0, usize::MAX, 0., 0., 0.),
        src,
        mask: vec![0; len],
        w,
        h: len / w,
        radius,
        limit,
        shift: (2 * radius + 1).next_power_of_two().ilog2(),
    }
}
pub(super) fn clean(px: &mut [u16], w: usize, level: i64, r: usize) {
    if w == 0 {
        return;
    }
    let forward: Vec<_> = (0..16384)
        .map(|i| ((i as f64 / 16383.).powi(2) * 65535.).round() as u16)
        .collect();
    let reverse: Vec<_> = (0..65536)
        .map(|i| ((i as f64 / 65535.).sqrt() * 16383.).round() as u16)
        .collect();
    for v in &mut *px {
        *v = forward[*v as usize];
    }
    let mut photo = film(px.as_chunks_mut::<3>().0, w, level, r);
    if w > 2 * r + 1 && photo.h > 2 * r + 1 {
        photo.detect();
    }
    for v in px {
        *v = reverse[*v as usize];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linear_round_trip_also_affects_unmarked_shadows() {
        let mut a = [1, 2, 3, 4, 5, 6, 8192, 12000, 16383];
        clean(&mut a, 3, 50, 4);
        assert_eq!(a, [0, 0, 0, 0, 0, 0, 8192, 12000, 16383]);
    }
    #[test]
    fn spot_averages_whole_pixels_by_summed_brightness() {
        let mut px = [[0; 3]; 9];
        px[1] = [40, 10, 100];
        px[7] = [105, 9, 0];
        px[3] = [20, 10, 10];
        px[5] = [0, 10, 10];
        let mut p = film(&mut px, 3, 50, 4);
        p.mask[4] = 8;
        p.repair(0, 3);
        assert_eq!(p.src[4], [72, 9, 50]);
    }
    #[test]
    fn scratch_at_top_and_block_boundaries_is_safe() {
        let mut x = 71u32;
        for height in [10, 53, 58, 59, 61, 109, 110, 159] {
            let mut px: Vec<_> = (0..3 * height * 37)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x >> 18) as u16
                })
                .collect();
            clean(&mut px, 37, 100, 4);
            assert!(px.iter().all(|&v| v <= 16383));
        }
    }
    #[test]
    fn scanner_radii_at_partial_block_boundaries() {
        for r in [1, 2, 3, 4, 5, 7, 11, 14] {
            for h in [4, 5, 7, 31, 48, 49, 50, 51, 52, 53, 97, 107, 153] {
                let mut px = vec![8192; 3 * 37 * h];
                clean(&mut px, 37, 75, r);
                assert!(px.iter().all(|&v| v == 8192));
            }
        }
    }

    #[test]
    fn short_final_block_and_flat_image() {
        for height in [1, 9, 10, 50, 51, 52, 58, 59, 100, 103, 162] {
            let mut px = vec![8192; 13 * height * 3];
            clean(&mut px, 13, 80, 4);
            assert!(px.iter().all(|&v| v == 8192));
        }
    }
}
