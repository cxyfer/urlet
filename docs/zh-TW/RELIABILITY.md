[English](../RELIABILITY.md) | **繁體中文**

# urlet — Agent 可靠性架構框架

> 基線：`urlet` v1.4.6（Rust 2021、MSRV 1.88、SQLite + PostgreSQL 單一執行檔）

本文件定義 `urlet` 面向人類貢獻者與 AI Coding Agent 的七層工程可靠性架構。核心原則為**防線下推（push guarantees down the stack）**：凡是能由型別系統（Layer 1）在編譯期排除的錯誤，就不留給靜態分析（Layer 2）；凡是能由靜態分析、測試、形式模型、執行期不變量或 CI（Layers 2–6）機械攔截的錯誤，就不留在純文字規範（Layer 7）。

## 設計約束

本架構下的每一項導入都必須遵守 `urlet` 的核心工程約束：

- **零新增 runtime 依賴**：release 執行檔體積（約 15–16 MB）與容器映像大小（≤ 40 MB，`docs/SPEC.md` §3.3）不得因開發期驗證工具而膨脹。
- **相容 MSRV 1.88**：任何 `dev-dependencies` 或 `[lints]` 設定都必須通過 `cargo +1.88 check --locked --all-targets`。
- **不拖慢主線 PR CI**：`.github/workflows/ci.yml` 的六個必要 job 維持精實；毫秒級靜態守衛併入 `Lints and tests`，耗時驗證（mutation testing、fuzzing、高樣本 property test、依賴稽核、TLA+ 模型檢驗）改由獨立的夜間或發版前排程執行。
- **優先延續原生零依賴風格**：承襲 `tests/contract.rs`、`tests/ci_workflow.rs`、`tests/postgres.rs` 與 `src/i18n/mod.rs` 的作法，結構與架構不變量優先以純 Rust 整合測試實作，不輕易堆疊外部工具。
- **雙語文件同步**：散文文件維持 `docs/` 與 `docs/zh-TW/` 雙語鏡像，每個段落與清單項維持單一原始行並由 `scripts/prose-lint.sh` 把關。

## 規則下推對照表

| 現有不變量或規範 | 原有防線 | 目標層級與機械化手段 |
|------------------|----------|----------------------|
| `url_cleaning::clean` 須先通過 `target::validate` | `src/services/url_cleaning.rs` 註解（L7） | **L1**：`target::validate` 回傳 `ValidatedTargetUrl`，`clean` 只接受 `&ValidatedTargetUrl` |
| 寫入交易須使用 `db::begin_write`，不可用 `pool.begin()` | `src/db/mod.rs` 註解（L7） | **L1 + L2**：`clippy.toml` 禁用 `sqlx::Pool::begin`；P23.2 導入專用 `WriteTx` 型別 |
| SQLite 與 PostgreSQL 雙後端可攜 SQL 規則（`docs/SPEC.md` §6.6） | 僅靠 PostgreSQL CI job（L3/L6） | **L2**：`tests/architecture.rs` 於 1 秒內靜態拒絕 SQLite 專用寫法（`?`/`?N`、`IFNULL`、`INSERT OR IGNORE`、`last_insert_rowid`） |
| 所有 SQL 只存在 `src/db/`；`routes` 經由 `services` 操作 | `docs/SPEC.md` NFR-MAINT-3 文字規範（L7） | **L1 + L2**：`tests/architecture.rs` 禁止 `src/db/` 之外出現 `sqlx::query*`，並以遞減棘輪鎖定 `routes -> db` 與 `db -> services` |
| `docs/`、`README`、`RELEASING` 與 `SECURITY` 雙語鏡像 | `AGENTS.md` 文字提醒（L7） | **L2**：`tests/architecture.rs` 自動驗證英文與 `docs/zh-TW/` 逐檔成對 |
| 已釋出 migration 不可修改且雙後端皆完整註冊 | 升級啟動時比對 checksum（L5） | **L2**：`tests/architecture.rs` 內嵌已釋出 SQL 檔 SHA-256 清冊，並檢查磁碟上的所有檔案皆已註冊於 `src/db/migrate.rs` |
| 正式程式碼不得呼叫 `.unwrap()` 或 `panic!()` | 開發者自律（L7） | **L2**：`[lints]` 搭配 `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::panic))]` |
| OpenAPI 合約與實際 API 回應一致 | `tests/contract.rs` 僅比對 `(METHOD, path)`（L3） | **L3**：在整合測試中將真實 JSON 回應對照內嵌 `openapi/dist/urlet.en.json` schema 驗證 |
| 密碼保護連結未解鎖前絕不洩漏 `target_url` | 範例整合測試（L3） | **L1 + L4 + L5**：重導決策抽為純函式狀態機、TLA+ 窮舉檢驗與 `debug_assert!` 守衛 |

## 七層架構設計

### Layer 1 — 程式碼形狀（Codebase Shape：讓正確的事最容易做）

讓非法狀態在型別層級無法表達，避免 Agent 複製錯誤模式或漏掉前置驗證。

- **精煉型別與 Newtypes**：分兩波導入以控制 diff 規模。第一波鎖定安全與交易邊界（`ValidatedTargetUrl`、`ValidSlug`、`RedirectType`、`SplashDelay`、`LinkStatus`、`WriteTx`）；第二波導入資料庫識別碼封裝（`UserId`、`UrlId`、`DomainId`、`GroupId`）。
- **深度模組與無環依賴邊界**：將共享純值型別（時間戳、`ThemeAppearance`、`RedirectMode`、內建規則常數）抽至無副作用的底層 model 模組，使模組依賴收斂為嚴格 DAG（`routes -> services -> db -> model`）。統一收斂分散在各 service 的 `sqlx::Error` 分類邏輯至 `src/db/mod.rs`，並依子領域逐步拆解超過千行的熱點檔案（`src/db/migrate.rs`、`src/routes/api_admin.rs`、`src/services/settings.rs`、`src/services/urls.rs`）。
- **AST 層級 Codemod**：在 `scripts/codemods/` 維護可重複執行的 `ast-grep` 規則，進行全庫語法樹層級重構，避免脆弱的 regex 搜尋取代。
- **死碼清除與可見度收緊**：將內部輔助函式從 `pub` 收緊為 `pub(crate)` 或私有，移除無用路徑，並以附理由的 `#[expect(..., reason = "...")]`（Rust 1.81+ 原生支援，相容 MSRV 1.88）取代裸 `#[allow(...)]`。
- **明確不做**：不以重型 ORM 取代 `sqlx`，也不在 `src/db/*` 已足夠清晰的情況下疊加無意義的 Repository trait 樣板。

### Layer 2 — 靜態分析（Static Analysis：執行前秒級攔截）

在執行整合測試前，於數秒內攔截結構、可攜性與程式碼衛生問題。

- **編譯器與 Clippy 政策**：在 `Cargo.toml` 設定 `[lints.rust]` 與 `[lints.clippy]`（`unsafe_code = "forbid"`、禁止 `todo`/`unimplemented`/`dbg_macro`、非測試程式碼禁止 `unwrap_used`/`panic`），並在 `clippy.toml` 以 `disallowed-methods` 禁止直接呼叫 `sqlx::Pool::begin`（待 `Clock`/`Rng` 注入完成後再擴充禁用全域時間與亂數旁路）。
- **零依賴架構守衛測試（`tests/architecture.rs`）**：驗證 `src/db/` 之外不得出現 `sqlx::query*`、`routes -> db` 與 `db -> services` 遞減棘輪、`docs/SPEC.md` §6.6 可攜 SQL 靜態掃描、雙語文件鏡像完整度，以及已釋出 migration SHA-256 不可變性與磁碟註冊一致。
- **棘輪紀律（Ratchet）**：既有的邊界例外明確列在 `tests/architecture.rs` 且只能縮減；一旦清掉某項例外卻未同步更新清單，測試也會失敗，確保架構基線只緊不鬆。
- **依賴治理**：於夜間／發版排程執行 `cargo-deny`（RustSec 漏洞、授權白名單、禁用 OpenSSL 以維持 musl 靜態建置）與 `cargo-machete`（未使用依賴偵測）。

### Layer 3 — 測試（Testing：範例、性質、契約、狀態機與變異）

維持 `urlet` 高訊號的整合測試重心（約 760 個涵蓋 SQLite 與 PostgreSQL 的測試，以及 `scripts/smoke.sh`、`scripts/merge-check.sh` 真實二進位 HTTP 驗證），並補強範例測試容易遺漏的盲區。

- **契約 Payload 驗證**：將 `tests/contract.rs` 從比對 `(METHOD, path)` 進一步延伸至整合測試中對真實 JSON 回應執行 OpenAPI schema 驗證。
- **性質測試（`proptest`，僅限 `dev-dependencies`）**：選用相容 MSRV 1.88 的版本，針對高風險純函式與解析邊界驗證不變量：`target::validate`（協定白名單、防反斜線混淆、與 `url::Url` 主機一致）、`url_cleaning::clean`（冪等性與未動 query 位元組保留）、`guest_allowlist`（萬用子網域邊界、拒絕 `..` 與編碼分隔符、空清單全拒）、`public_quota::window`（任意 IANA DST 轉換下恆滿足 `start <= now < end`）、`slug::validate`（合法生成往返與保留字必拒）、`custom_theme` CSS 外部資源阻擋、`export` CSV 公式中和，以及 `url_preview` 有界圖片解析。
- **模糊測試（Fuzzing）**：於獨立的 `fuzz/` 目錄（隔離主 crate `Cargo.lock`）建立 `cargo-fuzz` 目標，鎖定 `url_preview::webp`、`custom_theme` CSS、`target::validate`、`guest_allowlist` 與 `url_cleaning`；發現的崩潰輸入立即轉存為 `tests/fixtures/` 永久回歸測試。
- **Golden／Snapshot 測試**：以極薄的零依賴輔助函式（`URLET_UPDATE_GOLDEN=1`）守衛 Prometheus `/metrics` 輸出格式、CSV/JSON 匯出結構與六套主題的關鍵 HTML 結構不變量。
- **狀態機模型與差量測試**：以純記憶體參考模型 `RefModel` 搭配隨機操作序列（建立、編輯、停用、管理員鎖定、轉址、解鎖、變更群組政策、刪除）同步驅動 `TestApp`；同一測試於 SQLite 與 PostgreSQL 雙後端執行時，即自動形成跨資料庫差量測試。
- **變異測試（Mutation Testing）**：於夜間／發版前排程執行 `cargo-mutants`，範圍鎖定高風險安全與政策模組（`target`、`guest_allowlist`、`url_cleaning`、`limits`、`domain_policy`、`redirect_mode`、`public_quota`、`middleware/csrf`、`middleware/auth`），避免掃描整個 32k LOC 過於耗時。

### Layer 4 — 形式方法（Formal Methods：務實選點驗證關鍵協議）

僅針對狀態組合爆炸或併發交錯最難靠測試窮舉的極少數協議投入形式驗證；明確不導入維護成本遠超單機 Web 應用收益的重型定理證明器（Coq/Lean）。

- **TLA+ 規格模型（存放於 `docs/formal/`，夜間 CI 以 TLC 驗證）**：
  - `WriteSerializationAndQuota.tla`：建模 SQLite `BEGIN IMMEDIATE` 與 PostgreSQL `pg_advisory_xact_lock` 寫入序列化、使用者與訪客配額檢核、預設群組／預設網域唯一性轉移與非同步點擊計數更新，驗證無超額放行、無遺失更新、無死鎖。
  - `RedirectStateMachine.tla`：建模 `GET /{slug}` 與 `POST /{slug}/unlock` 在 `UrlState`、`admin_disabled_at`、`has_password`、解鎖 cookie、`RedirectMode`、社群爬蟲與自訂預覽全組合下的轉移，驗證 `NoTargetLeakWhileLocked`、`AdminLockDominatesOwner` 與 `TerminalStatesNeverRedirect`。
- **選配 Kani 有界驗證**：僅針對無 IO、無 SQLx 的純函式實驗（如 `metrics.rs` 直方圖桶單調性與無溢位、`url_preview/webp.rs` 無 panic／越界）。
- **契約式設計（Design by Contract）**：前置條件落實於 Layer 1 精煉型別、後置條件落實於 Layer 5 `debug_assert!`，不另行引入額外契約語法。

### Layer 5 — 執行期（Runtime：觀測性、不變量與決定性模擬）

- **執行期不變量**：在開發與測試建置中於關鍵路徑加入 `debug_assert!`（未解鎖密碼連結絕不輸出 `Location`、直方圖桶計數單調非遞減、快取重載後必有唯一啟用預設主題與預設網域、配額視窗滿足 `start < end`）；release 正式環境一律採 fail-closed 並以 `tracing` 記錄錯誤，不以 panic 中斷行程。
- **決定性模擬與重播**：在 `AppState` 注入極薄的零依賴 `Clock` 與 `Rng` trait（正式環境用 `SystemClock`，`TestApp` 用 `ManualClock` 與固定 seed RNG）。連結過期、session TTL、解鎖 cookie、token bucket 補桶、DST 跨期配額與背景清理皆可轉為毫秒級、零 flaky 的決定性測試，且狀態機失敗可由單一 seed 完整重播。
- **觀測性、Feature Flags 與安全發布**：擴充現有零依賴 Prometheus `/metrics` 至 HTTP 5xx 計數、寫鎖等待延遲、`ClickRecorder` 佇列深度與丟棄數、維護任務心跳；於路由與寫入交易掛載結構化 `tracing` span（`request_id`、`actor_id`、`domain_id`、`db_dialect`）；將 `settings` 表開關視為安全預設關閉的 runtime feature flags；搭配 `-rc.N` 預發布映像與前版 SQLite 檔案升級煙霧驗證作為自架部署的 canary 等價機制。

### Layer 6 — 回饋迴圈（The Feedback Loop：讓 Agent 高速自我修正）

- **三級驗證入口（`scripts/check.sh`）**：
  - `bash scripts/check.sh --fast`（目標 5–15 秒）：`cargo fmt --check`、`scripts/prose-lint.sh`、`tests/architecture`、`tests/contract`、`tests/ci_workflow`，以及本機有 PyYAML 時執行 `python3 scripts/build-openapi.py --check`。供 Agent 每次編輯後即時跑。
  - `bash scripts/check.sh --pr`（目標 1–3 分鐘）：涵蓋 `--fast` 加上 `cargo clippy --locked --all-targets -- -D warnings`、完整 `cargo test --locked`（本機有 `cargo-nextest` 時自動啟用）、`scripts/smoke.sh` 與 `scripts/merge-check.sh`，與 `.github/workflows/ci.yml` 對齊。
  - 夜間／發版前 workflow（`.github/workflows/nightly.yml`）：`cargo-deny`、`cargo-machete`、高樣本 `proptest`、核心模組 `cargo-mutants`、`fuzz/` 短時煙霧與 TLA+ TLC 驗證。
- **可重現與隔離環境**：全線使用 `--locked`、`.cargo/config.toml` 的 MSRV 回退解析，以及每個測試獨立的臨時 SQLite 目錄／PostgreSQL 資料庫。
- **Agent 可讀診斷訊息**：每個自訂守衛的錯誤輸出皆標示規則名稱、違規位置、理由與修正指引，讓 Agent 單輪即可精準修復。
- **Agent Evals**：維護一組精簡的代表性基準任務（新增 API 路由、新增雙後端 migration、調整重導政策、更新雙語文件），量測架構守衛對 Agent 一次通過率與本地攔截率的實際提升。

### Layer 7 — Agent 判斷（Agent Judgment：只留給工具無法決定的事）

待機械化規則下推至 Layers 1–6 後，`AGENTS.md` 得以精簡並直接指向 `scripts/check.sh`，不再堆疊冗長手工清單。人類審查者與 AI Agent 專注於工具無法判定的事：產品簡潔性取捨、API 人體工學與向後相容性、六套主題下的三語自然文案品質，以及搭配 `docs/aegis/` 與獨立 PR 審查的威脅模型與語意安全審查。

## 分階段交付計畫

各階段皆以獨立且全綠的 PR 交付，記錄於 `docs/PLAN.md` 的 P23：

| 階段 | 範圍 | 新增依賴 | 對 PR CI 影響 |
|------|------|----------|---------------|
| **P23.0** | 新增雙語 `docs/RELIABILITY.md` 與 `docs/zh-TW/RELIABILITY.md`，並於 `docs/PLAN.md` 記錄 P23 | 無 | 無 |
| **P23.1** | 設定 `[lints]` 與 `clippy.toml`、新增 `tests/architecture.rs`（棘輪、§6.6 SQL、雙語文件、migration SHA-256 不可變性）、新增 `scripts/check.sh` 並精簡 `AGENTS.md` | 無 | `Lints and tests` 約 +1 秒內 |
| **P23.2** | 導入第一波精煉型別（`ValidatedTargetUrl`、`ValidSlug`、`RedirectType`、`SplashDelay`、`WriteTx`）、以共享 model 解除 `db -> services` 反向依賴、統一 DB error 分類並建立 `scripts/codemods/` | 無 | 無 |
| **P23.3** | 將 `Clock`/`Rng` 注入 `AppState`、為 7 個安全／解析模組加入相容 MSRV 的 `proptest`、加入 OpenAPI 回應 payload 驗證、Golden 測試與 SQLite/PostgreSQL/`RefModel` 狀態機差量測試 | 僅 dev 依賴：`proptest` | 約 +5–15 秒 |
| **P23.4** | 新增夜間 workflow（`cargo-deny`、`cargo-machete`、核心模組 `cargo-mutants`、`fuzz/`、高樣本 `proptest`）、新增兩份 TLA+ 規格於 `docs/formal/`、擴充 `/metrics` 與關鍵 `debug_assert!` | 僅獨立 `fuzz/` | PR CI 零影響 |
| **P23.5** | 建立 Agent Evals 基準任務、逐步消減 `routes -> db` 棘輪清單並拆分 > 1,000 行的熱點模組 | 無 | 無 |
