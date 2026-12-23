//! Scans of one site, assembled radial by radial from Level II chunks.

use std::ops::Range;
use std::sync::Arc;

use nexrad_data::volume::{File, Record};
use nexrad_decode::messages::digital_radar_data::{self, GenericDataBlock};
use nexrad_decode::messages::{Message, MessageContents};

use crate::geo::EARTH_M;
use crate::net::Result;
use crate::dealias;
use crate::palette::Moment;

/// The 4/3-earth radius the standard beam height equation uses.
pub const BEAM_EARTH_M: f64 = EARTH_M * 4.0 / 3.0;

/// How the bins of a sweep map to range and value. A change starts a new sweep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub rows: usize,
    pub gates: usize,
    pub first_gate_m: f32,
    pub gate_m: f32,
    pub scale: f32,
    pub offset: f32,
    /// Codes after which velocity wraps around; 0 for the other moments.
    pub interval: f32,
}

#[derive(Clone, Debug)]
pub struct Sweep {
    pub moment: Moment,
    pub format: Format,
    pub elevation_deg: f32,
    /// One byte per gate, `rows * gates`; row `i` is centred on azimuth `(i + 0.5) * 360 / rows`.
    pub codes: Vec<u8>,
    /// Whole intervals to add to each velocity code; empty for the other moments.
    pub folds: Vec<i8>,
    /// The wind this sweep's velocities fit, for the layer storms move with.
    pub wind: Option<Wind>,
    /// When each row was scanned, in Unix milliseconds; 0 before its first radial.
    row_ms: Vec<i64>,
    /// When the newest radial was scanned.
    pub newest_ms: i64,
}

/// A wind in metres per second toward the east and north, and how many gates it was fitted to.
#[derive(Clone, Copy, Debug)]
pub struct Wind {
    pub east: f32,
    pub north: f32,
    pub gates: f32,
}

/// How much older a row must be before the radial beside it stands in for it. Radials drift a
/// little off the half-degree grid, so some rows never get one of their own.
const STALE_MS: i64 = 20_000;

impl Sweep {
    pub fn new(moment: Moment, format: Format) -> Self {
        Self {
            moment,
            format,
            elevation_deg: 0.5,
            codes: vec![0; format.rows * format.gates],
            folds: Vec::new(),
            wind: None,
            row_ms: vec![0; format.rows],
            newest_ms: 0,
        }
    }

    fn insert(&mut self, azimuth: f32, elevation: f32, ms: i64, codes: &[u8]) {
        let rows = self.format.rows;
        let row = (azimuth.rem_euclid(360.0) / 360.0 * rows as f32) as usize % rows;
        self.write(row, ms, codes);
        for beside in [(row + 1) % rows, (row + rows - 1) % rows] {
            self.write(beside, ms - STALE_MS, codes);
        }
        if ms > self.newest_ms {
            (self.newest_ms, self.elevation_deg) = (ms, elevation);
        }
    }

    fn write(&mut self, row: usize, ms: i64, codes: &[u8]) {
        if ms > self.row_ms[row] {
            self.row_ms[row] = ms;
            // Unfolded again once the chunks at hand are in.
            self.folds.clear();
            let at = row * self.format.gates;
            self.codes[at..at + self.format.gates].copy_from_slice(codes);
        }
    }

    /// Fits a wind to the velocities between 1 and 6 km up. Without echoes on enough sides of the
    /// radar there is no telling the wind's direction.
    fn fit_wind(&self) -> Option<Wind> {
        const EVERY: usize = 4;
        let f = &self.format;
        let layer: Vec<usize> = (0..f.gates)
            .step_by(EVERY)
            .filter(|&g| (1000.0..6000.0).contains(&self.height_at_slant_m((f.first_gate_m + g as f32 * f.gate_m) as f64)))
            .collect();
        let [mut n, mut ss, mut cc, mut sc, mut vs, mut vc] = [0.0f64; 6];
        for row in 0..f.rows {
            let (s, c) = ((row as f64 + 0.5) / f.rows as f64 * std::f64::consts::TAU).sin_cos();
            for at in layer.iter().map(|g| row * f.gates + g).filter(|&at| self.codes[at] > 1) {
                let v = self.value(at, true) as f64;
                n += 1.0;
                (ss, cc, sc, vs, vc) = (ss + s * s, cc + c * c, sc + s * c, vs + v * s, vc + v * c);
            }
        }
        let det = ss * cc - sc * sc;
        // An even spread round the circle gives a quarter of n squared.
        (n > 2000.0 && det > 0.06 * n * n).then(|| Wind { east: ((vs * cc - vc * sc) / det) as f32, north: ((vc * ss - vs * sc) / det) as f32, gates: n as f32 })
    }

    /// The radar's value at an index into `codes` that holds an echo.
    fn value(&self, at: usize, unfold: bool) -> f32 {
        let f = &self.format;
        let folds = self.folds.get(at).filter(|_| unfold).map_or(0.0, |&folds| folds as f32);
        (self.codes[at] as f32 + folds * f.interval - f.offset) / f.scale
    }

    pub fn complete(&self) -> bool {
        self.row_ms.iter().all(|&ms| ms > 0)
    }

    /// Slant range in metres for a ground distance from the radar.
    pub fn slant_m(&self, ground_m: f64) -> f64 {
        let (arc, tilt) = (ground_m / BEAM_EARTH_M, (self.elevation_deg as f64).to_radians());
        BEAM_EARTH_M * arc.sin() / (tilt + arc).cos()
    }

    /// The beam's height above the radar, in metres.
    pub fn beam_height_m(&self, ground_m: f64) -> f64 {
        self.height_at_slant_m(self.slant_m(ground_m))
    }

    fn height_at_slant_m(&self, r: f64) -> f64 {
        let tilt = (self.elevation_deg as f64).to_radians();
        (r * r + BEAM_EARTH_M * BEAM_EARTH_M + 2.0 * r * BEAM_EARTH_M * tilt.sin()).sqrt() - BEAM_EARTH_M
    }

    /// The radar's value at a ground distance and bearing, if there is an echo there.
    pub fn sample(&self, ground_m: f64, bearing: f64, unfold: bool) -> Option<f32> {
        let f = &self.format;
        let gate = ((self.slant_m(ground_m) - f.first_gate_m as f64) / f.gate_m as f64).round();
        if gate < 0.0 || gate >= f.gates as f64 {
            return None;
        }
        let row = (bearing / 360.0 * f.rows as f64) as usize % f.rows;
        let at = row * f.gates + gate as usize;
        (self.codes[at] > 1).then(|| self.value(at, unfold))
    }
}

/// Tilts this close are the same one: patterns differ by hundredths of a degree.
const SAME_TILT_DEG: f32 = 0.15;

pub fn same_tilt(a: f32, b: f32) -> bool {
    (a - b).abs() < SAME_TILT_DEG
}

/// One pass at a tilt within a volume, from the coverage pattern. Low tilts are scanned twice in a
/// row, and the lowest ones come around again partway through a volume.
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub tilt: f32,
    cuts: Range<u8>,
    /// Numbers of the chunks that carry it.
    pub chunks: Range<usize>,
}

/// Groups a pattern's cuts, each an angle and whether its rows are half a degree, into passes.
fn passes(cuts: impl Iterator<Item = (f32, bool)>) -> Vec<Pass> {
    let mut passes: Vec<Pass> = Vec::new();
    let mut chunk = 2;
    for (cut, (tilt, fine)) in (1..).zip(cuts) {
        // A chunk holds 120 radials.
        let end = chunk + if fine { 6 } else { 3 };
        match passes.last_mut() {
            Some(pass) if same_tilt(pass.tilt, tilt) => (pass.cuts.end, pass.chunks.end) = (cut + 1, end),
            _ => passes.push(Pass { tilt, cuts: cut..cut + 1, chunks: chunk..end }),
        }
        chunk = end;
    }
    passes
}

/// A volume's start time as the number `YYYYMMDDHHMMSS`, then the pass within it.
pub type ScanId = (u64, u8);

/// Every moment from one pass.
#[derive(Clone, Debug)]
pub struct Scan {
    pub id: ScanId,
    pub tilt: f32,
    /// When its first radial was scanned, in Unix milliseconds.
    pub start_ms: i64,
    pub sweeps: [Option<Arc<Sweep>>; 3],
}

/// Collects one site's scans. A new scan starts as a copy of the one before it at that tilt, which
/// its radials then replace.
#[derive(Default)]
pub struct Builder {
    volume: u64,
    pub passes: Vec<Pass>,
    scans: Vec<Scan>,
    changed: Vec<ScanId>,
}

impl Builder {
    /// Reads a volume's coverage pattern from its first chunk.
    pub fn start(&mut self, volume: u64, chunk: Vec<u8>) -> Result<()> {
        let previous = self.volume;
        self.scans.retain(|s| s.id.0 >= previous);
        (self.volume, self.passes) = (volume, Vec::new());
        for record in File::new(chunk).records()? {
            self.record(&record)?;
        }
        if self.passes.is_empty() { Err("no coverage pattern in the volume's first chunk".into()) } else { Ok(()) }
    }

    pub fn chunk(&mut self, chunk: &[u8]) -> Result<()> {
        self.record(&Record::from_slice(chunk))
    }

    /// The pattern's tilts, lowest first.
    pub fn tilts(&self) -> Vec<f32> {
        let mut tilts: Vec<f32> = self.passes.iter().map(|p| p.tilt).collect();
        tilts.sort_by(f32::total_cmp);
        tilts.dedup_by(|a, b| same_tilt(*a, *b));
        tilts
    }

    /// The scans changed since the last call, with their velocities unfolded.
    pub fn take_changed(&mut self) -> Vec<Scan> {
        let changed = std::mem::take(&mut self.changed);
        let mut out = Vec::new();
        for scan in self.scans.iter_mut().filter(|s| changed.contains(&s.id)) {
            if let Some(sweep) = scan.sweeps[Moment::Velocity as usize].as_mut().filter(|s| s.folds.is_empty()) {
                let sweep = Arc::make_mut(sweep);
                let f = sweep.format;
                sweep.folds = dealias::folds(&sweep.codes, f.gates, f.offset, f.interval);
                sweep.wind = sweep.fit_wind();
            }
            out.push(scan.clone());
        }
        out
    }

    fn record(&mut self, record: &Record<'_>) -> Result<()> {
        let record = record.decompress()?;
        for message in record.messages()? {
            self.message(&message);
        }
        Ok(())
    }

    fn message(&mut self, message: &Message<'_>) {
        match message.contents() {
            MessageContents::RdaVolumeCoveragePattern(pattern) => {
                let elevations = pattern.elevations();
                self.passes = passes(elevations.iter().map(|e| (e.elevation_angle_degrees(), e.super_resolution_half_degree_azimuth())));
            }
            MessageContents::DigitalRadarData(radial) => self.radial(radial),
            _ => {}
        }
    }

    fn radial(&mut self, radial: &digital_radar_data::Message<'_>) {
        let header = radial.header();
        let cut = header.elevation_number();
        let Some(index) = self.passes.iter().position(|p| p.cuts.contains(&cut)) else { return };
        let Some(time) = header.date_time() else { return };
        let ms = time.timestamp_millis();
        let nyquist = radial.radial_data_block().map_or(0.0, |r| r.inner().nyquist_velocity_mps());
        // A pass's first cut reaches furthest. A second one is for velocity: its reflectivity is shorter.
        let first = cut == self.passes[index].cuts.start;
        let blocks = [
            (Moment::Reflectivity, radial.reflectivity_data_block().filter(|_| first)),
            (Moment::Velocity, radial.velocity_data_block()),
            (Moment::Correlation, radial.correlation_coefficient_data_block().filter(|_| first)),
        ];
        for (moment, block) in blocks {
            let Some(block) = block.map(|b| b.inner()) else { continue };
            let Some(format) = format(block, header.azimuth_resolution_spacing_degrees(), moment, nyquist) else { continue };
            let sweep = self.sweep(index, ms, moment, format);
            sweep.insert(header.azimuth_angle_degrees(), header.elevation_angle_degrees(), ms, &block.encoded_values()[..format.gates]);
        }
    }

    /// The sweep a radial belongs to, started if this is its first.
    fn sweep(&mut self, pass: usize, ms: i64, moment: Moment, format: Format) -> &mut Sweep {
        let (id, tilt) = ((self.volume, pass as u8), self.passes[pass].tilt);
        if !self.changed.contains(&id) {
            self.changed.push(id);
        }
        let at = self.scans.iter().position(|s| s.id == id).unwrap_or_else(|| {
            let before = self.scans.iter().filter(|s| s.id < id && same_tilt(s.tilt, tilt)).max_by_key(|s| s.id);
            let sweeps = before.map_or([None, None, None], |s| s.sweeps.clone());
            self.scans.push(Scan { id, tilt, start_ms: ms, sweeps });
            self.scans.len() - 1
        });
        let scan = &mut self.scans[at];
        scan.start_ms = scan.start_ms.min(ms);
        let slot = &mut scan.sweeps[moment as usize];
        if slot.as_ref().is_none_or(|s| s.format != format) {
            *slot = Some(Arc::new(Sweep::new(moment, format)));
        }
        Arc::make_mut(slot.as_mut().expect("just filled"))
    }
}

fn format(block: &GenericDataBlock<'_>, spacing: f32, moment: Moment, nyquist: f32) -> Option<Format> {
    let header = block.header();
    let gates = header.data_moment_gate_count() as usize;
    if header.data_word_size_raw() != 8 || block.encoded_values().len() < gates || gates == 0 {
        return None;
    }
    let interval = if moment == Moment::Velocity { 2.0 * nyquist * header.scale() } else { 0.0 };
    Some(Format {
        rows: if spacing < 0.75 { 720 } else { 360 },
        gates,
        first_gate_m: header.data_moment_range_km() as f32 * 1000.0,
        gate_m: header.data_moment_range_sample_interval_km() as f32 * 1000.0,
        scale: header.scale(),
        offset: header.offset(),
        interval,
    })
    .filter(|f| moment != Moment::Velocity || f.interval > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sweep() -> Sweep {
        let format = Format { rows: 720, gates: 4, first_gate_m: 2125.0, gate_m: 250.0, scale: 2.0, offset: 66.0, interval: 0.0 };
        Sweep::new(Moment::Reflectivity, format)
    }

    #[test]
    fn newer_radials_win_whatever_order_chunks_arrive_in() {
        let mut s = sweep();
        s.insert(90.1, 0.5, 200_000, &[150; 4]);
        s.insert(90.1, 0.5, 100_000, &[50; 4]);
        let bearing = 90.1;
        assert_eq!(s.sample(2380.0, bearing, true), Some((150.0 - 66.0) / 2.0));
        assert_eq!(s.newest_ms, 200_000);
    }

    #[test]
    fn a_neighbour_fills_a_gap_but_never_replaces_a_fresh_radial() {
        let mut s = sweep();
        s.insert(10.2, 0.5, 100_000, &[100; 4]);
        assert_eq!(s.sample(2380.0, 10.7, true), Some(17.0), "the empty row beside it borrows the radial");
        s.insert(10.7, 0.5, 100_040, &[120; 4]);
        assert_eq!(s.sample(2380.0, 10.7, true), Some(27.0));
        assert_eq!(s.sample(2380.0, 10.2, true), Some(17.0));
    }

    #[test]
    fn codes_below_threshold_and_out_of_range_are_not_echoes() {
        let mut s = sweep();
        s.insert(0.1, 0.5, 1_000_000, &[0, 1, 2, 3]);
        assert_eq!(s.sample(2125.0, 0.1, true), None);
        assert_eq!(s.sample(2375.0, 0.1, true), None);
        assert_eq!(s.sample(2625.0, 0.1, true), Some(-32.0));
        assert_eq!(s.sample(1500.0, 0.1, true), None);
        assert_eq!(s.sample(9000.0, 0.1, true), None);
    }

    #[test]
    fn beam_height_follows_the_four_thirds_earth() {
        // 100 km out at 0.5 degrees: r sin(e) + r^2 / (2 * 4/3 R) = 873 + 589 m.
        let h = sweep().beam_height_m(100_000.0);
        assert!((h - 1462.0).abs() < 15.0, "{h}");
    }

    #[test]
    fn passes_pair_split_cuts_and_keep_repeats_apart() {
        // The start of a real pattern: split cuts at 0.5 and 0.9, one at 1.8, then 0.5 again.
        let cuts = [(0.48, true), (0.48, true), (0.88, true), (0.88, true), (1.8, false), (0.48, true), (0.48, true)];
        let found: Vec<_> = passes(cuts.into_iter()).into_iter().map(|p| (p.tilt, p.chunks)).collect();
        assert_eq!(found, [(0.48, 2..14), (0.88, 14..26), (1.8, 26..29), (0.48, 29..41)]);
    }
}
