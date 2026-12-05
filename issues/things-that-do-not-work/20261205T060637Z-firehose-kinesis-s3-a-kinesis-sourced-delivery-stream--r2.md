Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative
Issue-Key: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative|run#19|Timeout|time.sleep(10)
Issue-Commit: fc808fe238e62f2da85c9164b611d8dd67b32975

# firehose__kinesis__s3: a Kinesis-sourced delivery stream deployed by CloudFormation never reaches a verdict — neither the permitted sibling's delivery to S3 nor the denied stream's Kinesis.AccessDenied delivery-error log ever appears

> _Note: this issue was identified against the code base at commit `fc808fe238e62f2da85c9164b611d8dd67b32975`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeliveryStream

## Description
Cause 1 of 1: a Firehose delivery stream whose source is a Kinesis data stream (`KinesisStreamSourceConfiguration`) produces nothing observable — no delivered object in S3 for a stream whose role is fully permitted, and no delivery-error record in its CloudWatch Logs log stream for a stream whose role lacks `kinesis:GetRecords`. The check exhausts the whole harness budget waiting on those effects and never reaches an assertion.

AWS: a delivery stream created with `KinesisStreamSourceConfiguration` pulls records from the named Kinesis stream using its `RoleARN` and writes them to its S3/ExtendedS3 destination under the configured prefix. When that role is missing only `kinesis:GetRecords`, Firehose delivers nothing for that stream and instead writes a delivery-error record into the stream's configured CloudWatch Logs log group/log stream whose error code is the fixed token `Kinesis.AccessDenied`; a sibling stream reading the SAME Kinesis stream with the permission still delivers. Granting the missing permission in place (same role name, same delivery stream, nothing recreated) restores delivery for the previously blocked stream. Recorded behavior only for the pull loop and the log-record shape — the Smithy model describes `KinesisStreamSourceConfiguration` and `CloudWatchLoggingOptions` on `CreateDeliveryStream` but says nothing about delivery timing or the error-code token, so the `Kinesis.AccessDenied` token and the per-stream error logging are taken from the recording.

Emulator: the check is killed by the harness with `Check timed out after 60.0s`, with no service answer to quote. The budget is spent inside the check's polls, whose first two waits are (a) the positive control — the fully-permitted sibling's marker object appearing under the `good/` prefix in the destination bucket — and (b) the denied stream's `Kinesis.AccessDenied` record appearing in its CloudWatch log stream. Nothing else in the check blocks: the CloudFormation deploy, the two `kinesis:PutRecord` calls and the `iam:PutRolePolicy` repair all return before the polling begins. Hypothesis: the Kinesis-source pull loop does not run at all (so neither a permitted nor a denied Kinesis-sourced stream produces any effect) and Firehose writes no per-stream delivery-error records to CloudWatch Logs. Note that the emulator's direct-put delivery path does produce objects — open issue 20261204T213221Z-firehose-2-net-new-causes-delivery-ignores-bufferinghints.md records that records land in S3 synchronously on PutRecord — which makes the Kinesis-source path, not S3 delivery generally, the distinguishing element here.

Why: a client cannot build or test the standard Kinesis -> Firehose -> S3 pipeline. Nothing is delivered, so no downstream consumer ever sees data; and because no delivery-error record is written, a client diagnosing a stalled stream has no signal at all — it cannot distinguish a permission gap from a misconfigured source, which is exactly what the `Kinesis.AccessDenied` code exists to tell it.

Fix: the Firehose delivery engine's Kinesis-source ingestion path (the pull loop that assumes the stream's RoleARN to read the source stream) plus its CloudWatch-Logs delivery-error emitter — the role's `kinesis:GetRecords` grant must be evaluated on each read and a failed read must be recorded in the stream's configured log group/log stream with error code `Kinesis.AccessDenied`, while a permitted stream's records must reach the destination bucket under its configured prefix. A later in-place grant of the missing permission must take effect without recreating the stream.

Traces: check id firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator. Report heading `### firehose__kinesis__s3`, the service's only failing check, marked neither ALREADY FILED nor OWNED:

  #### [mismatch] firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative
  Error: Check timed out after 60.0s

The check's own waits, in order, are: `_poll_until(... _find_marker_in_bucket(bucket, "good/", good_marker) ..., timeout_s=240.0, description="good-role marker <m> delivered under good/")`; then `_poll_until(... _find_error_code(log_group, bad_log_stream) ..., timeout_s=180.0, description="Kinesis read error logged for <group>/<stream>")` followed by `assert error_code == "Kinesis.AccessDenied"`; then a 150 s absence window asserting the denied stream's marker never appears under `bad/`; then, after `iam.put_role_policy` grants the full Kinesis action set on the source stream ARN to the SAME role, `_poll_until(... _find_marker_in_bucket(bucket, "bad/", restored_marker) ..., timeout_s=240.0)`.

Expected: the permitted sibling's marker object exists under `good/`; the denied stream's CloudWatch log stream carries a delivery-error record whose error code is exactly `Kinesis.AccessDenied`; the denied stream's marker is absent from `bad/` for the whole absence window; and after the in-place grant the restored marker is delivered under `bad/`.
Actual: no answer to quote — the budget is exhausted before any of those effects materialise. The 60 s figure is the harness cap and is not itself a requirement; the divergence is that none of the four effects above is ever produced.

## Steps to Reproduce
1. Deploy a CloudFormation stack containing: an S3 bucket, a Kinesis data stream, a CloudWatch log group with two log streams, and TWO Firehose delivery streams both using `KinesisStreamSourceConfiguration` on that same Kinesis stream — one with a role granting the full Kinesis read action set plus S3 writes and `logs:PutLogEvents` (prefix `good/`), one with an otherwise identical role that omits `kinesis:GetRecords` (prefix `bad/`).
2. `kinesis:PutRecord` two records to the source stream.
3. Poll the bucket for the permitted stream's record under `good/`: it must appear.
4. Poll the denied stream's CloudWatch log stream for a delivery-error record: it must appear and its error code must be exactly `Kinesis.AccessDenied`.
5. Poll the bucket under `bad/` for a sustained window: the denied stream's record must never appear.
6. `iam:PutRolePolicy` on the SAME role name, granting the full Kinesis action set on the source stream ARN (nothing recreated), then PutRecord again: the previously blocked stream must now deliver under `bad/`.
7. Today none of steps 3-6 produces any observable effect and the check is killed at the harness cap.
