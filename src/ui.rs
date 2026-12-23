//! The interface over the map: the radar's name, the warnings, and one bar of controls.

use rune::tok::TextStyle;
use rune::{Anim, Color, Cursor, Cx, El, ScrollSpec, Shape, Transition, Tx, canvas, col, effect, el, row, spacer, text, text_input};

use crate::alerts::{Kind, Warning};
use crate::geo::{self, PLACES, RANGE_M, Site};
use crate::palette::Product;
use crate::{Link, State, gpu};

const TITLE: TextStyle = TextStyle::new(13.5, 600.0);
const BODY: TextStyle = TextStyle::new(13.0, 450.0);
const STRONG: TextStyle = TextStyle::new(13.0, 550.0);
const SMALL: TextStyle = TextStyle::new(11.5, 450.0).features("\"tnum\"");
const VALUE: TextStyle = TextStyle::new(15.0, 600.0).features("\"tnum\"");
const TICK: TextStyle = TextStyle::new(10.0, 500.0).features("\"tnum\"");

const MARGIN: f32 = 14.0;
pub const PANEL_W: f32 = 320.0;
const LEGEND_W: f32 = 252.0;

fn ink() -> Color {
    Color::srgb(0xf1f4f9)
}

fn soft() -> Color {
    Color::srgb(0x98a2b3)
}

fn amber() -> Color {
    Color::srgb(0xff9f45)
}

fn white(alpha: f32) -> Color {
    Color::srgb(0xffffff).alpha(alpha)
}

fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::srgb((r as u32) << 16 | (g as u32) << 8 | b as u32)
}

/// The surface every control sits on.
fn glass(content: El) -> El {
    content
        .fill(Color::srgb(0x12161d).alpha(0.78))
        .backdrop_blur(22.0)
        .border(1.0, white(0.08))
        .radius(13.0)
        .shadow(8.0, 28.0, Color::srgb(0x000000).alpha(0.38))
}

/// Keeps drags, scrolls and hovers on a surface from reaching the map under it.
fn solid(surface: El) -> El {
    surface.on_drag(|_: &mut State, _, _| {}).on_pointer_move_local(|s: &mut State, _, _| (s.pointer, s.hovered_site) = (None, None))
}

fn dot(size: f32, color: Color) -> El {
    el().size(size, size).radius(size / 2.0).fill(color)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let mut root = el().w_full().h_full().fill(Color::srgb(0x0b0e14)).child(map(s)).child(labels(s));
    root = root.child(top_bar(s, cx)).child(dock(s));
    if s.list_open {
        root = root.child(warning_panel(s));
    }
    if s.picker.is_some() {
        root = root.child(picker(s, cx));
    }
    root
}

// ---- the map

fn map(s: &State) -> El {
    let over_target = s.hovered_site.is_some();
    effect(gpu::MAP)
        .key("map")
        .label("Radar map")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .cursor(if over_target { Cursor::Pointer } else { Cursor::Default })
        .on_layout(State::on_resize)
        .on_drag(State::on_drag)
        .on_wheel(State::on_wheel)
        .on_magnify(State::on_magnify)
        .on_pointer_move_local(State::on_pointer)
        .on_hover_change(|s: &mut State, inside, _: &mut Tx| {
            if !inside {
                (s.pointer, s.hovered_site) = (None, None);
            }
        })
}

/// City names, largest first, each placed only where it clears the ones before it.
fn labels(s: &State) -> El {
    const MOST: usize = 42;
    let mut layer = el().key("labels").absolute(0.0, 0.0).w_full().h_full().inert();
    let mut taken: Vec<[f32; 4]> = Vec::with_capacity(MOST);
    let label = |at: [f32; 2], size: f32, name: &str, color: Color, key: String| {
        text(name.to_owned())
            .key(key)
            .font(TextStyle::new(size, 550.0).tracking(0.1))
            .color(color)
            .text_stroke(1.6, Color::srgb(0x0a0d12).alpha(0.72))
            .absolute(at[0].round(), at[1].round())
            .frame_motion(Anim::INSTANT)
            .transition(Transition::none())
    };
    if let Some(site) = s.hovered_site {
        let [x, y] = s.camera.project(site.at, s.size);
        let name = format!("{}  {}", site.id, site.name);
        taken.push([x, y - 10.0, x + 20.0 + name.len() as f32 * 7.0, y + 10.0]);
        layer = layer.child(label([x + 11.0, y - 8.5], 12.5, &name, white(1.0), "hovered-site".into()));
    }
    // Smaller towns earn a name as the map gets closer.
    let least = (2.6e6 / ((s.camera.zoom - 12.6) * 1.9).exp2()) as u32;
    for (i, place) in PLACES.iter().enumerate().take_while(|(_, p)| p.population >= least) {
        let [x, y] = s.camera.project(place.at, s.size);
        if x < -80.0 || y < -20.0 || x > s.size[0] + 80.0 || y > s.size[1] + 20.0 {
            continue;
        }
        let size = match place.population {
            1_000_000.. => 13.0,
            200_000.. => 12.0,
            _ => 11.0,
        };
        let half = place.name.chars().count() as f32 * size * 0.29;
        let rect = [x - half - 16.0, y - size - 5.0, x + half + 16.0, y + size + 5.0];
        if taken.iter().any(|t| rect[0] < t[2] && rect[2] > t[0] && rect[1] < t[3] && rect[3] > t[1]) {
            continue;
        }
        taken.push(rect);
        let color = if place.population >= 200_000 { white(0.92) } else { white(0.72) };
        layer = layer.child(label([x - half, y - size * 0.68], size, place.name, color, format!("place-{i}")));
        if taken.len() == MOST {
            break;
        }
    }
    layer
}

// ---- the top bar

/// Where the bar's content starts, clear of the window's own buttons.
fn lead(cx: &Cx<State>) -> f32 {
    cx.titlebar_inset().max(0.0) + MARGIN
}

fn top_bar(s: &State, cx: &mut Cx<State>) -> El {
    row()
        .key("top")
        .absolute(0.0, 0.0)
        .w_full()
        .h(52.0)
        .pl(lead(cx))
        .pr(MARGIN)
        .items_center()
        .window_drag()
        .child(site_button(s))
        .child(spacer())
        .child(warning_button(s))
}

fn site_button(s: &State) -> El {
    let (color, status) = match (s.link, s.age()) {
        (Link::Connecting, _) => (Color::srgb(0x7c8698), "Connecting".to_owned()),
        (Link::Offline, _) => (amber(), "No signal".to_owned()),
        (Link::Live, Some(age)) if s.is_live() => (Color::srgb(0x3ddc84), ago(age)),
        (Link::Live, age) => (amber(), age.map_or_else(|| "No echoes yet".to_owned(), ago)),
    };
    let button = row()
        .key("site")
        .role("button")
        .label(format!("Radar: {} {}, {status}. Change radar", s.site.id, s.site.name))
        .h(34.0)
        .px(13.0)
        .gap(9.0)
        .items_center()
        .child(dot(7.0, color))
        .child(text(s.site.name).font(TITLE).color(ink()))
        .child(text(s.site.id).font(SMALL).color(soft()))
        .child(el().w(1.0).h(13.0).fill(white(0.12)))
        .child(text(status).font(SMALL).color(soft()))
        .child(chevron())
        .hover(white(0.05))
        .press(white(0.09))
        .focusable(true)
        .on_press(|s: &mut State, tx: &mut Tx| if s.picker.is_some() { s.picker = None } else { s.open_picker(tx) });
    glass(button).radius(17.0)
}

fn chevron() -> El {
    canvas(Shape::new().stroke(vec![[1.5, 3.0], [4.5, 6.0], [7.5, 3.0]], 1.4, soft())).size(9.0, 9.0)
}

fn ago(seconds: i64) -> String {
    match seconds {
        ..60 => format!("{seconds}s ago"),
        60..5400 => format!("{} min ago", seconds / 60),
        _ => format!("{} hr ago", (seconds + 1800) / 3600),
    }
}

fn warning_button(s: &State) -> El {
    let mut button = row()
        .key("warnings")
        .role("button")
        .h(34.0)
        .px(13.0)
        .gap(11.0)
        .items_center()
        .hover(white(0.05))
        .press(white(0.09))
        .focusable(true)
        .on_press(|s: &mut State| s.list_open = !s.list_open);
    let kinds = [Kind::Tornado, Kind::Severe, Kind::FlashFlood];
    let counts = kinds.map(|kind| s.warnings.iter().filter(|w| w.kind == kind).count());
    for (kind, count) in kinds.into_iter().zip(counts).filter(|(_, n)| *n > 0) {
        button = button.child(
            row().gap(6.0).items_center().child(dot(7.0, rgb(kind.color()))).child(text(count.to_string()).font(STRONG).color(ink())),
        );
    }
    let label = match (s.warnings_link, s.warnings.is_empty()) {
        (Link::Connecting, _) => "Loading warnings",
        (Link::Offline, true) => "Warnings unavailable",
        (Link::Offline, false) => "Warnings not updating",
        (Link::Live, true) => "No warnings",
        (Link::Live, false) => "Warnings",
    };
    let color = if s.warnings_link == Link::Offline { amber() } else { soft() };
    let [tornado, severe, flood] = counts;
    let spoken = format!("{label}: {tornado} tornado, {severe} severe thunderstorm, {flood} flash flood");
    glass(button.label(spoken).child(text(label).font(BODY).color(color))).radius(17.0)
}

// ---- warnings

fn warning_panel(s: &State) -> El {
    let mut list = col().key("list").w_full().shrink().min_h(0.0).padding(6.0).gap(1.0).scroll(ScrollSpec::default());
    // Never let a lost connection read as an all-clear.
    let note = match (s.warnings_link, s.warnings.is_empty()) {
        (Link::Connecting, _) => Some(("Loading warnings", soft())),
        (Link::Offline, _) => Some(("Can\u{2019}t reach the National Weather Service. Trying again.", amber())),
        (Link::Live, true) => Some(("No active warnings", soft())),
        (Link::Live, false) => None,
    };
    if let Some((note, color)) = note {
        list = list.child(text(note).font(BODY).color(color).wrap().w_full().padding(11.0));
    }
    for warning in s.warnings.iter() {
        list = list.child(warning_row(warning, Some(&warning.key) == s.selected.as_ref()));
    }
    let panel = solid(glass(col().child(list))).key("warning-panel").w(PANEL_W).max_h(s.size[1] - 52.0 - 100.0).clip_rounded(13.0);
    el().key("warning-place").absolute((s.size[0] - PANEL_W - MARGIN).max(0.0), 52.0).frame_motion(Anim::INSTANT).child(panel)
}

fn warning_row(w: &Warning, open: bool) -> El {
    let key = w.key.clone();
    let color = rgb(w.kind.color());
    let head = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(text(w.event.clone()).font(STRONG).color(ink()).grow(1.0).truncate())
        .child(text(remaining(w)).font(SMALL).color(soft()));
    let mut body = col().grow(1.0).shrink().min_w(0.0).gap(3.0).child(head);
    let areas = text(w.areas.clone()).font(SMALL).color(soft()).w_full();
    body = body.child(if open { areas.wrap() } else { areas.truncate() });
    if open {
        if !w.tags.is_empty() {
            let mut tags = row().pt(6.0).gap(5.0).flex_wrap();
            for tag in &w.tags {
                tags = tags.child(text(tag.clone()).font(SMALL).color(color).px(7.0).py(2.5).radius(6.0).fill(color.alpha(0.13)));
            }
            body = body.child(tags);
        }
        body = body
            .child(text(w.body.clone()).font(TextStyle::new(12.0, 420.0).lh(18.0)).color(Color::srgb(0xc6cdd8)).wrap().w_full().pt(7.0))
            .child(text(w.office.clone()).font(SMALL).color(soft()).pt(6.0));
    }
    row()
        .key(format!("warning-{}", w.key))
        .role("button")
        .label(format!("{}, {}, {}", w.event, w.areas, remaining(w)))
        .w_full()
        .px(10.0)
        .py(9.0)
        .gap(10.0)
        .radius(9.0)
        .fill(white(if open { 0.06 } else { 0.0 }))
        .hover(white(0.05))
        .focusable(true)
        .on_press(move |s: &mut State| if s.selected.as_ref() == Some(&key) { s.selected = None } else { s.select(&key) })
        .child(el().w(3.0).radius(1.5).fill(color))
        .child(body)
}

fn remaining(w: &Warning) -> String {
    let minutes = (w.expires.as_second() - jiff::Timestamp::now().as_second()).div_euclid(60);
    match minutes {
        ..0 => "Expired".to_owned(),
        0 => "Expiring".to_owned(),
        1..60 => format!("{minutes} min left"),
        _ => {
            let local = w.expires.to_zoned(jiff::tz::TimeZone::system());
            let today = local.date() == jiff::Zoned::now().date();
            format!("Until {}", local.strftime(if today { "%-I:%M %p" } else { "%a %-I %p" }))
        }
    }
}

// ---- the dock

fn dock(s: &State) -> El {
    let bar = row()
        .key("dock")
        .h(58.0)
        .pl(9.0)
        .pr(9.0)
        .gap(16.0)
        .items_center()
        .child(products(s))
        .child(legend(s))
        .child(readout(s))
        .child(smooth_button(s));
    row()
        .key("dock-place")
        .absolute(0.0, (s.size[1] - 58.0 - MARGIN - 2.0).max(0.0))
        .frame_motion(Anim::INSTANT)
        .w_full()
        .justify_center()
        .child(solid(glass(bar).radius(16.0)).key("dock-surface").on_wheel(|_: &mut State, _, _| true))
}

fn products(s: &State) -> El {
    let mut group = row().key("products").role("radiogroup").label("Product").padding(3.0).radius(10.0).fill(white(0.05));
    for product in Product::ALL {
        let on = s.product == product;
        group = group.child(
            row()
                .key(product.name())
                .role("radio")
                .label(product.name())
                .checked(on)
                .h(34.0)
                .px(13.0)
                .items_center()
                .radius(7.5)
                .fill(white(if on { 0.13 } else { 0.0 }))
                .hover(white(if on { 0.0 } else { 0.04 }))
                .focusable(true)
                .on_press(move |s: &mut State| s.product = product)
                .child(text(product.name()).font(STRONG).color(if on { ink() } else { soft() })),
        );
    }
    group
}

fn legend(s: &State) -> El {
    const STEPS: usize = 84;
    let (lo, hi) = s.product.range();
    let place = |value: f32| ((value - lo) / (hi - lo)).clamp(0.0, 1.0) * LEGEND_W;
    let mut bar = row().key("bar").absolute(0.0, 12.0).w(LEGEND_W).h(8.0).clip_rounded(4.0);
    for i in 0..STEPS {
        let [r, g, b, a] = s.product.color(lo + (i as f32 + 0.5) / STEPS as f32 * (hi - lo));
        bar = bar.child(el().w(LEGEND_W / STEPS as f32).h(8.0).fill(rgb([r, g, b]).alpha(a as f32 / 255.0)));
    }
    let mut scale = el().key("legend").inert().w(LEGEND_W).h(38.0).child(bar);
    for tick in s.product.ticks() {
        scale = scale.child(
            row()
                .key(format!("tick-{tick}"))
                .absolute(place(*tick as f32) - 15.0, 24.0)
                .w(30.0)
                .justify_center()
                .child(text(tick.to_string()).font(TICK).color(soft())),
        );
    }
    if let Some(value) = probe(s).and_then(|p| p.value) {
        let marker = el().w(3.0).h(16.0).radius(1.5).fill(ink()).outline(1.5, 0.0, Color::srgb(0x0d1117));
        scale = scale.child(marker.key("marker").absolute(place(value) - 1.5, 8.0).frame_motion(Anim::INSTANT));
    }
    scale
}

/// What the radar sees under the pointer.
struct Probe {
    value: Option<f32>,
    miles: f64,
    bearing: f64,
    feet: f64,
}

fn probe(s: &State) -> Option<Probe> {
    let (metres, bearing) = geo::distance_bearing(s.site.at, s.camera.unproject(s.pointer?, s.size));
    let sweep = s.sweep().filter(|_| metres < RANGE_M)?;
    let feet = (sweep.beam_height_m(metres) + s.site.elevation_m as f64) * 3.280_84;
    Some(Probe { value: sweep.sample(metres, bearing), miles: metres / 1609.344, bearing, feet })
}

fn readout(s: &State) -> El {
    let (value, detail) = match (probe(s), s.sweep()) {
        (Some(p), _) => (
            p.value.map_or_else(|| "No echo".to_owned(), |v| format!("{v:.0} {}", s.product.unit())),
            format!("{:.0} mi {} \u{b7} {} ft", p.miles, geo::compass(p.bearing), thousands((p.feet / 100.0).round() as i64 * 100)),
        ),
        (None, Some(sweep)) => (s.product.unit().to_owned(), format!("{:.1}\u{b0} tilt", sweep.elevation_deg)),
        (None, None) => ("\u{2013}".to_owned(), "Waiting for radar".to_owned()),
    };
    col()
        .key("readout")
        .w(138.0)
        .gap(1.0)
        .child(text(value).font(VALUE).color(ink()))
        .child(text(detail).font(SMALL).color(soft()))
}

fn thousands(n: i64) -> String {
    if n >= 1000 { format!("{},{:03}", n / 1000, n % 1000) } else { n.to_string() }
}

fn smooth_button(s: &State) -> El {
    row()
        .key("smooth")
        .role("switch")
        .label("Smooth radar bins")
        .checked(s.smooth)
        .h(40.0)
        .px(13.0)
        .items_center()
        .radius(10.0)
        .fill(white(if s.smooth { 0.09 } else { 0.0 }))
        .hover(white(0.04))
        .focusable(true)
        .on_press(|s: &mut State| s.smooth = !s.smooth)
        .child(text("Smooth").font(STRONG).color(if s.smooth { ink() } else { soft() }))
}

// ---- the radar picker

fn picker(s: &State, cx: &mut Cx<State>) -> El {
    let Some(picker) = &s.picker else { return el() };
    let field = text_input(&picker.query, TextStyle::new(14.5, 450.0))
        .key("search")
        .label("Find a radar")
        .placeholder("Find a radar by city or ID", soft())
        .color(ink())
        .w_full()
        .px(14.0)
        .py(12.0)
        .on_edit(|s: &mut State| &mut s.picker.get_or_insert_with(|| crate::Picker { query: Default::default(), index: 0 }).query)
        .on_key(|s: &mut State, e, _: &mut Tx| s.on_picker_key(e));
    let mut rows = col().w_full().padding(6.0).gap(1.0);
    let found = s.matches();
    if found.is_empty() {
        rows = rows.child(text("No radar by that name").font(BODY).color(soft()).px(10.0).py(9.0));
    }
    for (i, site) in found.into_iter().enumerate() {
        rows = rows.child(site_row(s, site, i == picker.index));
    }
    let panel = glass(col().w(PANEL_W).child(field).child(el().w_full().h(1.0).fill(white(0.07))).child(rows))
        .key("picker")
        .clip_rounded(13.0);
    el().key("picker-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(|s: &mut State| s.picker = None)
        .child(panel.absolute(lead(cx), 52.0).on_press(|_: &mut State| {}))
}

fn site_row(s: &State, site: &'static Site, highlighted: bool) -> El {
    let miles = geo::distance_bearing(s.camera.center, site.at).0 / 1609.344;
    row()
        .key(format!("site-{}", site.id))
        .role("option")
        .label(format!("{} {}", site.id, site.name))
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(white(if highlighted { 0.08 } else { 0.0 }))
        .hover(white(0.05))
        .on_press(move |s: &mut State| s.open_site(site))
        .child(text(site.name).font(STRONG).color(ink()))
        .child(text(site.id).font(SMALL).color(soft()))
        .child(spacer())
        .child(text(format!("{} mi", thousands(miles.round() as i64))).font(SMALL).color(soft()))
}

// ---- states for headless snapshots

type Scene = (&'static str, fn(&mut State));

pub const SCENES: &[Scene] = &[
    ("velocity", |s| s.product = Product::Velocity),
    ("raw", |s| s.smooth = false),
    ("warnings", |s| s.list_open = true),
    ("picker", |s| s.picker = Some(crate::Picker { query: Default::default(), index: 0 })),
];

