//! Draws the map at its slot in Rune's scene: land, the radar sweep, borders and warnings.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable, cast_slice};
use rune::compose::{Compositor, DeviceKey, Frame};
use rune_gpu::util::DeviceExt;
use rune_gpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor, BindGroupLayoutEntry, BindingResource,
    BindingType, BlendState, Buffer, BufferUsages, ColorTargetState, ColorWrites, Device, Extent3d, Features, FragmentState, IndexFormat,
    PipelineLayoutDescriptor, PrimitiveState, PrimitiveTopology, Queue, RenderPass, RenderPipeline, RenderPipelineDescriptor, ShaderModule,
    ShaderModuleDescriptor, ShaderSource, ShaderStages, TexelCopyBufferLayout, TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType, TextureUsages,
    TextureView, TextureViewDimension, VertexAttribute, VertexBufferLayout, VertexFormat, VertexState, VertexStepMode,
};

use crate::State;
use crate::alerts::Warning;
use crate::geo::{Camera, EARTH_M, ORIGIN, Point, RANGE_M, SITES, destination, distance_bearing};
use crate::mosaic::{self, Grid, Mosaic};
use crate::palette::{Moment, Product};
use crate::sweep::Sweep;
use crate::theme::Theme;

/// The effect slot the map paints.
pub const MAP: u32 = 1;

static BASEMAP: &[u8] = include_bytes!("../assets/basemap.bin");
const SEGMENT: u64 = 16;
/// Pixels per point on the displays the national picture's detail is chosen for.
const DENSITY: f64 = 2.0;

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct View {
    center: [f32; 2],
    scale: f32,
    encoded: f32,
    slot: [f32; 4],
    target_size: [f32; 2],
    a: [f32; 2],
    b: [f32; 4],
    c: [f32; 4],
    d: [f32; 4],
    e: [f32; 4],
    ink: [f32; 4],
}

/// How one kind of line is drawn. Widths are in points.
struct Stroke {
    width: f32,
    color: [f32; 4],
    round: bool,
}

fn line(width: f32, [r, g, b]: [f32; 3], alpha: f32) -> Stroke {
    Stroke { width, color: [r, g, b, alpha], round: false }
}

fn opaque([r, g, b]: [f32; 3]) -> [f32; 4] {
    [r, g, b, 1.0]
}

/// The basemap's layers, in file order.
#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Coast,
    County,
    State,
    Road,
}

/// A run of one layer's segments that lie in one grid cell.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Cell {
    min: [f32; 2],
    max: [f32; 2],
    layer: u32,
    start: u32,
    count: u32,
}

struct Pipelines {
    fill: RenderPipeline,
    line: RenderPipeline,
    radar: RenderPipeline,
    national: RenderPipeline,
}

struct SweepTexture {
    sweep: Arc<Sweep>,
    group: BindGroup,
}

struct GridTexture {
    grid: Arc<Grid>,
    group: BindGroup,
}

struct Shapes {
    of: Arc<Vec<Warning>>,
    vertices: Buffer,
    segments: Buffer,
    /// Each warning's fill vertices and outline segments.
    ranges: Vec<(Range<u32>, Range<u32>)>,
}

struct Engine {
    module: ShaderModule,
    radar_layout: BindGroupLayout,
    pipelines: HashMap<TextureFormat, Pipelines>,
    land: Buffer,
    land_indices: Buffer,
    land_count: u32,
    segments: Buffer,
    cells: Vec<Cell>,
    sites: Buffer,
    /// Sweeps already uploaded, so a loop uploads each of its frames once.
    sweeps: Vec<SweepTexture>,
    grids: Vec<GridTexture>,
    shapes: Option<Shapes>,
    ruler: Option<Ruler>,
}

impl Engine {
    fn new(device: &Device) -> Self {
        rune::gpu::register_wgsl_compiler();
        let module = device.create_shader_module(ShaderModuleDescriptor { label: Some("map"), source: ShaderSource::Wgsl(include_str!("map.wgsl").into()) });
        let texture = |binding, sample_type| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::FRAGMENT,
            ty: BindingType::Texture { sample_type, view_dimension: TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let radar_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("radar"),
            entries: &[
                texture(0, TextureSampleType::Uint),
                texture(1, TextureSampleType::Float { filterable: false }),
                texture(2, TextureSampleType::Sint),
            ],
        });
        let (header, rest) = BASEMAP.split_at(16);
        let count = |i: usize| u32::from_le_bytes(header[i * 4..][..4].try_into().expect("four bytes")) as usize;
        let (vertices, rest) = rest.split_at(count(0) * 8);
        let (indices, rest) = rest.split_at(count(1) * 4);
        let (cells, segments) = rest.split_at(count(2) * size_of::<Cell>());
        let sites: Vec<[f32; 4]> = SITES.iter().map(|s| s.at.local()).map(|[x, y]| [x, y, x, y]).collect();
        Self {
            module,
            radar_layout,
            pipelines: HashMap::new(),
            land: buffer(device, vertices, BufferUsages::VERTEX),
            land_indices: buffer(device, indices, BufferUsages::INDEX),
            land_count: count(1) as u32,
            segments: buffer(device, segments, BufferUsages::VERTEX),
            cells: bytemuck::pod_collect_to_vec(cells),
            sites: buffer(device, cast_slice(&sites), BufferUsages::VERTEX),
            sweeps: Vec::new(),
            grids: Vec::new(),
            shapes: None,
            ruler: None,
        }
    }

    fn prepare(&mut self, device: &Device, queue: &Queue, sweep: Option<&Arc<Sweep>>, grid: Option<&Arc<Grid>>, warnings: &Arc<Vec<Warning>>) {
        // One nothing else holds has been replaced, or has left the loop.
        self.sweeps.retain(|s| Arc::strong_count(&s.sweep) > 1);
        if let Some(sweep) = sweep.filter(|sweep| self.sweeps.iter().all(|s| !Arc::ptr_eq(&s.sweep, sweep))) {
            let f = sweep.format;
            let group = self.upload(device, queue, sweep.moment, [f.rows, f.gates], &sweep.codes, &sweep.folds);
            self.sweeps.push(SweepTexture { sweep: sweep.clone(), group });
        }
        self.grids.retain(|g| Arc::strong_count(&g.grid) > 1);
        if let Some(grid) = grid.filter(|grid| self.grids.iter().all(|g| !Arc::ptr_eq(&g.grid, grid))) {
            let group = self.upload(device, queue, Moment::Reflectivity, [grid.rows, grid.cols], &grid.codes, &[]);
            self.grids.push(GridTexture { grid: grid.clone(), group });
        }
        if self.shapes.as_ref().is_none_or(|s| !Arc::ptr_eq(&s.of, warnings)) {
            self.shapes = Some(Shapes::new(device, warnings));
        }
    }

    /// Bins and what the shader needs to colour them.
    fn upload(&self, device: &Device, queue: &Queue, moment: Moment, [rows, gates]: [usize; 2], codes: &[u8], folds: &[i8]) -> BindGroup {
        let texture = |label, format, width: usize, height: usize, bytes: &[u8]| -> TextureView {
            let size = Extent3d { width: width as u32, height: height as u32, depth_or_array_layers: 1 };
            let descriptor = TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
            };
            let texture = device.create_texture(&descriptor);
            let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some((bytes.len() / height) as u32), rows_per_image: None };
            queue.write_texture(texture.as_image_copy(), bytes, layout, size);
            texture.create_view(&Default::default())
        };
        let codes = texture("codes", TextureFormat::R8Uint, gates, rows, codes);
        let colors = texture("colors", TextureFormat::Rgba8Unorm, 256, 1, cast_slice(&Product::table_of(moment)));
        let folds = match folds {
            [] => texture("folds", TextureFormat::R8Sint, 1, 1, &[0]),
            folds => texture("folds", TextureFormat::R8Sint, gates, rows, cast_slice(folds)),
        };
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("radar"),
            layout: &self.radar_layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&codes) },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&colors) },
                BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&folds) },
            ],
        })
    }

    fn pipelines(&mut self, device: &Device, format: TextureFormat) {
        if self.pipelines.contains_key(&format) {
            return;
        }
        let build = |name: &str, group: &[Option<&BindGroupLayout>], topology, buffers: &[Option<VertexBufferLayout<'_>>]| {
            let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(name),
                bind_group_layouts: group,
                immediate_size: size_of::<View>() as u32,
            });
            let (vs, fs) = (format!("{name}_vs"), format!("{name}_fs"));
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                vertex: VertexState { module: &self.module, entry_point: Some(&vs), compilation_options: Default::default(), buffers },
                fragment: Some(FragmentState {
                    module: &self.module,
                    entry_point: Some(&fs),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState { format, blend: Some(BlendState::ALPHA_BLENDING), write_mask: ColorWrites::ALL })],
                }),
                primitive: PrimitiveState { topology, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let point = [VertexAttribute { format: VertexFormat::Float32x2, offset: 0, shader_location: 0 }];
        let segment = [VertexAttribute { format: VertexFormat::Float32x4, offset: 0, shader_location: 0 }];
        let points = VertexBufferLayout { array_stride: 8, step_mode: VertexStepMode::Vertex, attributes: &point };
        let segments = VertexBufferLayout { array_stride: SEGMENT, step_mode: VertexStepMode::Instance, attributes: &segment };
        let pipelines = Pipelines {
            fill: build("fill", &[], PrimitiveTopology::TriangleList, &[Some(points)]),
            line: build("line", &[], PrimitiveTopology::TriangleStrip, &[Some(segments)]),
            radar: build("radar", &[Some(&self.radar_layout)], PrimitiveTopology::TriangleStrip, &[]),
            national: build("national", &[Some(&self.radar_layout)], PrimitiveTopology::TriangleStrip, &[]),
        };
        self.pipelines.insert(format, pipelines);
    }

    fn draw(&self, pass: &mut RenderPass<'_>, format: TextureFormat, scene: &Scene<'_>, base: View) {
        let pipelines = &self.pipelines[&format];
        let pen = Pen { pipelines, base, density: scene.density };
        let zoom = scene.camera.zoom;
        let paint = scene.theme.paint();
        let (ink, halo) = (paint.ink, paint.halo);

        pass.set_pipeline(&pipelines.fill);
        pass.set_immediates(0, bytemuck::bytes_of(&View { b: opaque(paint.land), ..base }));
        pass.set_vertex_buffer(0, self.land.slice(..));
        pass.set_index_buffer(self.land_indices.slice(..), IndexFormat::Uint32);
        pass.draw_indexed(0..self.land_count, 0, 0..1);

        if let Some(texture) = scene.grid.and_then(|grid| self.grids.iter().find(|g| Arc::ptr_eq(&g.grid, grid))) {
            self.national(pass, texture, pipelines, scene, base);
        }
        if let Some(texture) = scene.sweep.filter(|_| scene.opacity > 0.0).and_then(|sweep| self.sweeps.iter().find(|s| Arc::ptr_eq(&s.sweep, sweep))) {
            self.radar(pass, texture, pipelines, scene, base);
        }

        let half = [base.slot[2] / base.scale / 2.0, base.slot[3] / base.scale / 2.0];
        let visible: Vec<&Cell> = self
            .cells
            .iter()
            .filter(|c| (0..2).all(|i| c.max[i] >= base.center[i] - half[i] && c.min[i] <= base.center[i] + half[i]))
            .collect();
        let mut layer = |layer: Layer, stroke: Stroke| {
            pen.pick(pass, &stroke);
            pass.set_vertex_buffer(0, self.segments.slice(..));
            for cell in visible.iter().filter(|c| c.layer == layer as u32) {
                pass.draw(0..4, cell.start..cell.start + cell.count);
            }
        };
        let fade = |from: f64, to: f64| ((zoom - from) / (to - from)).clamp(0.0, 1.0) as f32;
        let (counties, roads) = (fade(14.2, 15.4), fade(13.4, 14.8));
        if counties > 0.0 {
            // Up close, echoes often cover the whole view: the lines need to hold up over them.
            let close = fade(16.0, 17.5);
            layer(Layer::County, line(2.4, halo, 0.3 * close));
            layer(Layer::County, line(1.0, ink, (0.11 + 0.2 * close) * counties));
        }
        if roads > 0.0 {
            layer(Layer::Road, line(2.6, halo, 0.3 * roads));
            layer(Layer::Road, line(1.1, paint.road, 0.42 * roads));
        }
        layer(Layer::Coast, line(1.0, ink, 0.2));
        layer(Layer::State, line(3.0, halo, 0.32));
        layer(Layer::State, line(1.1, ink, 0.42));

        if let Some(shapes) = &self.shapes {
            shapes.draw(pass, &pen, scene.selected);
        }

        pass.set_vertex_buffer(0, self.sites.slice(..));
        let current = SITES.iter().position(|s| std::ptr::eq(s, scene.site)).unwrap_or(0) as u32;
        let hovered = scene.hovered_site.and_then(|h| SITES.iter().position(|s| std::ptr::eq(s, h))).map(|i| i as u32);
        let mut dots = |width, color, range: Range<u32>| {
            pen.pick(pass, &Stroke { width, color, round: true });
            pass.draw(0..4, range);
        };
        let all = 0..SITES.len() as u32;
        dots(6.5, line(0.0, halo, 0.8).color, all.clone());
        dots(4.0, line(0.0, paint.site, 0.9).color, all);
        if let Some(i) = hovered {
            dots(9.0, opaque(paint.current_site), i..i + 1);
        }
        if !scene.national {
            dots(12.0, line(0.0, halo, 0.85).color, current..current + 1);
            dots(8.0, opaque(paint.current_site), current..current + 1);
        }
        if let Some([x, y]) = scene.here.map(Point::local) {
            let anchor = SITES[0].at.local();
            pen.dot(pass, [x, y], anchor, 19.0, [0.25, 0.56, 1.0, 0.25]);
            pen.dot(pass, [x, y], anchor, 13.0, [1.0, 1.0, 1.0, 1.0]);
            pen.dot(pass, [x, y], anchor, 9.0, [0.16, 0.5, 1.0, 1.0]);
        }
        if let Some(ruler) = &self.ruler {
            ruler.draw(pass, &pen, paint.measure, halo, &self.sites);
        }
    }

    fn national(&self, pass: &mut RenderPass<'_>, texture: &GridTexture, pipelines: &Pipelines, scene: &Scene<'_>, base: View) {
        let grid = &texture.grid;
        let (lo, hi) = Product::Reflectivity.table_range();
        let steps = 255.0 / (hi - lo);
        let per_code = steps / mosaic::SCALE;
        let view = View {
            a: [scene.grid_opacity, scene.smooth as u32 as f32],
            b: [ORIGIN.lon() as f32, ORIGIN.lat() as f32, mosaic::WEST as f32, mosaic::NORTH as f32],
            c: [grid.rows as f32, grid.cols as f32, grid.cell_deg as f32, 0.0],
            d: [(1.0 / pixels_per_cell(base.scale, grid)) as f32, 0.0, 0.0, 0.0],
            e: [per_code, -mosaic::OFFSET * per_code - lo * steps, 0.0, 0.0],
            ..base
        };
        pass.set_pipeline(&pipelines.national);
        pass.set_bind_group(0, &texture.group, &[]);
        pass.set_immediates(0, bytemuck::bytes_of(&view));
        pass.draw(0..4, 0..1);
    }

    fn radar(&self, pass: &mut RenderPass<'_>, texture: &SweepTexture, pipelines: &Pipelines, scene: &Scene<'_>, base: View) {
        let (sweep, site, camera) = (&texture.sweep, scene.site, scene.camera);
        let lat = site.at.lat().to_radians();
        let f = sweep.format;
        let (lo, hi) = scene.product.table_range();
        // From the radar's units to steps along the colour table.
        let steps = scene.product.per_unit() * 255.0 / (hi - lo);
        let per_code = steps / f.scale;
        let [east, north] = scene.motion.map(|v| v * steps);
        let view = View {
            center: [(camera.center.x - site.at.x) as f32, (camera.center.y - site.at.y) as f32],
            a: [scene.opacity, scene.smooth as u32 as f32],
            b: [lat.sin() as f32, lat.cos() as f32, lat.tan().asinh().exp() as f32, sweep.elevation_deg.to_radians()],
            c: [f.rows as f32, f.gates as f32, f.first_gate_m, f.gate_m],
            d: [(1.0 / (base.scale as f64 * camera.center.per_metre())) as f32, RANGE_M as f32, if scene.unfold { f.interval } else { 0.0 }, (sweep.moment == Moment::Velocity) as u32 as f32],
            e: [per_code, -f.offset * per_code - lo * 255.0 / (hi - lo), east, north],
            ink: opaque(scene.theme.paint().ink),
            ..base
        };
        pass.set_pipeline(&pipelines.radar);
        pass.set_bind_group(0, &texture.group, &[]);
        pass.set_immediates(0, bytemuck::bytes_of(&view));
        pass.draw(0..4, 0..1);
    }
}

fn pixels_per_cell(scale: f32, grid: &Grid) -> f64 {
    scale as f64 * grid.cell_deg / 360.0
}

/// The detail of a picture this scale can show.
fn detail(mosaic: &Mosaic, scale: f32) -> &Arc<Grid> {
    mosaic.full.as_ref().filter(|full| pixels_per_cell(scale, full) > 0.7).unwrap_or(&mosaic.half)
}

/// Sets up strokes for the line pipeline.
struct Pen<'a> {
    pipelines: &'a Pipelines,
    base: View,
    density: f32,
}

impl Pen<'_> {
    fn pick(&self, pass: &mut RenderPass<'_>, stroke: &Stroke) {
        pass.set_pipeline(&self.pipelines.line);
        let view = View { a: [stroke.width * self.density, stroke.round as u32 as f32], b: stroke.color, ..self.base };
        pass.set_immediates(0, bytemuck::bytes_of(&view));
    }

    /// A dot at `at`, drawn by shifting the camera so that `anchor`, the first instance in the
    /// bound buffer, lands there.
    fn dot(&self, pass: &mut RenderPass<'_>, at: [f32; 2], anchor: [f32; 2], width: f32, color: [f32; 4]) {
        let center = [0, 1].map(|i| self.base.center[i] - at[i] + anchor[i]);
        Pen { pipelines: self.pipelines, base: View { center, ..self.base }, density: self.density }.pick(pass, &Stroke { width, color, round: true });
        pass.draw(0..4, 0..1);
    }

    fn fill(&self, pass: &mut RenderPass<'_>, color: [f32; 4]) {
        pass.set_pipeline(&self.pipelines.fill);
        pass.set_immediates(0, bytemuck::bytes_of(&View { b: color, ..self.base }));
    }
}

impl Shapes {
    fn new(device: &Device, warnings: &Arc<Vec<Warning>>) -> Self {
        let (mut vertices, mut segments, mut ranges) = (Vec::<[f32; 2]>::new(), Vec::<[f32; 4]>::new(), Vec::new());
        for warning in warnings.iter() {
            let (v, s) = (vertices.len() as u32, segments.len() as u32);
            for ring in &warning.rings {
                let points: Vec<[f32; 2]> = ring.iter().map(|p| p.local()).collect();
                let flat: Vec<f64> = ring.iter().flat_map(|p| [p.x - ORIGIN.x, p.y - ORIGIN.y]).collect();
                vertices.extend(earcutr::earcut(&flat, &[], 2).unwrap_or_default().into_iter().map(|i| points[i]));
                segments.extend(points.iter().zip(points.iter().cycle().skip(1)).map(|(a, b)| [a[0], a[1], b[0], b[1]]));
            }
            ranges.push((v..vertices.len() as u32, s..segments.len() as u32));
        }
        Self {
            of: warnings.clone(),
            vertices: buffer(device, cast_slice(&vertices), BufferUsages::VERTEX),
            segments: buffer(device, cast_slice(&segments), BufferUsages::VERTEX),
            ranges,
        }
    }

    /// Least urgent first, so a tornado warning is never under a thunderstorm's; the selected one on top.
    fn draw(&self, pass: &mut RenderPass<'_>, pen: &Pen<'_>, selected: Option<&str>) {
        if self.of.is_empty() {
            return;
        }
        let (rest, top): (Vec<_>, Vec<_>) = self.of.iter().zip(&self.ranges).rev().partition(|(w, _)| Some(w.key.as_str()) != selected);
        for (chosen, (warning, (fill, outline))) in rest.into_iter().map(|w| (false, w)).chain(top.into_iter().map(|w| (true, w))) {
            let [r, g, b] = warning.kind.color().map(|c| c as f32 / 255.0);
            pen.fill(pass, [r, g, b, if chosen { 0.16 } else { 0.05 }]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.draw(fill.clone(), 0..1);
            pass.set_vertex_buffer(0, self.segments.slice(..));
            let width = if chosen { 3.0 } else { 1.8 };
            pen.pick(pass, &Stroke { width: width + 2.4, color: [0.02, 0.03, 0.05, 1.0], round: true });
            pass.draw(0..4, outline.clone());
            pen.pick(pass, &Stroke { width, color: [r, g, b, 1.0], round: true });
            pass.draw(0..4, outline.clone());
        }
    }
}

/// The measurement: a dashed line between its points, and everywhere as far from the first.
struct Ruler {
    ends: [[f32; 2]; 2],
    disc: Buffer,
    lines: Buffer,
    /// Segments in the circle, then in the line.
    circle: u32,
    dashes: u32,
}

impl Ruler {
    /// `scale` is in points per Mercator unit.
    fn new(device: &Device, from: Point, to: Point, scale: f64) -> Self {
        const STEPS: usize = 720;
        const PERIOD: f64 = 9.0;
        const DASH: f64 = 0.55;
        const MOST_DASHES: f64 = 2000.0;
        let (metres, bearing) = distance_bearing(from, to);
        let center = from.local();
        // One that comes near the pole would stretch without end on this projection.
        let fits = metres / EARTH_M < 0.8 * (90.0 - from.lat().abs()).to_radians();
        let turns = (0..=STEPS).filter(|_| fits && metres > 0.0).map(|i| bearing + i as f64 * 360.0 / STEPS as f64);
        let rim: Vec<[f32; 2]> = turns.map(|turn| destination(from, metres, turn).local()).collect();
        let disc: Vec<[[f32; 2]; 3]> = rim.windows(2).map(|w| [center, w[0], w[1]]).collect();
        let join = |a: [f32; 2], b: [f32; 2]| [a[0], a[1], b[0], b[1]];
        let mut lines: Vec<[f32; 4]> = rim.windows(2).map(|w| join(w[0], w[1])).collect();
        let circle = lines.len() as u32;
        let dashes = ((to.x - from.x).hypot(to.y - from.y) * scale / PERIOD).clamp(1.0, MOST_DASHES);
        let along = |dash: f64| destination(from, metres * (dash / dashes).min(1.0), bearing).local();
        lines.extend((0..dashes.ceil() as usize).map(|i| join(along(i as f64), along(i as f64 + DASH))));
        Self {
            ends: [center, to.local()],
            disc: buffer(device, cast_slice(&disc), BufferUsages::VERTEX),
            dashes: lines.len() as u32 - circle,
            lines: buffer(device, cast_slice(&lines), BufferUsages::VERTEX),
            circle,
        }
    }

    fn draw(&self, pass: &mut RenderPass<'_>, pen: &Pen<'_>, color: [f32; 3], halo: [f32; 3], sites: &Buffer) {
        let [r, g, b] = color;
        pen.fill(pass, [r, g, b, 0.08]);
        pass.set_vertex_buffer(0, self.disc.slice(..));
        pass.draw(0..self.circle * 3, 0..1);
        pass.set_vertex_buffer(0, self.lines.slice(..));
        for range in [0..self.circle, self.circle..self.circle + self.dashes] {
            for (width, color) in [(4.0, halo), (1.8, color)] {
                pen.pick(pass, &Stroke { width, color: opaque(color), round: true });
                pass.draw(0..4, range.clone());
            }
        }
        pass.set_vertex_buffer(0, sites.slice(..));
        let anchor = SITES[0].at.local();
        for end in self.ends {
            pen.dot(pass, end, anchor, 15.0, opaque(halo));
            pen.dot(pass, end, anchor, 11.0, opaque(color));
        }
    }
}

/// A buffer holding `bytes`; an empty one still gets some room, since the GPU needs it.
fn buffer(device: &Device, bytes: &[u8], usage: BufferUsages) -> Buffer {
    let contents = if bytes.is_empty() { &[0; SEGMENT as usize] } else { bytes };
    device.create_buffer_init(&rune_gpu::util::BufferInitDescriptor { label: None, contents, usage })
}

/// What the map shows this frame.
struct Scene<'a> {
    camera: Camera,
    site: &'static crate::geo::Site,
    hovered_site: Option<&'static crate::geo::Site>,
    selected: Option<&'a str>,
    sweep: Option<&'a Arc<Sweep>>,
    grid: Option<&'a Arc<Grid>>,
    grid_opacity: f32,
    national: bool,
    product: Product,
    unfold: bool,
    /// The storm motion taken off velocities, in metres per second east and north.
    motion: [f32; 2],
    here: Option<Point>,
    opacity: f32,
    smooth: bool,
    theme: Theme,
    /// Pixels per point.
    density: f32,
}

#[derive(Default)]
pub struct Map {
    engine: Option<(DeviceKey, Engine)>,
}

impl Compositor<State> for Map {
    fn features(&self) -> Features {
        Features::IMMEDIATES
    }

    fn render(&mut self, f: &mut Frame<'_, State>) {
        let key = f.device_key();
        if self.engine.as_ref().is_none_or(|(k, _)| *k != key) {
            self.engine = Some((key, Engine::new(f.device)));
        }
        let (_, engine) = self.engine.as_mut().expect("made above");
        let state = &f.rt.state;
        let fade = state.national_opacity();
        // A playing loop keeps to one level of detail, so its last frame doesn't jump out.
        let grid = state.mosaic().filter(|_| fade > 0.0).map(|m| {
            let scale = (state.camera.scale() * DENSITY) as f32;
            if state.is_playing() { m.half.clone() } else { detail(m, scale).clone() }
        });
        engine.prepare(f.device, f.queue, state.sweep(), grid.as_ref(), &state.warnings);
        engine.ruler = state.measured().map(|(from, to)| Ruler::new(f.device, from, to, state.camera.scale()));
        f.prepare_ui();
        let (device, clear, state) = (f.device, f.rt.clear_color(), &f.rt.state);
        f.ui.draw_with(f.encoder, f.target, clear, &mut |pass, site| {
            if site.mark != MAP {
                return;
            }
            engine.pipelines(device, site.format);
            let [x, y, w, h] = site.instance.rect;
            let scene = Scene {
                camera: state.camera,
                site: state.site,
                hovered_site: state.hovered_site,
                selected: state.selected.as_deref(),
                sweep: state.sweep(),
                grid: grid.as_ref(),
                grid_opacity: fade,
                national: state.national,
                product: state.product,
                unfold: state.unfold,
                motion: state.motion_removed(),
                here: state.here,
                opacity: state.radar_opacity() * (1.0 - fade),
                smooth: state.smooth,
                theme: state.theme,
                density: site.scale,
            };
            let base = View {
                center: state.camera.center.local(),
                scale: (state.camera.scale() * site.scale as f64) as f32,
                encoded: site.srgb_blend as u32 as f32,
                slot: [x - site.origin[0], y - site.origin[1], w, h],
                target_size: site.size.map(|s| s as f32),
                ..View::default()
            };
            engine.draw(pass, site.format, &scene, base);
        });
    }

    fn release_gpu(&mut self) {
        self.engine = None;
    }
}
