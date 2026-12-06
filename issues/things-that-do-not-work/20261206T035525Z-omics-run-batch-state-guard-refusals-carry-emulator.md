Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: omics.cancel-run-batch-on-cancelled-batch-rejected omics.delete-batch-while-live-rejected
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics.cancel-run-batch-on-cancelled-batch-rejected|run#36|AssertionError|assert refused == (
Issue-Key: omics.delete-batch-while-live-rejected|_refused_while_live#25|AssertionError|assert code == "ValidationException" and named, (
Issue-Commit: 3ebd9e9a8e2cc9780db2625c70c153013e43ce79

# omics run-batch state-guard refusals carry emulator-invented ValidationException messages (CancelRunBatch, DeleteBatch)

> _Note: this issue was identified against the code base at commit `3ebd9e9a8e2cc9780db2625c70c153013e43ce79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelRunBatch

## Description
Two net-new root causes, both in the HealthOmics run-batch state guards: the emulator refuses with the right error shape (ValidationException, HTTP 400) but with message text it invents itself instead of the text AWS words for that refusal class. The status and error code match; only the message diverges, and the message is part of the contract.

Cause 1 of 2: CancelRunBatch on a batch that is already CANCELLED.
AWS: Smithy (services/service-com-amazonaws-omics-omics/smithy-model/com-amazonaws-omics-omics.json) models CancelRunBatch POST /runBatch/cancel with batchId (BatchId, len 1..18, pattern ^[0-9]+$) and error ValidationException (httpError 400, "The input fails to satisfy the constraints specified by an Amazon Web Services service"). The model does not state the message text, so for the wording this is recorded behavior only: AWS refuses a cancel of a batch in a non-cancellable state with ValidationException and the message `Batch <batchId> cannot be cancelled as the status is <STATUS>`. Fixed text: `Batch `, ` cannot be cancelled as the status is `. Variable parts: <batchId> is the batchId taken from the request, <STATUS> is the batch's current status read from the emulator's state (CANCELLED in the recorded run). No other prose, no list of permitted states.
Emulator: answers ValidationException with `Run batch <batchId> is in status CANCELLED; cancel is only allowed on batches in PENDING, SUBMITTING, or INPROGRESS state` — a different sentence shape, a different subject noun ("Run batch" instead of "Batch"), and an added enumeration of permitted states AWS does not send.
Why: a client that classifies this refusal by message (the only way to tell "already cancelled" from the other ValidationException causes this operation shares one code and one status with) never matches, so idempotent cancel paths and retry/already-done handling that key off AWS's sentence fall through to a hard error against the emulator.
Fix: the refusal-message builder `crate::state::batch_not_cancellable_message`, reached from the CancelRunBatch handler's non-cancellable branch.
Traces: omics.cancel-run-batch-on-cancelled-batch-rejected.

Cause 2 of 2: DeleteBatch on a batch that is still live.
AWS: Smithy models DeleteBatch DELETE /runBatch/{batchId} (success 202, idempotent) with error ValidationException (httpError 400); the operation's own documentation states "DeleteBatch requires the batch to be in a terminal state: PROCESSED, FAILED, CANCELLED, RUNS_DELETE_FAILED, or RUNS_DELETED" — so refusing a live batch is correct. The message text is recorded behavior only: AWS refuses with ValidationException and the message `Cannot delete batch <batchId> while <STATUS>`. Fixed text: `Cannot delete batch `, ` while `. Variable parts: <batchId> from the request, <STATUS> the batch's live status from state (INPROGRESS in the recorded run).
Emulator: answers ValidationException with `Run batch <batchId> is in status INPROGRESS; delete requires the batch to be in a terminal state: PROCESSED, FAILED, CANCELLED, RUNS_DELETE_FAILED, or RUNS_DELETED` — again a different sentence, and it restates the terminal-state list AWS does not put in the message.
Why: the same misclassification as cause 1, on the delete path: a client cannot read the live state out of the refusal AWS words it with, so wait-then-delete loops that parse the refused state stall or abort.
Fix: the refusal-message builder `crate::state::batch_not_deletable_message`, reached from the DeleteBatch handler's `!batch.deletable()` branch (services/service-com-amazonaws-omics-omics/src/ops/delete_batch.rs lines 217-231).
Hypothesis (not grounded in a failing assertion, because the check aborted at DeleteBatch): the sibling DeleteRunBatch guard is likely worded by the same helper family and AWS words its refusal `Runs in batch <batchId> cannot be deleted while batch status is <STATUS>`; re-replaying the same check after fixing cause 2 will exercise it.

No open issue covers either cause: the open omics issues are the StartReferenceImportJob and DeleteRunCache stubs, the CreateSequenceStore response issue, and the cloudformation__omics CreateStack resource-type issue.

## Evidence
Check omics.cancel-run-batch-on-cancelled-batch-rejected:
  expected (AWS): ('ValidationException', 'Batch <batchId> cannot be cancelled as the status is CANCELLED')
  actual (emulator): ('ValidationException', 'Run batch 1100000 is in status CANCELLED; cancel is only allowed on batches in PENDING, SUBMITTING, or INPROGRESS state')
  assertion: "a second cancel of a CANCELLED batch was answered (...)" at check_omics_cancel_run_batch_on_cancelled_batch_rejected.py:303

Check omics.delete-batch-while-live-rejected:
  expected (AWS): ValidationException whose message fullmatches `Cannot delete batch <batchId> while (\w+)`
  actual (emulator): ('ValidationException', 'Run batch 1100000 is in status INPROGRESS; delete requires the batch to be in a terminal state: PROCESSED, FAILED, CANCELLED, RUNS_DELETE_FAILED, or RUNS_DELETED')
  assertion: "DeleteBatch on a batch in 'INPROGRESS' was answered (...)" at check_omics_delete_batch_while_live_rejected.py:192 (from :284)

In both cases the HTTP status (400) and error code (ValidationException) are correct; only the message body diverges. 1100000 is the batch id minted by that one run and is not part of the required text.

## Steps to Reproduce
1. CreateWorkflow (engine WDL, a definition with no task calls) and wait for status ACTIVE.
2. StartRunBatch against that workflow with a service role and an S3 output URI; note the returned batch id.

Cause 1: 3. Wait until a member run has been submitted and the batch reads PENDING/SUBMITTING/INPROGRESS, call CancelRunBatch(batchId), then poll GetBatch until status CANCELLED. 4. Call CancelRunBatch(batchId) again and read Error.Code and Error.Message: AWS answers ValidationException / `Batch <batchId> cannot be cancelled as the status is CANCELLED`; the emulator answers ValidationException / `Run batch <batchId> is in status CANCELLED; cancel is only allowed on batches in PENDING, SUBMITTING, or INPROGRESS state`.

Cause 2: 3. Poll GetBatch until the batch leaves CREATING for a live state (e.g. INPROGRESS). 4. Call DeleteBatch(batchId) while it is live and read Error.Message: AWS answers ValidationException / `Cannot delete batch <batchId> while INPROGRESS`; the emulator answers ValidationException / `Run batch <batchId> is in status INPROGRESS; delete requires the batch to be in a terminal state: ...`.

Replay: omics.cancel-run-batch-on-cancelled-batch-rejected and omics.delete-batch-while-live-rejected.
