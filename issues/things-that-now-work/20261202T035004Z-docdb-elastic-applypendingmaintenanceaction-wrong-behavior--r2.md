Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 1346a049102c9f5e6b96624a0603c99f45b0d532

# UNDO_OPT_IN withdraws an IMMEDIATE opt-in the model says cannot be undone

_Filed: 2026-12-02T03:50:04Z_
_Operation: ApplyPendingMaintenanceAction | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `1346a049102c9f5e6b96624a0603c99f45b0d532`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model states that an `IMMEDIATE` opt-in request cannot be undone. The handler's `OptIn::Undo` arm applies unconditionally: it clears `optInStatus` and `currentApplyDate` on whatever pending action the request names, including an action whose `optInStatus` the handler itself set to `IMMEDIATE` on a previous call. `OptIn::is_overridden` — the only place a request is turned into a no-op — looks exclusively at the action's PUBLISHED dates (`forcedApplyDate` / `autoAppliedAfterDate`) and answers `false` for `Self::Undo` in every case, so the already-recorded opt-in TYPE is never consulted. Sequence IMMEDIATE then UNDO_OPT_IN therefore leaves the action reporting no opt-in at all, and `GetPendingMaintenanceAction` / `ListPendingMaintenanceActions` then report that withdrawn state as the stored truth.

## Evidence

Model doc for `ApplyPendingMaintenanceActionInput$optInType` (smithy_query doc, quoted verbatim in the handler's own header at src/ops/apply_pending_maintenance_action.rs:52-54): "A value that specifies the type of opt-in request, or undoes an opt-in request. An opt-in request of type IMMEDIATE can't be undone."

Code that does the opposite — src/ops/apply_pending_maintenance_action.rs:205-210:
```
            // The opt-in is withdrawn: the action stays pending, with no opt-in status
            // and no effective date of its own.
            Self::Undo => {
                detail.opt_in_status = None;
                detail.current_apply_date = None;
            }
```
The no-op gate never considers the recorded opt-in — src/ops/apply_pending_maintenance_action.rs:168-174:
```
    fn is_overridden(&self, detail: &PendingMaintenanceActionDetails) -> bool {
        match self {
            Self::Immediate => is_date_specified(detail.forced_apply_date.as_deref()),
            Self::NextMaintenance => is_date_specified(detail.auto_applied_after_date.as_deref()),
            Self::On(_) | Self::Undo => false,
        }
    }
```
and the state it is supposed to protect is written by the same file at :192-195 (`detail.opt_in_status = Some(state::OPT_IN_IMMEDIATE.to_string());`). The write reaches the record via `opt_in.apply_to(detail)` at :335.

Test coverage: tests/all/pending_maintenance_opt_in.rs:276-319 `rows()` carries `opt_in_status` values `None`, `Some("APPLY_ON")` and `Some("NEXT_MAINTENANCE")` only — no row starts from an `IMMEDIATE` opt-in, so this case is unpinned, and the generic expectation at :355 (`let expected_status = (opt_in_type != "UNDO_OPT_IN").then_some(opt_in_type);`) stays true for every existing row.

## Steps to Reproduce

1. Create a cluster and schedule a pending action on its record the way the suite does (tests/all/pending_maintenance_opt_in.rs:152-164 `schedule()` writes `record.pending_maintenance_actions`), with an action that publishes no `forcedApplyDate`.
2. POST /pending-action with {resourceArn: <clusterArn>, applyAction: <action>, optInType: "IMMEDIATE"} -> the response reports optInStatus=IMMEDIATE and a currentApplyDate.
3. POST /pending-action with {resourceArn: <clusterArn>, applyAction: <action>, optInType: "UNDO_OPT_IN"}.
4. Observed: 200 with optInStatus absent and currentApplyDate absent — the IMMEDIATE opt-in has been undone, which the model says can't happen.
5. GET /pending-action/{clusterArn} confirms the withdrawal was persisted.
