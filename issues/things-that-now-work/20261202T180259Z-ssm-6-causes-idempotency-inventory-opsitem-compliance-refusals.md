Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.create-patch-baseline-client-token-reused-with-other-description-rejected ssm.delete-inventory-client-token-reused-with-other-option-rejected ssm.describe-available-patches-page-size-below-one-rejected ssm.opsitem-severity-outside-one-to-four-rejected ssm.put-compliance-items-refuses-oversized-and-over-count-writes ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.create-patch-baseline-client-token-reused-with-other-description-rejected|run#16|AssertionError|assert got == ("IdempotentParameterMismatch", _MISMATCH_MESSAGE), (
Issue-Key: ssm.delete-inventory-client-token-reused-with-other-option-rejected|run#11|AssertionError|assert got == (
Issue-Key: ssm|DescribeAvailablePatches|ValidationException
Issue-Key: ssm.opsitem-severity-outside-one-to-four-rejected|_assert_severity_refusal#7|AssertionError|assert msg.startswith(_HEAD) and msg.endswith(_TAIL), f"{label}: message was {msg!r}"
Issue-Key: ssm.put-compliance-items-refuses-oversized-and-over-count-writes|run#12|AssertionError|assert oversized == (
Issue-Key: ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress|_poll_until#11|Timeout|time.sleep(interval_s)
Issue-Commit: b3f8403c1614d17c8224b25082ccd082e413d56b

# ssm: 6 causes — idempotency/inventory/OpsItem/compliance refusals carry emulator-authored codes and messages, DescribeAvailablePatches enforces a MaxResults ceiling AWS does not, and a cancelled maintenance-window execution with an in-flight task never settles

> _Note: this issue was identified against the code base at commit `b3f8403c1614d17c8224b25082ccd082e413d56b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePatchBaseline, DeleteInventory, DescribeAvailablePatches, CreateOpsItem, UpdateOpsItem, PutComplianceItems, CancelMaintenanceWindowExecution

## Description
Six net-new root causes in the SSM emulator, all grounded in failing behavioral checks of the `ssm` service. Each cause below is independent and must be closed separately.

Related but NON-covering open issues (named for context only; none carries these replay keys): 20261127T234429Z-ssm-opscenter-and-opsmetadata-refusals-carry-wrong-codes-wrong.md, 20261127T234429Z-ssm-validationexception-rendering-diverges-on-ten-document-tag.md, 20261130T143112Z-ssm-cancelmaintenancewindowexecution-leaves-the-cancelled-run-s-queued.md, 20261130T003820Z-ssm-2-causes-a-cron-window-s-lambda.md, 20261129T214534Z-ssm-3-causes-a-maintenance-window-execution-is.md.

=== Cause 1 of 6: CreatePatchBaseline's IdempotentParameterMismatch carries a message AWS leaves empty ===
AWS: Smithy (services/service-com-amazonaws-ssm-amazonssm) models CreatePatchBaseline with the client error `IdempotentParameterMismatch` (httpError 400) and `ClientToken` as an @idempotencyToken of length 1-256. Recorded behavior only for the body: when a spent ClientToken is replayed with a different `Description`, AWS answers HTTP 400 with `Error.Code = IdempotentParameterMismatch` and an EMPTY `Error.Message` (the refusal carries no message text at all). There is no fixed text and no variable part — the message is the empty string.
Emulator: answers the right code but invents a message: `IdempotentParameterMismatch` / "The parameters don't match the original call to the API with the same idempotency token."
Why: a client that surfaces or matches on `Error.Message` for this refusal sees text AWS never sends; message-equality assertions and log/UX comparisons against AWS diverge even though the code matches.
Fix: the CreatePatchBaseline handler's idempotency-token comparison must raise IdempotentParameterMismatch with no message member set, rather than a hand-written string; the error serializer must then omit (or emit empty) `message` for that shape.
Traces: ssm.create-patch-baseline-client-token-reused-with-other-description-rejected.

=== Cause 2 of 6: DeleteInventory's token-reuse refusal uses the generic inventory-parameters message ===
AWS: Smithy models DeleteInventory with `ClientToken` as an @idempotencyToken (UUID pattern) and the client error `InvalidDeleteInventoryParametersException` (httpError 400, awsQueryError code InvalidDeleteInventoryParameters). Recorded behavior only for the text: reusing a spent token with a different `SchemaDeleteOption` is refused 400 `InvalidDeleteInventoryParametersException` with the fixed message "The client token is used with different request parameters than original request. You must specify same parameters" — that whole string is fixed text, with no values taken from the request.
Emulator: returns the same code with the unrelated generic message "One or more of the parameters specified for the delete operation isn't valid. Verify all parameters and try again.", i.e. the message for a malformed delete request rather than for a token conflict.
Why: the two failure classes become indistinguishable to a client — a caller cannot tell "you reused a token with other parameters" (retry with the original parameters, or a fresh token) from "your delete parameters are invalid" (fix the request), so retry logic takes the wrong branch.
Fix: the DeleteInventory handler's ClientToken-conflict branch must carry its own message text, distinct from the request-validation branch that currently supplies the message.
Traces: ssm.delete-inventory-client-token-reused-with-other-option-rejected.

=== Cause 3 of 6: DescribeAvailablePatches refuses a MaxResults above 100 that AWS serves ===
AWS: Smithy models `DescribeAvailablePatchesRequest$MaxResults` as PatchBaselineMaxResults with @range {min: 1, max: 100}. Recorded behavior shows AWS enforces only the LOWER bound server-side: `MaxResults = 101` is ACCEPTED and returns 101 patches in one page, while `MaxResults = 0` is refused HTTP 400 `ValidationException` with "1 validation error detected: Value '0' at 'maxResults' failed to satisfy constraint: Member must have value greater than or equal to 1" — fixed text with the offending value ('0'), the member path ('maxResults') and the limit (1) taken from the request and the model.
Emulator: refuses the 101-item page with HTTP 400 `ValidationException` "1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100", so the call never returns a page at all.
Why: a client that asks for a page larger than the modeled ceiling (as the SDK permits once client-side validation is disabled, and as AWS serves) is refused instead of served; paging code that works against AWS errors out against the emulator.
Fix: DescribeAvailablePatches input validation must drop the upper-bound check on `maxResults` and keep only the `>= 1` check, matching the server-side enforcement the recording shows.
Traces: ssm.describe-available-patches-page-size-below-one-rejected.

=== Cause 4 of 6: the OpsItem Severity refusal message is re-worded ===
AWS: Smithy models `CreateOpsItem$Severity` / `UpdateOpsItem$Severity` as OpsItemSeverity (length 1-64, pattern ^(?!\s*$).+$) and both operations with the client error `OpsItemInvalidParameterException` (httpError 400). The accepted values are the numbers 1 to 4 — not expressed in the model, so recorded behavior only: a Severity of "0", "5" or a 64-character non-numeric word is refused HTTP 400 `OpsItemInvalidParameterException`, `ParameterNames = ["Severity"]`, with the message built from fixed text plus the service's standard error suffix: "Severity should be a number from 1 to 4. (Service: AmazonSSM; Status Code: 400; Error Code: OpsItemInvalidParameterException; Request ID: <request id>; Proxy: null)". Everything outside `<request id>` is fixed text; the request id is the per-call value and is not part of the requirement. Notably the message does NOT echo the rejected value.
Emulator: refuses with the right code but the wrong text — "Severity 0 isn't one of the severity options, which range from 1 to 4 (Service: AmazonSSM; Status Code: 400; Error Code: OpsItemInvalidParameterException; Request ID: ...; Proxy: null)" — an emulator-authored sentence that also interpolates the rejected value, where AWS's sentence is value-free and ends with a period before the suffix.
Why: clients and operators that match or display OpsCenter validation text see a message AWS never emits; the same message is produced for the create and the update path, so neither matches AWS.
Fix: the CreateOpsItem/UpdateOpsItem Severity validation must emit AWS's fixed sentence (with no interpolated value) ahead of the standard "(Service: AmazonSSM; Status Code: 400; Error Code: ...; Request ID: ...; Proxy: null)" suffix.
Traces: ssm.opsitem-severity-outside-one-to-four-rejected.

=== Cause 5 of 6: PutComplianceItems refuses an oversized write with the wrong error shape ===
AWS: Smithy models PutComplianceItems with BOTH `ItemSizeLimitExceededException` and `TotalSizeLimitExceededException` as distinct client errors (each httpError 400), and `Items` as ComplianceItemEntryList with @length {min: 0, max: 10000}. Recorded behavior for the body-size refusal: a write whose 500-character `Title`s total about 1 MB is refused HTTP 400 `ItemSizeLimitExceededException` with the fixed message "Compliance item can have up to 800 KB in total." (whole string fixed; the 800 KB figure is the service limit, not a per-run value).
Emulator: refuses the same write with the sibling shape `TotalSizeLimitExceededException` and the inventory-flavoured message "The size of inventory data has exceeded the total size limit for the resource."
Why: a client catching `ItemSizeLimitExceededException` to shrink and resubmit one compliance upload never sees it, and instead sees the total-resource-size error, which means "this resource has no room left" rather than "this single upload is too big" — the two imply different remediations.
Fix: the PutComplianceItems size validation must select `ItemSizeLimitExceededException` with its own message for a single oversized upload, keeping `TotalSizeLimitExceededException` for the per-resource total.
Traces: ssm.put-compliance-items-refuses-oversized-and-over-count-writes.

=== Cause 6 of 6: cancelling a maintenance-window execution with a task already in flight never settles ===
AWS: Smithy models CancelMaintenanceWindowExecution (input WindowExecutionId, output WindowExecutionId, errors DoesNotExistException/InternalServerError). Recorded behavior: a window execution whose registered LAMBDA task is already IN_PROGRESS, plus a lower-priority task still queued behind it, is cancelled so that BOTH task invocations are reported CANCELLED and the window execution itself reaches the terminal status CANCELLED, observable through DescribeMaintenanceWindowExecutions / ...ExecutionTaskInvocations.
Emulator: the flow produces no verdict at all — the check reaches its 60 s budget with the scenario still unresolved (replay detail: "Check timed out after 60.0s"), so the IN_PROGRESS task, the queued task and the execution's terminal CANCELLED status are never observable. Hypothesis: the window execution/task state machine never presents an in-flight invocation that a cancel can reach, so the scenario cannot advance — consistent with, but not covered by, 20261130T003820Z-ssm-2-causes-a-cron-window-s-lambda.md (a LAMBDA task is already SUCCESS when first observed) and 20261130T143112Z-ssm-cancelmaintenancewindowexecution-leaves-the-cancelled-run-s-queued.md (a queued task of a cancelled run still starts). Neither of those issues carries this check's replay key.
Why: a client that cancels a running maintenance window cannot observe the cancellation — in-flight and queued task invocations never report CANCELLED and the execution never reaches a terminal state, so automation that waits for a cancelled window to settle hangs.
Fix: the maintenance-window execution engine's task dispatch/state transitions and the CancelMaintenanceWindowExecution handler, so a registered task occupies real time, is observable IN_PROGRESS, and cancellation drives both the in-flight and the queued invocation plus the execution record to CANCELLED.
Traces: ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress.

## Evidence
Replayed suite: 641/848 passed; the six causes below are the `ssm` failures not marked ALREADY FILED or OWNED.

Cause 1 — ssm.create-patch-baseline-client-token-reused-with-other-description-rejected (mismatch):
  expected: ('IdempotentParameterMismatch', '')  [AWS sends this refusal with no message text]
  actual:   ('IdempotentParameterMismatch', "The parameters don't match the original call to the API with the same idempotency token.")

Cause 2 — ssm.delete-inventory-client-token-reused-with-other-option-rejected (mismatch):
  expected: ('InvalidDeleteInventoryParametersException', 'The client token is used with different request parameters than original request. You must specify same parameters')
  actual:   ('InvalidDeleteInventoryParametersException', "One or more of the parameters specified for the delete operation isn't valid. Verify all parameters and try again.")

Cause 3 — ssm.describe-available-patches-page-size-below-one-rejected (error):
  expected: DescribeAvailablePatches(Filters=[PRODUCT=WindowsServer2019], MaxResults=101) returns 101 patches; only MaxResults=0 is refused, with "1 validation error detected: Value '0' at 'maxResults' failed to satisfy constraint: Member must have value greater than or equal to 1"
  actual:   botocore.errorfactory.ValidationException: An error occurred (ValidationException) when calling the DescribeAvailablePatches operation: 1 validation error detected: Value '101' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 100

Cause 4 — ssm.opsitem-severity-outside-one-to-four-rejected (mismatch):
  expected message head: "Severity should be a number from 1 to 4. (Service: AmazonSSM; Status Code: 400; Error Code: OpsItemInvalidParameterException; Request ID: " … tail "; Proxy: null)"; ParameterNames == ['Severity']
  actual:   "Severity 0 isn't one of the severity options, which range from 1 to 4 (Service: AmazonSSM; Status Code: 400; Error Code: OpsItemInvalidParameterException; Request ID: <per-run id>; Proxy: null)"

Cause 5 — ssm.put-compliance-items-refuses-oversized-and-over-count-writes (mismatch):
  expected: ('ItemSizeLimitExceededException', 'Compliance item can have up to 800 KB in total.')
  actual:   ('TotalSizeLimitExceededException', 'The size of inventory data has exceeded the total size limit for the resource.')

Cause 6 — ssm.cancel-maintenance-window-execution-reaches-a-task-already-in-progress (mismatch):
  expected: the IN_PROGRESS LAMBDA task invocation and the queued lower-priority task both reported CANCELLED, and the window execution reaching terminal CANCELLED
  actual:   "Check timed out after 60.0s" — the scenario never reaches any of those observations

## Steps to Reproduce
Boot the emulator and replay the ssm behavioral checks named in trace_ids. Per cause:

1. CreatePatchBaseline with Name, OperatingSystem=AMAZON_LINUX_2023, a Description, ApprovalRules and a fresh ClientToken; replay the identical request (same BaselineId comes back); then replay the SAME ClientToken with a different Description. Inspect Error.Code and Error.Message — AWS: code IdempotentParameterMismatch, message empty.

2. PutInventory a Custom:* inventory type on an Online managed node, then DeleteInventory(TypeName, ClientToken=<uuid>) with no SchemaDeleteOption; call DeleteInventory again with the SAME ClientToken and SchemaDeleteOption=DisableSchema. Inspect the refusal message.

3. With botocore parameter_validation disabled, call DescribeAvailablePatches(Filters=[{Key: PRODUCT, Values: [WindowsServer2019]}], MaxResults=101) — AWS returns 101 patches; then MaxResults=0 — AWS refuses with the "greater than or equal to 1" ValidationException.

4. CreateOpsItem(Title, Source, Description, Severity="0") — also "5" and a 64-character non-numeric word — and UpdateOpsItem(OpsItemId, Severity="5"). Inspect Error.Code, Error.Message and ParameterNames.

5. On an Online managed node, PutComplianceItems(ResourceId=<instance>, ResourceType=ManagedInstance, ComplianceType=Patch, ExecutionSummary, Items=100 entries with a 500-char Title) to succeed, then the same write with 2000 such entries (~1 MB). Inspect Error.Code and Error.Message.

6. Create a maintenance window, register a LAMBDA task invoking a function that sleeps ~45 s plus a lower-priority LAMBDA task, let the window execution start, then call CancelMaintenanceWindowExecution(WindowExecutionId) while the first task is IN_PROGRESS and poll DescribeMaintenanceWindowExecutions / DescribeMaintenanceWindowExecutionTaskInvocations for CANCELLED.
