# field_notes 範例模組

在 Windows 發行包根目錄開啟 PowerShell。確認 `voxel_client.exe` 與 `assets` 資料夾在同一層。以下指令都從這裡執行，無需修改 `assets/base`。

## 驗證繁中與英文

```powershell
.\voxel_client.exe --assets .\assets --mod field_notes --check-assets
.\voxel_client.exe --assets .\assets --mod field_notes --lang en-US --check-assets
```

`--check-assets` 會印出 JSON 後退出，不開視窗。兩次的 `follow` 都應為 `true`，其餘欄位可對照下表。

| language | scene | editor_title |
|---|---|---|
| zh-TW | 裝甲車組訓練 | 訓練地圖編輯器 |
| en-US | Armour drill | Training map editor |

## 啟動與恢復預設

依序啟動繁中遊戲、英文編輯器及原版遊戲。每次關閉視窗後再執行下一行。

```powershell
.\voxel_client.exe --mod field_notes --lang zh-TW
.\voxel_client.exe --mod field_notes --lang en-US --editor
.\voxel_client.exe
```

省略 `--mod` 和 `--lang` 即可恢復原版的繁中介面與關閉跟隨鏡頭的設定。模組可留在原處。

## 覆寫規則

程式先讀 `assets/base`，再依命令列上的 `--mod` 順序套用各模組。同一檔案或語系鍵出現多次時，以最後提供的模組為準。

- `assets/mods/field_notes/config/preview.ron` 整份取代原設定。範例預設 `language: "zh-TW"` 並啟用跟隨鏡頭。改為 `language: "en-US"` 可預設使用英文。命令列的 `--lang` 優先於檔案設定。
- `assets/mods/field_notes/locale/zh-TW.txt` 與 `en-US.txt` 僅覆寫 `hud.scene` 和 `editor.title`。其餘文字沿用前一層。修改後重新啟動即可生效。
