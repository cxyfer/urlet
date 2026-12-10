# 形式化規格模型（TLA+）

本目錄存放 [`docs/zh-TW/RELIABILITY.md`](../RELIABILITY.md) 第 4 層中針對 urlet 最高風險協定的輕量 TLA+ 模型。這些模型由排程的夜間工作流程（`.github/workflows/nightly.yml`）呼叫 TLC 進行窮舉檢查，以維持 PR CI 的快速回饋。

## 模型清單

- `WriteSerializationAndQuota.tla`：建置 SQLite `BEGIN IMMEDIATE`／PostgreSQL `pg_advisory_xact_lock` 的寫入序列化、兩段式「先查配額再寫入」連結建立與預設網域切換協定（驗證 `MutualExclusion`、`LockConsistency`、`CheckedImpliesRoom`、`QuotaNeverExceeded`、`SingleValidDefaultDomain`）。
- `RedirectStateMachine.tla`：建置 `GET /{slug}` 以及擁有者／管理員鎖定狀態轉換，涵蓋 `deleted`、`active`、`adminLocked`、`expired`、`limitReached`、`hasPassword`、`unlocked`、`redirectMode` 與社群預覽爬蟲（驗證 `AdminLockDominatesOwner`、`NoTargetLeakWhileLocked`、`TerminalStatesNeverRedirect`）。

## 本機執行

安裝 Java 17+ 並下載 [`tla2tools.jar`](https://github.com/tlaplus/tlaplus/releases) 後，於儲存庫根目錄執行：

```bash
java -XX:+UseParallelGC -cp tla2tools.jar tlc2.TLC -config docs/formal/WriteSerializationAndQuota.cfg docs/formal/WriteSerializationAndQuota.tla
java -XX:+UseParallelGC -cp tla2tools.jar tlc2.TLC -config docs/formal/RedirectStateMachine.cfg docs/formal/RedirectStateMachine.tla
```
