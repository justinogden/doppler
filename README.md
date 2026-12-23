# Doppler

A native Mac app for live NEXRAD radar and National Weather Service warnings, built with
[Rune](https://github.com/anomalyco/rune).

## Run it

```sh
cargo run --release
```

Build `target/bundle/Doppler.app` with Rune's CLI, pinned to the same revision as `Cargo.toml`:

```sh
cargo install --git https://github.com/anomalyco/rune --rev <rev> rune-cli
rune bundle
```

## Use it

| Do this | To |
| --- | --- |
| Drag, or scroll with two fingers | Pan |
| Pinch, turn a mouse wheel, or hold ⌘ and scroll | Zoom |
| Click a dot, or press ⌘K | Change radar |
| Click a warning | Read it |
| 1, 2 | Reflectivity, velocity |
| S | Smooth, or show raw bins |
| W | Show the warnings list |
| 0, +, − | Recentre, zoom in, zoom out |

## How it works

- `feed.rs` follows one site's Level II chunks in NOAA's public bucket. New radials land in the
  sweep a few seconds after the radar scans them.
- `sweep.rs` assembles the lowest tilt's reflectivity and velocity into one byte per gate.
- `gpu.rs` and `map.wgsl` upload that grid once. The shader finds each pixel's range and azimuth, so
  panning, zooming and smoothing never touch the data again.
- `alerts.rs` polls `api.weather.gov` every 20 seconds for warnings that have a polygon.
- `ui.rs` lays out the controls and city names.

Velocity is shown as the radar measures it, without dealiasing: winds past the radar's limit wrap
to the opposite colour.

`tools/build_basemap.py` rebuilds the map in `assets/` from US Census and Natural Earth data, both in
the public domain.

Do not rely on Doppler as your only source of warnings.
