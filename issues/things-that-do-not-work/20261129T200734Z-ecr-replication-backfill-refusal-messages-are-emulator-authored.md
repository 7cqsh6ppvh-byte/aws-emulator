Issue-Source: trace-sweep-divergence
Issue-Trace: ecr-replication-backfill-lifecycle
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecr-replication-backfill-lifecycle
Issue-Shape-Id: com.amazonaws.ecr#AmazonEC2ContainerRegistry_V20150921
Issue-Key: ecr|StopReplicationBackfill|4xx->4xx|$.message
Issue-Key: ecr|DescribeReplicationBackfillResults|4xx->4xx|$.message
Issue-Commit: 8565bd0ec89e2366fe173af47a88d7e42266b5ba

# ecr: replication-backfill refusal messages are emulator-authored instead of AWS wording

> _Note: this issue was identified against the code base at commit `8565bd0ec89e2366fe173af47a88d7e42266b5ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopReplicationBackfill

## Description
2 net-new causes. Both clusters have stub_path="" and owned_by=[] in the replay report — the replication-backfill family now answers (the operations are implemented and return the modeled 400s), and only the message text of the two refusals diverges. A fixer must close both before submitting.

Cause 1 of 2: StopReplicationBackfill on a backfill that has already reached a terminal status refuses with the right status but the wrong message.
AWS: Smithy (com-amazonaws-ecr-amazonec2containerregistry-v20150921): StopReplicationBackfill errors include ReplicationBackfillInvalidStatusException (client, HTTP 400), documented as "The requested operation can't be performed on the replication backfill because it is not in a valid status for that operation. For example, you can't stop a replication backfill that has already reached a terminal status." The recorded AWS response for this case is HTTP 400 with message: "The replication backfill with id '<replicationBackfillId>' in the registry with id '<registryId>' has already ended and cannot be stopped". Fixed text: "The replication backfill with id '", "' in the registry with id '", "' has already ended and cannot be stopped" — note the lower-case "id" in both clauses, that the message names the REGISTRY the backfill belongs to, and that it states the terminal condition as "has already ended" without naming the concrete status or recommending another operation. Variable parts: the replicationBackfillId from the request and the registryId resolved for the call (both taken from request/state, never literal).
Emulator: HTTP 400 (status matches) with message "The replication backfill with ID '<replicationBackfillId>' is in status '<status>' and cannot be stopped. Use the DescribeReplicationBackfillResults operation to check the current status before retrying." — it upper-cases "ID", omits the registry-id clause entirely, substitutes the concrete internal status value for AWS's "has already ended", and appends a remediation sentence (lifted from the error shape's documentation) that AWS does not put in the message.
Why: the message is the only place AWS reports WHICH registry the un-stoppable backfill belongs to, so a client (or an operator reading a log) loses that disambiguation. Clients and test suites that match on AWS's refusal wording — and anything that parses the message because the modeled error carries no structured status field — misclassify the refusal; the extra remediation sentence and the changing status value also make the text unstable across runs.
Fix: the StopReplicationBackfill handler's refusal path (the message it formats when it raises ReplicationBackfillInvalidStatusException), not the status or error code, which are already correct.
Traces: ecr-replication-backfill-lifecycle#task#5 (cluster representative) and ecr-replication-backfill-lifecycle#task#7.

Cause 2 of 2: DescribeReplicationBackfillResults for an unknown backfill id uses "ID" where AWS writes "id".
AWS: Smithy: DescribeReplicationBackfillResults errors include ReplicationBackfillNotFoundException (client, HTTP 400), documented as "The specified replication backfill could not be found. Check the specified replication backfill ID and ensure that you are operating on the correct registry." The recorded AWS response is HTTP 400 with message: "The replication backfill with id '<replicationBackfillId>' does not exist in the registry with id '<registryId>'". Fixed text: "The replication backfill with id '", "' does not exist in the registry with id '" — lower-case "id" in BOTH clauses, matching the wording AWS uses in the invalid-status message of cause 1. Variable parts: the requested replicationBackfillId and the registryId for the call.
Emulator: HTTP 400 with message "The replication backfill with ID '<replicationBackfillId>' does not exist in the registry with id '<registryId>'" — correct status, correct error class, correct structure, but the first identifier label is rendered "ID" instead of AWS's "id".
Why: the divergence is in the message's fixed text, so any client, assertion or log-matcher keyed on AWS's exact refusal wording fails against the emulator even though the error class is right; it also shows the two backfill messages are formatted by two different templates rather than one shared one.
Fix: the DescribeReplicationBackfillResults not-found refusal's message formatting (the shared replication-backfill message template, so both refusals render the identifier label identically).
Traces: ecr-replication-backfill-lifecycle#task#6 (cluster representative).

Relation to earlier issues: 20261127T122422Z-ecr-replication-backfill-operation-family-is-unimplemented-and.md records this family answering 501 NotImplemented; that is no longer what the replay observes (both operations answer the modeled 400s here), and it does not carry these replay keys, so it does not cover these two message divergences. 20261127T122422Z-ecr-batch-operation-failurereason-text-is-emulator-authored.md owns the analogous failureReason wording defect on the batch operations (those clusters are reported owned_by and are skipped here).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator (emulator_up=true, 536/592 steps passed, score 90.5%). Both clusters: stub_path="", owned_by=[].

[mismatch] service=ecr StopReplicationBackfill, expected 400 / actual 400 — fixture ecr-replication-backfill-lifecycle step task#5 (also affects task#7):
  $.message: value_mismatch
    expected: "The replication backfill with id '25bbb005-5af1-4ef1-b566-834a3d0cf027' in the registry with id '000000000000' has already ended and cannot be stopped"
    actual:   "The replication backfill with ID '25bbb005-5af1-4ef1-b566-834a3d0cf027' is in status 'COMPLETE' and cannot be stopped. Use the DescribeReplicationBackfillResults operation to check the current status before retrying."

[mismatch] service=ecr DescribeReplicationBackfillResults, expected 400 / actual 400 — fixture ecr-replication-backfill-lifecycle step task#6:
  $.message: value_mismatch
    expected: "The replication backfill with id '00000000-0000-0000-0000-000000000000' does not exist in the registry with id '000000000000'"
    actual:   "The replication backfill with ID '00000000-0000-0000-0000-000000000000' does not exist in the registry with id '000000000000'"

HTTP status (400) and the error class match in both cases; only the message text diverges. Smithy grounding: StopReplicationBackfill -> ReplicationBackfillInvalidStatusException (client, httpError 400, doc: "...you can't stop a replication backfill that has already reached a terminal status. Use the DescribeReplicationBackfillResults operation to check the current status before retrying." — documentation prose, which AWS does NOT put in the wire message); DescribeReplicationBackfillResults -> ReplicationBackfillNotFoundException (client, httpError 400).

Fixed vs variable: fixed text is "The replication backfill with id '" + "' in the registry with id '" + "' has already ended and cannot be stopped" for the invalid-status refusal, and "The replication backfill with id '" + "' does not exist in the registry with id '" for the not-found refusal. The backfill UUIDs (25bbb005-..., 00000000-...), the registry id (000000000000) and the status token (COMPLETE) in the lines above are per-run values from the request and the emulator's state, not part of the requirement.

## Steps to Reproduce
1. Point an AWS client at the emulator.
2. Start a replication backfill and let it reach a terminal status (the fixture's registry has backfill 25bbb005-... in COMPLETE), then call ecr:StopReplicationBackfill with that replicationBackfillId.
   -> AWS: 400 ReplicationBackfillInvalidStatusException, message "The replication backfill with id '<id>' in the registry with id '<registryId>' has already ended and cannot be stopped".
   -> Emulator: 400, but message "The replication backfill with ID '<id>' is in status '<status>' and cannot be stopped. Use the DescribeReplicationBackfillResults operation to check the current status before retrying." (upper-case ID, no registry clause, status echoed, extra remediation sentence).
3. Call ecr:DescribeReplicationBackfillResults with a well-formed but unknown replicationBackfillId (e.g. the all-zero UUID).
   -> AWS: 400 ReplicationBackfillNotFoundException, message "The replication backfill with id '<id>' does not exist in the registry with id '<registryId>'".
   -> Emulator: 400 with the same sentence but "ID" instead of "id".
4. Re-replay ecr-replication-backfill-lifecycle#task#5 (and #task#7) for cause 1 and ecr-replication-backfill-lifecycle#task#6 for cause 2 to confirm the fix.
