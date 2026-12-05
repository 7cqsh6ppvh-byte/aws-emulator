Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-entry-ids
Issue-Shape-Id: com.amazonaws.iotsitewise#AWSIoTSiteWise
Issue-Key: iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-entry-ids|run#17|AssertionError|assert empty == (
Issue-Commit: 2de43053b9be35b482d7b0dfd8ade518c9d8770c

# BatchGetAssetPropertyValueHistory refuses an empty entries list with an emulator-authored message instead of AWS's validation-framework sentence

> _Note: this issue was identified against the code base at commit `2de43053b9be35b482d7b0dfd8ade518c9d8770c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetAssetPropertyValueHistory

## Description
Cause 1 of 1: an empty `entries` list is refused with the right HTTP status and error code but the wrong error message.

AWS: `entries` is a required member of BatchGetAssetPropertyValueHistoryRequest (Smithy: BatchGetAssetPropertyValueHistoryRequest.entries -> BatchGetAssetPropertyValueHistoryEntries, required, list; the list shape carries NO @length trait, so the minimum-size rule is enforced at request time and is recorded behavior only). A request that sends `entries: []` is refused WHOLE with HTTP 400 and error code InvalidRequestException (Smithy: InvalidRequestException, client, httpError 400) and the message `Entries size failed to satisfy constraint: Must be at least 1 entry per request.` — recorded behavior; that sentence is entirely fixed text in AWS's validation-framework form (`Entries size failed to satisfy constraint: ` + the constraint clause), with no part taken from the request or from state.

Emulator: answers the same HTTP 400 / InvalidRequestException, but with the emulator-authored message `entries must not be empty.` — a different template (lower-case member name, no `size failed to satisfy constraint` clause, no stated minimum).

Why: InvalidRequestException is the single code this operation uses for every request-level validation failure (duplicate entryId, over-limit entry count, empty batch, malformed window), so a client can only tell them apart by the message text. Code that matches AWS's `... failed to satisfy constraint: ...` wording — retry/repair logic that re-batches when the batch came out empty, and log/metric classification keyed on the constraint sentence — never fires against the emulator, and the emulator's message does not tell the caller what the minimum is.

Fix: the request-level `entries` size validation in the BatchGetAssetPropertyValueHistory handler's input validation (the same validation that already enforces the 16-entry maximum and entryId uniqueness) must emit AWS's constraint sentence rather than its own phrasing. The sibling assertions in the same check — two distinct entry IDs over one property both returning the readings, and the whole-request refusal of a repeated entryId with `Entry Id is not unique` — passed, so only the empty-batch message diverges.

Related open issue (does NOT cover this): 20261130T110141Z-iotsitewise-iot-sitewise-batch-reads-per-entry-no-property.md covers the per-entry "no property identified" message and the missing duplicate-entryId rule for this operation; it says nothing about the empty-entries message, and the duplicate-entryId behaviour it describes now passes in this check.

Traces: iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-entry-ids.

## Evidence
Check iotsitewise.batch-get-asset-property-value-history-rejects-duplicate-entry-ids, assertion at line 132 of the check:

  AssertionError: a batch with no entries answered ('InvalidRequestException', 'entries must not be empty.')

Expected (code, message) from BatchGetAssetPropertyValueHistory(entries=[]):
  ('InvalidRequestException', 'Entries size failed to satisfy constraint: Must be at least 1 entry per request.')
Actual:
  ('InvalidRequestException', 'entries must not be empty.')

HTTP status (400) and error code (InvalidRequestException) match; only the message diverges. The expected message is 100% fixed text — no asset id, property id, entry id, count or timestamp appears in it, so nothing in it is a per-run value.

Earlier assertions in the same check passed against the emulator: BatchGetAssetPropertyValueHistory with entryIds 'first' and 'second' over the same asset property returned both histories with errorEntries [], and the repeated-entryId batch ('twin','twin') was refused with ('InvalidRequestException', 'Entry Id is not unique').

## Steps to Reproduce
1. CreateAssetModel with one DOUBLE measurement property ('speed', unit rpm); wait for assetModelStatus ACTIVE.
2. CreateAsset from that model; wait for assetStatus ACTIVE; read the asset property id from DescribeAsset.
3. BatchPutAssetPropertyValue two GOOD readings for that asset property at timestamps a few minutes in the past; confirm errorEntries == [].
4. Call BatchGetAssetPropertyValueHistory with entries=[] (an empty list).
5. Expect HTTP 400 with Error.Code 'InvalidRequestException' and Error.Message 'Entries size failed to satisfy constraint: Must be at least 1 entry per request.'; the emulator instead answers Error.Message 'entries must not be empty.'.
