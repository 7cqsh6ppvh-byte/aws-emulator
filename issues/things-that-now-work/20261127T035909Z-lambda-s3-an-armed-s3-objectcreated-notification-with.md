Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
Issue-Key: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix|_watch_absent#26|Timeout|return found
Issue-Commit: e9aa0118b8d3778084a8f5f6890b0994ca6ea9d7

# lambda__s3: an armed s3:ObjectCreated:* notification with a prefix/suffix filter never invokes its Lambda target, so the CSV→XLSX conversion never happens and the case-sensitivity negative cannot be graded

> _Note: this issue was identified against the code base at commit `e9aa0118b8d3778084a8f5f6890b0994ca6ea9d7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One net-new root cause in the lambda__s3 surface.

Cause 1 of 1: a bucket notification configuration with a LambdaFunctionConfigurations entry is accepted, but an upload that matches its filter never invokes the function, so the event-driven path produces no output object at all.

AWS: PutBucketNotificationConfiguration with LambdaFunctionConfigurations[{LambdaFunctionArn, Events:["s3:ObjectCreated:*"], Filter.Key.FilterRules:[{Name:prefix,Value:raw/},{Name:suffix,Value:.csv}]}] is validated against the function's resource policy at configuration time (S3 answers 400 InvalidArgument "Unable to validate the following destination configurations" while the lambda:InvokeFunction grant for Principal s3.amazonaws.com with SourceArn arn:aws:s3:::<bucket> is not yet visible) and, once accepted, every PutObject whose key starts with the prefix and ends with the suffix causes S3 to invoke that function asynchronously with an S3 event record (Records[].s3.bucket.name, Records[].s3.object.key). The prefix rule is a literal string match, not a directory boundary, so raw/nested/<name>.csv matches prefix=raw/; the suffix rule is literal and case-SENSITIVE, so suffix=".csv" does not match a key ending ".CSV". AWS documents the configuration change as taking effect in "usually about five minutes" and events fired before it arms are dropped, which is why the check re-uploads a fresh key each round rather than waiting on one. Recorded behavior only for the delivery itself: the S3 notification→Lambda invoke path is not described by any Smithy operation (s3 PutBucketNotificationConfiguration models only the configuration document; lambda AddPermission models only the resource policy), so the requirement is the recorded delivery.
Emulator: the configuration is accepted and the function is created and reaches Active, but no object ever appears under the converted/ output prefix: the check uploads raw/<token>-freshN.csv and raw/nested/<token>-deepN.csv every 15 s and polls ListObjectsV2 on converted/ until anything new appears, and the replay ends with no new key at all — the check is killed at the replay budget ("Check timed out after 60.0s") before its first positive observation. Every assertion after that point (the workbook's cell values and OPC parts, and the negative that a ".CSV" key must be suppressed by the case-sensitive suffix rule) is therefore never reached. Hypothesis: the notification configuration is stored but no delivery is ever emitted to a Lambda destination, the same shape of failure already reported for sibling scenarios.
Why: a client that wires an upload-driven pipeline (upload to raw/, read the derived artifact from converted/) gets a bucket that accepts the wiring and silently drops every event. No error is returned anywhere: PutBucketNotificationConfiguration answers 200, GetBucketNotificationConfiguration reads the configuration back, the function exists and is Active, and only the artifact is missing — so the failure is indistinguishable from "the handler produced nothing" and is undetectable by any control-plane read. It also makes the filter semantics unobservable: an emulator that never delivers cannot be shown to honour, or to break, the literal case-sensitive suffix rule, so a client relying on S3 (not the handler) to suppress ".CSV" keys has no signal either way.
Fix: the S3 notification dispatch path behind PutBucketNotificationConfiguration — the component that, on a completed object write, evaluates the stored LambdaFunctionConfigurations (event-type match, then the literal prefix/suffix FilterRules) and performs the asynchronous lambda Invoke with the S3 event record; plus whatever state records the bucket's notification configuration for that dispatcher to read.
Traces: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.

Open issues the replay report does NOT record as owning this check, and that do not cover it: 20261029T180026Z-dynamodb-lambda-s3-s3-notifications-never-invoke-lambda-are-accepted-without.md (same family of symptom, but its replay keys are the dynamodb__lambda__s3 ESM/notification checks), 20261126T050240Z-iam-lambda-s3-the-event-driven-csv-to-xlsx-pipeline-never.md (the CDK-deployed csv-to-xlsx pipeline under iam__lambda__s3), 20261118T064915Z-lambda-s3-stepfunctions-a-bucket-s-lambdafunctionconfigurations-notification.md and 20261121T221736Z-s3-2-net-new-causes-a-prefix-suffix.md (prefix+suffix-filtered delivery under the s3 heading). None of them carries this check's key, so this check is ungraded until the lambda__s3 filtered-delivery path works.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 2377/2681 passed (88.7%). This is one of only two failing checks the report returns with no owning issue and no blocking stub.

[mismatch] lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
Error: Check timed out after 60.0s

The check's own structure shows what was never reached:
  lam.add_permission(FunctionName=..., StatementId="s3invoke", Action="lambda:InvokeFunction", Principal="s3.amazonaws.com", SourceArn=f"arn:aws:s3:::{bucket}")
  _retry_client_error(lambda: s3.put_bucket_notification_configuration(Bucket=bucket, NotificationConfiguration={"LambdaFunctionConfigurations": [{"LambdaFunctionArn": pipe["arn"], "Events": ["s3:ObjectCreated:*"], "Filter": {"Key": {"FilterRules": [{"Name": "prefix", "Value": "raw/"}, {"Name": "suffix", "Value": ".csv"}]}}}]}), codes=("InvalidArgument",), timeout_s=180.0)
  ... per round: put_object(raw/<token>-caseN.CSV), put_object(raw/nested/<token>-deepN.csv), put_object(raw/<token>-freshN.csv), then poll `set(_list_keys(ctx, bucket, prefix="converted/")) - before` every 5 s for 15 s
  assert observed is not None, "no CSV uploaded under raw/ produced any object under 'converted/' ... the notification never armed"
The replay ends with no key under converted/ having appeared, so `observed` is still None and the budget fires before the assertion can even be evaluated. The subsequent graded claims — _sheet_rows(workbook) == the probe CSV's rows, _opc_parts(workbook) >= {"[Content_Types].xml", "xl/worksheets/sheet1.xml"}, and _watch_absent(...) == [] for the ".CSV" keys the case-sensitive suffix rule must suppress — are never exercised.

The per-run values here are not part of the requirement: the bucket/function/role names are ctx.unique_name()-generated, the token is per run, and the 60 s figure is this runner's budget, not a published AWS latency. The requirement is that a matching upload produces the handler's derived object under converted/ with no further API call, and that a ".CSV" key produces none.

## Steps to Reproduce
1. Create a bucket and a python3.12 Lambda function whose role trusts lambda.amazonaws.com and allows s3:GetObject/s3:PutObject on arn:aws:s3:::<bucket>/*; wait for the function to report State=Active. The handler reads the object named in Records[].s3.object.key and PutObjects a derived key under converted/.
2. lambda AddPermission(FunctionName=<fn>, StatementId="s3invoke", Action="lambda:InvokeFunction", Principal="s3.amazonaws.com", SourceArn="arn:aws:s3:::<bucket>").
3. s3 PutBucketNotificationConfiguration(Bucket=<bucket>, NotificationConfiguration={"LambdaFunctionConfigurations":[{"LambdaFunctionArn":<fn arn>,"Events":["s3:ObjectCreated:*"],"Filter":{"Key":{"FilterRules":[{"Name":"prefix","Value":"raw/"},{"Name":"suffix","Value":".csv"}]}}}]}), retrying while it answers InvalidArgument.
4. PutObject three keys with identical CSV bytes: raw/<t>-case1.CSV, raw/nested/<t>-deep1.csv, raw/<t>-fresh1.csv.
5. Poll ListObjectsV2(Bucket=<bucket>, Prefix="converted/"). AWS: once armed, converted/<t>-fresh1.xlsx and converted/<t>-deep1.xlsx appear with no further API call (the nested key matches because prefix is a literal string), each a readable OPC package whose xl/worksheets/sheet1.xml rows equal the CSV rows; converted/<t>-case1.xlsx never appears, because suffix=".csv" is literal and case-sensitive. Emulator: the prefix stays empty — no object is ever written, so nothing can be graded.
6. Re-replay to confirm: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.

## Fix status

Cause 1 (an armed `s3:ObjectCreated:*` notification with a prefix/suffix filter never invoking
its Lambda target) — DECLINED: not a defect of the emulator's own answers, and not a refusal.
Every call of the reported sequence is served and the whole event-driven chain RUNS, including
the binary CSV→workbook conversion the report says never happens.

Driven end to end on the assembled router — `CreateBucket`, a CloudFormation-provisioned
execution role plus `python3.12` converting function, `GetFunctionConfiguration` polled to
`Active`, lambda `AddPermission` for `s3.amazonaws.com` with `arn:aws:s3:::<bucket>` as
`SourceArn`, `PutBucketNotificationConfiguration` with one Lambda configuration on
`s3:ObjectCreated:*` filtered to prefix `raw/` and suffix `.csv`, then the writes — the bucket
arms (200) and every admitted write invokes the function with no further API call. Each
invocation reads the notified object, builds a real OPC package from its rows and stores it; the
package Amazon S3 serves back carries `[Content_Types].xml` and `xl/worksheets/sheet1.xml`,
holds the source CSV's rows in its worksheet, and is byte for byte the package the handler
wrote (same length, same SHA-256, read off the served bytes). A key several prefixes deep
(`raw/nested/deep.csv`) converts, because the `prefix` rule is a literal leading substring and
not a directory boundary; a key differing from a rule only in case (`raw/upper.CSV`) converts to
nothing, and the handler itself judges no key, so that absence can only be a delivery that
never happened. A fresh key written only after the first conversions were read converts too, so
the chain keeps delivering rather than delivering once. The whole sequence, from assembling the
router to reading the last absence, completes in 8.75 s.

What the harness reports is its own wall-clock ceiling, and this replay's own key names the
frame it died in: `…|_watch_absent#26|Timeout|return found` — the ABSENCE leg, which the check
opens only after its positive control has arrived. So the positive control does arrive; the
check then watches for an absence over a window longer than the 60 s the harness allows the
whole check, and no speed on this side can shorten that window. The same check was adjudicated
the same way, with the same key, in
`issues/things-that-now-work/20261117T134237Z-lambda-s3-the-armed-s3-objectcreated-notification-csv-conversion-scenario.md`.

The gap this left was COVERAGE, not behaviour, and a narrow one:
`core/router/tests/all/s3_notification_pipeline_lifecycle.rs` already drives this chain with a
converting handler and already reads the stored package's zip magic, its OPC parts and its
worksheet cells, so what no suite compared was the package's BYTES — a package re-encoded,
truncated or round-tripped through a text decoding between the handler's write and the client's
read still opens and still carries its parts.
`core/router/tests/all/s3_notification_converts_csv_into_a_workbook.rs` closes that: the handler
digests the package it is about to write, reads its own output back out of Amazon S3 and digests
that too, and the client takes its own digest of the same object — three readings of the same
bytes, which have to agree, so an alteration at the store and one at the read are each caught.
Beside that it pins the media type the write stamped the package with, as served, and a
fresh admitted write made only after the first conversions were read back. The dispatch and the
matcher it stands on are `crate::state::notifications::{key_matches, pending, publish, deliver}`
in `services/service-com-amazonaws-s3-amazons3/src/state/notifications.rs`.
