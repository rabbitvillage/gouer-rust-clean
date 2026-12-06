# 語音驗證素材（assets/voice）

入群驗證「語音」模式（整合計畫步驟 8）用的 21 個聲音檔：普通話與英文的 0–9 各一段，加一段靜音。機器人把它們內嵌進程式（src/moderation/voice.rs 的 `include_bytes!`），每次出題時把 4 個數字的 Opus 封包依序接起來、中間塞隨機長度的靜音，重新封裝成一個 Ogg/Opus 語音訊息送出；執行時不需要任何外部服務或語音程式。

## 來源

- **全部由 espeak-ng 合成**（eSpeak NG 1.52.0，Homebrew 安裝在開發者的 Mac；09-28 使用者同意安裝）。中文用 `cmn`（普通話）朗讀「零一二三四五六七八九」，英文用 `en` 朗讀 zero … nine；語速每分鐘 140 詞（`-s 140`，預設 175，放慢比較清楚）。
- 沒有真人錄音，也**沒有用 macOS 的 `say`**（Apple 語音的授權禁止商用再散布）。
- 合成後用 Python 標準函式庫切掉頭尾的無聲部分（振幅 400／32767 以下，前後各留 20 毫秒），再用 opusenc（opus-tools 0.2，libopus 1.6.1）編碼：`--bitrate 24 --framesize 20 --downmix-mono --padding 0 --serial 1`，也就是單聲道、每個封包 20 毫秒、不留標籤空白、固定串流序號。
- 靜音檔是 0.2 秒的全零 48 kHz 單聲道 WAV，用同樣參數編碼；程式只取其中一個 20 毫秒的靜音封包重複使用。

## 授權

- **espeak-ng 本身是 GPL-3.0-or-later**（部分資料檔另有 Apache-2.0、BSD-2-Clause、Unicode 授權）。本專案**沒有**內含、連結或散布 espeak-ng 的程式或語音資料，只內含它**合成出來的聲音檔**。
- 這些聲音檔是 espeak-ng 執行後的**輸出**：依 GPL 常見問答，程式的輸出不受該程式的 GPL 約束，除非輸出裡含有程式本身受著作權保護的部分；espeak-ng 是共振峰合成，輸出的是它算出來的波形，不是複製它的程式碼或錄音。因此本專案把這些聲音檔當作可隨機器人一起散布、商用的素材。這是開發者依公開授權條款的理解，不是法律意見；若業主或使用者有疑慮，可以改用真人錄音（見下）。
- opusenc（opus-tools，BSD-2-Clause）與 libopus（BSD-3-Clause）只用來編碼，編出來的位元串流同樣是工具的輸出，不帶這兩者的授權義務。
- 程式裡重新封裝 Ogg 的部分（頁面、CRC、封包長度）是本專案自己寫的，沒有引用 libogg 的程式碼。

## 重新產生

在 repo 根目錄執行（需要 espeak-ng 與 opus-tools）：

```bash
python3 Docs/design/voice-assets.py
```

同樣的工具版本會產生一模一樣的位元組（2026-09-29 連續兩次產生的 21 個檔案 SHA-256 全部相同）；重跑後 `git status` 沒有變動就表示素材未變。腳本會印出每個檔案的長度、大小與 SHA-256 前 16 碼。換了 espeak-ng 或 libopus 版本，位元組可能不同，但格式不變；重新產生後跑 `cargo test`（`ogg_crc_and_opus_durations`、`voice_is_a_valid_ogg_opus_of_the_spoken_digits`）確認每頁 CRC、單聲道與 20 毫秒封包仍然成立。

## 換成真人錄音

業主想用真人聲音時：錄 0–9 各一段（每段只唸一個數字，頭尾不要留太長空白），轉成 WAV 後用上面同一行 opusenc 參數編碼，覆蓋 `assets/voice/zh/0.opus`…`9.opus`（英文放 `en/`），再重新編譯。程式會在啟動後第一次出題時檢查每個檔案是單聲道 Ogg/Opus，不合格時語音題會出錯（測試也會擋下）。

## 檔案（2026-09-29 產生）

| 檔案 | 內容 | 長度 | 大小 | SHA-256 前 16 碼 |
| --- | --- | --- | --- | --- |
| zh/0.opus | 零 | 0.48 秒 | 1915 B | 688a74ca90e941fd |
| zh/1.opus | 一 | 0.31 秒 | 2365 B | 8137214b6af5050d |
| zh/2.opus | 二 | 0.31 秒 | 2265 B | 344867592e443316 |
| zh/3.opus | 三 | 0.42 秒 | 1594 B | 60dcb94659e12efa |
| zh/4.opus | 四 | 0.35 秒 | 1360 B | 5f1c7a06aa047454 |
| zh/5.opus | 五 | 0.38 秒 | 2829 B | 8f4c7329353a074f |
| zh/6.opus | 六 | 0.32 秒 | 1457 B | fbbbdb28d979225b |
| zh/7.opus | 七 | 0.39 秒 | 1486 B | b43a078df8e8f7ab |
| zh/8.opus | 八 | 0.30 秒 | 1135 B | 9d2e5a1e054c6c80 |
| zh/9.opus | 九 | 0.41 秒 | 1575 B | 68de132c04ab219c |
| en/0.opus | zero | 0.56 秒 | 2169 B | 4182705676aa1448 |
| en/1.opus | one | 0.43 秒 | 1690 B | 7451a98407ba4b0d |
| en/2.opus | two | 0.39 秒 | 1583 B | 1c001d76476dca37 |
| en/3.opus | three | 0.41 秒 | 1668 B | 2a37713b26899681 |
| en/4.opus | four | 0.48 秒 | 1857 B | c5d1333a667f198d |
| en/5.opus | five | 0.55 秒 | 1984 B | aec09521cf6896a3 |
| en/6.opus | six | 0.50 秒 | 1902 B | 2e68210b7219bc12 |
| en/7.opus | seven | 0.57 秒 | 2137 B | 477e30b789b16e7b |
| en/8.opus | eight | 0.36 秒 | 1403 B | 0e9d472e0d7445bc |
| en/9.opus | nine | 0.53 秒 | 2076 B | 15b70cf3f22154cb |
| silence.opus | 靜音 | 0.20 秒 | 315 B | 8a576123f5296d5c |

長度是切掉頭尾無聲後、編碼前的長度。合計約 36 KB。

## 限制（暫定做法）

同一個數字每次送出的 Opus 封包位元組完全相同，只有數字間的靜音長度隨機，可以被指紋比對或語音辨識破解；語音模式的防機器人強度有限，偏向無障礙與多一種選擇。之後要加強，可以每個數字多產生 2–3 種版本（不同語速或音高）隨機挑選。

Telegram Premium 成員可以在隱私設定限制誰能傳語音訊息給他；這時私聊的語音題會被平台拒收（400 VOICE_MESSAGES_FORBIDDEN）。機器人會把同一段錄音改成檔案（verify.ogg，sendDocument）重送一次，說明文字與「🔄 换一段」不變（src/runtime.rs 的 record_result、src/moderation/auth.rs 的 voice_as_file）。檔案在各版 Telegram 能不能直接播放要部署後實測；播不了的成員得下載後播放，或逾時被處置，因此大群建議改用驗證碼。群內作答不受這個設定影響。
