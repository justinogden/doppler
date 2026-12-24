//! Active National Weather Service tornado and severe thunderstorm warnings.

use std::time::Duration;

use jiff::Timestamp;
use serde::Deserialize;

use crate::geo::Point;
use crate::net::{Client, Result};

const POLL: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Tornado,
    Severe,
}

impl Kind {
    const EVENTS: [(&str, Kind); 2] = [("Tornado Warning", Kind::Tornado), ("Severe Thunderstorm Warning", Kind::Severe)];

    fn of(event: &str) -> Option<Self> {
        Self::EVENTS.iter().find(|e| e.0 == event).map(|e| e.1)
    }

    /// sRGB, 0..=255.
    pub fn color(self) -> [u8; 3] {
        match self {
            Kind::Tornado => [255, 69, 84],
            Kind::Severe => [255, 196, 66],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
    /// Stays the same as the office updates the warning.
    pub key: String,
    pub kind: Kind,
    pub event: String,
    pub areas: String,
    pub office: String,
    pub expires: Timestamp,
    /// Hazard details worth reading first, such as "60 mph wind".
    pub tags: Vec<String>,
    /// The storm's motion in metres per second toward the east and north.
    pub motion: Option<[f32; 2]>,
    pub body: String,
    pub rings: Vec<Vec<Point>>,
    pub min: Point,
    pub max: Point,
}

impl Warning {
    pub fn center(&self) -> Point {
        Point { x: (self.min.x + self.max.x) / 2.0, y: (self.min.y + self.max.y) / 2.0 }
    }

    pub fn contains(&self, p: Point) -> bool {
        self.rings.iter().any(|ring| {
            let mut inside = false;
            for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                    inside = !inside;
                }
            }
            inside
        })
    }
}

/// Polls for warnings, publishing each new list; `None` when the service can't be reached.
pub fn start(publish: impl Fn(Option<Vec<Warning>>) + Send + 'static) {
    let events: Vec<String> = Kind::EVENTS.iter().map(|e| e.0.replace(' ', "%20")).collect();
    let url = format!("https://api.weather.gov/alerts/active?status=actual&event={}", events.join(","));
    let poll = move || {
        let client = Client::new();
        loop {
            let warnings = client.text(&url).and_then(|json| parse(&json));
            if let Err(error) = &warnings {
                eprintln!("warnings: {error}");
            }
            publish(warnings.ok());
            std::thread::sleep(POLL);
        }
    };
    std::thread::Builder::new().name("warning-feed".into()).spawn(poll).expect("spawn the warning thread");
}

#[derive(Deserialize)]
struct Collection {
    features: Vec<Feature>,
}

#[derive(Deserialize)]
struct Feature {
    geometry: Option<Geometry>,
    properties: Properties,
}

#[derive(Deserialize)]
#[serde(tag = "type", content = "coordinates")]
enum Geometry {
    Polygon(Vec<Vec<[f64; 2]>>),
    MultiPolygon(Vec<Vec<Vec<[f64; 2]>>>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Properties {
    id: String,
    area_desc: String,
    event: String,
    sender_name: Option<String>,
    expires: Timestamp,
    ends: Option<Timestamp>,
    description: Option<String>,
    instruction: Option<String>,
    #[serde(default)]
    parameters: Parameters,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Parameters {
    event_motion_description: Vec<String>,
    max_hail_size: Vec<String>,
    max_wind_gust: Vec<String>,
    tornado_detection: Vec<String>,
    tornado_damage_threat: Vec<String>,
    thunderstorm_damage_threat: Vec<String>,
    #[serde(rename = "VTEC")]
    vtec: Vec<String>,
}

/// Reads the service's GeoJSON, most urgent first.
pub fn parse(json: &str) -> Result<Vec<Warning>> {
    let collection: Collection = serde_json::from_str(json)?;
    let mut warnings: Vec<Warning> = collection.features.into_iter().filter_map(warning).collect();
    warnings.sort_by(|a, b| (a.kind, a.expires, &a.key).cmp(&(b.kind, b.expires, &b.key)));
    Ok(warnings)
}

fn warning(feature: Feature) -> Option<Warning> {
    let p = feature.properties;
    let kind = Kind::of(&p.event)?;
    let polygons = match feature.geometry? {
        Geometry::Polygon(rings) => vec![rings],
        Geometry::MultiPolygon(polygons) => polygons,
    };
    let rings: Vec<Vec<Point>> = polygons
        .into_iter()
        .filter_map(|p| p.into_iter().next())
        .map(|ring| {
            let mut ring: Vec<Point> = ring.into_iter().map(|[lon, lat]| Point::from_lat_lon(lat, lon)).collect();
            ring.dedup();
            if ring.len() > 1 && ring.first() == ring.last() {
                ring.pop();
            }
            ring
        })
        .filter(|ring| ring.len() > 2)
        .collect();
    let first = *rings.first()?.first()?;
    let (min, max) = rings.iter().flatten().fold((first, first), |(lo, hi), p| {
        (Point { x: lo.x.min(p.x), y: lo.y.min(p.y) }, Point { x: hi.x.max(p.x), y: hi.y.max(p.y) })
    });
    let body = [p.description, p.instruction].into_iter().flatten().map(|t| unwrap_lines(&t)).collect::<Vec<_>>().join("\n\n");
    Some(Warning {
        key: p.parameters.vtec.first().and_then(|v| event_key(v)).unwrap_or(p.id),
        kind,
        areas: p.area_desc,
        office: p.sender_name.unwrap_or_default(),
        expires: p.ends.unwrap_or(p.expires),
        tags: tags(&p.parameters),
        motion: p.parameters.event_motion_description.first().and_then(|m| motion(m)),
        event: p.event,
        body,
        rings,
        min,
        max,
    })
}

/// Reads `…storm...233DEG...32KT...36.69,-87.4`, which names the direction the storm comes from.
fn motion(text: &str) -> Option<[f32; 2]> {
    let part = |unit: &str| text.split("...").find_map(|p| p.strip_suffix(unit)?.parse::<f32>().ok());
    let (from, speed) = (part("DEG")?.to_radians(), part("KT")? / 1.943_844);
    Some([-speed * from.sin(), -speed * from.cos()])
}

/// The office, phenomenon, significance and number from a VTEC line, such as `KPAH.TO.W.0108`:
/// the part that stays put across updates.
fn event_key(vtec: &str) -> Option<String> {
    let fields: Vec<&str> = vtec.trim_matches('/').split('.').collect();
    (fields.len() >= 7).then(|| fields[2..6].join("."))
}

fn tags(p: &Parameters) -> Vec<String> {
    let first = |values: &[String]| values.first().map(|v| v.trim().to_lowercase()).filter(|v| !v.is_empty());
    let number = |text: &str| text.trim_start_matches(|c: char| !c.is_ascii_digit() && c != '.').split_whitespace().next()?.parse::<f32>().ok().filter(|n| *n > 0.0);
    let mut out = Vec::new();
    for threat in [&p.tornado_damage_threat, &p.thunderstorm_damage_threat] {
        out.extend(first(threat).map(|t| format!("{} threat", capitalize(&t))));
    }
    if let Some(tornado) = first(&p.tornado_detection) {
        out.push(if tornado == "possible" { "Tornado possible".into() } else { format!("Tornado: {tornado}") });
    }
    out.extend(first(&p.max_wind_gust).and_then(|w| number(&w)).map(|n| format!("{n:.0} mph wind")));
    out.extend(first(&p.max_hail_size).and_then(|h| number(&h)).map(|n| format!("{n}\u{2033} hail")));
    out
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// The service hard-wraps text at about 70 columns. Joins those lines, keeping paragraphs, and
/// drops the product code some offices lead with, such as `TORPAH`.
fn unwrap_lines(text: &str) -> String {
    let code = |p: &str| p.len() == 6 && p.bytes().all(|b| b.is_ascii_uppercase());
    let paragraphs = text.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "));
    paragraphs.filter(|p| !p.is_empty() && !code(p)).collect::<Vec<_>>().join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{"features":[
      {"geometry":null,"properties":{"id":"z","areaDesc":"X","event":"Tornado Warning","expires":"2026-12-23T14:00:00-06:00"}},
      {"geometry":{"type":"Polygon","coordinates":[[[-88,37],[-87,37],[-87,38],[-88,37]]]},
       "properties":{"id":"a","areaDesc":"Ware, GA","event":"Severe Thunderstorm Warning","expires":"2026-12-23T15:30:00-05:00",
        "parameters":{"maxWindGust":["60 MPH"],"maxHailSize":["0.00"],"tornadoDetection":["POSSIBLE"],"eventMotionDescription":["2026-12-23T20:27:00-00:00...storm...270DEG...35KT...36.69,-87.4"],"VTEC":["/O.NEW.KJAX.SV.W.0278.261223T1939Z-261223T2030Z/"]}}},
      {"geometry":{"type":"Polygon","coordinates":[[[-88,37],[-87,37],[-87,38],[-88,37]]]},
       "properties":{"id":"b","areaDesc":"Hopkins, KY","event":"Tornado Warning","expires":"2026-12-23T14:00:00-06:00","ends":"2026-12-23T14:05:00-06:00",
        "description":"TORPAH\n\nAt 141 PM CST, a storm\nwas located.\n\nHAZARD...Tornado."}}]}"#;

    #[test]
    fn reads_polygons_most_urgent_first() {
        let w = parse(JSON).unwrap();
        assert_eq!(w.iter().map(|w| w.kind).collect::<Vec<_>>(), [Kind::Tornado, Kind::Severe]);
        assert_eq!(w[0].body, "At 141 PM CST, a storm was located.\n\nHAZARD...Tornado.");
        assert_eq!(w[0].expires, "2026-12-23T20:05:00Z".parse().unwrap());
        assert_eq!(w[1].key, "KJAX.SV.W.0278");
        assert_eq!(w[1].tags, ["Tornado possible", "60 mph wind"], "a zero hail size is not a hazard");
        let [east, north] = w[1].motion.unwrap();
        assert!((east - 18.0).abs() < 0.1 && north.abs() < 0.1, "a storm from the west moves east: {east} {north}");
    }

    #[test]
    fn hail_under_an_inch_keeps_its_decimal_point() {
        for size in [".75", "0.75", "Up to .75"] {
            let w = parse(&JSON.replace("0.00", size)).unwrap();
            assert_eq!(w[1].tags.last().unwrap(), "0.75\u{2033} hail", "from {size:?}");
        }
    }

    #[test]
    fn a_point_is_inside_only_its_side_of_the_hypotenuse() {
        let w = &parse(JSON).unwrap()[0];
        assert!(w.contains(Point::from_lat_lon(37.2, -87.2)));
        assert!(!w.contains(Point::from_lat_lon(37.8, -87.8)));
    }
}
