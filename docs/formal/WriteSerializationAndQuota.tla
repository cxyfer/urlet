---- MODULE WriteSerializationAndQuota ----
EXTENDS Naturals, FiniteSets

\* Models urlet's single-writer transaction protocol (SPEC FR-DB-6):
\* SQLite `BEGIN IMMEDIATE` and PostgreSQL `READ COMMITTED + pg_advisory_xact_lock`.
\* Explicitly splits quota validation (`CheckQuota`) and link insertion
\* (`CommitCreate`) into separate steps so TLC proves mutual exclusion prevents
\* TOCTOU quota overruns across arbitrary concurrent interleavings.

CONSTANTS
    Workers,
    MaxUrls,
    Domains

VARIABLES
    lockHolder,
    urlCount,
    workerState,
    defaultDomain

vars == <<lockHolder, urlCount, workerState, defaultDomain>>

HoldsLock(w) == workerState[w] \in {"holding", "checked"}

TypeOK ==
    /\ lockHolder \in (Workers \cup {"none"})
    /\ urlCount \in 0..MaxUrls
    /\ workerState \in [Workers -> {"idle", "holding", "checked"}]
    /\ defaultDomain \in Domains

Init ==
    /\ lockHolder = "none"
    /\ urlCount = 0
    /\ workerState = [w \in Workers |-> "idle"]
    /\ defaultDomain \in Domains

AcquireWriteLock(w) ==
    /\ workerState[w] = "idle"
    /\ lockHolder = "none"
    /\ lockHolder' = w
    /\ workerState' = [workerState EXCEPT ![w] = "holding"]
    /\ UNCHANGED <<urlCount, defaultDomain>>

\* Step 1 of link creation inside WriteTx: check quota while holding the write lock.
CheckQuota(w) ==
    /\ workerState[w] = "holding"
    /\ lockHolder = w
    /\ urlCount < MaxUrls
    /\ workerState' = [workerState EXCEPT ![w] = "checked"]
    /\ UNCHANGED <<lockHolder, urlCount, defaultDomain>>

RejectOverQuota(w) ==
    /\ workerState[w] = "holding"
    /\ lockHolder = w
    /\ urlCount = MaxUrls
    /\ lockHolder' = "none"
    /\ workerState' = [workerState EXCEPT ![w] = "idle"]
    /\ UNCHANGED <<urlCount, defaultDomain>>

\* Step 2 of link creation inside WriteTx: insert link and release the write lock.
CommitCreate(w) ==
    /\ workerState[w] = "checked"
    /\ lockHolder = w
    /\ urlCount' = urlCount + 1
    /\ lockHolder' = "none"
    /\ workerState' = [workerState EXCEPT ![w] = "idle"]
    /\ UNCHANGED defaultDomain

TransferDefaultDomain(w, d) ==
    /\ workerState[w] = "holding"
    /\ lockHolder = w
    /\ d \in Domains
    /\ defaultDomain' = d
    /\ lockHolder' = "none"
    /\ workerState' = [workerState EXCEPT ![w] = "idle"]
    /\ UNCHANGED urlCount

RollbackWriteTx(w) ==
    /\ HoldsLock(w)
    /\ lockHolder = w
    /\ lockHolder' = "none"
    /\ workerState' = [workerState EXCEPT ![w] = "idle"]
    /\ UNCHANGED <<urlCount, defaultDomain>>

SoftDeleteLink ==
    /\ urlCount > 0
    /\ urlCount' = urlCount - 1
    /\ UNCHANGED <<lockHolder, workerState, defaultDomain>>

Next ==
    \/ SoftDeleteLink
    \/ \E w \in Workers :
        \/ AcquireWriteLock(w)
        \/ CheckQuota(w)
        \/ RejectOverQuota(w)
        \/ CommitCreate(w)
        \/ RollbackWriteTx(w)
        \/ \E d \in Domains : TransferDefaultDomain(w, d)

Spec == Init /\ [][Next]_vars

\* Safety invariants checked on every reachable state.
MutualExclusion ==
    \A w1, w2 \in Workers :
        (HoldsLock(w1) /\ HoldsLock(w2)) => w1 = w2

LockConsistency ==
    \A w \in Workers : HoldsLock(w) <=> (lockHolder = w)

CheckedImpliesRoom ==
    \A w \in Workers : (workerState[w] = "checked") => (urlCount < MaxUrls)

QuotaNeverExceeded ==
    urlCount <= MaxUrls

SingleValidDefaultDomain ==
    defaultDomain \in Domains

====
