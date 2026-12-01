Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: quicksight.dashboard-snapshot-job-reused-id-rejected quicksight.dashboard-snapshot-job-unknown-sheet-rejected quicksight.dashboard-snapshot-job-without-anonymous-user-rejected quicksight.dashboard-snapshot-pdf-lands-in-own-s3-destination
Issue-Shape-Id: com.amazonaws.quicksight#QuickSight_20180401
Issue-Key: quicksight|StartDashboardSnapshotJob|NotImplemented
Issue-Key: quicksight.dashboard-snapshot-job-unknown-sheet-rejected|run#8|AssertionError|assert refused == (
Issue-Key: quicksight.dashboard-snapshot-job-without-anonymous-user-rejected|run#7|AssertionError|assert refused == (
Issue-Commit: 815da9f0e7eb8172e3ede65f2802b45112cdfef8

# Implement quicksight StartDashboardSnapshotJob: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `815da9f0e7eb8172e3ede65f2802b45112cdfef8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartDashboardSnapshotJob

## Description
`StartDashboardSnapshotJob` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/start_dashboard_snapshot_job.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

4 recorded unit(s) fail on their `StartDashboardSnapshotJob` call, so each one unblocks only when `StartDashboardSnapshotJob` works: `quicksight.dashboard-snapshot-job-reused-id-rejected`, `quicksight.dashboard-snapshot-job-unknown-sheet-rejected`, `quicksight.dashboard-snapshot-job-without-anonymous-user-rejected`, `quicksight.dashboard-snapshot-pdf-lands-in-own-s3-destination`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-quicksight-quicksight-20180401/src/ops/start_dashboard_snapshot_job.rs`. Replaying the corpus, the emulator refused the `StartDashboardSnapshotJob` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the StartDashboardSnapshotJob operation: operation StartDashboardSnapshotJob is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the quicksight emulator
Call StartDashboardSnapshotJob and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
