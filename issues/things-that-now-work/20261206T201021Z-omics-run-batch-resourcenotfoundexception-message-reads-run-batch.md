Issue-Source: trace-sweep-divergence
Issue-Trace: omics-cancel-run-batch-malformed-and-unknown-batch-id
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: omics-cancel-run-batch-malformed-and-unknown-batch-id omics-run-batch-operations-on-unknown-batch-not-found omics-run-batch-operations-unknown-batch-and-workflow-not-found run-batch-and-configuration-unknown-id-not-found
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics|CancelRunBatch|4xx->4xx|$.message
Issue-Key: omics|GetBatch|4xx->4xx|$.message
Issue-Key: omics|ListRunsInBatch|4xx->4xx|$.message
Issue-Key: omics|DeleteBatch|4xx->4xx|$.message
Issue-Commit: c6af744bb6e574ce0d55b183f51ea08cd44780bf

# omics run-batch ResourceNotFoundException message reads 'Run batch <id> not found' instead of AWS's 'Batch <id> not found'

> _Note: this issue was identified against the code base at commit `c6af744bb6e574ce0d55b183f51ea08cd44780bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBatch

## Description
FOUR net-new root causes, one per run-batch operation whose unknown-id lookup refuses with ResourceNotFoundException. In every case the HTTP status (404) and the error code (ResourceNotFoundException) are CORRECT; only the message text diverges, and the message is part of the contract. All four refusals are produced by the SAME shared message builder, `crate::state::batch_not_found_message`, so all four read the same wrong sentence — but each operation is its own reachable divergence and each must be confirmed by its own replay.

The required message for this refusal class is, in AWS's wording: `Batch <batchId> not found`. Fixed text: `Batch ` and ` not found`. The ONE variable part is <batchId>, taken verbatim from the request's `batchId` member. The emulator instead emits `Run batch <batchId> not found` — it prefixes the resource noun with `Run `, so the subject noun of the sentence is wrong for every run-batch lookup. The recorded ids (123456789012345678, 40000000000000017) are values of one run and are NOT part of the required text.

Cause 1 of 4: CancelRunBatch on a batchId no batch carries.
AWS: Smithy (services/service-com-amazonaws-omics-omics/smithy-model/com-amazonaws-omics-omics.json) models CancelRunBatch POST /runBatch/cancel (success 202) with `batchId` (BatchId, @length 1..18, @pattern ^[0-9]+$, required) and error ResourceNotFoundException (errorKind client, httpError 404, doc "The target resource was not found in the current Region"). The model does not state the message text, so for the wording this is recorded behavior only: the recorded response is 404 / ResourceNotFoundException with message `Batch <batchId> not found`.
Emulator: answers 404 / ResourceNotFoundException with message `Run batch <batchId> not found`.
Why: a client that distinguishes this refusal from the other 404-bearing refusals of the same operation by message text never matches AWS's sentence, so "batch already gone, treat cancel as done" paths fall through to a hard error against the emulator.
Fix: the shared refusal-message builder `crate::state::batch_not_found_message`, reached from this handler's `store.run_batch(...)` None branch.
Traces: omics-cancel-run-batch-malformed-and-unknown-batch-id#task#3 (cluster of 4 steps, also omics-run-batch-operations-on-unknown-batch-not-found#task#4, omics-run-batch-operations-unknown-batch-and-workflow-not-found#task#3, run-batch-and-configuration-unknown-id-not-found#task#4).

Cause 2 of 4: GetBatch on a batchId no batch carries.
AWS: Smithy models GetBatch GET /runBatch/{batchId} (readonly, success 200) with `batchId` as an @httpLabel (BatchId, @length 1..18, @pattern ^[0-9]+$, required) and error ResourceNotFoundException (httpError 404). Message wording is recorded behavior only: 404 / ResourceNotFoundException / `Batch <batchId> not found`.
Emulator: answers 404 / ResourceNotFoundException / `Run batch <batchId> not found`.
Why: GetBatch is the poll operation for every batch lifecycle wait; a waiter that reads the refusal message to decide "deleted" vs "not yet visible" reads a sentence AWS never sends.
Fix: same builder, reached from the `store.run_batch(&input.batch_id)` None branch of the GetBatch handler.
Traces: omics-cancel-run-batch-malformed-and-unknown-batch-id#task#4 (cluster of 4 steps, also omics-run-batch-operations-on-unknown-batch-not-found#task#2, omics-run-batch-operations-unknown-batch-and-workflow-not-found#task#1, run-batch-and-configuration-unknown-id-not-found#task#1).

Cause 3 of 4: ListRunsInBatch on a batchId no batch carries.
AWS: Smithy models ListRunsInBatch GET /runBatch/{batchId}/run (readonly, paginated on startingToken/nextToken) with `batchId` as an @httpLabel (required) and error ResourceNotFoundException (httpError 404). Message wording is recorded behavior only: 404 / ResourceNotFoundException / `Batch <batchId> not found`.
Emulator: answers 404 / ResourceNotFoundException / `Run batch <batchId> not found`.
Why: a pagination loop that classifies the terminating refusal by message cannot tell this "no such batch" from an unrelated not-found, so it retries or aborts where AWS would stop cleanly.
Fix: same builder, reached from the batch lookup in the ListRunsInBatch handler before any page is assembled.
Traces: omics-run-batch-operations-on-unknown-batch-not-found#task#3 (cluster of 3 steps, also omics-run-batch-operations-unknown-batch-and-workflow-not-found#task#2, run-batch-and-configuration-unknown-id-not-found#task#3).

Cause 4 of 4: DeleteBatch on a batchId no batch carries.
AWS: Smithy models DeleteBatch DELETE /runBatch/{batchId} (@idempotent, success 202) with `batchId` as an @httpLabel (required) and error ResourceNotFoundException (httpError 404). Message wording is recorded behavior only: 404 / ResourceNotFoundException / `Batch <batchId> not found`.
Emulator: answers 404 / ResourceNotFoundException / `Run batch <batchId> not found`.
Why: DeleteBatch is modeled @idempotent, so a repeated delete is a normal client path and its refusal message is exactly what a client matches on to swallow the second call; against the emulator the match fails and the delete looks failed.
Fix: same builder, reached from the batch lookup in the DeleteBatch handler.
Traces: omics-run-batch-operations-on-unknown-batch-not-found#task#6 (cluster of 3 steps, also omics-run-batch-operations-unknown-batch-and-workflow-not-found#task#5, run-batch-and-configuration-unknown-id-not-found#task#6).

No open issue covers these four. The open issue 20261206T035525Z-omics-run-batch-state-guard-refusals-carry-emulator.md concerns the ValidationException messages of the run-batch STATE GUARDS (cancel of an already-CANCELLED batch, delete of a live batch) produced by `batch_not_cancellable_message` / `batch_not_deletable_message`; it does not touch the ResourceNotFoundException wording of the id lookups filed here. The other open omics issues are the DeleteRunCache and GetReference stubs, the CreateSequenceStore response issue, and the cloudformation__omics CreateStack issue.

## Evidence
Replay of trace set simparity-wire-aws-v1 (19 fixtures, 126 steps, 89 passed):

Cause 1 — CancelRunBatch, omics-cancel-run-batch-malformed-and-unknown-batch-id#task#3:
  status 404 expected, 404 actual (correct)
  $.message: expected 'Batch 123456789012345678 not found', got 'Run batch 123456789012345678 not found'
  affected_count 4

Cause 2 — GetBatch, omics-cancel-run-batch-malformed-and-unknown-batch-id#task#4:
  status 404 expected, 404 actual (correct)
  $.message: expected 'Batch 123456789012345678 not found', got 'Run batch 123456789012345678 not found'
  affected_count 4

Cause 3 — ListRunsInBatch, omics-run-batch-operations-on-unknown-batch-not-found#task#3:
  status 404 expected, 404 actual (correct)
  $.message: expected 'Batch 40000000000000017 not found', got 'Run batch 40000000000000017 not found'
  affected_count 3

Cause 4 — DeleteBatch, omics-run-batch-operations-on-unknown-batch-not-found#task#6:
  status 404 expected, 404 actual (correct)
  $.message: expected 'Batch 40000000000000017 not found', got 'Run batch 40000000000000017 not found'
  affected_count 3

In all four the only diverging field is $.message, and the divergence is the same inserted word: the emulator's subject noun is 'Run batch' where AWS's is 'Batch'. The fixed text AWS requires is 'Batch ' + <batchId> + ' not found'; the only variable part is <batchId>, echoed from the request. The ids 123456789012345678 and 40000000000000017 are per-fixture request values, not part of the requirement.

Source: services/service-com-amazonaws-omics-omics/src/ops/get_batch.rs lines 202-212 constructs ResourceNotFoundException with message = crate::state::batch_not_found_message(&input.batch_id) — the single shared builder all four operations use.

## Steps to Reproduce
Against the emulator (and against AWS HealthOmics for comparison), with a batchId that matches BatchId's constraints (@length 1..18, @pattern ^[0-9]+$) but names no existing batch, e.g. 40000000000000017:

Cause 1: POST /runBatch/cancel with body {"batchId":"<unknownId>"} (CancelRunBatch). Read the response status, x-amzn-errortype and $.message. AWS: 404 / ResourceNotFoundException / 'Batch <unknownId> not found'. Emulator: 404 / ResourceNotFoundException / 'Run batch <unknownId> not found'.

Cause 2: GET /runBatch/<unknownId> (GetBatch). Same expected vs actual message divergence.

Cause 3: GET /runBatch/<unknownId>/run (ListRunsInBatch). Same expected vs actual message divergence.

Cause 4: DELETE /runBatch/<unknownId> (DeleteBatch). Same expected vs actual message divergence.

Replay to confirm: omics-cancel-run-batch-malformed-and-unknown-batch-id (task#3, task#4), omics-run-batch-operations-on-unknown-batch-not-found (task#2, task#3, task#4, task#6), omics-run-batch-operations-unknown-batch-and-workflow-not-found (task#1, task#2, task#3, task#5), run-batch-and-configuration-unknown-id-not-found (task#1, task#3, task#4, task#6).
