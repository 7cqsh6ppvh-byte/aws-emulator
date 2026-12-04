Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: networkflowmonitor.delete-scope-with-referencing-monitor-rejected
Issue-Shape-Id: com.amazonaws.networkflowmonitor#NetworkFlowMonitor
Issue-Key: networkflowmonitor.delete-scope-with-referencing-monitor-rejected|_poll_until#5|AssertionError|raise AssertionError(f"condition not met within {timeout_s}s; last={last!r}")
Issue-Commit: b5cde9ac742f85454e5c83f324f9ca50259cad9e

# networkflowmonitor scope provisioning holds a fresh scope IN_PROGRESS on a wall-clock timer, so a bounded GetScope poller never observes SUCCEEDED

> _Note: this issue was identified against the code base at commit `b5cde9ac742f85454e5c83f324f9ca50259cad9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateScope

## Description
One net-new root cause.

Cause 1 of 1: a scope minted by CreateScope is reported IN_PROGRESS by GetScope and only becomes SUCCEEDED once a chosen wall-clock span has elapsed between two separate requests, so the first GetScope a caller makes after CreateScope is always the non-terminal status and a caller that polls with a bounded budget can be left with IN_PROGRESS as its last observation and make no further progress. Failing check: networkflowmonitor.delete-scope-with-referencing-monitor-rejected, which never reaches the behavior it grades (DeleteScope on a settled scope that a monitor still references must be refused with ValidationException "Scope can't be deleted as there's monitors associated with it", and must leave the scope SUCCEEDED) because the scope it acquires never settles inside the window it polls.

AWS: Smithy (services/service-com-amazonaws-networkflowmonitor-networkflowmonitor/smithy-model/com-amazonaws-networkflowmonitor-networkflowmonitor.json): CreateScope POST /scopes returns a @required `status` of enum ScopeStatus, and GetScope GET /scopes/{scopeId} returns a @required `status` of the same enum; the enum's values are SUCCEEDED | IN_PROGRESS | FAILED | DEACTIVATING | DEACTIVATED. The model documents no provisioning duration, so for the transition timing this is recorded behavior only: against the recording, the scope the check acquires is readable as SUCCEEDED by the first GetScope the check issues, which is what lets the rest of the check (create monitor, wait ACTIVE, DeleteScope refusal, positive control) run at all. The status values and the refusal sentence are modelled/recorded requirements; no per-run scopeId, ARN or timestamp from the recording is.

Emulator: GetScope answers 'IN_PROGRESS' for the scope the check just acquired, for every probe it makes in the window it has, and the check ends with AssertionError: condition not met within 1.0s; last='IN_PROGRESS' raised from its scope wait. The emulator's scope lifecycle makes the terminal status due only after a chosen delay measured against the host clock: services/service-com-amazonaws-networkflowmonitor-networkflowmonitor/src/state.rs:55-65 (`PROVISIONING_DELAY: Duration = Duration::from_millis(500)`, documented as "long enough that a caller acting straight after the create still observes the transient status"), stored per record as `Scope::succeeded_at` (state.rs:283-287) and materialized by `Scope::settle` (state.rs:289-298), which only flips InProgress -> Succeeded once `now >= succeeded_at`. Nothing in the request path advances that clock, so the status a caller sees depends on how its polling cadence lines up with the span rather than on what it has already observed, and a caller whose first probe lands inside the span and whose budget is shorter than the span's remainder only ever sees IN_PROGRESS.

Why: a client that creates (or re-acquires) the account's singleton scope and then polls GetScope before doing anything with it — the documented way to use this API, since a monitor's @required scopeArn must name a settled scope — can be stalled on IN_PROGRESS and never reach the SUCCEEDED state every downstream call needs. Everything gated behind "scope is settled" (CreateMonitor against that scopeArn, the DeleteScope-while-referenced refusal, the DeleteScope positive control) becomes unreachable for such a client, so defects in those paths are invisible and a correct client's control flow deadlocks against the emulator where it completes against AWS.

Fix: the scope lifecycle in the service's state (the IN_PROGRESS -> SUCCEEDED transition owned by `Scope::settle`/`succeeded_at` in src/state.rs, used by the CreateScope/GetScope/UpdateScope handlers in src/ops/): make the terminal status reachable from a caller's own reads rather than from elapsed host time — settle the scope on the first GetScope that follows the create (so CreateScope may still answer IN_PROGRESS, as AWS does, while a poller always converges) instead of gating it on a wall-clock span no caller can influence. File/line citations above are pointers, not a patch.

Traces: networkflowmonitor.delete-scope-with-referencing-monitor-rejected (mismatch).

## Evidence
Failing check networkflowmonitor.delete-scope-with-referencing-monitor-rejected:
  Expected (AWS/recording): the scope the check acquires reads back SUCCEEDED from GetScope, the check then creates a referencing monitor, and DeleteScope on that settled, referenced scope is refused with Code=ValidationException, Message="Scope can't be deleted as there's monitors associated with it" (fixed text, no variable parts) while GetScope still reports status=SUCCEEDED; after the monitor is deleted, DeleteScope succeeds and GetScope answers ResourceNotFoundException.
  Actual (emulator): GetScope keeps answering status='IN_PROGRESS' for every probe in the check's window; the check aborts in _wait_scope_succeeded -> _poll_until with
      AssertionError: condition not met within 1.0s; last='IN_PROGRESS'
  so the DeleteScope refusal, the "effect absent" assertion and the positive control are never exercised.
  Emulator source behind it: src/state.rs:55-65 PROVISIONING_DELAY (500 ms, chosen not modelled), src/state.rs:283-287 Scope::succeeded_at, src/state.rs:289-298 Scope::settle (flips only when now >= succeeded_at).
  Smithy: CreateScope -> CreateScopeOutput.status (@required, ScopeStatus); GetScope -> GetScopeOutput.status (@required, ScopeStatus); ScopeStatus = SUCCEEDED | IN_PROGRESS | FAILED | DEACTIVATING | DEACTIVATED.

## Steps to Reproduce
1. Boot the emulator and point a networkflowmonitor client at it.
2. CreateScope with targets=[{targetIdentifier:{targetId:{accountId:<account>},targetType:'ACCOUNT'},region:<region>}] — observe status IN_PROGRESS (as AWS does).
3. Immediately poll GetScope(scopeId=<scopeId>) at a cadence coarser than the emulator's internal provisioning span (e.g. probe once, sleep 5 s) with a short overall budget (~1 s).
4. Every probe in that budget answers status='IN_PROGRESS'; the caller never observes SUCCEEDED and cannot proceed to CreateMonitor/DeleteScope.
5. Equivalently, replay the behavioral check networkflowmonitor.delete-scope-with-referencing-monitor-rejected: it fails with "condition not met within 1.0s; last='IN_PROGRESS'" before reaching the DeleteScope refusal it grades.
