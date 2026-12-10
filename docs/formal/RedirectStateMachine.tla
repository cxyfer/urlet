---- MODULE RedirectStateMachine ----
EXTENDS Naturals

\* Models GET /{slug} and administrative/owner status transitions in
\* src/routes/redirect.rs and src/services/{urls,admin}.rs.
\* Verifies NoTargetLeakWhileLocked, AdminLockDominatesOwner and
\* TerminalStatesNeverRedirect across all state combinations.

VARIABLES
    deleted,
    active,
    adminLocked,
    expired,
    limitReached,
    hasPassword,
    unlocked,
    redirectMode,
    hasPreview,
    lastResponse,
    leakedTarget

vars == <<deleted, active, adminLocked, expired, limitReached, hasPassword,
          unlocked, redirectMode, hasPreview, lastResponse, leakedTarget>>

Responses == {
    "none",
    "not_found_404",
    "gone_410",
    "social_preview_200",
    "password_prompt_200",
    "splash_200",
    "redirect_302"
}

TypeOK ==
    /\ deleted \in BOOLEAN
    /\ active \in BOOLEAN
    /\ adminLocked \in BOOLEAN
    /\ expired \in BOOLEAN
    /\ limitReached \in BOOLEAN
    /\ hasPassword \in BOOLEAN
    /\ unlocked \in BOOLEAN
    /\ redirectMode \in {"direct", "splash"}
    /\ hasPreview \in BOOLEAN
    /\ lastResponse \in Responses
    /\ leakedTarget \in BOOLEAN

Init ==
    /\ deleted = FALSE
    /\ active = TRUE
    /\ adminLocked = FALSE
    /\ expired = FALSE
    /\ limitReached = FALSE
    /\ hasPassword = FALSE
    /\ unlocked = FALSE
    /\ redirectMode = "direct"
    /\ hasPreview = FALSE
    /\ lastResponse = "none"
    /\ leakedTarget = FALSE

\* Reset transient observation whenever link state mutates.
ClearObservation ==
    /\ lastResponse' = "none"
    /\ leakedTarget' = FALSE

AdminDisable ==
    /\ ~deleted
    /\ active' = FALSE
    /\ adminLocked' = TRUE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, expired, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>

AdminEnable ==
    /\ ~deleted
    /\ active' = TRUE
    /\ adminLocked' = FALSE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, expired, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>

OwnerDisable ==
    /\ ~deleted
    /\ active' = FALSE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, adminLocked, expired, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>

OwnerEnable ==
    /\ ~deleted
    /\ ~adminLocked
    /\ active' = TRUE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, adminLocked, expired, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>

SoftDelete ==
    /\ ~deleted
    /\ deleted' = TRUE
    /\ ClearObservation
    /\ UNCHANGED <<active, adminLocked, expired, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>

TogglePassword ==
    /\ ~deleted
    /\ hasPassword' = ~hasPassword
    /\ unlocked' = FALSE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, expired, limitReached, redirectMode, hasPreview>>

UnlockWithCorrectPassword ==
    /\ ~deleted
    /\ active
    /\ ~expired
    /\ ~limitReached
    /\ hasPassword
    /\ unlocked' = TRUE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, expired, limitReached, hasPassword, redirectMode, hasPreview>>

ExpireUnlockCookie ==
    /\ unlocked
    /\ unlocked' = FALSE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, expired, limitReached, hasPassword, redirectMode, hasPreview>>

ToggleExpiry ==
    /\ expired' = ~expired
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>

ReachClickLimit ==
    /\ ~limitReached
    /\ limitReached' = TRUE
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, expired, hasPassword, unlocked, redirectMode, hasPreview>>

SwitchMode ==
    /\ redirectMode' = IF redirectMode = "direct" THEN "splash" ELSE "direct"
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, expired, limitReached, hasPassword, unlocked, hasPreview>>

TogglePreview ==
    /\ hasPreview' = ~hasPreview
    /\ ClearObservation
    /\ UNCHANGED <<deleted, active, adminLocked, expired, limitReached, hasPassword, unlocked, redirectMode>>

\* Mirrors `redirect_inner` in src/routes/redirect.rs.
HandleRedirect(isCrawler) ==
    /\ UNCHANGED <<deleted, active, adminLocked, expired, limitReached, hasPassword, unlocked, redirectMode, hasPreview>>
    /\ IF deleted \/ ~active THEN
           /\ lastResponse' = "not_found_404"
           /\ leakedTarget' = FALSE
       ELSE IF expired \/ limitReached THEN
           /\ lastResponse' = "gone_410"
           /\ leakedTarget' = FALSE
       ELSE IF isCrawler /\ hasPreview THEN
           \* Social preview renders title/description/image/short_url only, never target_url.
           /\ lastResponse' = "social_preview_200"
           /\ leakedTarget' = FALSE
       ELSE IF hasPassword /\ ~unlocked THEN
           /\ lastResponse' = "password_prompt_200"
           /\ leakedTarget' = FALSE
       ELSE IF hasPassword /\ unlocked THEN
           /\ lastResponse' = "redirect_302"
           /\ leakedTarget' = TRUE
       ELSE IF redirectMode = "splash" THEN
           /\ lastResponse' = "splash_200"
           /\ leakedTarget' = TRUE
       ELSE
           /\ lastResponse' = "redirect_302"
           /\ leakedTarget' = TRUE

Next ==
    \/ AdminDisable
    \/ AdminEnable
    \/ OwnerDisable
    \/ OwnerEnable
    \/ SoftDelete
    \/ TogglePassword
    \/ UnlockWithCorrectPassword
    \/ ExpireUnlockCookie
    \/ ToggleExpiry
    \/ ReachClickLimit
    \/ SwitchMode
    \/ TogglePreview
    \/ \E crawler \in BOOLEAN : HandleRedirect(crawler)

Spec == Init /\ [][Next]_vars

\* Core security & lifecycle invariants.
AdminLockDominatesOwner ==
    adminLocked => ~active

NoTargetLeakWhileLocked ==
    (hasPassword /\ ~unlocked) => ~leakedTarget

TerminalStatesNeverRedirect ==
    (deleted \/ ~active \/ expired \/ limitReached) =>
        (lastResponse \notin {"redirect_302", "splash_200"} /\ ~leakedTarget)

====
