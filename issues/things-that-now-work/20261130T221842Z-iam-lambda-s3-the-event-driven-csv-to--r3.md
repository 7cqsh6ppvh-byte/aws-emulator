Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle
Issue-Key: iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle|_watch_absent#9|Timeout|return found
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# iam__lambda__s3: the event-driven CSV-to-XLSX pipeline lifecycle reaches no verdict — the check is cut off at the 60 s harness cap

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
Cause 1 of 1: an S3 ObjectCreated notification with a prefix/suffix filter never produces its downstream effect, so the whole deploy-serve-teardown lifecycle never reaches a graded state. Open issue 20261127T035909Z-lambda-s3-an-armed-s3-objectcreated-notification-with.md describes the same shape under the `lambda__s3` heading; it does not carry this check's replay key and is not this service heading.

AWS: recorded behavior only for the trajectory. The recording builds the pipeline (execution role, Lambda, bucket notification with a `raw/` prefix and `.csv` suffix filter) and then shows that a CSV uploaded under `raw/` yields a real OPC workbook object holding the source rows with no further API call, while a key the filter rejects yields nothing; the stack then tears down. Every step is a single API call plus a bounded poll for the produced object, and the recorded run reaches its verdict inside the budget.

Emulator: the check is killed by the harness at its cap with the single diagnostic `Check timed out after 60.0s`; no converted object and no refusal were observed. Hypothesis: the armed notification never invokes the Lambda target (so the poll for the produced workbook runs to the deadline), the same failure mode the related issue above records.

Why: an event-driven S3 pipeline — the canonical S3-notification use — produces nothing and never reports an error. A client sees an upload succeed and then waits forever for the derived object, and the negative half (a filter-rejected key must produce nothing) is equally unverifiable because the positive half never happens.

Fix: the S3 event-notification dispatcher — the component that evaluates a bucket's LambdaFunctionConfigurations filter rules on ObjectCreated and invokes the configured target.

Traces: iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle.

## Evidence
Expected: a CSV put under `raw/` with a `.csv` suffix causes the notification's Lambda target to run and write an OPC workbook holding the source rows; a filter-rejected key produces nothing; the pipeline then tears down.
Actual: verdict `mismatch` with the only detail `Error: Check timed out after 60.0s` — no derived object and no error response were produced.

## Steps to Reproduce
1. Create a bucket, an execution role and a Lambda that converts a CSV object into an XLSX object in the same bucket.
2. PutBucketNotificationConfiguration with a LambdaFunctionConfigurations entry for s3:ObjectCreated:* filtered on prefix `raw/` and suffix `.csv`.
3. PutObject a CSV at `raw/<name>.csv`.
4. Poll for the derived workbook object: it never appears, and the run is killed at the 60 s budget.

## Fix status

Cause 1 (an ObjectCreated notification with a prefix/suffix filter never producing its
downstream effect) — DECLINED: not a defect of the emulator's own answers, and not a refusal.
Every call of the reported trajectory is served and the whole event-driven chain RUNS, the
binary CSV-to-workbook conversion included.

What was still uncovered was the bucket's PROVENANCE, which is this check's own shape and no
suite built: the bucket is a CloudFormation resource whose name the stack chose, and the
prefixes the pipeline works between travel from the stack's parameter into the function's
environment and into the stack's published outputs, so the client knows the bucket only by
what the stack published. `core/router/tests/all/s3_notification_pipeline_on_a_stack_declared_bucket.rs`
pins it over the assembled router with every request signed and verified: the stack is
deployed, two objects are seeded before any destination is named, the configuration is
recorded over the published bucket, and then each row of the key table gets the only outcome
its key admits — a key under the published prefix carrying the filtered suffix converts, so
does one several prefixes deep (the `prefix` rule is a literal leading substring, not a
directory boundary), while a key differing from the suffix rule only in case, a key with
another suffix and a key outside the prefix convert to nothing. The seeded objects are
published to nobody and are reached by the client's own `Invoke` of the same function with the
same event record; the conversions are read back as real Office Open XML packages, stamped as
spreadsheets, holding the source's cells at the references the format addresses them by; the
function's own policy reports exactly the grant the stack declared; a configuration that names
no destination publishes nothing for a write it would have admitted; and the stack then takes
the whole estate with it. The suite runs in 21.6 s, of which 15 s are its own three deliberate
quiet windows.

The dispatch and the matcher it stands on are
`crate::state::notifications::{key_matches, pending, publish, deliver}` in
`services/service-com-amazonaws-s3-amazons3/src/state/notifications.rs`, reached from every
write operation that produces an object event. The already-passing suites that pin the rest are
`notification_lambda_handler_run.rs`, `notification_filter_delivery.rs`,
`notification_covers_writes_after_it_is_recorded.rs` and `notification_pipeline_dismantling.rs`
in the Amazon S3 crate, `handler_workbook_pipeline.rs` in the Lambda crate, and
`s3_notification_pipeline_lifecycle.rs` / `s3_notification_converts_csv_into_a_workbook.rs` in
`core/router/tests/all/`.

What the replay reports is its own wall-clock ceiling rather than an emulator answer. This
check's replay key has walked forward with each fix — `phase#9` (the backfill invocation, a
python runtime defect, fixed 2026-11-05), `phase#10` (lambda `GetPolicy`'s not-found wording,
fixed 2026-11-08) — and now names the frame `_watch_absent` returning `found`: a leg the check
reaches only after its positive control has arrived, which then watches for an ABSENCE over a
window that spends wall clock by design. The emulator's whole share of this trajectory is
single-digit seconds (the suite above measures it), so no speed on this side shortens that
window. The only difference left between this emulator and the recording is the propagation
delay the recording measured (~330 s on that run, the S3 User Guide's "usually takes about five
minutes"), which is a per-run timing value an emulator must not sleep for: here the
configuration is in force from the moment it is recorded. The same check was adjudicated the
same way, with the same key, in
`issues/things-that-now-work/20261126T050240Z-iam-lambda-s3-the-event-driven-csv-to-xlsx-pipeline-never.md`
and `issues/things-that-now-work/20261123T111903Z-iam-lambda-s3-the-csv-to-xlsx-s3-notification-pipeline-lifecycle.md`.
