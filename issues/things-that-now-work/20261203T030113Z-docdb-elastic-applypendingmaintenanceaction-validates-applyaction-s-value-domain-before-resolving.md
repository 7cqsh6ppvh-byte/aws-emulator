Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: docdb-elastic.apply-maintenance-action-missing-resource-not-found
Issue-Shape-Id: com.amazonaws.docdbelastic#ChimeraDbLionfishServiceLambda
Issue-Key: docdb-elastic.apply-maintenance-action-missing-resource-not-found|run#5|AssertionError|assert code == "ResourceNotFoundException", f"expected ResourceNotFoundException, got {code}"
Issue-Commit: fe0e958abf6169cef952e06ab8c081665b4f3d51

# ApplyPendingMaintenanceAction validates applyAction's value domain before resolving resourceArn, so a nonexistent cluster is refused 400 ValidationException instead of 404 ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `fe0e958abf6169cef952e06ab8c081665b4f3d51`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApplyPendingMaintenanceAction

## Description
One net-new cause.

Cause 1 of 1: the request-rule/state-rule ordering in ApplyPendingMaintenanceAction puts the `applyAction` value-domain check ahead of the `resourceArn` lookup, so a syntactically valid ARN that names no cluster is never reported as missing whenever `applyAction` is spelled outside the documented action list. Failing check: docdb-elastic.apply-maintenance-action-missing-resource-not-found.

AWS: Smithy (services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/smithy-model/com-amazonaws-docdbelastic-chimeradblionfishservicelambda.json) models ApplyPendingMaintenanceAction with `resourceArn` (required, InputString @length 1..256), `applyAction` (required, InputString @length 1..256, documented "Valid actions are: ENGINE_UPDATE ENGINE_UPGRADE SECURITY_UPDATE OS_UPDATE MASTER_USER_PASSWORD_UPDATE"), `optInType` (required, OptInType one of APPLY_ON | IMMEDIATE | NEXT_MAINTENANCE | UNDO_OPT_IN), and the errors ResourceNotFoundException (httpError 404, "The specified resource could not be located.") and ValidationException (httpError 400). The model does not state an evaluation order; the recorded behavior does: for a well-formed `resourceArn` under the caller's own account and region that names no elastic cluster, the service resolves the resource FIRST and refuses with HTTP 404, error code `ResourceNotFoundException`, message `Unable to find the cluster` — the entire message is fixed text for the cluster resource class, with the ARN the request named reported in the structured member `resourceId` and never spliced into the message. That refusal is returned even though the request's `applyAction` (the recording uses the RDS-style spelling `system-update`) is outside the documented elastic action list, i.e. the nonexistent resource outranks the unrecognised action value.

Emulator: src/ops/apply_pending_maintenance_action.rs calls `state::validate_apply_action("applyAction", &input.apply_action)` (line 308) and `OptIn::parse` (line 310) BEFORE taking the store lock and looking the ARN up in `guard.clusters` (line 316). `validate_apply_action` (src/state.rs:1431) refuses any value outside `MAINTENANCE_ACTIONS` (src/state.rs:1417-1422) with a ValidationException, so the call is answered HTTP 400 / `ValidationException` with a message of the form `<MemberLabel> must be one of ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE.` and the cluster lookup at line 316 — which already builds the correct `state::not_found(state::ResourceKind::Cluster, ...)` / `Unable to find the cluster` refusal (src/state.rs:1025-1028, 1059-1065) — is never reached. The replay asserts on the code and gets `expected ResourceNotFoundException, got ValidationException`.

Why: a client branching on the refusal cannot tell "this cluster does not exist" from "this request was malformed". Existence probes and delete/retry loops that catch ResourceNotFoundException to treat the resource as absent instead see a 400 ValidationException, which SDK retry and error-handling layers classify as a non-retryable client bug rather than a missing resource; a caller that passes through an action name it got from another DocumentDB surface (the Amazon RDS view spells these `system-update`) is told its action name is wrong when the real problem is the ARN. The 400-vs-404 status difference also changes how proxies and metrics classify the call.

Fix: the operation's handler/validation ordering in src/ops/apply_pending_maintenance_action.rs — resolve `resourceArn` against `guard.clusters` and return the cluster ResourceNotFoundException before the `applyAction` value-domain check, keeping the request-shape checks the model itself constrains (lengths, enum membership of `optInType`) where they are. The not-found constructor and message are already correct and need no change. Note the separate open issue 20261201T082215Z-docdb-applypendingmaintenanceaction-not-found-is-answered-with-the.md covers the Amazon RDS (`docdb`) view of this operation, a different service and a different refusal; and 20261202T035004Z-docdb-elastic-applypendingmaintenanceaction-wrong-behavior--r2.md covers UNDO_OPT_IN semantics on an existing action. Neither covers this ordering.

Traces: docdb-elastic.apply-maintenance-action-missing-resource-not-found (group error-semantics, axis:rejection, concern:negative-classes).

## Evidence
Failing check docdb-elastic.apply-maintenance-action-missing-resource-not-found:

  AssertionError: expected ResourceNotFoundException, got ValidationException
  (check_docdb_elastic_apply_maintenance_action_missing_resource_not_found.py, line 32)

Expected (recorded AWS, and modeled: ResourceNotFoundException httpError 404):
  HTTP 404
  Error.Code    = ResourceNotFoundException
  Error.Message = "Unable to find the cluster"   <- whole message is fixed text for the
                                                    cluster class; the request's ARN is
                                                    carried in resourceId, not the message
  and no pending-action record is created for the nonexistent ARN.

Actual (emulator):
  HTTP 400
  Error.Code    = ValidationException
  Error.Message = "<MemberLabel> must be one of ENGINE_UPDATE, ENGINE_UPGRADE,
                   SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE."
                  (fixed text + the member label; the action list is the fixed set from
                   src/state.rs:1417-1422)

Code path, services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda:
  src/ops/apply_pending_maintenance_action.rs:308  validate_apply_action(...)?   <- refuses here
  src/ops/apply_pending_maintenance_action.rs:310  OptIn::parse(...)?
  src/ops/apply_pending_maintenance_action.rs:313  store.lock()
  src/ops/apply_pending_maintenance_action.rs:316  guard.clusters.get_mut(&input.resource_arn)  <- never reached
  src/ops/apply_pending_maintenance_action.rs:318-322  ResourceNotFoundException(state::not_found(ResourceKind::Cluster, ...))  <- correct refusal, unreachable for this request
  src/state.rs:1431-1443  validate_apply_action / MAINTENANCE_ACTIONS (src/state.rs:1417-1422)
  src/state.rs:1025-1028  ResourceKind::Cluster => "Unable to find the cluster"

The check's other assertions (ListPendingMaintenanceActions positive control, absence of a pending-action record for the fake ARN) are not reached because the code assertion fails first.

## Steps to Reproduce
1. Boot the emulator with the docdb-elastic service mounted. Create no cluster.
2. Obtain the caller's account id (sts:GetCallerIdentity) and build a well-formed ARN for a cluster that does not exist:
   arn:aws:docdb-elastic:<region>:<account>:cluster/00000000-0000-0000-0000-000000000000
3. Call ApplyPendingMaintenanceAction (POST /pending-action) with:
   {"resourceArn": "<that ARN>", "applyAction": "system-update", "optInType": "IMMEDIATE"}
4. Observed: HTTP 400, Error.Code = ValidationException, message saying applyAction must be one of ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE.
   Expected: HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "Unable to find the cluster", with resourceId = the ARN from the request and resourceType = the cluster resource type.
5. Repeat step 3 with an applyAction INSIDE the documented set (e.g. "OS_UPDATE") against the same nonexistent ARN: the emulator then answers the correct 404 ResourceNotFoundException / "Unable to find the cluster", which isolates the defect to the ordering of the applyAction value-domain check relative to the resourceArn lookup.
6. Call ListPendingMaintenanceActions(maxResults=100): no entry exists for the fake ARN (that part of the recording holds).
