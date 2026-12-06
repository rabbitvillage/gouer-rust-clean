# 名片內建底圖（assets/cardart）

黑金、毛玻璃、終端三張內建底圖（以及不再使用的舊毛玻璃）是用 OpenAI Codex（`codex exec`，模型 gpt-5.6-terra，內建 imagegen 圖片生成）產生的**原創圖**（提示詞由本專案撰寫，存在 Docs/design/名片素材提示詞/），不是從任何網站、參考名片或其他機器人複製來的，也不含文字、人物或標誌。產圖由使用者授權：09-25 使用者要求美術素材一律用 Codex 產；黑金、毛玻璃兩張是 2026-09-28 18:00（日本時間）使用者授權「調用 Codex 進行圖片生成」後產出。

金環那張（blackgold-background.png）是使用者 09-26 提供、業主從「商務風」八張候選裡選定的第 7 張；**產生方式與提示詞都沒有紀錄**（不能確定是否由 Codex 產生），待使用者確認後補上。

| 檔案 | 版式 | 產生日期 | 提示詞 |
| --- | --- | --- | --- |
| blackgold-horizon-background.jpg | 黑金『black_gold』 | 2026-09-28 | Docs/design/名片素材提示詞/blackgold-horizon-background.txt |
| glass-horizon-background.jpg | 毛玻璃『glass』 | 2026-09-28 | Docs/design/名片素材提示詞/glass-horizon-background.txt |
| terminal-background.png | 終端『terminal』 | 2026-09-25 | Docs/design/名片素材提示詞/terminal-background.txt |
| blackgold-background.png | 金環『gold_ring』（檔名沿用舊黑金） | 2026-09-26 | 使用者提供的「商務風」八張候選之第 7 張（業主選定）；產生方式與提示詞沒有紀錄，待使用者確認 |
| glass-background.png | 舊毛玻璃（09-28 起不再使用，檔案保留） | 2026-09-25 | Docs/design/名片素材提示詞/glass-background.txt |

- 業主 09-28 傳來的參考名片只拿來對照版面；它的背景美術與業主個資都**沒有**放進本專案。
- 黑金、毛玻璃兩張由 Codex 產出的 PNG 以 macOS 內建 `sips` 轉成品質 95 的 JPEG 後內建（尺寸 1280×650 不變），重產步驟見 [名片素材規格](../../Docs/design/名片素材規格.md)「產圖」。

## 內建底圖庫的六張尊貴底圖（assets/cardart/gallery/，2026-10-19；10-19 晚起內建進程式，1.1 補四十八）

六張黑金版式的替換底圖（vip-obsidian-marble、vip-gold-geometry、vip-violet-nebula、vip-carbon-gold、vip-emerald-gold、vip-crimson-gold）同樣是用 OpenAI Codex（`codex exec`，codex-cli 0.162.1，模型 gpt-5.6-terra，內建 imagegen）依本專案撰寫的提示詞（Docs/design/名片素材提示詞/vip-*.txt）產生的**原創圖**，不含文字、人物或標誌，不是從任何網站或其他名片複製。產圖由使用者 2026-10-19 授權（「調用 codex 多產幾個替換用的風格（給尊貴用的）」）。Codex 產出 930×472 PNG 後自行用 sips 放大到 1280×650，本專案再轉成 JPEG 品質 95 收錄。10-19 晚起以 `include_bytes!` 內建進程式（`src/content/card.rs` 的 `PRESETS`），放在素材頁的「內建底圖庫」給各群自己挑；沒挑的群仍用原本的內建預設圖。`Docs/design/名片素材候選-20261019/樣張/` 是用 examples/card_art_preview.rs 在這些底圖上畫的示範名片（假資料）。
