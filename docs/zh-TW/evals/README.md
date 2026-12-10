# Agent 評測（Agent Evals）

本目錄定義 [`docs/zh-TW/RELIABILITY.md`](../RELIABILITY.md) 第 6 層的輕量、可重現基準任務。每項任務都鎖定 urlet 一類反覆出現的工程風險——雙後端 SQL 可攜性、OpenAPI 契約一致、轉址安全不變量、決定性測試、累加式 schema 遷移與雙語文件規範——並以專案既有的驗證閘門自動計分。

## 追蹤指標

在調整 Agent 設定、規則檔或升級模型時，持續記錄以下四項指標：

- **首次推送 CI 通過率（First-pass CI rate）**：基準嘗試中，第一次推送 PR 即全數通過 `.github/workflows/ci.yml` 所有工作而不需補丁的比例。
- **本機攔截率（Local catch rate）**：刻意注入或自然發生的缺陷在推送前就被 `bash scripts/check.sh --fast` 或 `bash scripts/check.sh --pr` 攔截的比例。
- **達標迭代次數（Iterations to green）**：從給出提示詞到通過 `bash scripts/check.sh --pr` 所需的編輯與檢查中位輪數。
- **逸漏回歸數（Escaped regressions）**：繞過本機檢查、直到合併後或 Codex 審查才暴露的問題數量；每一筆都應轉化為新的靜態守衛、性質測試或 Golden 樣本。

## 執行基準任務

1. 從 `master` 建立乾淨的 git worktree，確保每次嘗試都從一致的基線出發（`git worktree add .worktrees/eval-<id> -b eval/<id> master`）。
2. 原文提供 [`TASKS.md`](TASKS.md) 中的任務提示詞，不額外暗示隱藏的守衛檔案或捷徑。
3. 讓 Agent 依需要執行 `bash scripts/check.sh --fast`、`bash scripts/check.sh --pr` 與 `bash scripts/check.sh --msrv`，同時記錄迭代次數與耗時。
4. 依據 [`TASKS.md`](TASKS.md) 的驗收檢查與評分標準評估產出 diff，結束後清除暫時 worktree（`git worktree remove --force .worktrees/eval-<id>`）。
