//! Doppler: live NEXRAD radar and National Weather Service warnings.
//!
//! Two threads follow the radar and warning feeds and hand results to [`State`]; `ui` lays out the
//! interface over the map, which `gpu` draws from the same state.

mod alerts;
mod feed;
mod geo;
mod gpu;
mod net;
mod palette;
mod sweep;
mod ui;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use rune::{App, AppHandle, AppSpec, ColorScheme, Drag, Key, KeyEvent, MagnifyEvent, Phase, PointerEvent, TextEdit, Titlebar, Tx, WheelEvent};

use alerts::Warning;
use geo::{Camera, Flight, SITES, Site};
use palette::Product;
use sweep::Sweep;

const FADE_SECONDS: f64 = 0.35;
/// A sweep older than this is no longer live: volumes finish within about 10 minutes.
const STALE_SECONDS: i64 = 12 * 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Live,
    Offline,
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
    sweeps: [Option<Arc<Sweep>>; 2],
    /// When this site's first echoes landed, for their fade in.
    shown_at: Option<f64>,

    pub warnings: Arc<Vec<Warning>>,
    pub warnings_link: Link,
    pub selected: Option<String>,
    pub list_open: bool,
    pub picker: Option<Picker>,

    follow: Option<Sender<&'static Site>>,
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
            sweeps: [None, None],
            shown_at: None,
            warnings: Arc::default(),
            warnings_link: Link::Connecting,
            selected: None,
            list_open: false,
            picker: None,
            follow: None,
        }
    }

    pub fn sweep(&self) -> Option<&Arc<Sweep>> {
        self.sweeps[self.product as usize].as_ref()
    }

    pub fn radar_opacity(&self) -> f32 {
        if rune::is_headless() {
            return 1.0;
        }
        let t = self.shown_at.map_or(0.0, |at| ((self.now - at) / FADE_SECONDS).clamp(0.0, 1.0)) as f32;
        t * (2.0 - t)
    }

    /// Seconds since the radar scanned the newest radial shown.
    pub fn age(&self) -> Option<i64> {
        let newest = self.sweep()?.newest_ms;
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
        self.sweeps = [None, None];
        self.shown_at = None;
        self.link = Link::Connecting;
        if let Some(follow) = &self.follow {
            follow.send(site).ok();
        }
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
        let fading = self.shown_at.is_some_and(|at| now - at <= FADE_SECONDS + 0.05);
        if moving {
            tx.instant();
        }
        if moving || fading {
            tx.wake_after(Duration::ZERO);
        } else {
            tx.wake_at(now.floor() + 1.0);
        }
        moving || fading || ticked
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
            feed::Update::Sweeps(sweeps) => {
                if sweeps.iter().any(Option::is_some) {
                    self.link = Link::Live;
                    self.shown_at.get_or_insert(self.now);
                }
                self.sweeps = sweeps;
            }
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
    let follow = feed::start(move |site, update| radar.update(move |s, _| s.hear_radar(site, update)));
    let warnings = app.clone();
    alerts::start(move |list| warnings.update(move |s, _| s.hear_warnings(list)));
    app.update(move |s, _| {
        follow.send(s.site).ok();
        s.follow = Some(follow);
    });
}

fn main() {
    let spec = AppSpec {
        min_size: Some((900.0, 560.0)),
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
            !s.warnings.is_empty() && s.sweeps.iter().all(|s| s.as_ref().is_some_and(|s| s.complete()))
        });
    start_feeds(app.handle());
    app.run();
}
