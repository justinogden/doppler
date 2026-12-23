//! The national picture: NOAA's MRMS mosaic of every radar's lowest tilt, every two minutes.
//!
//! Each file is a gzipped GRIB2 message holding one 16-bit greyscale PNG of a latitude-longitude
//! grid. The newest is kept at full detail, and the past hour at half, one for each few minutes.

use std::io::{BufReader, Read};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use crate::feed::{HISTORY_SECONDS, parallel, tags};
use crate::geo::Point;
use crate::net::{Client, Result};

const BUCKET: &str = "https://noaa-mrms-pds.s3.amazonaws.com";
const PRODUCT: &str = "MergedBaseReflectivityQC_00.50";
const POLL: Duration = Duration::from_secs(15);
/// How long pictures are kept after the view leaves them.
const LINGER: Duration = Duration::from_secs(5 * 60);
/// A loop keeps one picture from each of these.
const SLOT_MS: i64 = 4 * 60 * 1000;
const WORKERS: usize = 3;

pub const WEST: f64 = -130.0;
pub const NORTH: f64 = 55.0;
const COLS: usize = 7000;
const ROWS: usize = 3500;
const CELL_DEG: f64 = 0.01;

/// Codes are half-decibels, as in a radar's own reflectivity. 0 is no echo.
pub const SCALE: f32 = 2.0;
pub const OFFSET: f32 = 66.0;

pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub cell_deg: f64,
    pub codes: Vec<u8>,
}

#[derive(Clone)]
pub struct Mosaic {
    /// When it was made, in Unix milliseconds.
    pub ms: i64,
    pub half: Arc<Grid>,
    /// Only the newest has this.
    pub full: Option<Arc<Grid>>,
}

pub enum Update {
    /// Every picture held, oldest first, and whether the past hour is all there.
    Pictures(Vec<Mosaic>, bool),
    Offline,
}

/// The mosaic covers the lower 48 states and their surroundings.
pub fn covers(p: Point) -> bool {
    (WEST..WEST + COLS as f64 * CELL_DEG).contains(&p.lon()) && (NORTH - ROWS as f64 * CELL_DEG..NORTH).contains(&p.lat())
}

impl Grid {
    /// The reflectivity at a point, if there is an echo there.
    pub fn sample(&self, p: Point) -> Option<f32> {
        let (col, row) = ((p.lon() - WEST) / self.cell_deg, (NORTH - p.lat()) / self.cell_deg);
        if col < 0.0 || row < 0.0 || col >= self.cols as f64 || row >= self.rows as f64 {
            return None;
        }
        let code = self.codes[row as usize * self.cols + col as usize];
        (code > 1).then(|| (code as f32 - OFFSET) / SCALE)
    }

    /// Averages the echoes in each two-by-two block that is at least half echo.
    fn halved(&self) -> Self {
        let (cols, rows) = (self.cols / 2, self.rows / 2);
        let mut codes = Vec::with_capacity(cols * rows);
        for pair in self.codes.chunks_exact(self.cols * 2) {
            let (upper, lower) = pair.split_at(self.cols);
            codes.extend(upper.as_chunks::<2>().0.iter().zip(lower.as_chunks::<2>().0).map(|(a, b)| {
                let block = [a[0], a[1], b[0], b[1]];
                let echoes = block.iter().filter(|c| **c > 1).count() as u32;
                let sum: u32 = block.iter().map(|&c| c as u32).sum();
                if echoes < 2 { 0 } else { ((sum + echoes / 2) / echoes) as u8 }
            }));
        }
        Self { cols, rows, cell_deg: self.cell_deg * 2.0, codes }
    }
}

/// Starts the thread. Tell it when the national view is on show, and when it isn't.
pub fn start(publish: impl Fn(Update) + Send + 'static) -> Sender<bool> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("mosaic".into()).spawn(move || run(&rx, publish)).expect("spawn the mosaic thread");
    tx
}

fn run(shown: &Receiver<bool>, publish: impl Fn(Update)) {
    let client = Client::new();
    let mut held: Vec<Mosaic> = Vec::new();
    let mut on = false;
    loop {
        if on && let Err(error) = refresh(&client, &mut held, shown, &mut on, &publish) {
            eprintln!("mosaic: {error}");
            publish(Update::Offline);
        }
        match shown.recv_timeout(if on { POLL } else { LINGER }) {
            Ok(next) => on = shown.try_iter().last().unwrap_or(next),
            Err(RecvTimeoutError::Timeout) if !on && !held.is_empty() => {
                held.clear();
                publish(Update::Pictures(Vec::new(), false));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Fetches what the past hour lacks, the newest picture first, until the view leaves.
fn refresh(client: &Client, held: &mut Vec<Mosaic>, shown: &Receiver<bool>, on: &mut bool, publish: &impl Fn(Update)) -> Result<()> {
    let since = jiff::Timestamp::now().as_millisecond() - HISTORY_SECONDS * 1000;
    let after = jiff::Timestamp::from_millisecond(since)?.strftime("%Y%m%d/MRMS_").to_string();
    let after = format!("CONUS/{PRODUCT}/{after}{PRODUCT}_{}", jiff::Timestamp::from_millisecond(since)?.strftime("%Y%m%d-%H%M%S"));
    let listing = client.text(&format!("{BUCKET}/?list-type=2&prefix=CONUS/{PRODUCT}/&start-after={after}"))?;
    let keys: Vec<(i64, String)> = tags(&listing, "Key").filter_map(|k| Some((time_of(k)?, k.to_owned()))).collect();
    let times: Vec<i64> = keys.iter().map(|k| k.0).collect();
    let newest = *times.last().ok_or("no recent national picture")?;
    let keep = kept(&times);
    held.retain(|m| keep.contains(&m.ms));

    let missing: Vec<&(i64, String)> = keys.iter().rev().filter(|k| keep.contains(&k.0) && held.iter().all(|m| m.ms != k.0)).collect();
    // The newest goes alone, so that it shows at once.
    let (first, rest) = missing.split_at(missing.first().is_some_and(|k| k.0 == newest) as usize);
    for batch in first.chunks(1).chain(rest.chunks(WORKERS)) {
        let fetch = |&&(ms, ref key): &&(i64, String)| {
            let full = decode(&client.bytes(&format!("{BUCKET}/{key}"))?)?;
            Ok(Mosaic { ms, half: Arc::new(full.halved()), full: (ms == newest).then(|| Arc::new(full)) })
        };
        let pictures: Result<Vec<Mosaic>> = parallel(batch, fetch).into_iter().collect();
        held.extend(pictures?);
        held.sort_by_key(|m| m.ms);
        for m in held.iter_mut().filter(|m| m.ms != newest) {
            m.full = None;
        }
        publish(Update::Pictures(held.clone(), false));
        if let Some(next) = shown.try_iter().last() {
            *on = next;
        }
        if !*on {
            return Ok(());
        }
    }
    publish(Update::Pictures(held.clone(), true));
    Ok(())
}

/// The newest time, and the first in each slot. Slots follow the clock, so a new picture never
/// changes which past ones are wanted.
fn kept(times: &[i64]) -> Vec<i64> {
    let mut kept: Vec<i64> = Vec::new();
    for &t in times {
        if kept.last().is_none_or(|k| k / SLOT_MS != t / SLOT_MS) {
            kept.push(t);
        }
    }
    kept.extend(times.last().filter(|t| kept.last() != Some(t)));
    kept
}

/// The time in `…_20261223-222201.grib2.gz`, in Unix milliseconds.
fn time_of(key: &str) -> Option<i64> {
    let time = key.strip_suffix(".grib2.gz")?.rsplit('_').next()?;
    let time = jiff::civil::DateTime::strptime("%Y%m%d-%H%M%S", time).ok()?;
    Some(time.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_millisecond())
}

/// Reads the one PNG-packed grid in a gzipped GRIB2 file.
fn decode(gz: &[u8]) -> Result<Grid> {
    let mut grib = Vec::new();
    flate2::read::GzDecoder::new(gz).read_to_end(&mut grib)?;
    let packed = packed(&grib).ok_or("not a GRIB2 grid this can read")?;
    let mut png = png::Decoder::new(BufReader::new(std::io::Cursor::new(packed.png))).read_info()?;
    let info = png.info();
    if (info.width as usize, info.height as usize) != (COLS, ROWS) || info.bit_depth != png::BitDepth::Sixteen || info.color_type != png::ColorType::Grayscale {
        return Err("the national grid changed shape".into());
    }
    let table: Vec<u8> = (0..=u16::MAX).map(|raw| code((packed.reference + raw as f32 * packed.binary) * packed.decimal)).collect();
    let mut codes = Vec::with_capacity(COLS * ROWS);
    while let Some(row) = png.next_row()? {
        codes.extend(row.data().as_chunks::<2>().0.iter().map(|&b| table[u16::from_be_bytes(b) as usize]));
    }
    Ok(Grid { cols: COLS, rows: ROWS, cell_deg: CELL_DEG, codes })
}

/// A reflectivity as a code. The mosaic marks no echo with -99 and no coverage with -999.
fn code(dbz: f32) -> u8 {
    if dbz < -32.0 { 0 } else { (dbz * SCALE + OFFSET).round().clamp(2.0, 255.0) as u8 }
}

/// A value is `(reference + raw * binary) * decimal`.
struct Packed<'a> {
    reference: f32,
    binary: f32,
    decimal: f32,
    png: &'a [u8],
}

/// Walks the sections after GRIB2's 16-byte start: a length, a number, then the content.
fn packed(grib: &[u8]) -> Option<Packed<'_>> {
    const PNG_PACKING: [u8; 2] = [0, 41];
    // GRIB2 marks a negative number with its top bit.
    let signed = |b: &[u8]| {
        let raw = i16::from_be_bytes([b[0] & 0x7f, b[1]]) as i32;
        if b[0] & 0x80 == 0 { raw } else { -raw }
    };
    let (mut rest, mut scales) = (grib.strip_prefix(b"GRIB")?.get(12..)?, None);
    loop {
        let length = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let section = rest.get(..length)?;
        match section.get(4)? {
            5 => {
                // Some encoders number PNG packing 40010.
                let template: [u8; 2] = section.get(9..11)?.try_into().ok()?;
                if template != PNG_PACKING && template != 40010u16.to_be_bytes() {
                    return None;
                }
                let reference = f32::from_be_bytes(section.get(11..15)?.try_into().ok()?);
                scales = Some((reference, 2f32.powi(signed(section.get(15..17)?)), 10f32.powi(-signed(section.get(17..19)?))));
            }
            7 => return scales.map(|(reference, binary, decimal)| Packed { reference, binary, decimal, png: &section[5..] }),
            _ => {}
        }
        rest = &rest[length..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_picture_leaves_the_past_ones_kept_alone() {
        let minute = |m: i64| m * 60_000;
        let times: Vec<i64> = [1, 3, 5, 7, 9].map(minute).into();
        assert_eq!(kept(&times), [1, 5, 9].map(minute));
        assert_eq!(kept(&[times, vec![minute(11)]].concat()), [1, 5, 9, 11].map(minute), "the newest is always kept");
        assert!(kept(&[]).is_empty());
    }

    #[test]
    fn halving_averages_echoes_and_drops_specks() {
        let grid = Grid { cols: 4, rows: 2, cell_deg: 0.01, codes: vec![100, 0, 90, 0, 110, 0, 0, 0] };
        assert_eq!(grid.halved().codes, [105, 0]);
    }

    #[test]
    fn a_point_reads_the_cell_it_lies_in() {
        let mut grid = Grid { cols: 4, rows: 3, cell_deg: 0.01, codes: vec![0; 12] };
        grid.codes[4 + 2] = code(40.0);
        assert_eq!(grid.sample(Point::from_lat_lon(54.985, -129.975)), Some(40.0));
        assert_eq!(grid.sample(Point::from_lat_lon(54.975, -129.975)), None);
        assert_eq!(grid.sample(Point::from_lat_lon(54.985, -130.005)), None);
        assert_eq!((code(-99.0), code(-999.0)), (0, 0));
    }

    #[test]
    fn times_come_from_file_names() {
        let key = "CONUS/MergedBaseReflectivityQC_00.50/20261223/MRMS_MergedBaseReflectivityQC_00.50_20261223-222201.grib2.gz";
        let expected: jiff::Timestamp = "2026-12-23T22:22:01Z".parse().unwrap();
        assert_eq!(time_of(key), Some(expected.as_millisecond()));
    }
}
