Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
Issue-Key: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix|_watch_absent#26|Timeout|return found
Issue-Commit: 725de1353097b68c36d18a1615a2ab38629307c4

# lambda__s3: an S3 ObjectCreated notification with a prefix+suffix-filtered Lambda target never invokes the converter, so no converted/ object ever appears and the case-sensitive-suffix negative cannot be graded

> _Note: this issue was identified against the code base at commit `725de1353097b68c36d18a1615a2ab38629307c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One net-new root cause. The replay report marks this check neither ALREADY FILED nor OWNED by any open issue.

Cause 1 of 1: a bucket notification configuration whose only destination is a LambdaFunctionConfiguration with BOTH a prefix and a suffix FilterRule never produces an invocation, so the event-driven path yields no output object at all and the whole filter contract (positive and negative) is unobservable.

AWS: Smithy (com.amazonaws.s3#AmazonS3) models PutBucketNotificationConfiguration with NotificationConfiguration.LambdaFunctionConfigurations -> LambdaFunctionConfiguration{LambdaFunctionArn (@required, wire name CloudFunction), Events (@required, EventList of com.amazonaws.s3#Event which includes `s3:ObjectCreated:*`), Filter -> NotificationConfigurationFilter.Key -> S3KeyFilter.FilterRules -> FilterRule{Name: FilterRuleName enum [prefix, suffix], Value}}; LambdaFunctionArn is documented as "the Lambda function that Amazon S3 invokes when the specified event type occurs". Delivery timing is recorded behavior only (AWS documents notification arming as "usually about five minutes" and bounds it nowhere). On AWS, once the configuration is accepted and lambda:InvokeFunction is granted to Principal s3.amazonaws.com with SourceArn arn:aws:s3:::<bucket>, every PutObject whose key matches BOTH rules (prefix `raw/`, suffix `.csv`) invokes the function exactly once with an s3 ObjectCreated record naming that bucket and key — including keys nested deeper under the prefix, because `prefix` is a literal string match and not a directory boundary. FilterRule matching is literal and case-SENSITIVE, so a key ending `.CSV` matches no `suffix=.csv` rule and is stored but never delivered.

Emulator: the replay produces no verdict at all — `Error: Check timed out after 60.0s`. PutBucketNotificationConfiguration is accepted (the check's bounded retry on `InvalidArgument` is what gates acceptance, and the failure is not that assertion), and AddPermission for Principal s3.amazonaws.com succeeds, but the check's first assertion after that — that at least one new key appears under the `converted/` output prefix after uploading matching keys `raw/<token>-freshN.csv` and `raw/nested/<token>-deepN.csv`, re-uploading a fresh key every 15 s for up to 600 s — is still unsatisfied when the harness cap ends the run. Hypothesis: the emulator stores the notification configuration but never dispatches an ObjectCreated event to a Lambda destination (or never matches a two-rule prefix+suffix Filter.Key), so the function is never invoked and no object is written under `converted/`.

Why: a client whose pipeline is driven entirely by S3 -> Lambda notifications gets nothing on the emulator: the uploaded object is stored, the function exists and is Active, and yet no conversion ever happens and no error is reported anywhere. That is indistinguishable from a correctly suppressing filter, so the negative half of the contract (a `.CSV` key must NOT be converted even though the handler's own `key.lower().endswith('.csv')` guard would accept it) can never fail either — the check cannot distinguish "filter works" from "nothing is ever delivered". Any integration validated against the emulator will silently drop every event in production terms.

Fix: the S3 bucket-notification dispatch path — Filter.Key rule evaluation (prefix as a literal string match, suffix as a case-sensitive literal match) and the Lambda destination dispatch that must follow a successful PutObject, together with the lambda:InvokeFunction / SourceArn authorization check it performs before invoking.

Related but NOT covering this check (none carries its replay key): 20261121T221736Z-s3-2-net-new-causes-a-prefix-suffix.md (same prefix+suffix filter never delivering, but to an SQS destination under the `s3` heading), 20261118T064915Z-lambda-s3-stepfunctions-a-bucket-s-lambdafunctionconfigurations-notification.md and 20261116T230421Z-lambda-s3-stepfunctions-a-cloudformation-deployed-s3-objectcreated.md (Lambda destinations under the `lambda__s3__stepfunctions` heading), 20261103T101621Z-lambda-s3-sqs-cli-driven-s3-lambda-notification-wiring-after-the.md, and 20261027T052624Z-lambda-s3-an-s3-sourced-layer-version-omits.md.

Traces: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.

## Evidence
Replay of simparity-behavioral-aws-v1 against this checkout.

[mismatch] lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
  Error: Check timed out after 60.0s

Expected (AWS):
- PutBucketNotificationConfiguration with one LambdaFunctionConfigurations entry {LambdaFunctionArn: <converter arn>, Events: ['s3:ObjectCreated:*'], Filter.Key.FilterRules: [{Name: 'prefix', Value: 'raw/'}, {Name: 'suffix', Value: '.csv'}]} is accepted (HTTP 200, empty body) once the s3.amazonaws.com invoke grant exists.
- A PutObject of a key matching both rules (e.g. `raw/<name>.csv`) invokes the function once with an s3 ObjectCreated record naming that bucket and key; the handler then writes `converted/<stem>.xlsx` as a valid OPC package whose xl/worksheets/sheet1.xml rows equal the source CSV's rows.
- A nested key `raw/nested/<name>.csv` also matches, because `prefix` is a literal string match, not a directory boundary.
- A key ending `.CSV` matches no `suffix=.csv` rule (FilterRule matching is literal and case-sensitive), so it is stored but produces NO invocation and NO `converted/<stem>.xlsx`.

Actual (emulator):
- No verdict. The run is killed at the harness cap with `Check timed out after 60.0s`, while the check is still in its arming loop: it polls ListObjectsV2 with Prefix='converted/' every 5 s after each round of uploads and never sees any new key. The assertion that would otherwise report this is `no CSV uploaded under raw/ produced any object under 'converted/' within 600.0s over N round(s) — the notification never armed`.
- Nothing is ever written under the output prefix, so the subsequent OPC-package and row-equality assertions, the suppression window for the `.CSV` key, and the nested-key positive are all unreached.

Per-run values that are NOT part of the requirement: the generated bucket name, function name, role name/ARN, the `sim2real-xsvc-probe-*` token embedded in the object keys, the measured PutObject->output latency, and the number of arming rounds. The requirements are that a matching PutObject invokes the Lambda destination, that the handler's output object appears under the configured prefix, that a deeper key under `raw/` also matches, and that a `.CSV` key is suppressed.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. iam CreateRole trusted by lambda.amazonaws.com with AWSLambdaBasicExecutionRole attached and an inline policy allowing s3:GetObject/s3:PutObject on arn:aws:s3:::<bucket>/*.
3. s3 CreateBucket (with CreateBucketConfiguration.LocationConstraint outside us-east-1).
4. lambda CreateFunction (python3.12, Handler lambda_function.handler, inline ZipFile package) for a handler that, for each event Records entry, reads the named object, and for keys starting `raw/` and ending `.csv` (case-insensitively, in the handler) writes `converted/<stem>.xlsx`. Poll GetFunctionConfiguration until State == Active.
5. lambda AddPermission: StatementId s3invoke, Action lambda:InvokeFunction, Principal s3.amazonaws.com, SourceArn arn:aws:s3:::<bucket>.
6. s3 PutBucketNotificationConfiguration: NotificationConfiguration.LambdaFunctionConfigurations = [{LambdaFunctionArn: <function arn>, Events: ['s3:ObjectCreated:*'], Filter: {Key: {FilterRules: [{Name: 'prefix', Value: 'raw/'}, {Name: 'suffix', Value: '.csv'}]}}}]. It is accepted.
7. Confirm ListObjectsV2 Prefix='converted/' is empty.
8. PutObject `raw/<token>-case1.CSV`, then `raw/nested/<token>-deep1.csv`, then `raw/<token>-fresh1.csv`, each with body `id,name,value\n1,alpha,100\n2,beta,200\n`. Poll ListObjectsV2 Prefix='converted/' every 5 s, re-uploading a fresh matching key each 15 s round, for up to 600 s.
9. On AWS a `converted/<token>-fresh1.xlsx` (and `converted/<token>-deep1.xlsx`) appears, is a valid OPC zip containing [Content_Types].xml and xl/worksheets/sheet1.xml, and its sheet rows equal the source CSV rows. Observe that the emulator produces no object under `converted/` at all and the check is cut off at the harness cap.
10. On AWS, `converted/<token>-case1.xlsx` never appears even after the positive control has landed (the suffix rule is case-sensitive). On the emulator this half is unreachable because nothing is delivered.
11. Re-replay lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix to confirm a fix.

## Fix status

Cause 1 (an armed `s3:ObjectCreated:*` notification with a prefix+suffix filter never invoking
its Lambda destination, so no `converted/` object appears) — DECLINED: not a defect of the
emulator's own answers, and not a refusal. Every call of the reported sequence is served, the
invocation is really made, the handler really RUNS, and the derived package it writes is what
Amazon S3 serves back. Nothing is declined for want of an execution engine: the execution
happens, and the two suites added here are what pin it.

Driven end to end on Lambda, IAM, the token service and Amazon S3 over one engine — `CreateRole`
with the published `AWSLambdaBasicExecutionRole` attached and an inline grant of `s3:GetObject`
and `s3:PutObject` on `arn:aws:s3:::<bucket>/*` alone, `CreateBucket`, `CreateFunction`
(`python3.12`, package uploaded as `Code.ZipFile`), `GetFunctionConfiguration` polled to
`Active`, `AddPermission` for `s3.amazonaws.com` with `arn:aws:s3:::<bucket>` as `SourceArn`,
`PutBucketNotificationConfiguration` with one Lambda configuration on `s3:ObjectCreated:*`
filtered to prefix `raw/` and suffix `.csv`, then the writes — every admitted write invokes the
function with no further API call. `raw/flat.csv` and `raw/nested/deep.csv` are both converted,
because a `prefix` rule is a literal leading substring and not a directory boundary;
`raw/upper.CSV` is converted to nothing, and the handler judges no key itself, so that absence
can only be a delivery that never happened. Each produced object opens as the archive it claims
to be, carries the parts the handler wrote and holds the source CSV's rows, and is served under
the media type the handler's write named.

What the replay reports is its own per-check wall-clock ceiling: the check is written for AWS,
where a notification configuration "usually takes about five minutes to take effect", so it
re-uploads a fresh key each round over a 600 s propagation budget and then watches an output
prefix for an absence — a script no speed on this side can fit into the harness's 60 s cap. The
same check was adjudicated the same way, with the same key, in
`issues/things-that-now-work/20261117T134237Z-lambda-s3-the-armed-s3-objectcreated-notification-csv-conversion-scenario.md`
and
`issues/things-that-now-work/20261127T035909Z-lambda-s3-an-armed-s3-objectcreated-notification-with.md`.

The gap those left was COVERAGE, and this change closes it: the suites that RUN handlers each
state a generous `Timeout` (25 s in
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/handler_workbook_pipeline.rs`,
30–60 s in the cross-service pipeline suites), so no suite drove a conversion at the span a
create that states NO `Timeout` really gets — the documented default of 3 seconds, which is the
span the reported sequence's own function carries. A handler stopped on that deadline is
invisible to the client that uploaded the object: the output prefix simply stays empty and the
delivery is attempted again only a minute later, which is precisely the shape this report
describes. The two new suites pin it:
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/handler_package_work_inside_its_span.rs`
(one row per `Timeout` a create may state — none, the smallest the model allows, a generous one)
and
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/handler_pipeline_inside_the_default_span.rs`
(the same conversion driven by the armed notification on a function created with no `Timeout`,
one row per key shape). The dispatch and the matcher they stand on are
`crate::state::notifications::{event_matches, key_matches, pending, publish, deliver}` in
`services/service-com-amazonaws-s3-amazons3/src/state/notifications.rs`.
