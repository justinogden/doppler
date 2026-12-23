//! Radar colour scales, shared by the shader's lookup table and the legend.

/// A value and its sRGB colour with straight alpha.
type Stop = (f32, [u8; 4]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Product {
    Reflectivity,
    Velocity,
}

impl Product {
    pub const ALL: [Product; 2] = [Product::Reflectivity, Product::Velocity];

    pub fn name(self) -> &'static str {
        match self {
            Product::Reflectivity => "Reflectivity",
            Product::Velocity => "Velocity",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Product::Reflectivity => "dBZ",
            Product::Velocity => "kt",
        }
    }

    /// Converts the radar's own unit (dBZ, m/s) to the one shown.
    pub fn display(self, value: f32) -> f32 {
        match self {
            Product::Reflectivity => value,
            Product::Velocity => value * 1.943_844,
        }
    }

    /// The values at the legend's ends, in display units.
    pub fn range(self) -> (f32, f32) {
        match self {
            Product::Reflectivity => (5.0, 75.0),
            Product::Velocity => (-100.0, 100.0),
        }
    }

    pub fn ticks(self) -> &'static [i32] {
        match self {
            Product::Reflectivity => &[10, 20, 30, 40, 50, 60, 70],
            Product::Velocity => &[-75, -50, -25, 0, 25, 50, 75],
        }
    }

    fn stops(self) -> &'static [Stop] {
        match self {
            Product::Reflectivity => &[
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
            Product::Velocity => &[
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

    /// One colour per 8-bit code. Code 0 is below threshold and 1 is range folded.
    pub fn table(self, scale: f32, offset: f32) -> [[u8; 4]; 256] {
        std::array::from_fn(|code| match code {
            0 => [0; 4],
            1 if self == Product::Velocity => [92, 66, 140, 130],
            1 => [0; 4],
            _ => self.color(self.display((code as f32 - offset) / scale)),
        })
    }
}
