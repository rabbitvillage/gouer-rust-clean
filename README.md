# gouer-rust

A modular Telegram group-management bot written in Rust. It is a ground-up
rewrite of the Python project Gouer (MIT, by kugua311); the original source and its license are kept for reference
in [`Gouer-main/`](Gouer-main/).

> This repository is a sanitized public snapshot of a bot that was built for a
> private customer. Deployment records, customer requirements and operational
> notes have been removed; see
> [Docs/FR/FR-20261206-public-sanitize.md](Docs/FR/FR-20261206-public-sanitize.md).

## Features

- **Moderation** – join verification (math, buttons, voice digits, WebApp,
  optional identity-based auto-approval), banned words, spam/flood handling,
  speaking eligibility, timed deletion, AI-assisted review (OpenAI-compatible or
  custom HTTP templates).
- **Content** – welcome messages, keyword replies, rich text / media / buttons,
  scheduled posts with time zones, quick-publish material.
- **Engagement** – points ledger, check-in, lotteries and refunds, member cards
  rendered as images.
- **Payments** – paid items and paid bot clones verified on-chain (TRC-20 USDT),
  with idempotent activation.
- **Queries** – optional public-data lookups (TRON / TON addresses, quotes).
- **Admin surfaces** – in-chat menus and private-chat panels, plus an optional
  web dashboard served by the bot itself.
- **Runtime** – durable inbox and job queue, restart recovery, group-upgrade
  (`migrate_to_chat_id`) handling, a join-flood queue (floodgate), shared send
  rate limiting, log rate limiting, supervised background loops with a
  watchdog, `/healthz` and `/readyz` endpoints.

## Architecture

| Module | Responsibility |
|---|---|
| `src/bot` | Telegram updates, permission checks, buttons, multi-step settings, web dashboard pages |
| `src/moderation` | Join verification, banned words, spam, speaking rules, AI review |
| `src/content` | Text / media / buttons, keywords, welcome, scheduling, member cards |
| `src/engagement` | Points, check-in, lotteries, refunds |
| `src/payments` | Paid items, TRC-20 payment verification, clone activation |
| `src/db`, `migrations/` | Data layer and schema migrations (PostgreSQL in production, SQLite for local tests; the MySQL driver is kept for a future import tool) |
| `src/runtime.rs`, `src/supervisor.rs` | Inbox / job processing, scheduling, restart recovery, watchdog |
| `src/access.rs`, `src/ingress.rs` | Deployment scope (which chats/users are served) and raw update capture |
| `src/floodgate` | Join-flood queueing and the shared send rate limiter |
| `src/dashboard` | Optional web dashboard (Telegram login, per-group settings) |
| `assets/` | UI strings, dashboard front-end, card artwork, fonts, voice digits (embedded at build time) |
| `deploy/` | Docker Compose file and helper scripts for a self-hosted deployment |

## Requirements

- Rust 1.93 (or a compatible toolchain; `rust-version` in `Cargo.toml` is 1.88)
- PostgreSQL for production, or SQLite for local development
- A Telegram bot token from [@BotFather](https://t.me/BotFather)

## Setup

```sh
cp .env.example .env      # fill in BOT_TOKEN and anything else you need
mkdir -p data             # when using the default SQLite DATABASE_URL
cargo check --locked
cargo test --locked
cargo run --locked -- check-config
cargo run --locked -- migrate
cargo run --locked -- serve
```

Commands: `serve` (run), `migrate` (apply schema migrations), `check-config`,
`probe` (container health check), `capture-updates` (store pending updates and
list chat ids without processing them), `retry-migration` (retry a recorded
group upgrade).

The default mode `standby` only serves health checks. Set `GOUER_MODE=polling`
to receive and process updates. Never run two polling processes for the same
bot token.

### Docker

`Dockerfile` builds a slim runtime image; `deploy/compose.yaml` runs the app
with PostgreSQL. It expects `GOUER_IMAGE` and `GOUER_CONFIG_DIR` (a private
folder containing `app.env` and `postgres.env`) to be set.

## Environment variables

All configuration comes from environment variables (`.env` is read when
present). See [.env.example](.env.example) for comments on every variable.

| Variable | Required | Description |
|---|---|---|
| `BOT_TOKEN` | yes | Telegram bot token |
| `DATABASE_URL` | yes | `postgres://…` or `sqlite://data/gouer.db?mode=rwc` |
| `GOUER_MODE` | no | `standby` (default) or `polling` |
| `GOUER_ACCESS` | no | `restricted` (default; only listed chats/users), `managed` (any qualified admin can bind a group) or `all` |
| `GOUER_ALLOWED_CHATS` / `GOUER_ALLOWED_USERS` | for `restricted` | Comma-separated chat ids (negative) and user ids (positive) |
| `TENANT_ID` | no | Tenant name inside the database (default `main`) |
| `HEALTH_BIND` | no | Health endpoint bind address (default `127.0.0.1:8787`) |
| `TELEGRAM_API_BASE` | no | Bot API base URL |
| `ENCRYPTION_KEY` | for AI keys / clones | 32 random bytes, standard base64; encrypts stored AI keys and clone tokens. Do not rotate casually |
| `GOUER_OWNER_USERS` | no | Owner user ids (comma-separated) |
| `GOUER_PRINCIPAL_USERS`, `GOUER_ENGINEER_USERS` | no | Extra role lists (ads/payments principal, maintenance engineer) |
| `IDENTITY_API_BASE`, `IDENTITY_API_TOKEN` | no | Optional identity lookup service (see `deploy/identity-service/`) |
| `TRC20_RECEIVE_ADDRESS`, `CLONE_PRICES_USDT`, `TRC20_CONTRACT` | no | Paid clones via TRC-20 USDT |
| `TRON_API_BASE`, `TRON_API_KEY`, `TON_API_BASE`, `TON_API_KEY`, `QUOTE_API_BASE` | no | Public-data query services |
| `WEBAPP_URL`, `WEBAPP_BIND`, `WEBAPP_SHORT_NAME` | no | WebApp join verification |
| `DASHBOARD_BIND`, `DASHBOARD_URL`, `DASHBOARD_LOGIN_WIDGET`, `DASHBOARD_SESSION_DAYS` | no | Web dashboard |
| `GOUER_DEFAULT_LANGUAGE`, `GOUER_DEFAULT_TIMEZONE` | no | Defaults for users without a saved preference (built-in: `zh-TW`, `Asia/Taipei`) |
| `GOUER_PREMIUM_EMOJI`, `GOUER_BUTTON_STYLE`, `GOUER_BROADCAST_DAILY` | no | UI and broadcast options |
| `GOUER_STALL_SECONDS`, `GOUER_READY_MAX_BACKLOG`, `GOUER_READY_MAX_BACKLOG_AGE`, `GOUER_WATCHDOG_EXIT_SECONDS` | no | Watchdog and readiness thresholds |
| `RUST_LOG` | no | Log filter, e.g. `gouer=info` |

Helper scripts under `deploy/` and `Docs/custom-queries/` that talk to a remote
host take the SSH host alias from `--host` or `GOUER_SSH_HOST`; nothing in this
repository points at a real server.

## Tests

```sh
cargo test --locked                                   # Rust tests (SQLite)
python3 -m unittest discover -s tests/deployment      # deployment script tests
python3 -m unittest discover -s meta-tests/risk       # tests about the tests
```

## License and credits

MIT, see [LICENSE](LICENSE).

- Rust rewrite: rabbitvillage and takahashiyosuke (co-author).
- Original Python project Gouer: Copyright (c) 2026 kugua311, MIT
  ([Gouer-main/LICENSE](Gouer-main/LICENSE)).
- Bundled third-party assets keep their own licenses: Noto Sans SC (SIL OFL,
  `assets/fonts/LICENSE-OFL.txt`), OpenCC conversion tables (Apache-2.0,
  `assets/licenses/`), card artwork and voice digits (see `assets/licenses/`).

---

## 繁體中文說明

以 Rust 改寫的 Telegram 群組管理機器人，原型是 MIT 授權的 Python 專案 Gouer（作者 kugua311），原始碼與授權保留在 `Gouer-main/`。此 repo 是替客戶開發的機器人去敏感化後的公開版本，已移除部署紀錄、客戶需求與維運筆記。

- 功能：入群驗證、違禁詞、防洗版、發言資格、AI 審核；歡迎、關鍵字、定時發布；積分、簽到、抽獎、群名片；TRC-20 USDT 付費克隆；公開資料查詢；群內選單、私聊面板與網頁後台。
- 執行面：持久化收件匣與工作佇列、重啟恢復、群組升級銜接、防洪排隊、看門狗、`/healthz` 與 `/readyz`。
- 安裝：`cp .env.example .env` 填入 `BOT_TOKEN` 等設定，接著 `cargo run --locked -- migrate`、`cargo run --locked -- serve`。預設 `standby` 只開健康檢查，`GOUER_MODE=polling` 才會收發訊息。
- 設定全部走環境變數，說明見 `.env.example`；連到遠端主機的輔助腳本用 `--host` 或 `GOUER_SSH_HOST` 指定 ssh 別名。
- 授權：MIT。Rust 改寫由 rabbitvillage 與 takahashiyosuke 共同完成；原 Python 專案版權屬 kugua311。
