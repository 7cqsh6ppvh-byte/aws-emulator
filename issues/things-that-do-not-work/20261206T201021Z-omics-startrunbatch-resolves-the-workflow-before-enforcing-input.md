Issue-Source: trace-sweep-divergence
Issue-Trace: omics-start-run-batch-member-constraint-validation-errors
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: omics-start-run-batch-member-constraint-validation-errors
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics|StartRunBatch|4xx->4xx|$.message
Issue-Key: omics|StartRunBatch|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: omics|StartRunBatch|4xx->4xx|status
Issue-Commit: c6af744bb6e574ce0d55b183f51ea08cd44780bf

# omics StartRunBatch resolves the workflow before enforcing input constraints, answering 404 ResourceNotFoundException where AWS answers 400 ValidationException

> _Note: this issue was identified against the code base at commit `c6af744bb6e574ce0d55b183f51ea08cd44780bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartRunBatch

## Description
One root cause: StartRunBatch performs resource resolution (the workflow lookup) BEFORE the modeled input-constraint validation of its request members, so a request that is both constraint-invalid and names a nonexistent workflow is refused as a missing resource instead of as invalid input. Protocol-level constraint validation precedes any state lookup in AWS, so the constraint error is the one that must surface.

Cause 1 of 1: StartRunBatch with an empty `batchRunSettings.inlineSettings` list and an unknown workflow id.
AWS: Smithy (services/service-com-amazonaws-omics-omics/smithy-model/com-amazonaws-omics-omics.json) models StartRunBatch POST /runBatch (success 201) with required members `requestId` (@idempotencyToken), `defaultRunSetting` and `batchRunSettings`. `batchRunSettings` targets the union BatchRunSettings, whose member `inlineSettings` targets list InlineSettings with @length {min: 1, max: 100} ("A list of per-run configurations provided inline in the request... Supports up to 100 entries"). A member violating a @length constraint is a ValidationException (errorKind client, httpError 400, doc "The input fails to satisfy the constraints specified by an Amazon Web Services service"), raised during request validation and therefore BEFORE the handler can look a workflow up. The recorded response is 400 / ValidationException with the standard AWS constraint-violation message: `1 validation error detected: Value '[]' at 'batchRunSettings.inlineSettings' failed to satisfy constraint: Member must have length greater than or equal to 1`. Fixed text: `<N> validation error(s) detected: Value '` ... `' at '` ... `' failed to satisfy constraint: Member must have length greater than or equal to ` ... . Variable parts: the error count N (1 here), the rejected value as serialized ('[]' for the empty list), the member path from the request shape ('batchRunSettings.inlineSettings'), and the limit from the model's @length min (1). The error type header is x-amzn-errortype: ValidationException.
Emulator: answers 404 with x-amzn-errortype: ResourceNotFoundException and message `Workflow 9999999999 not found` — it skipped the member-constraint check entirely and reported the workflow lookup result instead. The message template it chose ('Workflow <workflowId> not found') is not at issue here; the status, the error code and the whole error class are.
Why: a client gets the wrong error class for a malformed request. Constraint violations are permanent client bugs that an SDK surfaces as ValidationException and must never retry or re-resolve, whereas ResourceNotFoundException drives "create the workflow / wait and retry" recovery; so a caller submitting an empty inlineSettings list is told its workflow is missing, chases a nonexistent resource problem, and never learns its request body is invalid. SDK error-shape matching on ValidationException also fails, and any code branching on 400 vs 404 takes the wrong branch.
Fix: the StartRunBatch request-validation stage must run the modeled member constraints (BatchRunSettings.inlineSettings @length min 1, and its siblings) and return ValidationException before the handler's workflow resolution; today the handler's workflow lookup runs first. The validation seam is the deserialize-then-validate step ahead of `handle` in services/service-com-amazonaws-omics-omics/src/ops/start_run_batch.rs.
Traces: omics-start-run-batch-member-constraint-validation-errors#task#6.

No open issue covers this. The open omics issues are the DeleteRunCache and GetReference stubs, the CreateSequenceStore response issue, the run-batch state-guard ValidationException message issue (20261206T035525Z-omics-run-batch-state-guard-refusals-carry-emulator.md, about cancel/delete state guards, not validation ordering), and the cloudformation__omics CreateStack issue.

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture omics-start-run-batch-member-constraint-validation-errors, step task#6 (operation StartRunBatch):
  status: expected 400, got 404
  $headers.x-amzn-errortype: expected a ValidationException-shaped error, got 'ResourceNotFoundException'
  $.message: expected "1 validation error detected: Value '[]' at 'batchRunSettings.inlineSettings' failed to satisfy constraint: Member must have length greater than or equal to 1", got 'Workflow 9999999999 not found'

Model evidence: BatchRunSettings is a union whose member inlineSettings targets list InlineSettings with @length {min 1, max 100}; StartRunBatch declares ValidationException (httpError 400) and ResourceNotFoundException (httpError 404) among its errors, and marks requestId, defaultRunSetting and batchRunSettings required.

In the expected message, the fixed text is the AWS constraint-violation template ('<N> validation error detected: Value '<value>' at '<memberPath>' failed to satisfy constraint: Member must have length greater than or equal to <min>'); the variable parts are the count (1), the serialized rejected value ('[]'), the member path taken from the request shape ('batchRunSettings.inlineSettings') and the limit taken from the model (1). The workflow id 9999999999 in the emulator's message is a per-fixture request value.

## Steps to Reproduce
1. POST /runBatch (StartRunBatch) with a valid requestId, a defaultRunSetting whose workflowId names no existing workflow (e.g. 9999999999), and batchRunSettings set to {"inlineSettings": []} — i.e. the request violates InlineSettings' @length min of 1 AND names a missing workflow.
2. Read the response status, the x-amzn-errortype header and $.message.
   AWS: 400 / ValidationException / "1 validation error detected: Value '[]' at 'batchRunSettings.inlineSettings' failed to satisfy constraint: Member must have length greater than or equal to 1" — the constraint error wins because request validation precedes resource resolution.
   Emulator: 404 / ResourceNotFoundException / 'Workflow <workflowId> not found'.
3. Control: repeat with the SAME empty inlineSettings but an existing workflow id — the emulator then does report the constraint error, confirming the ordering (not the check itself) is the defect.

Replay to confirm: omics-start-run-batch-member-constraint-validation-errors#task#6.
