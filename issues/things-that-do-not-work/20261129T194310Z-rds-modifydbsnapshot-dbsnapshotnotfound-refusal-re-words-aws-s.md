Issue-Source: trace-sweep-divergence
Issue-Trace: rds-db-instance-snapshot-and-restore
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rds-db-instance-snapshot-and-restore rds-db-instance-snapshot-errors rds-db-snapshot-and-export-task-error-paths
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds|ModifyDBSnapshot|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: 3ed6e73ad0f66bad827d2809553532a68891edfa

# rds ModifyDBSnapshot DBSnapshotNotFound refusal re-words AWS's "Could not find snapshot with name <id>" sentence

> _Note: this issue was identified against the code base at commit `3ed6e73ad0f66bad827d2809553532a68891edfa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ModifyDBSnapshot

## Description
Cause 1 of 1: the DBSnapshotNotFound refusal message for ModifyDBSnapshot is emulator-authored prose rather than AWS's sentence for that error class.

AWS: ModifyDBSnapshot models DBSnapshotNotFoundFault (Smithy: ModifyDBSnapshot errors -> DBSnapshotNotFoundFault, errorKind client, httpError 404, awsQueryError code 'DBSnapshotNotFound'; shape doc: "DBSnapshotIdentifier doesn't refer to an existing DB snapshot."). The model does not fix the message text, so the message is recorded behavior only: the recording shows AWS answering HTTP 404 with ErrorResponse.Error.Code 'DBSnapshotNotFound' and ErrorResponse.Error.Message of the form 'Could not find snapshot with name <DBSnapshotIdentifier>'. The fixed text of that template is 'Could not find snapshot with name ' and the only variable part is the DBSnapshotIdentifier taken verbatim from the request (in the recording that value happens to be a generated probe snapshot name, which is request data, not part of the requirement).

Emulator: the same request is answered with the right status (404) and the right code ('DBSnapshotNotFound'), but the message is 'DBSnapshot not found: <DBSnapshotIdentifier>' — a different fixed text (shape-name-prefixed, colon-separated) that is not AWS's wording for this error class.

Why: a client that keys off the refusal sentence — error-message assertions in tests, log scrapers, Terraform/CloudFormation provider diagnostics and SDK wrappers that surface the message to the user — sees a sentence AWS never emits, so missing-snapshot handling built against AWS text does not match, and operator-facing diagnostics differ from the real service even though code and status agree.

Fix: the ModifyDBSnapshot handler's snapshot-resolution path in the rds service crate (the DBSnapshotNotFound construction it shares with the other snapshot-addressing readers/writers) must emit AWS's template — the fixed text 'Could not find snapshot with name ' followed by the requested DBSnapshotIdentifier — instead of the generic '<ShapeName> not found: <id>' form. This is the message only; the 404 status and 'DBSnapshotNotFound' code already match.

Traces: rds-db-instance-snapshot-and-restore#task#4 (representative), rds-db-instance-snapshot-errors#task#4, rds-db-snapshot-and-export-task-error-paths#task#9 — all three are the same cluster of this one cause.

Not covered elsewhere: the only other ModifyDBSnapshot issue in the repo, 20261123T060821Z-rds-3-net-new-behavioral-causes-modifydbsnapshot-answers.md, is already resolved and concerns a 501 NotImplemented on an invalid engine-version target, not the not-found message wording.

## Evidence
Fixture rds-db-instance-snapshot-and-restore, step task#4, operation ModifyDBSnapshot on a snapshot identifier that does not exist.

Expected (recorded AWS): status 404, $.ErrorResponse.Error.Code = 'DBSnapshotNotFound', $.ErrorResponse.Error.Message = 'Could not find snapshot with name <DBSnapshotIdentifier>' (recording: '... sim2real-probe-rds-snap-e9ee7d59').

Actual (emulator): status 404, $.ErrorResponse.Error.Code = 'DBSnapshotNotFound', $.ErrorResponse.Error.Message = 'DBSnapshot not found: <DBSnapshotIdentifier>' (recording: 'DBSnapshot not found: sim2real-probe-rds-snap-e9ee7d59').

Replay verdict: mismatch, expected_status 404 / actual_status 404, diverging key $.ErrorResponse.Error.Message only. Cluster size 3 (affected_count 3).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture rds-db-instance-snapshot-and-restore up to step task#4 — or, equivalently, call RDS ModifyDBSnapshot (Query protocol, API version 2014-10-31) with DBSnapshotIdentifier set to a snapshot identifier that has never been created in the emulator.
3. Read the error envelope: the response is 404 with Error.Code 'DBSnapshotNotFound', and Error.Message reads 'DBSnapshot not found: <identifier>' instead of AWS's 'Could not find snapshot with name <identifier>'.
4. The same divergence reproduces at rds-db-instance-snapshot-errors#task#4 and rds-db-snapshot-and-export-task-error-paths#task#9.
