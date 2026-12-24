//! Web Mercator, the camera, and the embedded radar sites and places.

use std::f64::consts::{PI, TAU};
use std::sync::LazyLock;

pub const EARTH_M: f64 = 6_371_000.0;
/// Longest range a Level II surveillance sweep reaches.
pub const RANGE_M: f64 = 460_000.0;

/// A Web Mercator point: 0..1 across the world, y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// The basemap stores offsets from this point (98°W 39°N), which keeps `f32` near a metre.
pub static ORIGIN: LazyLock<Point> = LazyLock::new(|| Point::from_lat_lon(39.0, -98.0));

impl Point {
    pub fn from_lat_lon(lat: f64, lon: f64) -> Self {
        Self { x: (lon + 180.0) / 360.0, y: 0.5 - lat.to_radians().tan().asinh() / TAU }
    }

    pub fn lat(self) -> f64 {
        ((0.5 - self.y) * TAU).sinh().atan().to_degrees()
    }

    pub fn lon(self) -> f64 {
        self.x * 360.0 - 180.0
    }

    /// Offset from [`ORIGIN`], as the GPU's vertices are stored.
    pub fn local(self) -> [f32; 2] {
        [(self.x - ORIGIN.x) as f32, (self.y - ORIGIN.y) as f32]
    }

    /// Mercator units per metre on the ground here.
    pub fn per_metre(self) -> f64 {
        1.0 / (TAU * EARTH_M * self.lat().to_radians().cos())
    }
}

/// Great-circle distance in metres and bearing in degrees from `a` to `b`.
pub fn distance_bearing(a: Point, b: Point) -> (f64, f64) {
    let (la, lb) = (a.lat().to_radians(), b.lat().to_radians());
    let dlon = (b.lon() - a.lon()).to_radians();
    let east = lb.cos() * dlon.sin();
    let north = la.cos() * lb.sin() - la.sin() * lb.cos() * dlon.cos();
    let up = la.sin() * lb.sin() + la.cos() * lb.cos() * dlon.cos();
    (east.hypot(north).atan2(up) * EARTH_M, east.atan2(north).to_degrees().rem_euclid(360.0))
}

/// Where a great circle from `a` comes to after `metres`, setting out at `bearing` degrees.
pub fn destination(a: Point, metres: f64, bearing: f64) -> Point {
    let (lat, arc, bearing) = (a.lat().to_radians(), metres / EARTH_M, bearing.to_radians());
    let to = (lat.sin() * arc.cos() + lat.cos() * arc.sin() * bearing.cos()).asin();
    let east = (bearing.sin() * arc.sin() * lat.cos()).atan2(arc.cos() - lat.sin() * to.sin());
    Point::from_lat_lon(to.to_degrees(), a.lon() + east.to_degrees())
}

pub fn compass(bearing: f64) -> &'static str {
    const NAMES: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    NAMES[(bearing / 45.0).round() as usize % 8]
}

/// What the window shows: a centre and a zoom, where the world is `2^zoom` points wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub center: Point,
    pub zoom: f64,
}

pub const MIN_ZOOM: f64 = 11.4;
pub const MAX_ZOOM: f64 = 20.5;

impl Camera {
    /// Points per Mercator unit.
    pub fn scale(self) -> f64 {
        self.zoom.exp2()
    }

    pub fn project(self, p: Point, size: [f32; 2]) -> [f32; 2] {
        let s = self.scale();
        [
            ((p.x - self.center.x) * s) as f32 + size[0] / 2.0,
            ((p.y - self.center.y) * s) as f32 + size[1] / 2.0,
        ]
    }

    pub fn unproject(self, at: [f32; 2], size: [f32; 2]) -> Point {
        let s = self.scale();
        Point {
            x: self.center.x + (at[0] - size[0] / 2.0) as f64 / s,
            y: self.center.y + (at[1] - size[1] / 2.0) as f64 / s,
        }
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let s = self.scale();
        self.center.x -= dx as f64 / s;
        self.center.y -= dy as f64 / s;
        self.clamp();
    }

    /// Zooms by `delta` doublings, keeping the ground under `at` still.
    pub fn zoom_about(&mut self, delta: f64, at: [f32; 2], size: [f32; 2]) {
        let anchor = self.unproject(at, size);
        self.zoom = (self.zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
        let moved = self.unproject(at, size);
        self.center.x += anchor.x - moved.x;
        self.center.y += anchor.y - moved.y;
        self.clamp();
    }

    fn clamp(&mut self) {
        self.center.x = self.center.x.clamp(0.0, 0.36);
        self.center.y = self.center.y.clamp(0.2, 0.49);
    }

    /// The camera that fits a circle of `radius_m` around `center`.
    pub fn around(center: Point, radius_m: f64, size: [f32; 2]) -> Self {
        let across = 2.0 * radius_m * center.per_metre();
        let zoom = (size[0].min(size[1]).max(1.0) as f64 / across).log2();
        Self { center, zoom: zoom.clamp(MIN_ZOOM, MAX_ZOOM) }
    }
}

/// The camera that fits the lower 48 states between the top bar and the dock.
pub fn country(size: [f32; 2]) -> Camera {
    const TOP: f32 = 56.0;
    const BOTTOM: f32 = 96.0;
    let (nw, se) = (Point::from_lat_lon(49.8, -125.5), Point::from_lat_lon(24.2, -66.0));
    let (w, h) = (size[0].max(1.0) as f64, (size[1] - TOP - BOTTOM).max(1.0) as f64);
    let zoom = (w / (se.x - nw.x)).min(h / (se.y - nw.y)).log2().clamp(MIN_ZOOM, MAX_ZOOM);
    let mut camera = Camera { center: Point { x: (nw.x + se.x) / 2.0, y: (nw.y + se.y) / 2.0 }, zoom };
    camera.pan(0.0, (TOP - BOTTOM) / 2.0);
    camera
}

/// A camera move with an ease in and out, arcing out for long trips.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    pub from: Camera,
    pub to: Camera,
    pub start: f64,
    pub seconds: f64,
}

impl Flight {
    pub fn new(from: Camera, to: Camera, start: f64) -> Self {
        let screens = (to.center.x - from.center.x).hypot(to.center.y - from.center.y) * from.scale().min(to.scale()) / 1000.0;
        Self { from, to, start, seconds: 0.45 + (screens.min(4.0) + (to.zoom - from.zoom).abs().min(4.0)) * 0.09 }
    }

    /// The camera at `now`, and whether the flight has landed.
    pub fn at(&self, now: f64) -> (Camera, bool) {
        let t = ((now - self.start) / self.seconds).clamp(0.0, 1.0);
        if t >= 1.0 {
            return (self.to, true);
        }
        let k = t * t * t * (t * (6.0 * t - 15.0) + 10.0);
        let mix = |a: f64, b: f64| a + (b - a) * k;
        let travel = (self.to.center.x - self.from.center.x).hypot(self.to.center.y - self.from.center.y);
        let screens = travel * self.from.scale().min(self.to.scale()) / 1000.0;
        let arc = (screens.max(1.0).log2() * 0.7).min(2.5) * (PI * k).sin();
        let zoom = (mix(self.from.zoom, self.to.zoom) - arc).max(MIN_ZOOM);
        (Camera { center: Point { x: mix(self.from.center.x, self.to.center.x), y: mix(self.from.center.y, self.to.center.y) }, zoom }, false)
    }
}

#[derive(Debug)]
pub struct Site {
    pub id: &'static str,
    pub name: &'static str,
    pub at: Point,
    pub elevation_m: f32,
}

pub static SITES: LazyLock<Vec<Site>> = LazyLock::new(|| {
    include_str!("../assets/sites.tsv")
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (id, name) = (f.next()?, f.next()?);
            let at = Point::from_lat_lon(f.next()?.parse().ok()?, f.next()?.parse().ok()?);
            Some(Site { id, name, at, elevation_m: f.next()?.parse().ok()? })
        })
        .collect()
});

pub fn site(id: &str) -> Option<&'static Site> {
    SITES.iter().find(|s| s.id == id)
}

pub fn nearest_site(p: Point) -> &'static Site {
    SITES.iter().min_by(|a, b| distance_bearing(a.at, p).0.total_cmp(&distance_bearing(b.at, p).0)).expect("sites are embedded")
}

pub struct Place {
    pub name: &'static str,
    pub at: Point,
    pub population: u32,
}

/// Towns and cities, largest first.
pub static PLACES: LazyLock<Vec<Place>> = LazyLock::new(|| {
    include_str!("../assets/places.tsv")
        .lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let name = f.next()?;
            let at = Point::from_lat_lon(f.next()?.parse().ok()?, f.next()?.parse().ok()?);
            Some(Place { name, at, population: f.next()?.parse().ok()? })
        })
        .collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_and_bearing_match_a_known_pair() {
        // KTLX to KFWS: 307 km by the haversine formula worked separately, a little west of south.
        let (d, b) = distance_bearing(site("KTLX").unwrap().at, site("KFWS").unwrap().at);
        assert!((d - 307_000.0).abs() < 2_000.0, "{d}");
        assert_eq!(compass(b), "S");
        assert!(b > 180.0, "{b}");
    }

    #[test]
    fn a_destination_is_as_far_and_in_the_direction_asked() {
        let from = site("KTLX").unwrap().at;
        for (metres, bearing) in [(500.0, 12.0), (307_000.0, 190.0), (2_400_000.0, 71.0)] {
            let (d, b) = distance_bearing(from, destination(from, metres, bearing));
            assert!((d - metres).abs() < 0.5 && (b - bearing).abs() < 1e-3, "{d} {b}");
        }
    }

    #[test]
    fn zooming_keeps_the_ground_under_the_pointer() {
        let size = [1200.0, 700.0];
        let mut camera = Camera::around(site("KTLX").unwrap().at, 200_000.0, size);
        let at = [930.0, 120.0];
        let before = camera.unproject(at, size);
        camera.zoom_about(1.7, at, size);
        let after = camera.unproject(at, size);
        assert!((before.x - after.x).abs() < 1e-12 && (before.y - after.y).abs() < 1e-12);
    }
}
