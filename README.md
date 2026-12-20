# Shattered Front 破碎戰線 · Open

以巴黎凱旋門周邊為戰場的體素即時戰術遊戲。指揮步兵與裝甲車穿越可破壞的街區，安排火力、補給與傷員後送。

Shattered Front is a Windows tactical game prototype set in a destructible Paris district. Each side fields 50 infantry, one tank and three support vehicles. The 500 × 500 m battlefield runs at 30 simulation ticks per second with eight workers and a 30 FPS cap by default.

## 開始遊戲 / Quick start

Windows x64 · PowerShell 7 · Git with SHA-256 repository support · Rustup · MSVC C++ build tools and Windows SDK · Python 3.10+

~~~powershell
git clone -b master https://github.com/color8892/Shattered_Front-Open.git
cd Shattered_Front-Open
./play.ps1
~~~

首次執行會下載 [Rust 工具鏈](rust-toolchain.toml) 及相依套件。腳本會重新產生基礎測試模型及巴黎地圖，請勿將自訂作品存入 `assets/base/vox/` 或覆寫 `assets/mods/paris/maps/training.vmap`。按空白鍵開始，WASD 移動鏡頭，Q／E 旋轉。

The launcher builds the game and regenerates the test models and Paris training map. Keep custom assets outside those generated paths. Press Space to start, WASD to pan and Q/E to rotate. Run `./play.ps1 -CheckOnly` to build and validate content without opening a window.

Run `./play.ps1 -TourSmoke` for a short automated Paris rendering tour. Captures are written under `target/smoke-*/`. This checks the environment and renderer only.

**已知問題 / Known issue** — 巴黎戰鬥模式的自動右鍵定位檢查未通過。The separate battle smoke test reports that a right click did not resolve to the central ground tile. Battle input remains under investigation.

## 公開快照 / Public snapshots

此分支只發布審核過的快照，使用程式產生的測試模型。正式美術、內部紀錄和私人開發歷史未收錄。

The master branch contains reviewed snapshots with procedural test models. Production art and private development history are excluded. Sculta is not needed to play.

## 授權 / Licenses

程式採 MPL 2.0，美術保留權利。地圖資料另依原授權提供。

- [MPL 2.0](LICENSE) covers original software source, shaders, scripts, configuration and localization, including the model generator. The following notice applies to these files.

  > This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was not distributed with this file, You can obtain one at https://mozilla.org/MPL/2.0/.

- [Artwork rights](ASSETS_LICENSE.md) are reserved. Project prose has no separate reuse license unless stated.
- Map data © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright) and © IGN, RGE ALTI® and BD TOPO®. See [map credits](assets/paris/attribution.md) and [third-party notices](THIRD_PARTY_NOTICES.md).

[Roadmap](ROADMAP.md) · [Contributing](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md)
