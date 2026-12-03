Issue-Source: trace-sweep-divergence
Issue-Trace: docdb-elastic-apply-maintenance-action-missing-resource-not-found
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: docdb-elastic-apply-maintenance-action-missing-resource-not-found
Issue-Shape-Id: com.amazonaws.docdbelastic#ChimeraDbLionfishServiceLambda
Issue-Key: docdb-elastic|ApplyPendingMaintenanceAction|4xx->4xx|$.message
Issue-Key: docdb-elastic|ApplyPendingMaintenanceAction|4xx->4xx|$.resourceId
Issue-Key: docdb-elastic|ApplyPendingMaintenanceAction|4xx->4xx|$.resourceType
Issue-Key: docdb-elastic|ApplyPendingMaintenanceAction|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: docdb-elastic|ApplyPendingMaintenanceAction|4xx->4xx|status
Issue-Commit: fd5eacb8bce7143f233d4b4acae0787d77619473

# DocDB Elastic ApplyPendingMaintenanceAction checks applyAction's value domain before resolving resourceArn, so a missing cluster is refused 400 ValidationException instead of 404 ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `fd5eacb8bce7143f233d4b4acae0787d77619473`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApplyPendingMaintenanceAction

## Description
One net-new cause. This bundle contains 1 cause; it must be closed before submitting.

Cause 1 of 1: ApplyPendingMaintenanceAction evaluates the `applyAction` value-domain check ahead of the `resourceArn` lookup, so a syntactically valid ARN that names no elastic cluster is never reported as missing whenever `applyAction` is spelled outside this service's documented action list. Fixture docdb-elastic-apply-maintenance-action-missing-resource-not-found, step task#1.

AWS: Smithy (services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/smithy-model/com-amazonaws-docdbelastic-chimeradblionfishservicelambda.json) - service ChimeraDbLionfishServiceLambda, sdkId "DocDB Elastic", version 2022-11-28, protocols [restJson1], sigv4Name/arnNamespace docdb-elastic. ApplyPendingMaintenanceAction is POST /pending-action, @idempotent, with input members resourceArn (@required, InputString @length 1-256), applyAction (@required, InputString @length 1-256 - NOTE: the model places no enum constraint on this member, its value list is prose only), optInType (@required, OptInType) and applyOn (InputString @length 1-256); modeled errors include ResourceNotFoundException (client, httpError 404, doc "The specified resource could not be located.", members message/resourceId/resourceType all @required) and ValidationException (client, httpError 400, members message/reason @required). The model does not state an evaluation order between request-shape rules and resource resolution; the recording does: for a well-formed resourceArn in the caller's own partition/region/account that names no elastic cluster, AWS resolves the resource FIRST and refuses with HTTP 404, error code ResourceNotFoundException and message "Unable to find the cluster" - the whole message is fixed text for the cluster resource class, with no part taken from the request or from state; the ARN the request named is carried in the structured member resourceId and the resource class in resourceType ("Cluster"), never spliced into the message. That 404 is returned even though the recorded request's applyAction is the Amazon RDS spelling `system-update`, i.e. outside the action list this service documents - so the nonexistent resource outranks the unrecognised action value.

Emulator: the handler refuses on the action value instead. services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/src/ops/apply_pending_maintenance_action.rs calls state::validate_apply_action("applyAction", ...) (line 308) and OptIn::parse (line 310) BEFORE taking the store lock (line 313) and looking the ARN up in guard.clusters (line 316), so the already-correct cluster not-found refusal built at lines 316-323 via state::not_found(state::ResourceKind::Cluster, ...) is unreachable for this request. Replay result: expected_status 404, actual_status 400; detail '$.message: value_mismatch (expected \'Unable to find the cluster\', got "Invalid Input - \'system-update\'. ApplyAction must be one of ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE.")', '$.resourceId: missing (expected the cluster ARN, got None)', '$.resourceType: missing (expected \'Cluster\', got None)'. So the emulator serves HTTP 400 with error code ValidationException and a message of the form "Invalid Input - '<the applyAction value from the request>'. ApplyAction must be one of ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE." (fixed text plus the rejected value echoed from the request and the fixed action list), and the body carries no resourceId/resourceType because it is not the not-found shape at all. Divergence_key service=docdb-elastic|ApplyPendingMaintenanceAction|status=404->400|keys=$.message,$.resourceId,$.resourceType,$headers.x-amzn-errortype,status.

Why: a client branching on the refusal cannot tell "this cluster does not exist" from "this request was malformed". Existence probes, delete-then-poll loops and provisioning code that catches ResourceNotFoundException to treat the resource as absent instead get a 400 ValidationException, which SDK error-handling and retry layers classify as a non-retryable caller bug rather than a missing resource; the two structured members AWS always populates on this error (resourceId, resourceType), which such clients read to identify WHICH resource was missing, are absent entirely. A caller that forwards an action name obtained from the Amazon RDS view of DocumentDB (which spells these actions `system-update`) is told its action name is wrong when the real problem is that the ARN names nothing. The 400-vs-404 status difference also changes how proxies, metrics and alarm thresholds classify the call.

Fix: the operation's handler/validation ordering in src/ops/apply_pending_maintenance_action.rs of the docdb-elastic crate - resolve resourceArn against guard.clusters and return the cluster ResourceNotFoundException before the applyAction value-domain check, leaving the request-shape rules the model itself constrains (member lengths, OptInType enum membership) where they are. The not-found constructor and its message in src/state.rs are already correct and need no change.

Note on the header line in the same detail: '$headers.x-amzn-errortype: shape_mismatch (expected <shaped-not-asserted>, got ValidationException:http://internal.amazon.com/coral/com.amazonaws.docdbelastic/)' is a consequence of serving the wrong error class PLUS the already-filed shared restJson1 error-serializer fault that appends an Amazon-internal Coral namespace URL to x-amzn-errortype (open issue 20261125T105922Z-docdb-elastic-tagresource-and-untagresource-not-found-refusals.md, which carries its own wire replay keys on fixture docdb-elastic-tag-resource-ops-missing-cluster-not-found). It is therefore not counted as a separate cause here; once this handler returns the 404 the header will still read ResourceNotFoundException:<coral-url> until that serializer issue is closed.

Related open issues (none covers this wire step - replay reports owned_by EMPTY and stub_path empty for this cluster): 20261203T030113Z-docdb-elastic-applypendingmaintenanceaction-validates-applyaction-s-value-domain-before-resolving.md describes the same ordering fault but is a BEHAVIORAL issue (Issue-Corpus: simparity-behavioral-aws-v1) keyed to check docdb-elastic.apply-maintenance-action-missing-resource-not-found and carries no wire replay key, so this wire step is left un-gated by it; 20261201T082215Z-docdb-applypendingmaintenanceaction-not-found-is-answered-with-the.md covers the Amazon RDS (`docdb`) view of this operation - a different service and a different refusal (InvalidParameterValue vs ResourceNotFoundFault); 20261202T035004Z-docdb-elastic-applypendingmaintenanceaction-wrong-behavior--r2.md covers UNDO_OPT_IN semantics on an action that already exists.

Traces: docdb-elastic-apply-maintenance-action-missing-resource-not-found#task#1 (ApplyPendingMaintenanceAction, Cause 1).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up true; /__admin/health answered 200 and the :37393 data listener accepts). 6 fixtures replayed, 16 steps total: 15 passed, 1 mismatched, 0 errored, 0 blocked; score_pct 93.8; divergence_count 1; bootstrap_signal false.

Divergence cluster - ApplyPendingMaintenanceAction, fixture docdb-elastic-apply-maintenance-action-missing-resource-not-found, step task#1, verdict 'mismatch', expected_status 404, actual_status 400, affected ['docdb-elastic-apply-maintenance-action-missing-resource-not-found#task#1'] (affected_count 1), stub_path empty, owned_by EMPTY. Detail as returned:

  status: expected 404, got 400
  $.message: value_mismatch (expected 'Unable to find the cluster', got "Invalid Input - 'system-update'. ApplyAction must be one of ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE.")
  $.resourceId: missing (expected 'arn:aws:docdb-elastic:<region>:<account>:cluster/<cluster-id>', got None)
  $.resourceType: missing (expected 'Cluster', got None)
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ValidationException:http://internal.amazon.com/coral/com.amazonaws.docdbelastic/')

Expected (recorded AWS; modeled ResourceNotFoundException httpError 404):
  HTTP 404
  error code  = ResourceNotFoundException
  message     = "Unable to find the cluster"   <- entirely FIXED text for the cluster
                                                  resource class; nothing in it comes from
                                                  the request or from state
  resourceId  = the resourceArn the request named          <- value from the REQUEST
  resourceType= the cluster resource class, "Cluster"      <- fixed text
  and no pending-action record is created for the nonexistent ARN.

Actual (emulator):
  HTTP 400
  error code  = ValidationException
  message     = "Invalid Input - '<applyAction from the request>'. ApplyAction must be one of
                 ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE,
                 MASTER_USER_PASSWORD_UPDATE."
                 (fixed text + the rejected value echoed from the request + the fixed
                  action list from the crate's MAINTENANCE_ACTIONS)
  resourceId / resourceType absent - the body is the ValidationException shape, not the
  not-found shape.

Requirement classes: the HTTP status (404), the error code (ResourceNotFoundException) and the error message ("Unable to find the cluster", fixed text in full) are requirements and all three diverge. resourceId's value is taken from the request's resourceArn and resourceType is the fixed cluster class string - the specific ARN/account/region/cluster-id in any one recording is NOT part of the requirement, only that the member is present and echoes the ARN the request supplied. The x-amzn-errortype value is asserted by SHAPE (expected '<shaped-not-asserted>'): its leading token must be the modeled error code; the Coral-namespace qualifier the emulator appends is the already-filed shared-serializer fault noted in the description.

Code path (services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda):
  src/ops/apply_pending_maintenance_action.rs:308  state::validate_apply_action("applyAction", &input.apply_action)  <- refuses here, 400 ValidationException
  src/ops/apply_pending_maintenance_action.rs:310  OptIn::parse(...)
  src/ops/apply_pending_maintenance_action.rs:313  store.lock()
  src/ops/apply_pending_maintenance_action.rs:316  guard.clusters.get_mut(&input.resource_arn)      <- never reached
  src/ops/apply_pending_maintenance_action.rs:318-322  ResourceNotFoundException(state::not_found(ResourceKind::Cluster, ...))  <- the correct refusal, unreachable for this request

Model basis: smithy_query on services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/smithy-model/com-amazonaws-docdbelastic-chimeradblionfishservicelambda.json - service_info (protocols [restJson1], sigv4Name docdb-elastic, arnNamespace docdb-elastic, version 2022-11-28, common_errors InternalServerException/ThrottlingException/ValidationException), operation ApplyPendingMaintenanceAction (POST /pending-action, @idempotent, required resourceArn/applyAction/optInType, errors incl. ResourceNotFoundException httpError 404 and ValidationException httpError 400), and shapes ResourceNotFoundException (message/resourceId/resourceType all @required) and ValidationException (message/reason @required).

## Steps to Reproduce
1. Boot the emulator with the docdb-elastic service mounted and target it with sigv4 credentials. Create no elastic cluster.
2. Build a well-formed ARN for a cluster that does not exist, e.g. arn:aws:docdb-elastic:<region>:<account>:cluster/00000000-0000-0000-0000-000000000000.
3. Call ApplyPendingMaintenanceAction: POST /pending-action with body {"resourceArn": "<that ARN>", "applyAction": "system-update", "optInType": "IMMEDIATE"}.
4. Observed: HTTP 400, error code ValidationException, message "Invalid Input - 'system-update'. ApplyAction must be one of ENGINE_UPDATE, ENGINE_UPGRADE, SECURITY_UPDATE, OS_UPDATE, MASTER_USER_PASSWORD_UPDATE.", and no resourceId/resourceType members.
   Expected: HTTP 404, error code ResourceNotFoundException, message "Unable to find the cluster", resourceId = the resourceArn from the request, resourceType = the cluster resource class ("Cluster").
5. Isolate the ordering: repeat step 3 with an applyAction INSIDE the documented set (e.g. "OS_UPDATE") against the same nonexistent ARN - the emulator then answers the correct 404 ResourceNotFoundException / "Unable to find the cluster", which shows the defect is the position of the applyAction value-domain check relative to the resourceArn lookup, not the not-found refusal itself.
6. Re-replay fixture docdb-elastic-apply-maintenance-action-missing-resource-not-found, step task#1, to confirm the fix; the step must pass.
