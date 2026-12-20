"""Bake geodetic inputs to integer game coordinates, without runtime network access."""
from collections import Counter
from pathlib import Path
import json
from shapely import Polygon, STRtree, box

BASE = Path(__file__).resolve().parents[1] / "assets" / "paris"


def project(p):
    return [round(x * 8) + 4000 for x in p]


def polygon(row):
    return Polygon(row["outer"], row["holes"]).buffer(0)


def main():
    osm, ign = [json.loads((BASE / f"{name}.json").read_text(encoding="utf8"))
                for name in ("osm", "ign")]
    shapes = [polygon(row) for row in ign["buildings"]]
    tree = STRtree(shapes)
    counts = Counter()
    bounds = box(-250, -250, 250, 250)
    for row in osm["buildings"]:
        footprint = polygon(row).intersection(bounds)
        overlap, index = max(((footprint.intersection(shapes[i]).area, int(i))
                              for i in tree.query(footprint)), default=(0, -1))
        # French reference heights generally stop at the eaves.
        if overlap >= max(4, footprint.area * 0.4):
            height = ign["buildings"][index]["height"] + 3
            source = "IGN + roof allowance"
        elif row["height"]:
            height, source = row["height"], "OSM"
        else:
            height, source = (20 if footprint.area > 80 else 8), "fallback"
        counts[source] += 1
        row["source"] = source
        row["height"] = min(384, max(32, round(height * 8)))
        row["outer"] = list(map(project, row["outer"]))
        row["holes"] = [list(map(project, ring)) for ring in row["holes"]]
    for row in osm["roads"]:
        row["points"] = list(map(project, row["points"]))
        row["width"] = round(row["width"] * 8)
    osm["trees"] = list(map(project, osm["trees"]))
    osm["elevation"] = [[round(m * 100) for m in row] for row in ign["elevation"]]
    (BASE / "recipe.json").write_text(json.dumps(osm, separators=(",", ":")), encoding="utf8")
    print(counts)


if __name__ == "__main__":
    main()
