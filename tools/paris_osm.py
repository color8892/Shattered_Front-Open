"""Extract Arc de Triomphe surroundings from a local OSM map XML response."""
import json
from pathlib import Path
import sys
import xml.etree.ElementTree as ET

from pyproj import Proj
from shapely import LineString, MultiLineString, Point, box, build_area, get_parts

AREA = box(-250, -250, 250, 250)
PROJ = Proj(proj="aeqd", lon_0=2.295, lat_0=48.8738, ellps="WGS84")
WIDTH = {"primary": 12, "secondary": 9, "tertiary": 7, "residential": 6,
         "unclassified": 6, "service": 4}


def tags(element):
    return {t.attrib["k"]: t.attrib["v"] for t in element.findall("tag")}


def number(value):
    try:
        return float(value.removesuffix("m").strip())
    except (ValueError, AttributeError):
        return 0


def coords(line):
    return [[round(x, 3), round(z, 3)] for x, z in line.coords]


def extract(root):
    buildings, roads, trees = [], [], []
    nodes, ways = {}, {}
    for node in root.findall("node"):
        x, north = PROJ(float(node.get("lon")), float(node.get("lat")))
        nodes[node.get("id")] = (x, -north)
        if tags(node).get("natural") == "tree" and AREA.covers(Point(x, -north)):
            trees.append([round(x, 3), round(-north, 3)])

    def add_building(lines, t):
        height = number(t.get("height")) or 3 * number(t.get("building:levels"))
        for poly in get_parts(build_area(MultiLineString(lines))):
            if poly.intersects(AREA):
                buildings.append(dict(outer=coords(poly.exterior)[:-1],
                                      holes=[coords(h)[:-1] for h in poly.interiors],
                                      height=height))

    def building(t):
        return (t.get("building") not in (None, "no", "roof", "triumphal_arch")
                and t.get("location") != "underground" and number(t.get("layer")) >= 0)

    for way in root.findall("way"):
        line = LineString([nodes[n.get("ref")] for n in way.findall("nd")])
        ways[way.get("id")] = line
        t = tags(way)
        road = t.get("highway")
        if (road in WIDTH and t.get("tunnel", "no") == "no"
                and t.get("area") != "yes" and number(t.get("layer")) >= 0):
            width = number(t.get("width")) or 3 * number(t.get("lanes")) or WIDTH[road]
            for part in get_parts(line.intersection(AREA)):
                if part.length:
                    roads.append(dict(points=coords(part), width=width))

    outlines = set()
    for relation in root.findall("relation"):
        t = tags(relation)
        if building(t) and t.get("type") == "multipolygon":
            refs = [m.get("ref") for m in relation.findall("member")
                    if m.get("type") == "way" and m.get("role") in ("outer", "inner", "")]
            if refs and all(ref in ways for ref in refs):
                add_building([ways[ref] for ref in refs], t)
                outlines.update(m.get("ref") for m in relation.findall("member")
                                if m.get("role") == "outer")
            elif any(ways[r].intersects(AREA) for r in refs if r in ways):
                raise ValueError(f"Incomplete building {relation.get('id')}, enlarge bbox")

    for way in root.findall("way"):
        key = way.get("id")
        if key not in outlines and building(tags(way)) and ways[key].is_closed:
            add_building([ways[key]], tags(way))
    return dict(buildings=buildings, roads=roads, trees=trees)


if __name__ == "__main__":
    data = extract(ET.parse(sys.argv[1]).getroot())
    print({key: len(items) for key, items in data.items()})
    output = Path(__file__).resolve().parents[1] / "assets/paris/osm.json"
    output.write_text(json.dumps(data, allow_nan=False, separators=(",", ":")), encoding="utf8")
