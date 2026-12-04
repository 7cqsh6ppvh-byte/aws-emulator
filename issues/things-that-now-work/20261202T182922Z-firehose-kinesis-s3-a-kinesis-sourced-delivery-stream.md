Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative
Issue-Key: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative|run#19|Timeout|time.sleep(10)
Issue-Commit: c0b8dd76cc2d91e9ac055abed3a44791c6cd16ab

# firehose__kinesis__s3: a Kinesis-sourced delivery stream never pulls records, so neither the delivered object nor the Kinesis.AccessDenied delivery-error log ever appears

> _Note: this issue was identified against the code base at commit `c0b8dd76cc2d91e9ac055abed3a44791c6cd16ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeliveryStream

## Description
Cause 1 of 1: a Firehose delivery stream whose source is a Kinesis data stream (DeliveryStreamType KinesisStreamAsSource) never reads the stream, so no record is delivered to its S3 destination and no delivery-error event is written to its CloudWatch log stream. Failing check: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative.

AWS: Smithy (com.amazonaws.firehose, firehose-2015-08-04) models CreateDeliveryStream with DeliveryStreamType (enum, includes KinesisStreamAsSource) and KinesisStreamSourceConfiguration{KinesisStreamARN (required, pattern ^arn:.*:kinesis:[a-zA-Z0-9\-]+:\d{12}:stream/[a-zA-Z0-9_.-]+$), RoleARN (required, pattern ^arn:.*:iam::\d{12}:role/...$)} — "The stream and role Amazon Resource Names (ARNs) for a Kinesis data stream used as the source for a Firehose stream" — and every S3/ExtendedS3 destination configuration carries CloudWatchLoggingOptions{Enabled, LogGroupName, LogStreamName} ("Describes the Amazon CloudWatch logging options for your Firehose stream"). On real AWS, after CreateDeliveryStream returns a DeliveryStreamARN and the stream becomes ACTIVE, Firehose continuously assumes the configured RoleARN and reads the source Kinesis stream (kinesis:DescribeStream / GetShardIterator / GetRecords), then writes the buffered records as objects under the destination bucket's configured prefix. The ability to read is governed by that role: a role that lacks kinesis:GetRecords delivers nothing, and Firehose records the failure in the stream's CloudWatch log stream as a delivery-error event whose ErrorCode is the fixed string "Kinesis.AccessDenied" (the event's variable parts — the delivery-stream name, the Kinesis stream ARN, the role ARN and the timestamp — come from the request and account state). Granting the missing kinesis:GetRecords to the SAME role, with no resource recreated, restores delivery for records put afterwards. Recorded behavior confirms all three beats: the fully permissioned sibling stream reading the same Kinesis stream delivers its marker object, the under-permissioned stream delivers nothing and logs Kinesis.AccessDenied, and delivery resumes in place once the permission is added.

Emulator: the check reaches no verdict at all — it is killed by the per-check 60 s budget ("Check timed out after 60.0s") while still on its FIRST poll, the positive control that waits for the fully permissioned stream's marker object to appear under the good/ prefix of the destination bucket. No object is ever listed for the Kinesis-sourced stream, and nothing is written to the CloudWatch log group/stream named in the stream's CloudWatchLoggingOptions, so the Kinesis.AccessDenied delivery-error event is never produced either. The emulator does not refuse any call: CreateDeliveryStream (via the CloudFormation AWS::KinesisFirehose::DeliveryStream resources), kinesis:PutRecord and the S3/Logs reads all answer 2xx; the Kinesis->Firehose pull simply never runs, so the permission gate on the source role is never exercised and both the positive and negative halves of the behavior are unobservable.

Why: a client that wires a Kinesis data stream into Firehose — the standard ingestion path for streaming data into S3 — sees a stream it can create and describe, and PutRecord calls that succeed, but no data ever lands in the destination bucket. Pipelines built on that path appear healthy and silently lose every record. Worse, the diagnostic AWS offers is absent as well: operators troubleshooting a permission-starved source role rely on the Kinesis.AccessDenied error code in the stream's CloudWatch log stream, and here the log stream stays empty, so a misconfigured role and a working role are indistinguishable. Negative tests that assert 'this specific permission gap blocks delivery' pass for the wrong reason, because nothing is delivered under any role.

Fix: the Firehose delivery engine for a KinesisStreamAsSource stream — the source poller that, once the stream is ACTIVE, assumes KinesisStreamSourceConfiguration.RoleARN, reads the named Kinesis stream and hands records to the destination writer — together with (a) the authorization check on that assumed role so a role lacking kinesis:GetRecords is denied the read, and (b) the delivery-error emitter that writes the failure to the stream's CloudWatchLoggingOptions log group/stream with ErrorCode "Kinesis.AccessDenied". Delivery must also become observable again, for the same stream and role, as soon as the missing permission is granted in place.

Traces: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative (mismatch; the check deploys, via CloudFormation, one Kinesis stream, one destination bucket, one log group and two delivery streams reading that same Kinesis stream — one with a full role, one whose role omits kinesis:GetRecords).

## Evidence
Expected (AWS / recording): after the CloudFormation stack is ACTIVE and two records are put to the source Kinesis stream, (1) the fully permissioned stream's record is delivered as an object under the bucket's good/ prefix within the poll window; (2) the under-permissioned stream delivers nothing under bad/ for the whole absence window; (3) its CloudWatch log stream contains a delivery-error event with ErrorCode exactly "Kinesis.AccessDenied"; (4) after iam:PutRolePolicy grants the same role kinesis:GetRecords (plus the already-present S3 and logs:PutLogEvents grants) and a new record is put, that record is delivered under bad/.

Actual (emulator): beat (1) never happens — the poll for the good/ marker object never observes it and the check is terminated by the 60 s per-check budget with 'Check timed out after 60.0s'; beats (2)-(4) are never reached. No object appears for either Kinesis-sourced delivery stream and the configured CloudWatch log stream receives no events, so no ErrorCode is produced for the denied read. No HTTP error is returned anywhere: CreateDeliveryStream, kinesis:PutRecord, s3:ListObjectsV2 and logs:GetLogEvents all answer 2xx; the divergence is the absent effect (no delivery, no delivery-error log), not a refusal.

## Steps to Reproduce
1. Create a Kinesis data stream, a destination S3 bucket and a CloudWatch log group with two log streams.
2. Create two Firehose delivery streams with DeliveryStreamType=KinesisStreamAsSource and KinesisStreamSourceConfiguration pointing at that same Kinesis stream (the check does this through a CloudFormation stack of AWS::KinesisFirehose::DeliveryStream resources): stream A's RoleARN grants the full kinesis read set plus s3 writes and logs:PutLogEvents; stream B's RoleARN is identical except kinesis:GetRecords is omitted. Give A the bucket prefix good/ and B the prefix bad/, and enable CloudWatchLoggingOptions on both with the log group and their own log streams.
3. kinesis:PutRecord two records (one marker JSON each) to the source stream.
4. Poll s3:ListObjectsV2 under good/ for A's marker — on AWS it appears; on the emulator it never does, and the check is killed by the 60 s budget here.
5. Poll logs:GetLogEvents on B's log stream for a delivery-error event — on AWS its ErrorCode is "Kinesis.AccessDenied"; on the emulator the stream stays empty.
6. Confirm nothing is under bad/, then iam:PutRolePolicy on B's role adding kinesis:GetRecords on the source stream ARN, PutRecord a third marker and poll under bad/ — on AWS it is delivered; on the emulator it is not.

## Resolution

The cause as stated — "a Kinesis-sourced delivery stream never pulls records, so neither the
delivered object nor the Kinesis.AccessDenied delivery-error log ever appears" — does not hold in
this tree, and nothing here re-words a refusal: no call of this scenario is refused.

A `KinesisStreamAsSource` stream retrieves its source under the role its
`KinesisStreamSourceConfiguration` names, and what that retrieval may do is decided by the
permissions in force on that role at the ATTEMPT. The retrieval lives in
`services/service-com-amazonaws-firehose-firehose-20150804/src/state/kinesis_source.rs` (the source
poll, driven by the one in-process delivery clock, which reads the Amazon Kinesis Data Streams store
and buffers what each stream has not consumed), its authorization question and its report in
`.../src/state/kinesis_source/source_read_authorization.rs` (the `Kinesis.AccessDenied` event into
the log group and log stream the destination's `CloudWatchLoggingOptions` name, naming the first
call the role may not make, the source stream and the role).

All four beats of this scenario are driven end to end, through CloudFormation, over the estate this
report describes:

- `core/router/tests/all/cfn_firehose_declared_source_grant_decides_the_retrieval.rs` — the stack
  DECLARES one role short of the records read; it deploys, the sibling delivers under its prefix,
  the short role's stream delivers nothing and reports `Kinesis.AccessDenied`, and a grant stated in
  place delivers the record it never took.
- `core/router/tests/all/cfn_firehose_source_grant_forms_restore_each_retrieval.rs` (added with this
  report) — the same, tabled over the FORM the later grant takes (a second inline policy embedded
  beside the declared one, a managed policy attached to the role, the declared policy restated) and
  over the destination member the Amazon S3 location is declared under
  (`ExtendedS3DestinationConfiguration` and the deprecated `S3DestinationConfiguration`).
- `core/router/tests/all/firehose_source_grant_is_every_policy_the_role_carries.rs` — the same rule
  on directly created streams, where the repair is a second inline policy put beside the role's
  existing one, tabled over WHICH of the three retrieval calls the role is short of.
- `core/router/tests/all/cfn_deployed_firehose_under_permissioned_source_stack.rs` and
  `core/router/tests/all/cfn_deployed_firehose_source_permission_repair.rs` — the same question for
  roles narrowed, and repaired, once their streams are live.

What the recorded check cannot do is OBSERVE it inside the replay harness's 60 s wall clock: it
looks again only after a fixed `time.sleep(10)`, so each of its waits — the deploy, the positive
control's delivery, the absence window, the report, and the grant-and-deliver beat this check adds
over its `missing-s3-permission` sibling — costs ten seconds however fast the emulator answered. The
whole scenario is answered in about 8 s (the suite above runs in 8.6 s), and the spans it is made of
— a Kinesis activation, a Firehose `CREATING`→`ACTIVE` span, a source poll, the authorization span
and a zero-second buffer window — are each a span this tree states for its own reasons; compressing
a clock-owed transition to nothing would make the transient status it exists to show unobservable.
The earlier records of this same cause
(`20261120T082455Z-firehose-kinesis-s3-the-cfn-deployed-kinesis-firehose.md`,
`20261127T120636Z-firehose-kinesis-s3-2-net-new-causes-the.md`) landed with the same finding.
