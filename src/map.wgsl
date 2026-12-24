// The map: land, radar, then lines and dots. Every pass shares `view`, in the slot's pixels.

struct View {
    // The camera's centre: an offset from the vertices' origin, or from the radar site.
    center: vec2<f32>,
    // Pixels per Mercator unit.
    scale: f32,
    // 1 when the target blends sRGB-encoded colours.
    encoded: f32,
    slot: vec4<f32>,
    target_size: vec2<f32>,
    a: vec2<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
    d: vec4<f32>,
    e: vec4<f32>,
    // The range ring's colour.
    ink: vec4<f32>,
}
var<immediate> view: View;

const TAU = 6.283185307;
const EARTH = 6371000.0;
const BEAM_EARTH = 8494666.667;

fn clip(px: vec2<f32>) -> vec4<f32> {
    let at = px / view.target_size * 2.0 - 1.0;
    return vec4<f32>(at.x, -at.y, 0.0, 1.0);
}

fn place(p: vec2<f32>) -> vec2<f32> {
    return (p - view.center) * view.scale + view.slot.xy + view.slot.zw * 0.5;
}

fn output(c: vec4<f32>) -> vec4<f32> {
    let low = c.rgb / 12.92;
    let high = pow((c.rgb + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(select(high, low, c.rgb <= vec3<f32>(0.04045)), c.rgb, view.encoded > 0.5), c.a);
}

// ---- filled shapes: b is the colour

@vertex
fn fill_vs(@location(0) p: vec2<f32>) -> @builtin(position) vec4<f32> {
    return clip(place(p));
}

@fragment
fn fill_fs() -> @location(0) vec4<f32> {
    return output(view.b);
}

// ---- lines and dots: a segment per instance; a.x is the width, a.y is 1 for round ends

struct Line {
    @builtin(position) position: vec4<f32>,
    @location(0) along: vec2<f32>,
    @location(1) @interpolate(flat) length: f32,
}

@vertex
fn line_vs(@builtin(vertex_index) i: u32, @location(0) s: vec4<f32>) -> Line {
    let a = place(s.xy);
    let b = place(s.zw);
    let length = distance(a, b);
    let dir = select(vec2<f32>(1.0, 0.0), (b - a) / max(length, 1e-6), length > 1e-6);
    let reach = view.a.x * 0.5 + 1.0;
    let ends = select(0.0, reach, view.a.y > 0.5);
    let corner = vec2<f32>(select(-ends, length + ends, (i & 1u) == 1u), select(-reach, reach, (i >> 1u) == 1u));
    return Line(clip(a + dir * corner.x + vec2<f32>(-dir.y, dir.x) * corner.y), corner, length);
}

@fragment
fn line_fs(in: Line) -> @location(0) vec4<f32> {
    let past = max(max(-in.along.x, in.along.x - in.length), 0.0);
    let away = length(vec2<f32>(past, in.along.y));
    let cover = clamp(view.a.x * 0.5 + 0.5 - away, 0.0, 1.0);
    return output(vec4<f32>(view.b.rgb, view.b.a * cover));
}

// ---- radar
// a: opacity, smooth. b: sin(lat), cos(lat), exp(mercator latitude), tilt in radians.
// c: rows, gates, first gate and gate length in metres. d.x: metres per pixel. d.y: range ring.
// d.z: codes per velocity fold, 0 to leave them wrapped. d.w: 1 for velocity.
// e: colour steps per code, the step at code 0, then the storm motion in steps, east and north.

@group(0) @binding(0) var codes: texture_2d<u32>;
@group(0) @binding(1) var colors: texture_2d<f32>;
@group(0) @binding(2) var folds: texture_2d<i32>;

const RANGE_FOLDED = vec4<f32>(0.184, 0.132, 0.28, 0.51);

fn radar_corner(i: u32) -> vec4<f32> {
    return clip(view.slot.xy + view.slot.zw * vec2<f32>(f32(i & 1u), f32(i >> 1u)));
}

@vertex
fn radar_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return radar_corner(i);
}

// Distance along the ground in metres and bearing in turns, exact on the sphere and written with
// differences so 32-bit floats keep their precision near the site.
fn polar(px: vec2<f32>) -> vec2<f32> {
    let m = view.center + (px - view.slot.xy - view.slot.zw * 0.5) / view.scale;
    let lon = m.x * TAU;
    let y = -m.y * TAU;
    let grow = y * (1.0 + y / 2.0 * (1.0 + y / 3.0 * (1.0 + y / 4.0 * (1.0 + y / 5.0))));
    let t = view.b.z;
    let lat = 2.0 * atan(t * grow / (1.0 + t * t * (1.0 + grow)));
    let cos_lat = view.b.y * cos(lat) - view.b.x * sin(lat);
    let half_lon = sin(lon * 0.5);
    let east = cos_lat * sin(lon);
    let north = sin(lat) + 2.0 * view.b.x * cos_lat * half_lon * half_lon;
    return vec2<f32>(asin(min(length(vec2<f32>(east, north)), 1.0)) * EARTH, fract(atan2(east, north) / TAU + 1.0));
}

// A gate's raw code, then the code with its folds undone, which may lie outside 0..255.
fn gate_at(row: i32, gate: i32) -> vec2<f32> {
    let rows = i32(view.c.x);
    if gate < 0 || gate >= i32(view.c.y) { return vec2<f32>(0.0); }
    let at = vec2<i32>(gate, (row + rows) % rows);
    let code = f32(textureLoad(codes, at, 0).r);
    if view.d.z == 0.0 { return vec2<f32>(code); }
    return vec2<f32>(code, code + f32(textureLoad(folds, at, 0).r) * view.d.z);
}

// The colour of an unfolded code at a bearing in turns, premultiplied.
fn color_of(code: f32, bearing: f32) -> vec4<f32> {
    let storm = view.e.z * sin(bearing * TAU) + view.e.w * cos(bearing * TAU);
    let step = clamp(code * view.e.x + view.e.y - storm, 0.0, 255.0);
    let low = i32(floor(step));
    let c = mix(textureLoad(colors, vec2<i32>(low, 0), 0), textureLoad(colors, vec2<i32>(min(low + 1, 255), 0), 0), fract(step));
    return vec4<f32>(c.rgb * c.a, c.a);
}

// The colour at a place in the grid, counted from the first bin's centre, premultiplied.
fn blend(row: f32, gate: f32, bearing: f32) -> vec4<f32> {
    let nearest = gate_at(i32(round(row)), i32(round(gate)));
    // Codes 0 and 1 are flags, below threshold and range folded, not values.
    if nearest.x == 1.0 { return RANGE_FOLDED * view.d.w; }
    if view.a.y < 0.5 {
        if nearest.x == 0.0 { return vec4<f32>(0.0); }
        return color_of(nearest.y, bearing);
    }

    let r = floor(row);
    let g = floor(gate);
    let f = vec2<f32>(gate - g, row - r);
    var sum = 0.0;
    var weight = 0.0;
    var echoes = 0.0;
    for (var i = 0; i < 4; i++) {
        let at = vec2<i32>(i & 1, i >> 1);
        let code = gate_at(i32(r) + at.y, i32(g) + at.x);
        let w = mix(1.0 - f.x, f.x, f32(at.x)) * mix(1.0 - f.y, f.y, f32(at.y));
        if code.x < 2.0 { continue; }
        echoes += w;
        // Far-apart codes are a real edge, such as a velocity couplet: blending across one would
        // invent the values between.
        if nearest.x < 2.0 || abs(code.y - nearest.y) < 40.0 {
            sum += code.y * w;
            weight += w;
        }
    }
    if weight < 0.001 { return vec4<f32>(0.0); }
    return color_of(sum / weight, bearing) * smoothstep(0.3, 0.7, echoes);
}

fn echo(px: vec2<f32>) -> vec4<f32> {
    let p = polar(px);
    let arc = p.x / BEAM_EARTH;
    let slant = BEAM_EARTH * sin(arc) / cos(view.b.w + arc);
    return blend(p.y * view.c.x - 0.5, (slant - view.c.z) / view.c.w, p.y);
}

@fragment
fn radar_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let range = polar(at.xy).x;
    let per_px = view.d.x;
    if range > view.d.y + 2.0 * per_px { discard; }
    var c: vec4<f32>;
    if per_px > view.c.w * 1.5 {
        c = (echo(at.xy + vec2<f32>(-0.375, -0.125)) + echo(at.xy + vec2<f32>(0.125, -0.375))
            + echo(at.xy + vec2<f32>(0.375, 0.125)) + echo(at.xy + vec2<f32>(-0.125, 0.375))) * 0.25;
    } else {
        c = echo(at.xy);
    }
    c *= view.a.x;
    let ring = 0.13 * clamp(1.0 - abs(range - view.d.y) / per_px, 0.0, 1.0);
    c = c * (1.0 - ring) + vec4<f32>(view.ink.rgb, 1.0) * ring;
    if c.a < 0.002 { discard; }
    return output(vec4<f32>(c.rgb / c.a, c.a));
}

// ---- the national picture: the radar pass with a latitude-longitude grid
// a, c.xy, d.zw, e: as for a radar. b: the vertices' origin, then the grid's north-west corner, as
// longitude and latitude in degrees. c.z: a cell in degrees. d.x: cells per pixel.

fn national(px: vec2<f32>) -> vec4<f32> {
    let m = view.center + (px - view.slot.xy - view.slot.zw * 0.5) / view.scale;
    let y = asinh(tan(radians(view.b.y))) - m.y * TAU;
    let lon = view.b.x + m.x * 360.0;
    let lat = degrees(atan(sinh(y)));
    let row = (view.b.w - lat) / view.c.z - 0.5;
    let col = (lon - view.b.z) / view.c.z - 0.5;
    if row < 0.0 || col < 0.0 || row > view.c.x - 1.0 || col > view.c.y - 1.0 { return vec4<f32>(0.0); }
    return blend(row, col, 0.0);
}

@vertex
fn national_vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return radar_corner(i);
}

@fragment
fn national_fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    var c: vec4<f32>;
    if view.d.x > 0.7 {
        c = (national(at.xy + vec2<f32>(-0.375, -0.125)) + national(at.xy + vec2<f32>(0.125, -0.375))
            + national(at.xy + vec2<f32>(0.375, 0.125)) + national(at.xy + vec2<f32>(-0.125, 0.375))) * 0.25;
    } else {
        c = national(at.xy);
    }
    c *= view.a.x;
    if c.a < 0.002 { discard; }
    return output(vec4<f32>(c.rgb / c.a, c.a));
}
