Issue-Source: trace-sweep-divergence
Issue-Trace: memorydb-cluster-and-multiregion-request-validation
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: memorydb-cluster-and-multiregion-request-validation memorydb-cluster-and-snapshot-not-found-envelopes
Issue-Shape-Id: com.amazonaws.memorydb#AmazonMemoryDB
Issue-Key: memorydb|DeleteSnapshot|4xx->4xx|$.message
Issue-Key: memorydb|DescribeSnapshots|4xx->4xx|$.message
Issue-Key: memorydb|CreateSnapshot|4xx->4xx|$.message
Issue-Commit: 4939555d4e019db24168bddd054f9444c1ffb522

# memorydb snapshot APIs return non-AWS error messages in client-error envelopes

> _Note: this issue was identified against the code base at commit `4939555d4e019db24168bddd054f9444c1ffb522`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteSnapshot

## Description
The memorydb snapshot operations raise the correct error class and HTTP status, but the `message` field of the JSON error envelope is written in the emulator's own wording instead of the wording AWS uses for that error class. Clients and SDK tooling that surface or match on the service message therefore see text that never appears in AWS. Three distinct causes, all in the memorydb snapshot handlers' error construction.

Cause 1 of 3 — DeleteSnapshot, snapshot not found (fixture memorydb-cluster-and-multiregion-request-validation, step task#6):
AWS: Smithy (com-amazonaws-memorydb-amazonmemorydb): DeleteSnapshot takes required member SnapshotName and models SnapshotNotFoundFault (awsQueryError code SnapshotNotFoundFault). The model does not state the message text, so recorded behavior only: deleting a snapshot name that does not exist answers HTTP 400 with __type SnapshotNotFoundFault and message `Snapshot with name <SnapshotName> not found`. Fixed text: `Snapshot with name ` ... ` not found` (no trailing period); variable part: the requested SnapshotName, taken verbatim from the request.
Emulator: same status 400 and same error code, but message `Snapshot <SnapshotName> not found.` — it drops `with name`, and appends a trailing period AWS does not emit.
Why: a client that reports or asserts on the service-supplied message (log scraping, error-mapping tables, user-facing text) gets a string that does not occur in AWS, so behavior validated against the emulator breaks against the real service.
Fix: the DeleteSnapshot handler's not-found error construction in the memorydb service crate — emit the AWS message template with SnapshotName interpolated.
Traces: memorydb-cluster-and-multiregion-request-validation#task#6.

Cause 2 of 3 — DescribeSnapshots, invalid Source (fixture memorydb-cluster-and-multiregion-request-validation, step task#7):
AWS: Smithy: DescribeSnapshots.Source is a plain String (no enum, no pattern) and the operation models InvalidParameterValueException (awsQueryError code InvalidParameterValue, 400). The member documentation describes the accepted values as `system` and `user`, but the model does not state the rejection message, so recorded behavior only: an unaccepted Source answers HTTP 400 with message `Invalid snapshot source specified. If specified, should be either 'automated' or 'manual'` — i.e. AWS words the rejection in terms of 'automated'/'manual'. That whole string is fixed text; it interpolates nothing from the request.
Emulator: status 400 with message `Invalid snapshot source. Valid sources are system,user` — different fixed text, and it names a different value vocabulary than the one AWS's message names.
Why: a client shown this message is told to retry with values AWS's own message does not mention, and any assertion or mapping on AWS's wording fails.
Fix: the DescribeSnapshots handler's Source validation in the memorydb service crate — keep the 400/InvalidParameterValueException classification and emit AWS's fixed message text.
Traces: memorydb-cluster-and-multiregion-request-validation#task#7, memorydb-cluster-and-snapshot-not-found-envelopes#task#7.

Cause 3 of 3 — CreateSnapshot, cluster not found (fixture memorydb-cluster-and-snapshot-not-found-envelopes, step task#6):
AWS: Smithy: CreateSnapshot takes required members ClusterName and SnapshotName and models ClusterNotFoundFault (awsQueryError code ClusterNotFound). Message text is recorded behavior only: snapshotting a cluster name that does not exist answers HTTP 400 with message `Cluster not found: <ClusterName>`. Fixed text: `Cluster not found: ` (colon-prefixed, no trailing period); variable part: the requested ClusterName from the request.
Emulator: same status 400, message `Cluster <ClusterName> not found.` — a different sentence shape plus a trailing period.
Why: same client impact as cause 1 — the message is a requirement of the error, and the emulator's differs for every such request.
Fix: the CreateSnapshot handler's cluster-lookup failure path in the memorydb service crate.
Traces: memorydb-cluster-and-snapshot-not-found-envelopes#task#6.

Note: the open issues `memorydb UpdateSubnetGroup with no modifications ...` and `memorydb RESP data plane ...` touch memorydb error wording elsewhere but cover neither these operations nor these messages.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator (18 fixtures, 250 steps):

1) DeleteSnapshot — memorydb-cluster-and-multiregion-request-validation#task#6: expected 400, got 400; $.message value_mismatch: expected 'Snapshot with name sim2real-probe-mdb-dc361242-snap not found', got 'Snapshot sim2real-probe-mdb-dc361242-snap not found.' (the snapshot name is the request's value; only the surrounding fixed text diverges).

2) DescribeSnapshots — memorydb-cluster-and-multiregion-request-validation#task#7 (also memorydb-cluster-and-snapshot-not-found-envelopes#task#7): expected 400, got 400; $.message value_mismatch: expected "Invalid snapshot source specified. If specified, should be either 'automated' or 'manual'", got 'Invalid snapshot source. Valid sources are system,user'.

3) CreateSnapshot — memorydb-cluster-and-snapshot-not-found-envelopes#task#6: expected 400, got 400; $.message value_mismatch: expected 'Cluster not found: sim2real-probe-mdbcx-9dd25b16', got 'Cluster sim2real-probe-mdbcx-9dd25b16 not found.' (the cluster name is the request's value).

In all three the HTTP status and the error code/__type match; only the message text diverges, and it diverges in fixed text, not in a per-run value.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: call memorydb DeleteSnapshot with a SnapshotName that does not exist (fixture memorydb-cluster-and-multiregion-request-validation, step task#6) and read $.message of the 400 body.
3. Cause 2: call memorydb DescribeSnapshots with Source set to a value the service does not accept (same fixture, step task#7) and read $.message of the 400 body.
4. Cause 3: call memorydb CreateSnapshot with a ClusterName that does not exist (fixture memorydb-cluster-and-snapshot-not-found-envelopes, step task#6) and read $.message of the 400 body.
5. Each message differs from the recorded AWS message in its fixed text; re-replay all three fixture steps listed in Issue-Trace/Issue-Step and trace_ids to confirm a fix.
