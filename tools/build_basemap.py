# /// script
# dependencies = ["shapely>=2.1", "pyshp", "numpy", "mapbox-earcut>=1.0,<2"]
# ///
"""Builds assets/{basemap.bin,places.tsv,sites.tsv} from public-domain sources.

    uv run tools/build_basemap.py <download-dir>

Sources: US Census cartographic boundaries and TIGER primary roads, Natural Earth 10m, and the
NWS radar station list. Coordinates are Web Mercator, 0..1 over the world with y down, stored as
offsets from ORIGIN so f32 keeps about a metre of precision across North America.
"""
import csv, io, json, math, struct, sys, urllib.request, zipfile
from collections import defaultdict
from pathlib import Path

import mapbox_earcut, numpy as np, shapefile, shapely
from shapely.geometry import shape, box
from shapely.ops import unary_union, linemerge

SRC = Path(sys.argv[1])
OUT = Path(__file__).resolve().parent.parent / "assets"
CENSUS, NE = "https://www2.census.gov/geo/tiger", "https://naciscdn.org/naturalearth/10m"
URLS = {
    "cb_2023_us_county_500k.zip": f"{CENSUS}/GENZ2023/shp/", "cb_2023_us_state_500k.zip": f"{CENSUS}/GENZ2023/shp/",
    "tl_2023_us_primaryroads.zip": f"{CENSUS}/TIGER2023/PRIMARYROADS/",
    "ne_10m_admin_0_countries_lakes.zip": f"{NE}/cultural/", "ne_10m_populated_places.zip": f"{NE}/cultural/",
    "ne_10m_lakes.zip": f"{NE}/physical/",
    "2023_Gaz_place_national.zip": "https://www2.census.gov/geo/docs/maps-data/data/gazetteer/2023_Gazetteer/",
    "sub-est2023.csv": "https://www2.census.gov/programs-surveys/popest/datasets/2020-2023/cities/totals/",
}
METRE = 1 / 40_075_017 / math.cos(math.radians(38))
WEST, SOUTH, EAST, NORTH = -180, 7, -50, 74


def merc(xy):
    lon, lat = np.asarray(xy, float)[:, 0], np.radians(np.asarray(xy, float)[:, 1])
    return np.column_stack([(lon + 180) / 360, 0.5 - np.arcsinh(np.tan(lat)) / (2 * math.pi)])


ORIGIN = merc([(-98.0, 39.0)])[0]


def fetch(name):
    path = SRC / name
    if not path.exists():
        urllib.request.urlretrieve(URLS[name] + name, path)
    return path


def load(name, keep=lambda r: True):
    for item in shapefile.Reader(str(fetch(name)), encoding="utf-8").iterShapeRecords():
        record = item.record.as_dict()
        if keep(record):
            yield record, item.shape


def area(items):
    window = box(WEST, SOUTH, EAST, NORTH)
    for record, geometry in items:
        clipped = shapely.make_valid(shape(geometry)).intersection(window)
        if not clipped.is_empty:
            yield record, shapely.transform(clipped, merc)


def polygons(geometry):
    return [g for g in shapely.get_parts(geometry) if g.geom_type == "Polygon"]


def lines(geometry):
    if geometry.geom_type == "MultiLineString":
        geometry = linemerge(geometry)
    return [g for g in shapely.get_parts(geometry) if g.geom_type == "LineString"]


def shared_edges(coverage):
    """Edges two members of a coverage have in common, each once."""
    seen = defaultdict(int)
    for geometry in coverage:
        for polygon in polygons(geometry):
            for ring in [polygon.exterior, *polygon.interiors]:
                c = np.asarray(ring.coords)
                for a, b in zip(map(tuple, c), map(tuple, c[1:])):
                    seen[min(a, b), max(a, b)] += 1
    return np.array([a + b for (a, b), n in seen.items() if n > 1])


def segments(geoms):
    return np.vstack([np.hstack([c[:-1], c[1:]]) for c in (np.asarray(g.coords) for g in geoms)])


counties = list(area(load("cb_2023_us_county_500k.zip")))
simple = shapely.coverage_simplify([g for _, g in counties], 160 * METRE)
by_state = defaultdict(list)
for (record, _), geometry in zip(counties, simple):
    by_state[record["STUSPS"]].append(geometry)
states = [shapely.coverage_union_all(g) for g in by_state.values()]
state_lines = shared_edges(states)
state_set = {tuple(e) for e in state_lines}
county_lines = np.array([e for e in shared_edges(simple) if tuple(e) not in state_set])

us = unary_union(states)
countries = list(area(load("ne_10m_admin_0_countries_lakes.zip")))
ne_us = unary_union([g for r, g in countries if r["ADM0_A3"] == "USA"])
abroad = unary_union([g for r, g in countries if r["ADM0_A3"] not in ("USA", "PRI", "VIR")])
border = ne_us.boundary.intersection(abroad.buffer(20 * METRE))
seam = border.buffer(5000 * METRE)
lakes = unary_union([g for r, g in area(load("ne_10m_lakes.zip", lambda r: r["scalerank"] <= 4))
                     if r["name"] not in ("Lake Superior", "Lake Michigan", "Lake Huron", "Lake Erie", "Lake Ontario")])
land = unary_union([us, abroad.simplify(200 * METRE), seam]).difference(lakes)
land = unary_union([p for p in polygons(land) if p.area > (900 * METRE) ** 2]).simplify(60 * METRE)
national = us.boundary.intersection(seam)

vertices, indices = [], []
for polygon in polygons(land):
    rings = [np.asarray(r.coords)[:-1] for r in [polygon.exterior, *polygon.interiors]]
    points = np.vstack(rings)
    tris = mapbox_earcut.triangulate_float64(points, np.cumsum([len(r) for r in rings]).astype(np.uint32))
    indices.append(tris + sum(map(len, vertices)))
    vertices.append(points)
vertices, indices = np.vstack(vertices) - ORIGIN, np.concatenate(indices).astype("<u4")

roads = []
for _, geometry in load("tl_2023_us_primaryroads.zip", lambda r: r["RTTYP"] == "I"):
    line = shapely.transform(shape(geometry), merc).simplify(90 * METRE)
    roads.append(line)
merged = linemerge([part for r in roads for part in lines(r)])

coast = segments([shapely.LineString(r.coords) for p in polygons(land) for r in [p.exterior, *p.interiors]])
layers = [coast, county_lines, np.vstack([state_lines, segments(lines(national))]), segments(lines(merged))]

CELL = 1 / 96
chunks, table = [], []
start = 0
for layer, segs in enumerate(layers):
    cells = defaultdict(list)
    for s in segs - np.tile(ORIGIN, 2):
        cells[int(s[0] // CELL), int(s[1] // CELL)].append(s)
    for members in cells.values():
        m = np.array(members)
        lo, hi = np.minimum(m[:, :2], m[:, 2:]).min(0), np.maximum(m[:, :2], m[:, 2:]).max(0)
        table.append(struct.pack("<4f3I", *lo, *hi, layer, start, len(m)))
        chunks.append(m.astype("<f4"))
        start += len(m)

with open(OUT / "basemap.bin", "wb") as f:
    f.write(struct.pack("<4I", len(vertices), len(indices), len(table), start))
    f.write(vertices.astype("<f4").tobytes() + indices.tobytes() + b"".join(table) + np.vstack(chunks).tobytes())
print("land", len(vertices), len(indices) // 3, "segments", [len(x) for x in layers], "cells", len(table))

# Natural Earth ranks cities by metro population; Census adds every incorporated US town.
places = {}
metros = []
for r, _ in load("ne_10m_populated_places.zip", lambda r: r["ADM0_A3"] in ("USA", "PRI", "CAN", "MEX", "CUB", "BHS")):
    lon, lat = r["LONGITUDE"], r["LATITUDE"]
    if WEST < lon < EAST and SOUTH < lat < NORTH:
        metros.append((r["NAME"], lat, lon, int(r["POP_MAX"])))
populations = {r["STATE"] + r["PLACE"]: int(r["POPESTIMATE2023"])
               for r in csv.DictReader(open(fetch("sub-est2023.csv"), encoding="latin-1")) if r["SUMLEV"] == "162"}
with zipfile.ZipFile(fetch("2023_Gaz_place_national.zip")) as z:
    gazetteer = z.read(z.namelist()[0]).decode("utf-8-sig")
for r in csv.DictReader(io.StringIO(gazetteer), delimiter="\t"):
    r = {k.strip(): v.strip() for k, v in r.items() if k}
    population = populations.get(r["GEOID"], 0)
    if population < 1500:
        continue
    name = r["NAME"].removesuffix(" (balance)")
    for suffix in (" city", " town", " village", " borough", " municipality", " metropolitan government", " metro government",
                   " consolidated government", " unified government", " urban county"):
        name = name.removesuffix(suffix)
    if "(balance)" in r["NAME"] or "government" in r["NAME"] or "urban county" in r["NAME"]:
        name = name.split("-")[0].split("/")[0]
    lat, lon = float(r["INTPTLAT"]), float(r["INTPTLONG"])
    if WEST < lon < EAST:
        places[name, round(lat, 4), round(lon, 4)] = population
for name, lat, lon, population in metros:
    twin = next((k for k in places if k[0] == name and abs(k[1] - lat) < 0.4 and abs(k[2] - lon) < 0.4), None)
    key = twin or (name, round(lat, 4), round(lon, 4))
    places[key] = max(places.get(key, 0), population)
ranked = sorted(places.items(), key=lambda p: -p[1])
(OUT / "places.tsv").write_text("".join(f"{n}\t{a}\t{o}\t{p}\n" for (n, a, o), p in ranked))

request = urllib.request.Request("https://api.weather.gov/radar/stations", headers={"User-Agent": "doppler-basemap"})
sites = []
for f in json.load(urllib.request.urlopen(request))["features"]:
    p, (lon, lat) = f["properties"], f["geometry"]["coordinates"]
    if p["stationType"] == "WSR-88D" and -180 < lon < -60:
        sites.append((p["id"], p["name"], round(lat, 5), round(lon, 5), round(p["elevation"]["value"])))
(OUT / "sites.tsv").write_text("".join("\t".join(map(str, s)) + "\n" for s in sorted(sites)))
print("places", len(places), "sites", len(sites))
