Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative
Issue-Key: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative|run#19|Timeout|time.sleep(10)
Issue-Commit: 77dc43250a956b7be2382e4ebe3b53742bd3a239

# firehose__kinesis__s3: a KinesisStreamAsSource delivery stream whose source role lacks kinesis:GetRecords never logs a Kinesis.AccessDenied delivery error, so the negative-permission contract reaches no verdict (check killed at the 60 s budget)

> _Note: this issue was identified against the code base at commit `77dc43250a956b7be2382e4ebe3b53742bd3a239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeliveryStream

## Description
One net-new root cause (Cause 1 of 1).

Cause 1 of 1: a CloudFormation-deployed AWS::KinesisFirehose::DeliveryStream of DeliveryStreamType KinesisStreamAsSource, whose KinesisStreamSourceConfiguration.RoleARN names an IAM role granted kinesis:DescribeStream, kinesis:DescribeStreamSummary, kinesis:GetShardIterator and kinesis:ListShards but NOT kinesis:GetRecords, produces no Firehose delivery-error log event at all, so the authorization failure is never observable. Failing check: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative.

AWS: Firehose assumes KinesisStreamSourceConfiguration.RoleARN to read the source stream (Smithy: KinesisStreamSourceConfiguration.RoleARN, required, pattern ^arn:.*:iam::\d{12}:role/[a-zA-Z_0-9+=,.@\-_/]+$ — "The ARN of the role that provides access to the source Kinesis data stream"). When that role may not call kinesis:GetRecords, the read is denied: the stream delivers nothing for that source, and — because the destination carries CloudWatchLoggingOptions with Enabled=true, a LogGroupName and a LogStreamName (Smithy: CloudWatchLoggingOptions.{Enabled,LogGroupName,LogStreamName}) — Firehose writes a delivery-error event into exactly that log group/stream whose JSON body carries the error code of the failed source read, i.e. a member `"errorCode":"Kinesis.AccessDenied"` alongside the human-readable `errorMessage`. The fixed part of that contract is the member name `errorCode` and the literal code value `Kinesis.AccessDenied` for a denied Kinesis read; the variable parts are the delivery-stream name, the source stream ARN, the role ARN and the timestamp, all taken from the request/state. Granting the same role kinesis:GetRecords in place (same role name, same delivery stream, nothing recreated) must restore delivery of subsequently-ingested records under that stream's configured S3 Prefix. Recorded behavior only for the exact errorMessage prose; the errorCode value and the fact that an event is emitted are the requirement here.

Emulator: no event with an `errorCode` member ever appears in the configured log group/stream for the under-permissioned stream. The check polls logs:GetLogEvents for that log group/stream (`_find_error_code`, regex "errorCode"\s*:\s*"([^"]+)") and never matches, so the poll spins until the whole 60 s per-check budget is consumed and the check is killed ("Check timed out after 60.0s") before it ever reaches its later beats: the absence assertion for the bad marker under the `bad/` prefix, the in-place iam:PutRolePolicy grant of kinesis:GetRecords, and the restored-delivery poll under `bad/`. The emulator appears not to evaluate the source role's policy on the Kinesis-source ingestion path at all, and emits no CloudWatch delivery-error logging for a failed source read. The sibling fully-permissioned stream in the same stack reading the SAME Kinesis stream is the positive control, so this is specific to the denied read, not to Kinesis-source delivery in general.

Why: a client that uses Firehose's CloudWatch delivery-error logs to diagnose a mis-scoped delivery role gets silence instead of Kinesis.AccessDenied — a permission gap that real AWS surfaces explicitly looks, against the emulator, identical to a healthy-but-idle stream. Least-privilege IAM policies for Firehose cannot be developed or regression-tested against the emulator: an over-restrictive role is never reported, and conversely no test can show that granting kinesis:GetRecords is what restores delivery. Any operator runbook or alarm keyed on the Kinesis.AccessDenied error code never fires.

Fix: the Firehose crate's Kinesis-source ingestion path — the component that pulls records for a DeliveryStreamType=KinesisStreamAsSource stream using KinesisStreamSourceConfiguration.RoleARN — must (a) authorize that pull against the named role's policy (kinesis:GetRecords on the source stream ARN) and refuse the read when it is not allowed, and (b) when the destination's CloudWatchLoggingOptions are Enabled, write the delivery-error event carrying "errorCode":"Kinesis.AccessDenied" into the configured LogGroupName/LogStreamName, while delivering nothing to the destination prefix for that source. The same path must pick up an in-place policy grant so that delivery resumes without recreating the stream.

Traces: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative (mismatch, "Check timed out after 60.0s").

## Evidence
Failing check: firehose__kinesis__s3.cfn-deploy-firehose-missing-kinesis-permission-negative — verdict: mismatch, "Error: Check timed out after 60.0s".

Setup (one CloudFormation stack): SourceStream (AWS::Kinesis::Stream, 1 shard), DestBucket, LogGroup, GoodLogStream, BadLogStream, GoodRole (kinesis:DescribeStream, DescribeStreamSummary, GetShardIterator, ListShards, GetRecords + full S3 + logs:PutLogEvents), BadRole (the SAME set MINUS kinesis:GetRecords), and two AWS::KinesisFirehose::DeliveryStream resources of DeliveryStreamType KinesisStreamAsSource over the same SourceStream — GoodDeliveryStream (GoodRole, Prefix "good/", BadLogStream's sibling GoodLogStream) and BadDeliveryStream (BadRole, Prefix "bad/", BadLogStream); both with BufferingHints {IntervalInSeconds: 0, SizeInMBs: 1} and CloudWatchLoggingOptions Enabled=true.

Expected (AWS): after kinesis:PutRecord of a good-marker and a bad-marker record, (1) the good marker lands under good/; (2) logs:GetLogEvents on LogGroup/BadLogStream returns an event whose JSON contains "errorCode":"Kinesis.AccessDenied"; (3) the bad marker never appears under bad/; (4) after iam:PutRolePolicy grants BadRole kinesis:GetRecords in place, a newly-put record is delivered under bad/.

Actual (emulator): step (2) never happens — _find_error_code polls logs:GetLogEvents(logGroupName=LogGroup, logStreamName=BadLogStream, startFromHead=True) and no returned event ever contains an "errorCode" member, so the poll (nominally 180 s, bounded by ctx.time_left()) consumes the remaining per-check budget and the harness kills the check at 60 s. assert error_code == "Kinesis.AccessDenied" is never reached, and neither are the absence window for bad/ nor the grant-and-restore beat. 23 of the 24 firehose__kinesis__s3 checks pass, so Kinesis-source delivery itself works; what is missing is authorization of the source read and the delivery-error log event it must produce.

## Steps to Reproduce
1. Create a CloudFormation stack containing: an AWS::Kinesis::Stream (ShardCount 1), an S3 bucket, an AWS::Logs::LogGroup with two AWS::Logs::LogStream children, and two AWS::IAM::Role resources whose inline policy grants full S3 access, logs:PutLogEvents, and on the stream ARN — role A: kinesis:DescribeStream, DescribeStreamSummary, GetShardIterator, ListShards, GetRecords; role B: the same list WITHOUT kinesis:GetRecords.
2. In the same stack create two AWS::KinesisFirehose::DeliveryStream resources, both DeliveryStreamType=KinesisStreamAsSource over that stream, one using role A with Prefix "good/" and the first log stream, one using role B with Prefix "bad/" and the second log stream; both with BufferingHints {IntervalInSeconds:0, SizeInMBs:1} and CloudWatchLoggingOptions Enabled=true pointing at the log group/stream.
3. Wait for CREATE_COMPLETE, then kinesis:PutRecord two distinct JSON markers onto the source stream.
4. Poll s3:ListObjectsV2/GetObject under good/ — the good marker is delivered (positive control).
5. Poll logs:GetLogEvents(logGroupName=<LogGroup>, logStreamName=<BadLogStream>, startFromHead=true) for an event whose message contains "errorCode":"...".
   Expected: an event with "errorCode":"Kinesis.AccessDenied".
   Observed: no event carrying an errorCode member is ever written; the poll never satisfies its predicate and the check is killed at the 60 s budget.
6. (Never reached) Confirm the bad marker never appears under bad/, then iam:PutRolePolicy on role B adding kinesis:GetRecords on the stream ARN, kinesis:PutRecord a new marker, and confirm it is delivered under bad/.

## Resolution

The cause as stated — "no event with an `errorCode` member ever appears in the configured log
group/stream for the under-permissioned stream", "the emulator appears not to evaluate the source
role's policy on the Kinesis-source ingestion path at all" — does not hold in this tree, and
nothing here re-words a refusal: every call of this scenario answers 2xx.

A `KinesisStreamAsSource` stream RETRIEVES its records under the role its
`KinesisStreamSourceConfiguration` names, and what that retrieval may do is decided by the
permissions in force on that role at the ATTEMPT. The retrieval is
`services/service-com-amazonaws-firehose-firehose-20150804/src/state/kinesis_source.rs` (the source
poll, driven by the one in-process delivery clock); its authorization question and its report are
`.../src/state/kinesis_source/source_read_authorization.rs`, which asks IAM about the first call of
the read set the role withholds and writes one event under the `errorCode`
`Kinesis.AccessDenied` — naming that call, the source stream and the role — into the log group and
log stream the destination's `CloudWatchLoggingOptions` name, while the shard positions stay where
they were, so the destination prefix receives nothing.

Two suites added with this report drive the whole scenario end to end:

- `services/service-com-amazonaws-firehose-firehose-20150804/tests/all/kinesis_source_read_refusal.rs`
  — a table over WHICH call the role withholds and HOW (an allow stopping short of the records
  read, one stopping short of the shard iterator, the read set granted on another stream, an
  explicit `Deny` beside a grant of everything) beside the role that allows the whole read set,
  plus the grant added in place that restores the retrieval with nothing recreated.
- `core/router/tests/all/firehose_source_read_refusal_on_an_authenticating_router.rs` — the same
  four beats on the ASSEMBLED emulator with request authentication ON, which is how the emulator
  serves traffic: the retrieval's question to IAM is signed and verified like any other call.

What the recorded check cannot do is OBSERVE it inside the replay harness's 60 s wall clock: it
looks again only after a fixed `time.sleep(10)`, so each of its waits — the deployment, the
positive control's delivery, the report, the absence window, and the grant-and-deliver beat this
check adds over its `missing-s3-permission` sibling — costs ten seconds however fast the emulator
answered. The whole scenario is answered in about 6 s (the authenticating-router suite above runs
in 6.4 s), and the spans it is made of — a Kinesis activation, a Firehose `CREATING`→`ACTIVE`
span, a source poll, the authorization span and a zero-second buffer window — are each a span this
tree states for its own reasons. Earlier records of this same cause
(`20261120T082455Z-firehose-kinesis-s3-the-cfn-deployed-kinesis-firehose.md`,
`20261127T120636Z-firehose-kinesis-s3-2-net-new-causes-the.md`,
`20261202T182922Z-firehose-kinesis-s3-a-kinesis-sourced-delivery-stream.md`) landed with the same
finding.
