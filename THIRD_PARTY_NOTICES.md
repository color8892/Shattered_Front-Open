# 第三方資料與軟體 / Third-party notices

## Paris map

| File under `assets/paris/` | Source and terms |
| --- | --- |
| [osm.json](assets/paris/osm.json) | © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright), [ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/) |
| [ign.json](assets/paris/ign.json) | RGE ALTI® and BD TOPO® © IGN, extracted 2026-12-20, [Licence Ouverte 2.0](https://www.etalab.gouv.fr/licence-ouverte-open-licence/) |
| [recipe.json](assets/paris/recipe.json) | Combined database derived from both sources, [ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/). Retain both credits. |

See [data provenance and regeneration instructions](assets/paris/attribution.md). Map data and third-party rights are excluded from the project's software and original artwork terms.

## Dependencies and tools

[Cargo.lock](Cargo.lock) pins Rust dependencies. Each dependency retains its own license. Before distributing binaries, check the licenses and notices for the versions and features actually included. Use `cargo metadata --locked --format-version 1` to locate package manifests and license files. This inventory is for the source repository and does not replace notices required in a packaged release.
