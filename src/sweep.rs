//! The lowest-tilt sweep of one product, assembled radial by radial from Level II chunks.

use nexrad_data::volume::{File, Record};
use nexrad_decode::messages::digital_radar_data::{self, GenericDataBlock};
use nexrad_decode::messages::{Message, MessageContents};

use crate::geo::EARTH_M;
use crate::net::Result;
use crate::palette::Product;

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
}

#[derive(Clone, Debug)]
pub struct Sweep {
    pub product: Product,
    pub format: Format,
    pub elevation_deg: f32,
    /// One byte per gate, `rows * gates`; row `i` is centred on azimuth `(i + 0.5) * 360 / rows`.
    pub codes: Vec<u8>,
    /// When each row was scanned, in Unix milliseconds; 0 before its first radial.
    row_ms: Vec<i64>,
    /// When the newest radial was scanned.
    pub newest_ms: i64,
}

/// How much older a row must be before the radial beside it stands in for it. Radials drift a
/// little off the half-degree grid, so some rows never get one of their own.
const STALE_MS: i64 = 20_000;

impl Sweep {
    fn new(product: Product, format: Format) -> Self {
        Self {
            product,
            format,
            elevation_deg: 0.5,
            codes: vec![0; format.rows * format.gates],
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
            let at = row * self.format.gates;
            self.codes[at..at + self.format.gates].copy_from_slice(codes);
        }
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
        let (r, tilt) = (self.slant_m(ground_m), (self.elevation_deg as f64).to_radians());
        (r * r + BEAM_EARTH_M * BEAM_EARTH_M + 2.0 * r * BEAM_EARTH_M * tilt.sin()).sqrt() - BEAM_EARTH_M
    }

    /// The value in display units at a ground distance and bearing, if there is an echo there.
    pub fn sample(&self, ground_m: f64, bearing: f64) -> Option<f32> {
        let f = &self.format;
        let gate = ((self.slant_m(ground_m) - f.first_gate_m as f64) / f.gate_m as f64).round();
        if gate < 0.0 || gate >= f.gates as f64 {
            return None;
        }
        let row = (bearing / 360.0 * f.rows as f64) as usize % f.rows;
        let code = self.codes[row * f.gates + gate as usize];
        (code > 1).then(|| self.product.display((code as f32 - f.offset) / f.scale))
    }
}

/// Collects one site's lowest-tilt sweeps. Chunks may arrive in any order.
#[derive(Default)]
pub struct Builder {
    sweeps: [Option<Sweep>; 2],
    /// Cut numbers of the lowest tilt, from the volume's coverage pattern.
    cuts: Vec<u8>,
}

impl Builder {
    pub fn sweeps(&self) -> [Option<Sweep>; 2] {
        self.sweeps.clone()
    }

    /// Reads the coverage pattern from a volume's first chunk, then its radials.
    pub fn start(&mut self, chunk: Vec<u8>) -> Result<()> {
        for record in File::new(chunk).records()? {
            self.record(&record)?;
        }
        Ok(())
    }

    pub fn chunk(&mut self, chunk: &[u8]) -> Result<()> {
        self.record(&Record::from_slice(chunk))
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
                let angles: Vec<f32> = pattern.elevations().iter().map(|e| e.elevation_angle_degrees()).collect();
                let lowest = angles.iter().copied().fold(f32::INFINITY, f32::min);
                self.cuts = (1..).zip(&angles).filter(|(_, a)| **a < lowest + 0.05).map(|(n, _)| n).collect();
            }
            MessageContents::DigitalRadarData(radial) => self.radial(radial),
            _ => {}
        }
    }

    fn radial(&mut self, radial: &digital_radar_data::Message<'_>) {
        let header = radial.header();
        let lowest = match self.cuts.as_slice() {
            // The volume's first chunk is missing: every coverage pattern's next tilt is above this.
            [] => header.elevation_angle_degrees() < 0.7,
            cuts => cuts.contains(&header.elevation_number()),
        };
        if !lowest {
            return;
        }
        // The lowest tilt is scanned twice. The surveillance cut carries reflectivity to full
        // range; the Doppler cut that follows carries velocity and a shorter reflectivity.
        let (product, block) = match (radial.velocity_data_block(), radial.reflectivity_data_block()) {
            (Some(velocity), _) => (Product::Velocity, velocity),
            (None, Some(reflectivity)) => (Product::Reflectivity, reflectivity),
            (None, None) => return,
        };
        let Some(time) = header.date_time() else { return };
        self.insert(
            product,
            block.inner(),
            header.azimuth_resolution_spacing_degrees(),
            header.azimuth_angle_degrees(),
            header.elevation_angle_degrees(),
            time.timestamp_millis(),
        );
    }

    fn insert(&mut self, product: Product, block: &GenericDataBlock<'_>, spacing: f32, azimuth: f32, elevation: f32, ms: i64) {
        let (header, codes) = (block.header(), block.encoded_values());
        let gates = header.data_moment_gate_count() as usize;
        if header.data_word_size_raw() != 8 || codes.len() < gates || gates == 0 {
            return;
        }
        let format = Format {
            rows: if spacing < 0.75 { 720 } else { 360 },
            gates,
            first_gate_m: header.data_moment_range_km() as f32 * 1000.0,
            gate_m: header.data_moment_range_sample_interval_km() as f32 * 1000.0,
            scale: header.scale(),
            offset: header.offset(),
        };
        let slot = &mut self.sweeps[product as usize];
        match slot {
            Some(sweep) if sweep.format == format => {}
            Some(sweep) if sweep.newest_ms > ms => return,
            _ => *slot = Some(Sweep::new(product, format)),
        }
        slot.as_mut().expect("just filled").insert(azimuth, elevation, ms, &codes[..gates]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sweep() -> Sweep {
        let format = Format { rows: 720, gates: 4, first_gate_m: 2125.0, gate_m: 250.0, scale: 2.0, offset: 66.0 };
        Sweep::new(Product::Reflectivity, format)
    }

    #[test]
    fn newer_radials_win_whatever_order_chunks_arrive_in() {
        let mut s = sweep();
        s.insert(90.1, 0.5, 200_000, &[150; 4]);
        s.insert(90.1, 0.5, 100_000, &[50; 4]);
        let bearing = 90.1;
        assert_eq!(s.sample(2380.0, bearing), Some((150.0 - 66.0) / 2.0));
        assert_eq!(s.newest_ms, 200_000);
    }

    #[test]
    fn a_neighbour_fills_a_gap_but_never_replaces_a_fresh_radial() {
        let mut s = sweep();
        s.insert(10.2, 0.5, 100_000, &[100; 4]);
        assert_eq!(s.sample(2380.0, 10.7), Some(17.0), "the empty row beside it borrows the radial");
        s.insert(10.7, 0.5, 100_040, &[120; 4]);
        assert_eq!(s.sample(2380.0, 10.7), Some(27.0));
        assert_eq!(s.sample(2380.0, 10.2), Some(17.0));
    }

    #[test]
    fn codes_below_threshold_and_out_of_range_are_not_echoes() {
        let mut s = sweep();
        s.insert(0.1, 0.5, 1_000_000, &[0, 1, 2, 3]);
        assert_eq!(s.sample(2125.0, 0.1), None);
        assert_eq!(s.sample(2375.0, 0.1), None);
        assert_eq!(s.sample(2625.0, 0.1), Some(-32.0));
        assert_eq!(s.sample(1500.0, 0.1), None);
        assert_eq!(s.sample(9000.0, 0.1), None);
    }

    #[test]
    fn beam_height_follows_the_four_thirds_earth() {
        // 100 km out at 0.5 degrees: r sin(e) + r^2 / (2 * 4/3 R) = 873 + 589 m.
        let h = sweep().beam_height_m(100_000.0);
        assert!((h - 1462.0).abs() < 15.0, "{h}");
    }
}
