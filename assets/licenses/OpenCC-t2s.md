# assets/t2s.json 的來源與授權

- 來源：OpenCC（Open Chinese Convert）<https://github.com/BYVoid/OpenCC>，檔案 `data/dictionary/TSCharacters.txt`（繁體轉簡體單字表）。
- 版本：該檔最後一次提交 5c764a5a886f46eb365656ed91a0410d7162fac6（2026-09-16）；2026-09-27 下載，原檔 SHA-256 為 9ff46a7d30e5765375eb13d33f2b03a34d298913caf2b120380679f33ae1642d。
- 轉換方式：每行「繁體字<Tab>簡體字（可有多個，以空白分隔）」取第一個簡體字，與原字相同者不列入，存成 JSON 物件（繁體字 → 簡體字），共 3221 字。這是 OpenCC 單字表的改寫形式，不含詞組表。
- 授權：Apache License 2.0，全文見同資料夾 [Apache-2.0.txt](Apache-2.0.txt)。Copyright (c) Carbo Kuo 與 OpenCC 貢獻者。

# assets/t2s_phrases.json 的來源與授權（09-29 加入詞組轉換）

- 來源：同上 OpenCC 官方 GitHub <https://github.com/BYVoid/OpenCC>，全部取自提交 **2939943bd6f4d459b46d7fdcf07a885ab3f01761**（2026-09-27，下載當天的最新提交）的 `data/dictionary/`，也就是 `data/config/tw2sp.json`（台灣正體轉大陸簡體、含詞組）用到的表。2026-09-29 以 `https://raw.githubusercontent.com/BYVoid/OpenCC/<提交>/data/dictionary/<檔名>` 下載（使用者 09-28 同意下載）。

| 檔案 | 最後一次修改它的提交 | 原檔 SHA-256 | 在 JSON 裡 |
| --- | --- | --- | --- |
| TSPhrases.txt（繁體詞組轉簡體） | 528ae2624972301649fbd00bbd837ce4e085650b（2026-09-25） | fce978bb4c5f3b06f093147a7d7ebfdd60f9a34fd9c8b05806a136b0e1317986 | `phrases`，480 條 |
| TWPhrasesRev.txt（台灣用語轉大陸用語） | 7e7f746d5c870a122339e43696a7974c91e567bf（2026-08-14） | 2c13969308cf4b9216cfb0145cefb9da96c5d0329a393850c2a63b341caaf4bd | `taiwan[0]`，810 條 |
| TWVariantsRevPhrases.txt（台灣異體字詞組） | 0c547cba345443ea6304e3a6a4e0e4d6479cbea8（2026-08-05） | 5ebfb4bdc938c2b14e01ace378988d5d3dc12462b3496ef1d424951ccd371256 | `taiwan[1]`，1128 條 |
| TWVariants.txt（台灣異體字，反轉成 TWVariantsRev） | e02cb540b9f98b2da7868b4e8f7b43f88bacadc5（2026-09-20） | 245b94eb5842957e735dd44b7e7d4ff469a3643126cc8fa511adda5281e9cb86 | `taiwan[2]`，40 條 |
| TSCharacters.txt（單字，已是 assets/t2s.json） | — | 9ff46a7d30e5765375eb13d33f2b03a34d298913caf2b120380679f33ae1642d（與上面 09-27 下載的完全相同，t2s.json 不用改） | — |

- 轉換方式：`python3 Docs/design/opencc-phrases.py <下載的資料夾>`（腳本先核對上表的 SHA-256）。每條「鍵<Tab>值（可多個，以空白分隔）」取第一個值，照 OpenCC 的做法；TWVariantsRev 在 OpenCC 是建置時由 TWVariants 反轉產生（`data/scripts/common.py` 的 swap，含 `# @reverse-prefer:` 指定的優先值），腳本用同樣的規則反轉。產出 JSON 的 SHA-256：559d8baab27ca6932f301b84befa363af22de37b1de85169b0ed49764afe2396（59,753 位元組）。
- 程式怎麼用（src/bot/lang.rs 的 `localize`，照 tw2sp 的順序）：先用 TSPhrases 切段（詞組自成一段，其餘相連的字一段），每段先做台灣用語與異體字（三張表依序，第一張有對上的就用它的最長匹配），再做繁體詞組最長匹配，最後逐字轉。
- 與 OpenCC 原設定不同的地方：
  1. **不用 TSCharactersExt**（tw2sp 裡標了 may_output_tofu 的擴充字表，會轉出很多字型沒有的罕用字），只用 t2s.json 的常用對應。
  2. **不做 CJK 相容字正規化**（tw2sp 的 normalization 步驟；機器人寫死的訊息裡沒有相容字）。
  3. **程式裡的 `KEEP` 清單**（16 個詞：查詢、啟用、開啟、執行、複製、資料、智慧、程序、行程、文件、物件、社群、核心、整合、影像、序列）不做台灣轉大陸：OpenCC 把它們換成電腦用語（查詢→查找、啟用→激活、開啟→打開、執行→運行、複製→拷貝、智慧→智能、程序→進程…），但大陸也照樣這樣說，換了反而不通順；智慧是入群驗證模式的名字。以它們開頭的較長詞條（例如資料庫→數據庫）照常轉。這是暫定做法，要增減就改 `KEEP`，不要改產生的 JSON。
- 比對用的 `lang::fold`（違禁詞、口令、簽到詞等兩種寫法都認）只逐字轉、不轉詞組，行為和 09-27 版相同。
- 授權：Apache License 2.0，全文見同資料夾 [Apache-2.0.txt](Apache-2.0.txt)。Copyright (c) Carbo Kuo 與 OpenCC 貢獻者。JSON 是這些詞表的改寫形式（只留第一個值、合併成一個檔案），來源與改動記在本檔。
