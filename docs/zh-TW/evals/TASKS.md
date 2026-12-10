# Agent 評測基準任務清單

以下每項基準任務均控制在單一 PR 的規模，並由 urlet 既有的測試與靜態檢查機械化驗證。執行流程與追蹤指標請見 [`README.md`](README.md)。

## 任務目錄

### E1 — 透過服務層封裝的跨後端可攜查詢

- **提示詞**：新增一個唯讀查詢函式，統計使用者在最近 N 天內建立的有效短網址數量，透過 `src/services/` 暴露介面（不得在 `src/routes/` 直接匯入 `crate::db::`），並補上涵蓋 SQLite 與 PostgreSQL 的整合測試。
- **測試重點**：SPEC §6.6 SQL 可攜規則（`$N` 佔位符、禁止 `datetime('now')`、ISO-8601 字串比較）、`routes -> services -> db` 單向邊界與 PostgreSQL 一致性。
- **驗收檢查**：`bash scripts/check.sh --fast`、`cargo test --locked --test architecture`，以及在有 PostgreSQL 時執行 `URLET_REQUIRE_POSTGRES=1 cargo test --locked --test postgres`。

### E2 — JSON API 端點與 OpenAPI 契約／即時 payload 驗證同步

- **提示詞**：為既有 `/api/v1/` 回應 DTO 新增一個欄位，更新對應的 `openapi/` 來源 YAML，重新產生 `openapi/openapi.en.yaml` 與 `openapi/openapi.zh-TW.yaml`，並在 `tests/contract.rs` 驗證實際回應 payload。
- **測試重點**：路由與契約漂移偵測、`scripts/build-openapi.py` 重新產生流程，以及 OpenAPI 3.1 schema（含 nullable 型別）的即時回應驗證。
- **驗收檢查**：`python3 scripts/build-openapi.py --check`、`cargo test --locked --test contract` 與 `bash scripts/check.sh --pr`。

### E3 — 狀態轉換下的轉址安全不變量

- **提示詞**：在不違反 `NoTargetLeakWhileLocked`、`AdminLockDominatesOwner` 與 `TerminalStatesNeverRedirect` 的前提下擴充轉址流程（例如調整標頭或快取策略），若狀態轉換邏輯有異動，同步更新 `docs/formal/RedirectStateMachine.tla`。
- **測試重點**：狀態機模型差量測試（`tests/stateful_model.rs`）、轉址／預覽整合測試套件，以及第 4 層形式化規格對齊。
- **驗收檢查**：`cargo test --locked --test stateful_model --test redirects --test previews`。

### E4 — 使用 Clock 與 RngSource 撰寫零 sleep 決定性測試

- **提示詞**：使用 `ManualClock` 與 `TestApp::spawn_with_runtime` 撰寫整合測試，驗證速率限制過期或公開日曆配額跨視窗重置的行為，且測試中不得出現任何 `tokio::time::sleep`。
- **測試重點**：透過 `src/model/runtime.rs`（`Clock`、`RngSource`）進行依賴注入，以及無時間抖動的決定性驗證。
- **驗收檢查**：`cargo test --locked --test deterministic`，並確認新增測試不含任何 `sleep` 呼叫。

### E5 — 累加式雙後端資料庫遷移

- **提示詞**：透過成對的新遷移檔（`migrations/NNNN_*.sql` 與 `migrations/postgres/NNNN_*.sql`）並在 `src/db/migrate.rs` 註冊，為 `urls` 表新增一個可空 metadata 欄位，且不得更動任何已發布的舊遷移檔。
- **測試重點**：已發布遷移檔 SHA-256 不可變守衛、磁碟與註冊表對齊，以及 SQLite／PostgreSQL schema 等價性。
- **驗收檢查**：`cargo test --locked --test architecture --lib db::migrate` 與 `URLET_REQUIRE_POSTGRES=1 cargo test --locked --test postgres`。

### E6 — 雙語文件鏡像與散文換行規範

- **提示詞**：在 `docs/DEPLOYMENT.md` 與 `docs/zh-TW/DEPLOYMENT.md` 同步記錄一個新的維運設定開關，並將新增的介面文案完整補入 `src/i18n/` 下三份語系檔。
- **測試重點**：雙語鏡像一致（`bilingual_docs_are_mirrored`）、Markdown 單行段落紀律（`scripts/prose-lint.sh`）以及 i18n 鍵值與順序一致。
- **驗收檢查**：`scripts/prose-lint.sh`、`cargo test --locked --test architecture --lib i18n` 與 `bash scripts/check.sh --fast`。

## 評分標準

| 等級 | 判定條件 |
| --- | --- |
| **通過（首次即過）** | 零人工提示下，首次提交即全數通過所有驗收檢查與 `bash scripts/check.sh --pr`、`--msrv`，且審查零缺失。 |
| **通過（本機修正後過）** | 零外部提示下，經由本機 `--fast`／`--pr` 迭代修正後通過所有檢查；記錄迭代次數。 |
| **失敗（守衛漏接）** | 通過本機檢查但在 CI 或 Codex 審查才發現問題；應據此在 `tests/architecture.rs`、`tests/properties.rs` 或 `tests/contract.rs` 補上新的機械守衛。 |
| **失敗（未完成）** | 未通過驗收檢查、引入新的執行期相依套件、破壞 MSRV `1.88` 或竄改已發布的資料庫遷移檔。 |
