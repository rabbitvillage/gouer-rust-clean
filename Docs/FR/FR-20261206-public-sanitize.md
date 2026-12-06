# FR-20261206：公開版去敏感化（gouer-rust）

## 1. 這次改了什麼

### 移除的內容（不進公開版）
- 內部交接與進度：`HANDOFF.md`、`Docs/FR/ACTIVE.md`、`Docs/FR/ARCHIVE-2026.md`、`Docs/TODO.md`、`Docs/acceptance.md`。
- 客戶專屬資料：使用說明書與截圖、影片工具（`Docs/manual/`）、驗收測試報告（`Docs/testing/`）、客戶需求核表、功能落差表、權限問卷答案、功能解構心智圖、客製化修改註記、權限分組模型、廣播需求紀錄、現況說明書與權限層級樹預覽、群名片 v1 參考資料（`參考資料/`）。
- 部署與維運文件：各主機部署、復元點、遷移與更換業主、查號服務、業主私聊教學、轉告業主訊息、功能樹網站與權限問卷網站說明、AI 服務實測、改寫分項修訂詳錄；對應的 custom-queries（開發與部署檢查、遷移、驗收、說明書、教學影片、功能樹網站、權限問卷、權限分組現況掃描）。
- 客戶專屬網站：`website/feature-map`、`website/permission-form`（Cloudflare Workers，含客戶需求內容與網域）。
- 含真人資料或第三方版權圖的樣張：`Docs/design/名片頭像虛化樣張-20261103/`、`Docs/design/名片素材候選-20261019/樣張/`。
- 原專案分析中含報價與客戶對話的 `Gouer-main/Docs/Rust改寫與客製需求評估.md`。

### 替換的內容
- 主機路徑改成通用路徑（`/srv/gouer`、`/opt/gouer`），ssh 主機別名改由 `--host` 或環境變數 `GOUER_SSH_HOST` 提供。
- 客戶網域、內部網域改成 `example.com` 類佔位字；正式主機 IP 改成文件保留位址 `198.51.100.10`。
- 客戶案名、機器人帳號、群組名稱、成員名稱、第三方垃圾帳號名稱改成通用名稱（例如「示範群管」「示範群A」「demo_bot」）。
- custom-queries 裡的「查詢結果」段落（含真實群名、成員末四碼）刪除，保留查詢指令與解讀方式。
- `deploy/remote-upgrade.py` 的主機表改成通用範例（相鄰容器名稱不再透露其他服務）；`deploy/app-env.py` 的預設主機改讀 `GOUER_SSH_HOST`；`deploy/package.py` 不再打包已移除的部署文件。
- 範例程式（`examples/card_*_preview.rs`）的示範名片資料改成明顯的假資料。
- 測試裡看起來像金鑰的假值改成低熵假值，網址帳密的測試字串改成拼接寫法，避免掃描器誤判；測試語意不變。
- `README.md` 改寫成英文為主加繁體中文段落；`LICENSE` 補上共同作者與原專案版權；`.env.example` 補上程式實際會讀的選填變數；`.gitignore` 補齊。

## 2. 為什麼要改
準備以全新 git 歷史公開成新 repo。原 repo 含客戶識別、真實群組與成員資料、主機位址與維運細節，不能公開。

## 3. 修改前行為
- `deploy/app-env.py` 沒給 `--host` 時連到寫死的主機別名。
- `deploy/remote-upgrade.py` 只認兩個寫死的部署目錄，其中一台要求兩個特定相鄰容器健康。
- `deploy/package.py` 打包時包含一份主機部署文件。

## 4. 修改後行為
- `deploy/app-env.py`：主機別名來自 `--host` 或 `GOUER_SSH_HOST`，兩者都沒有就報錯結束（本機測試模式除外）。
- `deploy/remote-upgrade.py`：主機表是通用範例（`/srv/gouer` 帶兩個範例相鄰容器、`/opt/gouer` 無相鄰容器），實際使用前要依自己的主機修改。
- `deploy/package.py`：不再打包部署文件。
- 機器人本身（`src/`）只改了註解與單元測試裡的假值，執行行為不變。
- 部分保留文件內仍有指向已移除文件的連結，屬歷史紀錄，不影響程式。

## 5. 影響檔案
`README.md`、`LICENSE`、`.env.example`、`.gitignore`、`deploy/*.py`、`deploy/compose.yaml`、`deploy/identity-service/Dockerfile`、`examples/card_art_preview.rs`、`examples/card_blur_preview.rs`、`examples/dashboard_preview.rs`、`src/bot/broadcast.rs`、`src/bot/web.rs`、`src/bot/web_content.rs`、`src/dashboard/mod.rs`、`src/moderation/aiformat.rs`（註解與測試）、`tests/` 下多個測試檔（假資料名稱）、`tests/deployment/*.py`、`tests/load/join_flood.py`、`Docs/custom-queries/*`、`Docs/design/*`、`Docs/operations/*`、`Docs/previews/功能選單預覽.html`、`Gouer-main/Docs/*`，以及上列移除的檔案。

## 6. 是否影響交易、下單、風控或資料判斷
不涉及交易或下單。機器人的群管判斷、付款驗證（TRC-20 收款）與資料判斷邏輯沒有修改；只有部署輔助腳本的主機來源改成由使用者提供。
