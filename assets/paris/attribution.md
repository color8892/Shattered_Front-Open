# Paris / Arc de Triomphe

© [OpenStreetMap contributors](https://www.openstreetmap.org/copyright).
The derived database in [osm.json](osm.json) is available under the
[Open Database License 1.0](https://opendatacommons.org/licenses/odbl/1-0/).

[Original XML query](https://api.openstreetmap.org/api/0.6/map?bbox=2.2903,48.8707,2.2997,48.8769)
retrieved 2026-12-20 local time. Input SHA-256
`9ffdd263ad1c869c415990641dab07511ef4c7168bfd3d51c9b36d6dfbfc4ba6`.
Save the query response as center.osm and run
`python tools/paris_osm.py center.osm` from the repository root to refresh.
Generated using Python 3.12, pyproj 3.8.0 and Shapely 2.2.0.
The live query changes with map edits.

All coordinates are metres east and south of 2.295° E, 48.8738° N using
a WGS84 azimuthal equidistant projection. The square extends 250 m each
way. The larger source bounds allow complete building outlines at edges.

- 258 building polygons intersect the square, with 36 interior rings.
  Rings close implicitly. Underground stations, roof-only ways and the
  separately modelled triumphal arch are excluded. Heights use OSM height,
  then an estimate of 3 m per mapped storey. Zero means unknown (85 polygons).
- 106 surface road polylines clipped to the square exclude footpaths,
  cycleways and tunnels. Widths use mapped width, then 3 m per lane, then
  a class estimate of 4–12 m as defined in the converter.
- 683 individual mapped tree nodes lie inside the square.

IGN RGE ALTI® and BD TOPO® © IGN, extracted 2026-12-20, Licence Ouverte 2.0
https://www.etalab.gouv.fr/licence-ouverte-open-licence/
https://www.data.gouv.fr/datasets/rge-alti-r
https://www.data.gouv.fr/datasets/bd-topo-r
Combined database recipe.json (OSM + IGN) is provided under ODbL 1.0.
Run python tools/bake_paris.py to regenerate the integer geometry from osm.json and ign.json.
