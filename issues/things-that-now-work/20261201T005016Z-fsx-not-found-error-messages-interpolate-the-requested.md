Issue-Source: trace-sweep-divergence
Issue-Trace: fsx-absent-subresource-guards
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: fsx-absent-subresource-guards fsx-cancel-data-repository-task-refusals
Issue-Shape-Id: com.amazonaws.fsx#AWSSimbaAPIService_v20180301
Issue-Key: fsx|DescribeSnapshots|4xx->4xx|$.Message
Issue-Key: fsx|DescribeDataRepositoryTasks|4xx->4xx|$.Message
Issue-Commit: d8dee6f504e02dbd1be758f7d37021a18ac90479

# fsx: not-found error messages interpolate the requested resource id instead of AWS's fixed text

> _Note: this issue was identified against the code base at commit `d8dee6f504e02dbd1be758f7d37021a18ac90479`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeSnapshots

## Description
Shared fault (2 causes): when a sub-resource lookup finds nothing, the emulator's FSx not-found error builder renders its OWN message template that embeds the requested identifier in single quotes, instead of the fixed, identifier-free text AWS returns for that error shape. The HTTP status (400) and the error shape are right in both causes; only the $.Message member diverges, and it diverges the same way — a quoted id is spliced into a message AWS words without any id.

Cause 1 of 2: DescribeSnapshots with a snapshot id that does not exist.
AWS: DescribeSnapshots takes SnapshotIds (list, @length 0..50) and models the client error SnapshotNotFound (Smithy: DescribeSnapshots errors BadRequest / SnapshotNotFound / InternalServerError, SnapshotNotFound errorKind client, httpError 400; member Message targets ErrorMessage, @length 1..256; doc "No Amazon FSx snapshots were found based on the supplied parameters."). The model does not fix the message string, so the wording is recorded behavior only: the recording shows AWS answering HTTP 400 with error SnapshotNotFound and Message exactly "Unable to describe snapshot because the snapshot is not found". Every character of that message is FIXED TEXT: there is no variable part at all — the requested snapshot id does not appear, because the error is reported against the supplied parameters as a whole rather than against one id.
Emulator: answers HTTP 400 (status agrees) but Message is "Snapshot '<snapshotId>' does not exist." — a different template, with the requested snapshot id from the request quoted into it and a trailing period AWS does not emit.
Why: a client that branches on the FSx not-found text (SDK waiters, retry/alert matchers, idempotent "create if absent" flows, recorded-response assertions) never matches, so an absent snapshot is treated as an unclassified 400. Worse, tooling that parses the quoted segment reads a submitted id out of a message AWS does not put an id in, so log scrapers and dashboards built on real FSx output break against the emulator.
Fix: the DescribeSnapshots handler's not-found path / the FSx error-message construction it calls — it must emit the modelled SnapshotNotFound shape with AWS's fixed message text and must not interpolate the requested id.
Traces: fsx-absent-subresource-guards step task#2 (cluster size 1).

Cause 2 of 2: DescribeDataRepositoryTasks with a data repository task id that does not exist.
AWS: DescribeDataRepositoryTasks takes TaskIds (list, @length 0..50) and models DataRepositoryTaskNotFound (Smithy: DescribeDataRepositoryTasks errors BadRequest / DataRepositoryTaskNotFound / FileSystemNotFound / InternalServerError; DataRepositoryTaskNotFound errorKind client, httpError 400, member Message targets ErrorMessage @length 1..256; doc "The data repository task or tasks you specified could not be found."). The exact string is recorded behavior only: the recording shows HTTP 400 with Message exactly "Data repository task does not exist." — entirely fixed text, with NO variable part; the requested task id is deliberately absent because the error covers the task or tasks specified.
Emulator: answers HTTP 400 (status agrees) but Message is "Data repository task '<taskId>' does not exist." — AWS's sentence with the requested task id quoted and spliced in after "task".
Why: same class of breakage as Cause 1 — exact-text matchers on the FSx not-found message miss, and consumers that treat the quoted token as a structured field extract an id from a message that has none. Because the inserted token is taken from the request, the emulator's message also varies per request where AWS's is constant, so any snapshot/golden comparison over this error is unstable.
Fix: the DescribeDataRepositoryTasks handler's task-lookup miss path / the same shared FSx not-found message construction — emit DataRepositoryTaskNotFound with the fixed text and drop the id interpolation.
Traces: fsx-absent-subresource-guards step task#5, also fsx-cancel-data-repository-task-refusals step task#5 (cluster size 2).

Related but NOT covered here: the open issue 20261127T131124Z-fsx-canceldatarepositorytask-null-required-member-validation-message-inserts.md owns the CancelDataRepositoryTask $.Message cluster (including its own not-found steps, which the replay reports as owned_by that issue); it is a different operation and a different message template, and it does not carry either replay key above.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, bootstrap_signal=false).

Cause 1 — fixture fsx-absent-subresource-guards, step task#2, operation DescribeSnapshots, service fsx. Verdict: mismatch. Expected status 400, actual status 400 (status agrees). Diverging key $.Message (value_mismatch):
  expected: "Unable to describe snapshot because the snapshot is not found"
  actual:   "Snapshot 'fsvolsnap-0916b3ad78e5c24f1' does not exist."
The expected message is 100% fixed text (no request- or state-derived part). In the actual message, the fixed part is "Snapshot '" / "' does not exist." and the variable part is the snapshot id taken from the request's SnapshotIds (the literal fsvolsnap-0916b3ad78e5c24f1 is just this recording's value, not a requirement). Divergence key: service=fsx|DescribeSnapshots|status=400->400|keys=$.Message. affected: [fsx-absent-subresource-guards#task#2]. stub_path empty, owned_by empty.

Cause 2 — fixture fsx-absent-subresource-guards, step task#5, operation DescribeDataRepositoryTasks, service fsx. Verdict: mismatch. Expected status 400, actual status 400 (status agrees). Diverging key $.Message (value_mismatch):
  expected: "Data repository task does not exist."
  actual:   "Data repository task 'task-0e39c7a52d8b146f0' does not exist."
Fixed text of the AWS message: the whole sentence "Data repository task does not exist."; the emulator adds a quoted variable segment holding the task id from the request's TaskIds (task-0e39c7a52d8b146f0 is this recording's value only). Divergence key: service=fsx|DescribeDataRepositoryTasks|status=400->400|keys=$.Message. affected: [fsx-absent-subresource-guards#task#5, fsx-cancel-data-repository-task-refusals#task#5], affected_count 2. stub_path empty, owned_by empty.

No per-run value (request id, timestamp, host/port, generated name) participates in either divergence: the only difference is the message template plus an id echoed from the request.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout, then replay the wire corpus (replay_wire_corpus), trace set simparity-wire-aws-v1.
2. Cause 1: fixture fsx-absent-subresource-guards, step task#2 — DescribeSnapshots is called with a snapshot id that is not in state. Inspect the 400 body's Message: the emulator returns "Snapshot '<id>' does not exist." where AWS returns "Unable to describe snapshot because the snapshot is not found".
3. Cause 2: fixture fsx-absent-subresource-guards, step task#5 (same divergence also at fsx-cancel-data-repository-task-refusals step task#5) — DescribeDataRepositoryTasks is called with a task id that is not in state. Inspect the 400 body's Message: the emulator returns "Data repository task '<id>' does not exist." where AWS returns "Data repository task does not exist.".
4. By hand: POST to the FSx JSON-RPC endpoint with X-Amz-Target AWSSimbaAPIService_v20180301.DescribeSnapshots and body {"SnapshotIds":["fsvolsnap-00000000000000000"]}, then AWSSimbaAPIService_v20180301.DescribeDataRepositoryTasks with body {"TaskIds":["task-00000000000000000"]}; in both cases the status is 400 and only the Message member diverges from AWS's fixed text.
