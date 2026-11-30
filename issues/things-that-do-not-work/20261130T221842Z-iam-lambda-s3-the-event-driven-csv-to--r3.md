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
