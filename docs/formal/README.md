# Formal Specifications (TLA+)

This directory holds lightweight TLA+ models for urlet's highest-leverage protocols under Layer 4 of [`docs/RELIABILITY.md`](../RELIABILITY.md). They are checked by TLC in the scheduled nightly workflow (`.github/workflows/nightly.yml`) so pull-request CI remains fast.

## Models

- `WriteSerializationAndQuota.tla`: models SQLite `BEGIN IMMEDIATE` / PostgreSQL `pg_advisory_xact_lock` write serialisation, two-step check-then-insert quota-bounded link creation and default-domain transfers (`MutualExclusion`, `LockConsistency`, `CheckedImpliesRoom`, `QuotaNeverExceeded`, `SingleValidDefaultDomain`).
- `RedirectStateMachine.tla`: models `GET /{slug}` and owner/administrator lock transitions across `deleted`, `active`, `adminLocked`, `expired`, `limitReached`, `hasPassword`, `unlocked`, `redirectMode` and social preview crawlers (`AdminLockDominatesOwner`, `NoTargetLeakWhileLocked`, `TerminalStatesNeverRedirect`).

## Running locally

With Java 17+ and [`tla2tools.jar`](https://github.com/tlaplus/tlaplus/releases) downloaded:

```bash
java -XX:+UseParallelGC -cp tla2tools.jar tlc2.TLC -config docs/formal/WriteSerializationAndQuota.cfg docs/formal/WriteSerializationAndQuota.tla
java -XX:+UseParallelGC -cp tla2tools.jar tlc2.TLC -config docs/formal/RedirectStateMachine.cfg docs/formal/RedirectStateMachine.tla
```
