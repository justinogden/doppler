//! Radar colour scales, shared by the shader's lookup table and the legend.

/// A value and its sRGB colour with straight alpha.
type Stop = (f32, [u8; 4]);

/// What the radar measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Reflectivity,
    Velocity,
    Correlation,
}

/// What the map shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Product {
    Reflectivity,
    Velocity,
    StormRelative,
    Correlation,
}

impl Product {
    pub const ALL: [Product; 4] = [Product::Reflectivity, Product::Velocity, Product::StormRelative, Product::Correlation];

    pub fn moment(self) -> Moment {
        match self {
            Product::Reflectivity => Moment::Reflectivity,
            Product::Velocity | Product::StormRelative => Moment::Velocity,
            Product::Correlation => Moment::Correlation,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Product::Reflectivity => "Reflectivity",
            Product::Velocity => "Velocity",
            Product::StormRelative => "Storm relative",
            Product::Correlation => "Correlation",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Product::Reflectivity => "dBZ",
            Product::Velocity | Product::StormRelative => "kt",
            Product::Correlation => "CC",
        }
    }

    /// Display units per unit of the radar's own (dBZ, m/s, ratio).
    pub fn per_unit(self) -> f32 {
        if self.moment() == Moment::Velocity { 1.943_844 } else { 1.0 }
    }

    /// A value in display units, as text.
    pub fn format(self, value: f32) -> String {
        match self {
            Product::Correlation => format!("{value:.2}"),
            _ => format!("{value:.0} {}", self.unit()),
        }
    }

    /// The values at the legend's ends, in display units.
    pub fn range(self) -> (f32, f32) {
        match self.moment() {
            Moment::Reflectivity => (5.0, 75.0),
            Moment::Velocity => (-100.0, 100.0),
            Moment::Correlation => (0.3, 1.05),
        }
    }

    pub fn ticks(self) -> &'static [f32] {
        match self.moment() {
            Moment::Reflectivity => &[10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0],
            Moment::Velocity => &[-75.0, -50.0, -25.0, 0.0, 25.0, 50.0, 75.0],
            Moment::Correlation => &[0.4, 0.6, 0.8, 0.9, 1.0],
        }
    }

    fn stops(self) -> &'static [Stop] {
        match self.moment() {
            Moment::Reflectivity => &[
                (4.0, [62, 92, 120, 0]),
                (10.0, [62, 98, 130, 90]),
                (18.0, [58, 126, 160, 190]),
                (22.0, [52, 158, 150, 235]),
                (27.0, [44, 174, 108, 255]),
                (34.0, [22, 124, 66, 255]),
                (37.0, [196, 196, 62, 255]),
                (41.0, [250, 214, 64, 255]),
                (47.0, [240, 152, 44, 255]),
                (51.0, [230, 78, 48, 255]),
                (58.0, [172, 24, 44, 255]),
                (62.0, [198, 48, 150, 255]),
                (68.0, [226, 120, 226, 255]),
                (75.0, [250, 236, 255, 255]),
            ],
            Moment::Velocity => &[
                (-120.0, [206, 248, 255, 255]),
                (-80.0, [84, 214, 240, 255]),
                (-50.0, [38, 214, 140, 255]),
                (-22.0, [26, 138, 82, 255]),
                (-5.0, [38, 74, 60, 245]),
                (0.0, [74, 78, 86, 235]),
                (5.0, [84, 46, 50, 245]),
                (22.0, [158, 34, 44, 255]),
                (50.0, [240, 68, 58, 255]),
                (80.0, [255, 158, 92, 255]),
                (120.0, [255, 238, 200, 255]),
            ],
            // Rain sits above 0.95. Debris, hail and birds fall below, so contrast is kept for them.
            Moment::Correlation => &[
                (0.3, [52, 56, 78, 200]),
                (0.6, [58, 84, 158, 255]),
                (0.75, [52, 158, 200, 255]),
                (0.85, [84, 200, 130, 255]),
                (0.92, [244, 212, 84, 255]),
                (0.96, [232, 118, 56, 255]),
                (0.99, [158, 36, 58, 255]),
                (1.05, [104, 36, 84, 255]),
            ],
        }
    }

    pub fn color(self, display: f32) -> [u8; 4] {
        let stops = self.stops();
        let next = stops.partition_point(|s| s.0 <= display);
        if next == 0 {
            return stops[0].1;
        }
        let Some(&(hi, b)) = stops.get(next) else { return stops[next - 1].1 };
        let (lo, a) = stops[next - 1];
        let t = (display - lo) / (hi - lo);
        std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t).round() as u8)
    }

    /// The display values at the ends of [`Self::table`].
    pub fn table_range(self) -> (f32, f32) {
        match self.moment() {
            Moment::Reflectivity => (0.0, 80.0),
            Moment::Velocity => (-127.5, 127.5),
            Moment::Correlation => (0.2, 1.06),
        }
    }

    /// Evenly spaced colours across [`Self::table_range`].
    fn table(self) -> [[u8; 4]; 256] {
        let (lo, hi) = self.table_range();
        std::array::from_fn(|i| self.color(lo + (hi - lo) * i as f32 / 255.0))
    }

    /// The table every product of a moment shares.
    pub fn table_of(moment: Moment) -> [[u8; 4]; 256] {
        Self::ALL.into_iter().find(|p| p.moment() == moment).expect("every moment has a product").table()
    }
}
