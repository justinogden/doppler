//! Unfolds velocities the radar wrapped at its Nyquist limit.
//!
//! Gates are grouped into regions of similar velocity. Neighbouring regions then join, longest
//! shared border first, each shifted by the whole number of folds that best closes the step
//! between them. What remains is one unknown per connected area, settled by a uniform wind fit.

use std::collections::{BinaryHeap, HashMap};
use std::f32::consts::TAU;

const BANDS: f32 = 3.0;
/// How far a border may reach across missing gates and rows.
const GATE_GAP: usize = 12;
const ROW_GAP: usize = 3;
const NONE: u32 = u32::MAX;

/// A shared border: how many gate pairs cross it, and the sum of their differences.
type Border = (u32, f32);

/// Whole folds to add to each gate. `codes` below 2 are flags; the rest are velocity codes with
/// zero at `zero`, wrapping every `interval` codes. Rows run evenly around the circle.
pub fn folds(codes: &[u8], gates: usize, zero: f32, interval: f32) -> Vec<i8> {
    let rows = codes.len() / gates;
    let (labels, sizes) = regions(codes, rows, gates, zero, interval);
    let (parent, shift) = join(borders(codes, &labels, rows, gates, sizes.len()), sizes, interval);

    let resolve = |mut region: usize| {
        let mut folds = shift[region];
        while parent[region] as usize != region {
            region = parent[region] as usize;
            folds += shift[region];
        }
        (region, folds)
    };
    let resolved: Vec<(usize, i32)> = (0..parent.len()).map(resolve).collect();
    let settled = settle(codes, &labels, &resolved, gates, zero, interval);
    let of = |&label: &u32| match label {
        NONE => 0,
        label => {
            let (root, folds) = resolved[label as usize];
            (folds + settled[root]).clamp(-8, 8) as i8
        }
    };
    labels.iter().map(of).collect()
}

/// Labels each gate with its region, and counts each region's gates.
fn regions(codes: &[u8], rows: usize, gates: usize, zero: f32, interval: f32) -> (Vec<u32>, Vec<u32>) {
    let band = |code: u8| (((code as f32 - zero) / interval + 0.5) * BANDS).clamp(0.0, BANDS - 1.0) as u8;
    let (mut labels, mut sizes, mut stack) = (vec![NONE; codes.len()], Vec::new(), Vec::new());
    for seed in 0..codes.len() {
        if codes[seed] < 2 || labels[seed] != NONE {
            continue;
        }
        let (label, own) = (sizes.len() as u32, band(codes[seed]));
        let mut size = 0;
        labels[seed] = label;
        stack.push(seed);
        while let Some(at) = stack.pop() {
            size += 1;
            let (row, gate) = (at / gates, at % gates);
            let beside = [
                (gate > 0).then(|| at - 1),
                (gate + 1 < gates).then(|| at + 1),
                Some((row + 1) % rows * gates + gate),
                Some((row + rows - 1) % rows * gates + gate),
            ];
            for next in beside.into_iter().flatten() {
                if labels[next] == NONE && codes[next] >= 2 && band(codes[next]) == own {
                    labels[next] = label;
                    stack.push(next);
                }
            }
        }
        sizes.push(size);
    }
    (labels, sizes)
}

/// Each region's borders, as seen from its side: its own velocity less its neighbour's.
fn borders(codes: &[u8], labels: &[u32], rows: usize, gates: usize, count: usize) -> Vec<HashMap<u32, Border>> {
    let mut borders = vec![HashMap::new(); count];
    let mut cross = |a: usize, b: usize| {
        let (la, lb, step) = (labels[a], labels[b], codes[a] as f32 - codes[b] as f32);
        if la != lb {
            add(&mut borders[la as usize], lb, (1, step));
            add(&mut borders[lb as usize], la, (1, -step));
        }
    };
    for at in (0..codes.len()).filter(|&at| labels[at] != NONE) {
        let (row, gate) = (at / gates, at % gates);
        let along = (1..=GATE_GAP).take_while(|d| gate + d < gates).map(|d| at + d);
        let around = (1..=ROW_GAP).map(|d| (row + d) % rows * gates + gate);
        for next in [along.into_iter().find(|&i| labels[i] != NONE), around.into_iter().find(|&i| labels[i] != NONE)] {
            next.into_iter().for_each(|next| cross(at, next));
        }
    }
    borders
}

fn add(borders: &mut HashMap<u32, Border>, to: u32, border: Border) -> u32 {
    let sum = borders.entry(to).or_default();
    *sum = (sum.0 + border.0, sum.1 + border.1);
    sum.0
}

/// Joins regions until none share a border. Gives each region's parent, itself for a root, and
/// its folds relative to that parent.
fn join(mut borders: Vec<HashMap<u32, Border>>, mut sizes: Vec<u32>, interval: f32) -> (Vec<u32>, Vec<i32>) {
    let mut parent: Vec<u32> = (0..sizes.len() as u32).collect();
    let mut shift = vec![0; sizes.len()];
    let mut queue: BinaryHeap<(u32, u32, u32)> = BinaryHeap::new();
    for (a, all) in borders.iter().enumerate() {
        queue.extend(all.iter().filter(|(b, _)| (a as u32) < **b).map(|(&b, border)| (border.0, a as u32, b)));
    }
    while let Some((length, a, b)) = queue.pop() {
        // Borders grow as regions join: only the entry with the current length counts.
        if borders[a as usize].get(&b).is_none_or(|border| border.0 != length) {
            continue;
        }
        let (big, small) = if sizes[a as usize] >= sizes[b as usize] { (a, b) } else { (b, a) };
        let (_, step) = borders[big as usize].remove(&small).expect("borders are mutual");
        let folds = (step / length as f32 / interval).round();
        (parent[small as usize], shift[small as usize]) = (big, folds as i32);
        sizes[big as usize] += sizes[small as usize];
        for (other, (n, step)) in std::mem::take(&mut borders[small as usize]) {
            if other == big {
                continue;
            }
            let step = step + n as f32 * folds * interval;
            borders[other as usize].remove(&small);
            add(&mut borders[other as usize], big, (n, -step));
            let length = add(&mut borders[big as usize], other, (n, step));
            queue.push((length, big, other));
        }
    }
    (parent, shift)
}

/// One area's sums for fitting `v = east * sin(azimuth) + north * cos(azimuth)`.
#[derive(Clone, Copy, Default)]
struct Area {
    n: f32,
    folds: f32,
    v: f32,
    s: f32,
    c: f32,
    ss: f32,
    cc: f32,
    sc: f32,
    vs: f32,
    vc: f32,
    vv: f32,
}

impl Area {
    /// The wind that best fits these velocities moved by `by`, and how badly it fits. A little
    /// damping keeps a narrow area from asking for an enormous wind.
    fn fit(&self, by: f32) -> ([f32; 2], f32) {
        let damp = 0.02 * self.n;
        let (ss, cc) = (self.ss + damp, self.cc + damp);
        let (vs, vc) = (self.vs + by * self.s, self.vc + by * self.c);
        let det = ss * cc - self.sc * self.sc;
        let wind = [(vs * cc - vc * self.sc) / det, (vc * ss - vs * self.sc) / det];
        let vv = self.vv + 2.0 * by * self.v + by * by * self.n;
        (wind, vv - wind[0] * vs - wind[1] * vc)
    }
}

/// Folds to add to every gate of each root's area: the largest takes the shift a uniform wind fits
/// best, and the others the shift nearest that wind.
fn settle(codes: &[u8], labels: &[u32], resolved: &[(usize, i32)], gates: usize, zero: f32, interval: f32) -> Vec<i32> {
    let mut areas = vec![Area::default(); resolved.len()];
    let rows = codes.len() / gates;
    for row in 0..rows {
        let (s, c) = ((row as f32 + 0.5) / rows as f32 * TAU).sin_cos();
        for at in (row * gates..(row + 1) * gates).filter(|&at| labels[at] != NONE) {
            let (root, folds) = resolved[labels[at] as usize];
            let v = codes[at] as f32 - zero + folds as f32 * interval;
            let a = &mut areas[root];
            a.n += 1.0;
            a.folds += folds as f32;
            (a.v, a.s, a.c) = (a.v + v, a.s + s, a.c + c);
            (a.ss, a.cc, a.sc) = (a.ss + s * s, a.cc + c * c, a.sc + s * c);
            (a.vs, a.vc, a.vv) = (a.vs + v * s, a.vc + v * c, a.vv + v * v);
        }
    }
    let Some(largest) = (0..areas.len()).max_by(|&a, &b| areas[a].n.total_cmp(&areas[b].n)) else { return Vec::new() };
    let main = areas[largest];
    let near = -(main.folds / main.n.max(1.0)).round() as i32;
    let miss = |k: i32| main.fit(k as f32 * interval).1;
    let best = (near - 2..=near + 2).min_by(|&a, &b| miss(a).total_cmp(&miss(b))).expect("five shifts");
    let [east, north] = main.fit(best as f32 * interval).0;
    let of = |(root, a): (usize, &Area)| match a.n {
        0.0 => 0,
        _ if root == largest => best,
        n => ((east * a.s + north * a.c - a.v) / n / interval).round() as i32,
    };
    areas.iter().enumerate().map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: usize = 360;
    const GATES: usize = 200;
    const ZERO: f32 = 129.0;
    /// Twice a 26.5 m/s Nyquist velocity, in half-metre codes.
    const INTERVAL: f32 = 106.0;

    /// Wraps `truth`, in codes from zero, as the radar would, and checks it comes back whole.
    /// `None` is a gate without an echo.
    fn check(truth: impl Fn(usize, usize) -> Option<f32>) {
        let gate = |i: usize| truth(i / GATES, i % GATES);
        let wrap = |v: f32| v - (v / INTERVAL).round() * INTERVAL;
        let codes: Vec<u8> = (0..ROWS * GATES).map(|i| gate(i).map_or(0, |v| (wrap(v) + ZERO).round() as u8)).collect();
        let folds = folds(&codes, GATES, ZERO, INTERVAL);
        let wrong = |i: &usize| gate(*i).is_some_and(|v| (codes[*i] as f32 - ZERO + folds[*i] as f32 * INTERVAL - v).abs() > 1.0);
        let wrong: Vec<usize> = (0..codes.len()).filter(wrong).collect();
        let first = wrong.first().map(|i| (i / GATES, i % GATES));
        assert!(wrong.is_empty(), "{} gates wrong, first at row and gate {first:?}", wrong.len());
    }

    fn wind(row: usize, speed: f32, toward: f32) -> f32 {
        speed * ((row as f32 + 0.5 - toward).to_radians()).cos()
    }

    #[test]
    fn a_wind_past_the_limit_is_unfolded_all_the_way_round() {
        check(|row, gate| Some(wind(row, 40.0 + gate as f32 * 0.6, 37.0)));
    }

    #[test]
    fn a_storm_cut_off_from_the_rest_follows_the_surrounding_wind() {
        check(|row, gate| {
            let storm = (30..45).contains(&row) && (150..180).contains(&gate);
            (gate < 100 || storm).then(|| wind(row, 90.0, 37.0))
        });
    }

    #[test]
    fn a_tight_couplet_keeps_both_its_sides() {
        check(|row, gate| {
            let (across, along) = (row as f32 - 90.0, gate as f32 - 100.0);
            let spin = 70.0 * (across / 4.0) * (0.5 - (across * across + along * along) / 32.0).exp();
            Some(wind(row, 45.0, 60.0) + spin)
        });
    }

    #[test]
    fn a_sweep_without_echoes_has_no_folds() {
        assert!(folds(&[0; 400], 100, ZERO, INTERVAL).iter().all(|&f| f == 0));
    }
}
