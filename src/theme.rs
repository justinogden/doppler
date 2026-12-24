//! The dark and light looks, shared by the controls and the map.

use rune::{Color, ColorScheme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Dark,
    Light,
}

/// The map's own colours.
pub struct Paint {
    pub land: [f32; 3],
    /// Borders, coasts and the range ring.
    pub ink: [f32; 3],
    /// Set behind lines and dots so they hold up over echoes.
    pub halo: [f32; 3],
    pub road: [f32; 3],
    pub site: [f32; 3],
    pub current_site: [f32; 3],
    pub measure: [f32; 3],
}

impl Theme {
    fn pick<T>(self, dark: T, light: T) -> T {
        match self {
            Theme::Dark => dark,
            Theme::Light => light,
        }
    }

    pub fn other(self) -> Self {
        self.pick(Theme::Light, Theme::Dark)
    }

    /// Its name on disk.
    pub fn id(self) -> &'static str {
        self.pick("dark", "light")
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Theme::Dark, Theme::Light].into_iter().find(|t| t.id() == id)
    }

    pub fn scheme(self) -> ColorScheme {
        self.pick(ColorScheme::Dark, ColorScheme::Light)
    }

    // ---- controls

    pub fn ink(self) -> Color {
        Color::srgb(self.pick(0xf1f4f9, 0x151a22))
    }

    pub fn soft(self) -> Color {
        Color::srgb(self.pick(0x98a2b3, 0x59636f))
    }

    /// Long text.
    pub fn prose(self) -> Color {
        Color::srgb(self.pick(0xc6cdd8, 0x343c47))
    }

    pub fn amber(self) -> Color {
        Color::srgb(self.pick(0xff9f45, 0xb45309))
    }

    pub fn live(self) -> Color {
        Color::srgb(self.pick(0x3ddc84, 0x13803f))
    }

    pub fn accent(self) -> Color {
        Color::srgb(self.pick(0x5b9dff, 0x1f66e0))
    }

    /// A wash over a surface, for fills, borders and hovers.
    pub fn tint(self, alpha: f32) -> Color {
        Color::srgb(self.pick(0xffffff, 0x0b1424)).alpha(alpha)
    }

    /// The chosen one of a group.
    pub fn chosen(self) -> Color {
        self.pick(self.tint(0.13), Color::srgb(0xffffff))
    }

    /// What controls sit on.
    pub fn surface(self) -> Color {
        Color::srgb(self.pick(0x12161d, 0xffffff))
    }

    pub fn shadow(self) -> Color {
        self.pick(Color::srgb(0x000000).alpha(0.38), Color::srgb(0x0b1424).alpha(0.16))
    }

    // ---- the map

    pub fn water(self) -> Color {
        Color::srgb(self.pick(0x0b0e14, 0xdbe5ee))
    }

    /// Set behind the names of places.
    pub fn name_halo(self) -> Color {
        self.pick(Color::srgb(0x0a0d12).alpha(0.72), Color::srgb(0xffffff).alpha(0.85))
    }

    pub fn paint(self) -> Paint {
        self.pick(
            Paint {
                land: [0.082, 0.094, 0.118],
                ink: [0.86, 0.91, 1.0],
                halo: [0.02, 0.03, 0.05],
                road: [0.72, 0.66, 0.56],
                site: [0.62, 0.68, 0.78],
                current_site: [1.0, 1.0, 1.0],
                measure: [0.36, 0.74, 1.0],
            },
            Paint {
                land: [1.0, 1.0, 1.0],
                ink: [0.16, 0.21, 0.29],
                halo: [1.0, 1.0, 1.0],
                road: [0.62, 0.44, 0.2],
                site: [0.36, 0.42, 0.52],
                current_site: [0.06, 0.08, 0.12],
                measure: [0.05, 0.36, 0.86],
            },
        )
    }
}
