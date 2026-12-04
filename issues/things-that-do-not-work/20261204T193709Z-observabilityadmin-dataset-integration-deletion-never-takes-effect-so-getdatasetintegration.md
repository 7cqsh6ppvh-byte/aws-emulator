Issue-Source: trace-sweep-divergence
Issue-Trace: observabilityadmin-dataset-integration-lifecycle
Issue-Step: task#10
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: observabilityadmin-dataset-integration-lifecycle
Issue-Shape-Id: com.amazonaws.observabilityadmin#ObservabilityAdmin
Issue-Key: observabilityadmin|GetDatasetIntegration|4xx->2xx|$.Message
Issue-Key: observabilityadmin|GetDatasetIntegration|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: observabilityadmin|GetDatasetIntegration|4xx->2xx|status
Issue-Commit: 877ca542e8d381d8ff0f1947aecd2f473801d842

# Dataset integration deletion never takes effect, so GetDatasetIntegration answers 200 for a deleted integration

> _Note: this issue was identified against the code base at commit `877ca542e8d381d8ff0f1947aecd2f473801d842`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDatasetIntegration

## Description
One cause, filed as one issue.

Cause 1 of 1: after the account's dataset integration has been deleted, GetDatasetIntegration still reports it as present (fixture observabilityadmin-dataset-integration-lifecycle, step task#10).

AWS: Smithy GetDatasetIntegration is readonly, takes required input Arn (ResourceArn, length 1..1011, pattern ^arn:aws([a-z0-9\-]+)?:([a-zA-Z0-9\-]+):([a-z0-9\-]+)?:([0-9]{12})?:(.+)$), returns 200 with Arn/RoleArn/CreatedAt/UpdatedAt, and models ResourceNotFoundException (HTTP 404, documented "The specified resource (such as a telemetry rule) could not be found") for an ARN no record answers. DeleteDatasetIntegration is documented as "Deletes a dataset integration for the caller's account in the current region. This operation is idempotent; if you submit the same delete more than once, each call succeeds" and is modelled @idempotent with success status 204. So once the delete has succeeded, the account/region holds no dataset integration and every subsequent read of that ARN is a 404 ResourceNotFoundException whose body carries the modelled ResourceNotFoundException (x-amzn-errortype: ResourceNotFoundException, ResourceId = the requested ARN, ResourceType = the dataset-integration resource type) — the deletion is durable, not a no-op.
  Error-message requirement for that refusal: the model states no text, so the wording is recorded behavior only — the recording shows the whole sentence as FIXED text, "Dataset integration not found.", with no variable part spliced in from the request or state (the requested ARN travels in ResourceId, not in the message). The recorded 404 for this step asserts exactly that Message. NOTE: the emulator's own constant drops the terminating period, and THAT wording divergence is already owned by the open issue 20261129T073539Z-observabilityadmin-dataset-integration-arn-identity-and-refusal-message-text.md (its Cause 4, keyed status 404->404 on $.Message). This issue is NOT that: this step's divergence is keyed status 404->200 — the emulator does not refuse at all — and no open issue carries its replay key.

Emulator: answers HTTP 200 with a full GetDatasetIntegration payload (Arn, RoleArn, CreatedAt, UpdatedAt) for the integration the preceding delete in the same fixture had removed. The replay reports: status expected 404, got 200; $.Message missing (expected 'Dataset integration not found.', got None); response header x-amzn-errortype missing entirely (no modelled error is emitted). The reason is that nothing in the emulator ever removes the record: services/service-com-amazonaws-observabilityadmin-observabilityadmin/src/ops/delete_dataset_integration.rs is still the scaffold (its handler returns crate::scaffolded::Scaffolded::not_implemented("DeleteDatasetIntegration")), and the dataset-integration state module exposes only insert_dataset_integration / resolve_dataset_integration_key / dataset_integration / dataset_integration_count — there is no removal path and no un-indexing of the ARN. GetDatasetIntegration's handler therefore keeps resolving the stored record through store.dataset_integration(&region, &input.arn) forever and returns 200. The unimplemented DeleteDatasetIntegration operation itself is reported separately by the replay as a stub-blocked step; this entry is the read-after-delete fidelity divergence the stub leaves on an operation that IS implemented, and closing it requires the delete to actually remove the record so that this Get refuses.

Why: the dataset-integration lifecycle has no terminal state against the emulator. A provisioning or teardown client (CloudFormation/Terraform-style delete-then-poll-until-gone, or an idempotent cleanup that deletes and then confirms absence) deletes the account's integration, reads it back, is told 200 that it still exists, and either loops forever waiting for the resource to disappear or concludes the delete silently failed and retries. Conversely a client that keys "already exists" off a successful Get will refuse to re-create the integration after a legitimate delete, since the emulator claims the singleton is still present; a re-create then hits the ConflictException path instead of succeeding, so the account can never get back to a clean state.

Fix: DeleteDatasetIntegration's handler (services/.../src/ops/delete_dataset_integration.rs) plus the dataset-integration state module it needs — the state needs a removal that drops the (region, resource-id) record AND its entry in the ARN index, and the delete handler must call it and answer the modelled 204 idempotently (a delete of an ARN no record answers still succeeds). GetDatasetIntegration's own handler is correct in shape: once the record is gone its existing not-found branch produces the 404 ResourceNotFoundException, so this cause is closed in the delete path and the state's removal, and verified through this Get step.

Traces: observabilityadmin-dataset-integration-lifecycle#task#10 (GetDatasetIntegration, expected 404 ResourceNotFoundException, got 200). Related but NOT part of this issue: task#12 (ListDatasetIntegrations still reporting the deleted summary) is owned by the open dataset-integration ARN/message issue, and task#3's message-period divergence is its Cause 4.

## Evidence
Replayed against the emulator booted from this checkout, trace set simparity-wire-aws-v1, fixture observabilityadmin-dataset-integration-lifecycle, step task#10, service token "observabilityadmin" (bootstrapped).

Divergence key: service=observabilityadmin|GetDatasetIntegration|status=404->200|keys=$.Message,$headers.x-amzn-errortype,status

Expected (AWS recording): HTTP 404; body a ResourceNotFoundException with $.Message = 'Dataset integration not found.' (entirely fixed text; the requested ARN travels in ResourceId, not in the message); response header x-amzn-errortype present naming the modelled error (ResourceNotFoundException).

Actual (emulator): HTTP 200; $.Message missing (got None); x-amzn-errortype header missing; the response instead carries the Arn/RoleArn/CreatedAt/UpdatedAt of the integration that was already deleted earlier in the same fixture. Timestamps and the generated role ARN in that payload are per-run values and are not part of the requirement; the requirement is that there be no 200 at all.

Emulator source for the cause: services/service-com-amazonaws-observabilityadmin-observabilityadmin/src/ops/delete_dataset_integration.rs:188 (handler returns Scaffolded::not_implemented, so nothing is ever removed); src/state/dataset_integrations.rs:159-207 (the state impl offers insert_dataset_integration and the ARN index, but no removal and no un-indexing); src/ops/get_dataset_integration.rs:174-197 (the Get resolves the still-stored record and returns 200).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1), fixture observabilityadmin-dataset-integration-lifecycle.
2. POST /CreateDatasetIntegration with a RoleArn so the account/region holds its one dataset integration.
3. POST /DeleteDatasetIntegration with Arn = the account's dataset-integration ARN (arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default) — AWS answers 204 and the integration is gone.
4. POST /GetDatasetIntegration (step task#10) with that same Arn -> observe HTTP 200 carrying Arn/RoleArn/CreatedAt/UpdatedAt instead of HTTP 404 with x-amzn-errortype ResourceNotFoundException and Message 'Dataset integration not found.'
5. Re-replay fixture observabilityadmin-dataset-integration-lifecycle step task#10 to confirm the Get refuses with the modelled 404 once the delete removes the record.
