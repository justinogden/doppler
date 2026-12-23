//! Doppler: live NEXRAD radar and National Weather Service warnings.
//!
//! Two threads follow the radar and warning feeds and hand results to [`State`]; `ui` lays out the
//! interface over the map, which `gpu` draws from the same state.

mod alerts;
mod dealias;
mod feed;
mod geo;
mod gpu;
mod location;
mod net;
mod palette;
mod sweep;
mod ui;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rune::{App, AppHandle, AppSpec, ColorScheme, Drag, Key, KeyEvent, MagnifyEvent, Phase, PointerEvent, TextEdit, Titlebar, Tx, WheelEvent};

use alerts::Warning;
use geo::{Camera, Flight, Point, SITES, Site};
use location::Locator;
use palette::{Moment, Product};
use sweep::{Scan, ScanId, Sweep, same_tilt};

const FADE_SECONDS: f64 = 0.35;
/// A sweep older than this is no longer live: volumes finish within about 10 minutes.
const STALE_SECONDS: i64 = 12 * 60;
const LOOP_FRAME_SECONDS: f64 = 0.16;
/// How long a loop rests on the newest scan before starting over.
const LOOP_REST_SECONDS: f64 = 1.1;
const LOWEST_TILT: f32 = 0.5;
const NOTICE_SECONDS: f64 = 7.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Live,
    Offline,
}

/// The past hour's scans at the tilt in view.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum History {
    Loading,
    Complete,
    Failed,
}

/// What storm-relative velocity takes off, in metres per second east and north.
#[derive(Clone, Copy)]
pub enum Motion {
    /// The storm's own, from a warning.
    Storm([f32; 2]),
    /// The wind the radar measures at storm height, which storms roughly follow.
    Wind([f32; 2]),
}

/// The radar search, open over the map.
pub struct Picker {
    pub query: TextEdit,
    pub index: usize,
}

pub struct State {
    /// The window clock, in seconds.
    now: f64,
    pub size: [f32; 2],
    pub camera: Camera,
    flight: Option<Flight>,
    /// Where a mouse-wheel zoom is heading: doublings left, and the point it holds still.
    zooming: Option<(f64, [f32; 2])>,
    /// Points per second the map keeps drifting after a throw.
    drift: Option<[f32; 2]>,
    drag: Option<DragTrack>,
    pub pointer: Option<[f32; 2]>,

    pub site: &'static Site,
    pub hovered_site: Option<&'static Site>,
    pub link: Link,
    pub product: Product,
    pub smooth: bool,
    /// Velocities show with their folds undone.
    pub unfold: bool,
    /// Oldest first: the past hour at the tilt in view, and the newest scan at every other.
    scans: Vec<Scan>,
    pub tilts: Vec<f32>,
    pub tilt: f32,
    pub history: History,
    /// The past scan on show; `None` follows the newest.
    at: Option<ScanId>,
    /// When a playing loop moves on.
    next_frame: Option<f64>,
    /// When this site's first echoes landed, for their fade in.
    shown_at: Option<f64>,

    pub warnings: Arc<Vec<Warning>>,
    pub warnings_link: Link,
    pub selected: Option<String>,
    pub list_open: bool,
    pub picker: Option<Picker>,

    pub here: Option<Point>,
    pub locating: bool,
    /// Something to tell the user, and when to stop.
    notice: Option<(&'static str, f64)>,

    feed: Option<feed::Feed>,
    locator: Option<Locator>,
}

struct DragTrack {
    last: [f32; 2],
    at: f64,
    velocity: [f32; 2],
}

impl State {
    fn new() -> Self {
        let site = saved_site().unwrap_or_else(|| geo::site("KTLX").expect("KTLX is embedded"));
        Self {
            now: 0.0,
            size: [0.0; 2],
            camera: Camera { center: site.at, zoom: 15.0 },
            flight: None,
            zooming: None,
            drift: None,
            drag: None,
            pointer: None,
            site,
            hovered_site: None,
            link: Link::Connecting,
            product: Product::Reflectivity,
            smooth: true,
            unfold: true,
            scans: Vec::new(),
            tilts: Vec::new(),
            tilt: LOWEST_TILT,
            history: History::Loading,
            at: None,
            next_frame: None,
            shown_at: None,
            warnings: Arc::default(),
            warnings_link: Link::Connecting,
            selected: None,
            list_open: false,
            picker: None,
            here: None,
            locating: false,
            notice: None,
            feed: None,
            locator: None,
        }
    }

    pub fn sweep(&self) -> Option<&Arc<Sweep>> {
        self.scan()?.sweeps[self.product.moment() as usize].as_ref()
    }

    // ---- time and tilt

    /// The scans a loop plays, oldest first.
    pub fn frames(&self) -> impl DoubleEndedIterator<Item = &Scan> {
        let moment = self.product.moment() as usize;
        self.scans.iter().filter(move |s| same_tilt(s.tilt, self.tilt) && s.sweeps[moment].is_some())
    }

    /// The scan on show.
    pub fn scan(&self) -> Option<&Scan> {
        self.at.and_then(|at| self.frames().find(|s| s.id >= at)).or_else(|| self.frames().next_back())
    }

    /// The newest scan is on show, and will keep being.
    pub fn at_newest(&self) -> bool {
        self.at.is_none()
    }

    pub fn is_playing(&self) -> bool {
        self.next_frame.is_some()
    }

    pub fn toggle_play(&mut self, tx: &mut Tx) {
        self.next_frame = if self.is_playing() { None } else { Some(self.now) };
        tx.request_poll();
    }

    /// Shows the loop's `index`th scan. The last one goes back to following the newest.
    pub fn show_frame(&mut self, index: usize) {
        let at = self.frames().nth(index).map(|s| s.id);
        self.at = at.filter(|_| index + 1 < self.frames().count());
    }

    pub fn frame_index(&self) -> usize {
        let shown = self.scan().map(|s| s.id);
        self.frames().position(|s| Some(s.id) == shown).unwrap_or(0)
    }

    /// Pauses on the scan nearest a point along the timeline, from 0 an hour back to 1 now.
    pub fn scrub(&mut self, along: f32) {
        self.next_frame = None;
        let away = |s: &Scan| (self.along(s) - along).abs();
        let nearest = self.frames().enumerate().min_by(|a, b| away(a.1).total_cmp(&away(b.1))).map(|(i, _)| i);
        self.show_frame(nearest.unwrap_or(0));
    }

    /// Where a scan sits on the timeline.
    pub fn along(&self, scan: &Scan) -> f32 {
        let newest = self.frames().next_back().map_or(0, |s| s.start_ms);
        1.0 - (newest - scan.start_ms) as f32 / (feed::HISTORY_SECONDS * 1000) as f32
    }

    pub fn show_newest(&mut self) {
        (self.at, self.next_frame) = (None, None);
    }

    /// Pauses, then moves by whole scans.
    pub fn step(&mut self, by: i32) {
        self.next_frame = None;
        let last = self.frames().count().saturating_sub(1);
        self.show_frame(self.frame_index().saturating_add_signed(by as isize).min(last));
    }

    fn advance(&mut self) {
        let (index, count) = (self.frame_index(), self.frames().count());
        let next = if index + 1 >= count { 0 } else { index + 1 };
        self.show_frame(next);
        let rest = if next + 1 >= count { LOOP_REST_SECONDS } else { LOOP_FRAME_SECONDS };
        self.next_frame = Some(self.now + rest);
    }

    pub fn tilt_index(&self) -> Option<usize> {
        self.tilts.iter().position(|&t| same_tilt(t, self.tilt))
    }

    pub fn step_tilt(&mut self, by: i32) {
        let Some(index) = self.tilt_index() else { return };
        let to = index.saturating_add_signed(by as isize).min(self.tilts.len() - 1);
        if to != index {
            self.set_tilt(self.tilts[to]);
        }
    }

    fn set_tilt(&mut self, tilt: f32) {
        self.tilt = tilt;
        self.prune();
        self.ask();
    }

    fn ask(&mut self) {
        self.history = History::Loading;
        if let Some(feed) = &self.feed {
            feed.ask(feed::Ask { site: self.site, tilt: self.tilt });
        }
    }

    /// Drops scans older than the loop, and past ones at tilts out of view.
    fn prune(&mut self) {
        let Some(newest) = self.scans.iter().map(|s| s.start_ms).max() else { return };
        let mut newer: Vec<f32> = Vec::new();
        let tilt = self.tilt;
        for i in (0..self.scans.len()).rev() {
            let s = &self.scans[i];
            let latest = !newer.iter().any(|&t| same_tilt(t, s.tilt));
            newer.push(s.tilt);
            if s.start_ms < newest - feed::HISTORY_SECONDS * 1000 || !(latest || same_tilt(s.tilt, tilt)) {
                self.scans.remove(i);
            }
        }
    }

    // ---- storm motion

    /// How storms here are moving: as the selected warning says, else the nearest one, else with
    /// the wind.
    pub fn storm_motion(&self) -> Option<Motion> {
        const NEAR_M: f64 = 230_000.0;
        let away = |w: &Warning| geo::distance_bearing(self.site.at, w.center()).0;
        let near = || {
            let moving = self.warnings.iter().filter_map(|w| Some((away(w), w.motion?)));
            moving.filter(|(m, _)| *m < NEAR_M).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, motion)| motion)
        };
        let wind = || {
            let winds = self.scans.iter().filter_map(|s| s.sweeps[Moment::Velocity as usize].as_ref()?.wind);
            winds.max_by(|a, b| a.gates.total_cmp(&b.gates)).map(|w| Motion::Wind([w.east, w.north]))
        };
        self.selected_warning().filter(|w| away(w) < NEAR_M).and_then(|w| w.motion).or_else(near).map(Motion::Storm).or_else(wind)
    }

    /// The motion taken off the velocities on show.
    pub fn motion_removed(&self) -> [f32; 2] {
        match self.storm_motion().filter(|_| self.product == Product::StormRelative) {
            Some(Motion::Storm(v) | Motion::Wind(v)) => v,
            None => [0.0; 2],
        }
    }

    // ---- where the user is

    pub fn locate(&mut self) {
        if self.here.is_some() {
            self.go_here();
        } else if let Some(locator) = &self.locator {
            self.locating = true;
            locator.request();
        }
    }

    fn hear_location(&mut self, found: Result<Point, &'static str>) {
        if !std::mem::take(&mut self.locating) {
            return;
        }
        match found {
            Ok(here) => {
                self.here = Some(here);
                self.go_here();
            }
            Err(why) => self.notice = Some((why, self.now + NOTICE_SECONDS)),
        }
    }

    fn go_here(&mut self) {
        let Some(here) = self.here else { return };
        let site = geo::nearest_site(here);
        if geo::distance_bearing(site.at, here).0 > geo::RANGE_M {
            self.notice = Some(("No radar here covers your location", self.now + NOTICE_SECONDS));
            return;
        }
        (self.picker, self.selected) = (None, None);
        self.follow(site);
        self.fly(Camera::around(here, 90_000.0, self.size));
    }

    pub fn notice(&self) -> Option<&'static str> {
        self.notice.map(|n| n.0)
    }

    pub fn radar_opacity(&self) -> f32 {
        if rune::is_headless() {
            return 1.0;
        }
        let t = self.shown_at.map_or(0.0, |at| ((self.now - at) / FADE_SECONDS).clamp(0.0, 1.0)) as f32;
        t * (2.0 - t)
    }

    /// Seconds since the radar scanned the newest radial at this tilt.
    pub fn age(&self) -> Option<i64> {
        let newest = self.frames().next_back()?.sweeps[self.product.moment() as usize].as_ref()?.newest_ms;
        Some(((jiff::Timestamp::now().as_millisecond() - newest) / 1000).max(0))
    }

    pub fn is_live(&self) -> bool {
        self.link == Link::Live && self.age().is_some_and(|age| age < STALE_SECONDS)
    }

    pub fn selected_warning(&self) -> Option<&Warning> {
        self.warnings.iter().find(|w| Some(&w.key) == self.selected.as_ref())
    }

    /// Radars for the picker: matches for the query, else the ones nearest the view.
    pub fn matches(&self) -> Vec<&'static Site> {
        const SHOWN: usize = 7;
        let query = self.picker.as_ref().map(|p| p.query.text.trim().to_lowercase()).unwrap_or_default();
        let from = self.camera.center;
        let rank = |s: &Site| {
            let (id, name) = (s.id.to_lowercase(), s.name.to_lowercase());
            if id == query || id.get(1..) == Some(&query) {
                Some(0)
            } else if name.starts_with(&query) {
                Some(1)
            } else if id.contains(&query) || name.contains(&query) {
                Some(2)
            } else {
                None
            }
        };
        let mut found: Vec<(i32, f64, &Site)> =
            SITES.iter().filter_map(|s| Some((rank(s)?, geo::distance_bearing(from, s.at).0, s))).collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        found.into_iter().take(SHOWN).map(|f| f.2).collect()
    }

    fn fly(&mut self, to: Camera) {
        self.zooming = None;
        self.drift = None;
        self.flight = Some(Flight::new(self.camera, to, self.now));
    }

    fn home(&self) -> Camera {
        Camera::around(self.site.at, 190_000.0, self.size)
    }

    fn follow(&mut self, site: &'static Site) {
        if std::ptr::eq(site, self.site) {
            return;
        }
        self.site = site;
        (self.scans, self.tilts, self.tilt) = (Vec::new(), Vec::new(), LOWEST_TILT);
        (self.at, self.next_frame) = (None, None);
        self.shown_at = None;
        self.link = Link::Connecting;
        self.ask();
        save_site(site);
    }

    pub fn open_site(&mut self, site: &'static Site) {
        self.picker = None;
        self.follow(site);
        let home = self.home();
        self.fly(home);
    }

    pub fn select(&mut self, key: &str) {
        let Some(warning) = self.warnings.iter().find(|w| w.key == key) else { return };
        let center = warning.center();
        let across = (warning.max.x - warning.min.x).max(warning.max.y - warning.min.y);
        let radius = (across / center.per_metre()).max(70_000.0);
        self.selected = Some(key.into());
        self.list_open = true;
        // Watch it from a radar that sees it well.
        if geo::distance_bearing(self.site.at, center).0 > 150_000.0 {
            self.follow(geo::nearest_site(center));
        }
        let mut to = Camera::around(center, radius, self.size);
        // Centre it in the part of the map the list leaves clear.
        to.pan(-ui::PANEL_W / 2.0, 0.0);
        self.fly(to);
    }

    pub fn open_picker(&mut self, tx: &mut Tx) {
        self.picker = Some(Picker { query: TextEdit::default(), index: 0 });
        tx.focus_when_shown("search", false);
    }

    fn site_at(&self, at: [f32; 2]) -> Option<&'static Site> {
        let away = |s: &Site| {
            let p = self.camera.project(s.at, self.size);
            (p[0] - at[0]).hypot(p[1] - at[1])
        };
        SITES.iter().filter(|s| away(s) < 10.0).min_by(|a, b| away(a).total_cmp(&away(b)))
    }

    fn click(&mut self, at: [f32; 2], clicks: u32) {
        let ground = self.camera.unproject(at, self.size);
        if clicks == 2 {
            let mut to = self.camera;
            to.zoom_about(1.0, at, self.size);
            self.fly(to);
        } else if let Some(site) = self.site_at(at) {
            self.open_site(site);
        } else if let Some(key) = self.warnings.iter().find(|w| w.contains(ground)).map(|w| w.key.clone()) {
            // Already in view: show its details without moving the map.
            self.selected = Some(key);
            self.list_open = true;
        } else {
            self.selected = None;
        }
    }

    // ---- map input

    pub fn on_drag(&mut self, d: &mut Drag, tx: &mut Tx) {
        tx.instant();
        let at = [d.x, d.y];
        match d.phase {
            Phase::Down => {
                (self.flight, self.zooming, self.drift) = (None, None, None);
                self.drag = Some(DragTrack { last: at, at: tx.clock(), velocity: [0.0; 2] });
            }
            Phase::Move => {
                let Some(track) = &mut self.drag else { return };
                let (moved, dt) = ([at[0] - track.last[0], at[1] - track.last[1]], (tx.clock() - track.at) as f32);
                if dt > 0.0 {
                    let blend = 1.0 - (-dt / 0.04).exp();
                    for (velocity, moved) in track.velocity.iter_mut().zip(moved) {
                        *velocity += (moved / dt - *velocity) * blend;
                    }
                }
                (track.last, track.at) = (at, tx.clock());
                self.camera.pan(moved[0], moved[1]);
                self.pointer = Some(at);
            }
            Phase::Up => {
                let Some(track) = self.drag.take() else { return };
                if d.dx.hypot(d.dy) < 4.0 {
                    self.click(at, d.clicks);
                } else if tx.clock() - track.at < 0.05 && track.velocity[0].hypot(track.velocity[1]) > 60.0 {
                    self.drift = Some(track.velocity);
                }
            }
        }
        tx.request_poll();
    }

    /// Two fingers on a trackpad pan, as in Maps. A mouse wheel, or a scroll with ⌘ held, zooms.
    pub fn on_wheel(&mut self, e: WheelEvent, tx: &mut Tx) -> bool {
        tx.instant();
        (self.flight, self.drift) = (None, None);
        let at = [e.x, e.y];
        if e.precise && !e.mods.cmd {
            self.camera.pan(e.dx, e.dy);
        } else if e.precise {
            self.camera.zoom_about(e.dy as f64 / 160.0, at, self.size);
        } else {
            let left = self.zooming.map_or(0.0, |z| z.0);
            self.zooming = Some(((left + e.dy as f64 / 110.0).clamp(-3.0, 3.0), at));
            tx.request_poll();
        }
        true
    }

    pub fn on_magnify(&mut self, e: MagnifyEvent, tx: &mut Tx) -> bool {
        tx.instant();
        (self.flight, self.drift, self.zooming) = (None, None, None);
        self.camera.zoom_about((1.0 + e.delta as f64).max(0.2).log2(), [e.x, e.y], self.size);
        true
    }

    pub fn on_pointer(&mut self, e: PointerEvent, tx: &mut Tx) {
        tx.instant();
        self.pointer = Some([e.x, e.y]);
        self.hovered_site = self.site_at([e.x, e.y]);
    }

    pub fn on_resize(&mut self, [_, _, w, h]: [f32; 4]) {
        let first = self.size[0] == 0.0;
        self.size = [w, h];
        if first {
            self.camera = self.home();
        }
    }

    // ---- frames and keys

    fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        let dt = (now - self.now).clamp(0.0, 0.05);
        // Ages and expiry times count along while nothing else moves.
        let ticked = now.floor() != self.now.floor();
        self.now = now;
        let mut moving = false;
        if let Some(flight) = self.flight {
            let (camera, landed) = flight.at(now);
            self.camera = camera;
            self.flight = (!landed).then_some(flight);
            moving = true;
        }
        if let Some((left, at)) = self.zooming {
            let step = if left.abs() < 0.002 { left } else { left * (1.0 - (-dt / 0.07).exp()) };
            self.camera.zoom_about(step, at, self.size);
            self.zooming = (left != step).then_some((left - step, at));
            moving = true;
        }
        if let Some(v) = self.drift {
            self.camera.pan(v[0] * dt as f32, v[1] * dt as f32);
            let keep = (-dt / 0.28).exp() as f32;
            let v = v.map(|v| v * keep);
            self.drift = (v[0].hypot(v[1]) > 8.0).then_some(v);
            moving = true;
        }
        let turned = self.next_frame.is_some_and(|at| now >= at);
        if turned {
            self.advance();
            tx.instant();
        }
        self.notice = self.notice.filter(|n| now < n.1);
        let fading = self.shown_at.is_some_and(|at| now - at <= FADE_SECONDS + 0.05);
        if moving {
            tx.instant();
        }
        if moving || fading {
            tx.wake_after(Duration::ZERO);
        } else {
            tx.wake_at(self.next_frame.unwrap_or(f64::INFINITY).min(now.floor() + 1.0));
        }
        moving || fading || ticked || turned
    }

    fn on_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if e.is_command('k') {
            self.open_picker(tx);
            return true;
        }
        if e.mods.cmd || e.mods.ctrl {
            return false;
        }
        let middle = [self.size[0] / 2.0, self.size[1] / 2.0];
        match &e.key {
            Key::Text(t) => match t.as_str() {
                "1" => self.product = Product::Reflectivity,
                "2" => self.product = Product::Velocity,
                "3" => self.product = Product::StormRelative,
                "4" => self.product = Product::Correlation,
                " " => self.toggle_play(tx),
                "d" => self.unfold = !self.unfold,
                "l" => self.locate(),
                "s" => self.smooth = !self.smooth,
                "w" => self.list_open = !self.list_open,
                "0" => {
                    let home = self.home();
                    self.fly(home);
                }
                "=" | "+" => self.zooming = Some((self.zooming.map_or(0.0, |z| z.0) + 0.7, middle)),
                "-" => self.zooming = Some((self.zooming.map_or(0.0, |z| z.0) - 0.7, middle)),
                _ => return false,
            },
            Key::Left => self.step(-1),
            Key::Right => self.step(1),
            Key::Up => self.step_tilt(1),
            Key::Down => self.step_tilt(-1),
            Key::Escape if self.picker.is_some() => self.picker = None,
            Key::Escape if self.selected.is_some() => self.selected = None,
            Key::Escape if self.list_open => self.list_open = false,
            _ => return false,
        }
        true
    }

    pub fn on_picker_key(&mut self, e: &KeyEvent) -> bool {
        let found = self.matches();
        let Some(picker) = &mut self.picker else { return false };
        match e.key {
            Key::Down => picker.index = (picker.index + 1).min(found.len().saturating_sub(1)),
            Key::Up => picker.index = picker.index.saturating_sub(1),
            Key::Escape => self.picker = None,
            Key::Enter => {
                if let Some(site) = found.get(picker.index).or(found.first()) {
                    self.open_site(site);
                }
            }
            _ => {
                picker.index = 0;
                return false;
            }
        }
        true
    }

    // ---- feeds

    fn hear_radar(&mut self, site: &'static Site, update: feed::Update) {
        if !std::ptr::eq(site, self.site) {
            return;
        }
        match update {
            feed::Update::Scans(scans) => {
                for scan in scans {
                    match self.scans.binary_search_by_key(&scan.id, |s| s.id) {
                        Ok(i) => self.scans[i] = scan,
                        Err(i) => self.scans.insert(i, scan),
                    }
                }
                self.prune();
                self.link = Link::Live;
                if self.sweep().is_some() {
                    self.shown_at.get_or_insert(self.now);
                }
            }
            feed::Update::Tilts(tilts) => {
                let nearest = tilts.iter().copied().min_by(|a, b| (a - self.tilt).abs().total_cmp(&(b - self.tilt).abs()));
                self.tilts = tilts;
                // Some radars start lower, and a radar can change its pattern.
                if let Some(nearest) = nearest.filter(|&t| !same_tilt(t, self.tilt)) {
                    self.set_tilt(nearest);
                }
            }
            feed::Update::HistoryDone(tilt) if same_tilt(tilt, self.tilt) => self.history = History::Complete,
            feed::Update::HistoryDone(_) => {}
            feed::Update::HistoryFailed => self.history = History::Failed,
            feed::Update::Offline => self.link = Link::Offline,
        }
    }

    fn hear_warnings(&mut self, warnings: Option<Vec<Warning>>) {
        self.warnings_link = if warnings.is_some() { Link::Live } else { Link::Offline };
        if let Some(warnings) = warnings.filter(|w| *w != *self.warnings) {
            self.warnings = Arc::new(warnings);
            if self.selected_warning().is_none() {
                self.selected = None;
            }
        }
    }
}

fn site_file() -> Option<PathBuf> {
    Some(rune::dirs::AppDirs::new("doppler")?.data().join("site"))
}

fn saved_site() -> Option<&'static Site> {
    geo::site(std::fs::read_to_string(site_file()?).ok()?.trim())
}

/// Remembers the radar for the next launch. Losing it costs only a trip back to the default.
fn save_site(site: &Site) {
    if let Some(file) = site_file() {
        file.parent().map(std::fs::create_dir_all);
        std::fs::write(file, site.id).ok();
    }
}

fn start_feeds(app: AppHandle<State>) {
    let radar = app.clone();
    let feed = feed::start(move |site, update| radar.update(move |s, _| s.hear_radar(site, update)));
    let warnings = app.clone();
    alerts::start(move |list| warnings.update(move |s, _| s.hear_warnings(list)));
    let located = app.clone();
    app.update(move |s, _| {
        s.locator = Some(Locator::new(move |found| located.update(move |s, _| s.hear_location(found))));
        s.feed = Some(feed);
        s.ask();
    });
}

fn main() {
    let spec = AppSpec {
        min_size: Some((920.0, 560.0)),
        poll: Some(State::poll),
        on_key: Some(State::on_key),
        scenes: ui::SCENES,
        ..AppSpec::new("Doppler", (1280.0, 820.0), State::new, ui::view)
    };
    let app = App::new(spec)
        .titlebar(Titlebar::new(52.0).traffic_lights(20.0, 19.0))
        .color_scheme(ColorScheme::Dark)
        .standard_menus()
        .compositor(gpu::Map::default())
        .settle_ready(Duration::from_secs(20), |s: &State| {
            s.warnings_link == Link::Live && s.scan().is_some_and(|s| s.sweeps.iter().all(|s| s.as_ref().is_some_and(|s| s.complete())))
        });
    start_feeds(app.handle());
    app.run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use sweep::Format;

    fn scan(minute: i64, tilt: f32) -> Scan {
        let format = Format { rows: 360, gates: 1, first_gate_m: 0.0, gate_m: 250.0, scale: 2.0, offset: 66.0, interval: 0.0 };
        let sweep = Some(Arc::new(Sweep::new(Moment::Reflectivity, format)));
        Scan { id: (minute as u64, 0), tilt, start_ms: minute * 60_000, sweeps: [sweep, None, None] }
    }

    fn hear(s: &mut State, scans: Vec<Scan>) {
        s.hear_radar(s.site, feed::Update::Scans(scans));
    }

    fn minutes(s: &State) -> Vec<u64> {
        s.frames().map(|s| s.id.0).collect()
    }

    #[test]
    fn a_loop_keeps_an_hour_in_order_at_the_tilt_in_view() {
        let mut s = State::new();
        hear(&mut s, vec![scan(100, 0.5), scan(101, 1.8)]);
        hear(&mut s, vec![scan(90, 0.48), scan(91, 1.8), scan(39, 0.5), scan(45, 0.5)]);
        assert_eq!(minutes(&s), [45, 90, 100], "39 is over an hour before the newest scan");
        s.tilt = 1.8;
        assert_eq!(minutes(&s), [101], "other tilts keep only their newest scan");
    }

    #[test]
    fn new_scans_move_the_view_only_while_it_follows_the_newest() {
        let mut s = State::new();
        hear(&mut s, vec![scan(80, 0.5), scan(90, 0.5), scan(100, 0.5)]);
        let shown = |s: &State| s.scan().unwrap().id.0;
        hear(&mut s, vec![scan(110, 0.5)]);
        assert_eq!(shown(&s), 110);
        s.step(-2);
        assert_eq!(shown(&s), 90);
        hear(&mut s, vec![scan(120, 0.5)]);
        assert_eq!(shown(&s), 90);
        // Once the scan on show is over an hour old, the oldest one left takes its place.
        hear(&mut s, vec![scan(155, 0.5)]);
        assert_eq!(shown(&s), 100);
        s.step(9);
        assert!(s.at_newest() && shown(&s) == 155);
    }
}
