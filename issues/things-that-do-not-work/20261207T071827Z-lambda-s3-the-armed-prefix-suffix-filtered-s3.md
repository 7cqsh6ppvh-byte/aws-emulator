Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
Issue-Key: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix|_watch_absent#26|Timeout|return found
Issue-Commit: 21a7105370fa398ee1c6cf607ea4d47e05141aab

# lambda__s3: the armed prefix+suffix-filtered S3 ObjectCreated -> Lambda conversion scenario still reaches no verdict, so the case-sensitive suffix contract is ungraded

> _Note: this issue was identified against the code base at commit `21a7105370fa398ee1c6cf607ea4d47e05141aab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One net-new root cause. The replay report lists this check under `### lambda__s3` and marks it neither ALREADY FILED nor OWNED by any open issue, so no open issue carries its replay key. Three resolved issues carried this same check id before — 20261117T134237Z-lambda-s3-the-armed-s3-objectcreated-notification-csv-conversion-scenario.md, 20261127T035909Z-lambda-s3-an-armed-s3-objectcreated-notification-with.md and 20261203T172447Z-lambda-s3-an-s3-objectcreated-notification-with-a.md — and the last of those was closed DECLINED on the reasoning that the only observable is the harness's own per-check wall-clock ceiling. A resolved issue does not cover a live failure, so the check is reported again here, with that adjudication stated plainly so it is not re-investigated from scratch. The failure is a timeout, not a refusal, so this is not worded as a REOPENS of a refused call.

Cause 1 of 1: the scenario in which a bucket notification whose only destination is a LambdaFunctionConfiguration carrying BOTH a prefix and a suffix FilterRule drives a CSV->XLSX conversion reaches no assertion at all. The check is cut off at the harness cap, so neither the positive legs (a matching key, and a key nested deeper under the prefix, each converted) nor the negative leg (a `.CSV` key suppressed by S3's literal, case-sensitive suffix rule) is graded.

AWS: Smithy (com.amazonaws.s3#AmazonS3) models `PutBucketNotificationConfiguration` as `PUT /{Bucket}?notification` (success 200, empty output, no modeled errors) with `NotificationConfiguration` as the @required httpPayload, plus `x-amz-expected-bucket-owner` and `x-amz-skip-destination-validation` headers. NotificationConfiguration.LambdaFunctionConfigurations -> LambdaFunctionConfiguration{LambdaFunctionArn @required (wire name CloudFunction), Events @required (EventList of s3#Event, which includes `s3:ObjectCreated:*`), Filter -> NotificationConfigurationFilter.Key -> S3KeyFilter.FilterRules -> FilterRule{Name: FilterRuleName enum [prefix, suffix], Value}}. Once the configuration is accepted and lambda:InvokeFunction is granted to Principal `s3.amazonaws.com` with SourceArn `arn:aws:s3:::<bucket>`, every PutObject whose key matches BOTH rules invokes the function exactly once with an s3 ObjectCreated record naming that bucket and key — including keys nested deeper under the prefix, because `prefix` is a literal leading-substring match and not a directory boundary. FilterRule matching is literal and case-SENSITIVE, so a key ending `.CSV` matches no `suffix=.csv` rule: it is stored and never delivered. Delivery timing is recorded behavior only — AWS documents notification arming as "usually about five minutes" and bounds it nowhere.

Emulator: `Error: Check timed out after 60.0s`. No status, error code or error message is produced for any leg; the check is still in its arming loop, polling ListObjectsV2 with Prefix='converted/' and never seeing a new key. Note that the check carries a mandatory 60 s absence window (`_ABSENCE_WINDOW_S = 60.0`) on top of a 600 s arming budget (`_PROPAGATION_DEADLINE_S = 600.0`), and its own source states that declaring a deadline above 300 s is what is supposed to lift the wrapper timeout to 1800 s — so this check cannot complete inside a 60 s cap even against real AWS, and the previous DECLINED adjudication rested on exactly that. A fixer should therefore first establish whether the dispatch path settles immediately (in which case the remaining gap is the per-check budget the suite grants this check, not the emulator's answers) before changing emulator behavior. If it does not settle, the defect is that a stored notification configuration with a two-rule prefix+suffix Filter.Key never dispatches an ObjectCreated event to its Lambda destination.

Why: a client whose pipeline is driven entirely by S3 -> Lambda notifications cannot tell a correctly suppressing filter from a channel that delivers nothing: the object is stored, the function is Active, no error is reported anywhere, and no converted object appears. That makes the negative half of the contract — a `.CSV` key must NOT be converted even though the handler's own `key.lower().endswith('.csv')` guard would accept it — unfalsifiable.

Fix: the S3 bucket-notification dispatch path — Filter.Key rule evaluation (prefix as a literal leading-substring match, suffix as a case-sensitive literal match) and the Lambda destination dispatch that must follow a successful PutObject, together with the lambda:InvokeFunction / SourceArn authorization check performed before invoking; and, if that path is already immediate, the per-check wall-clock budget this check is replayed under.

Related open issues that do NOT carry this check's replay key: 20261121T221736Z-s3-2-net-new-causes-a-prefix-suffix.md (same prefix+suffix filter never delivering, but to an SQS destination, under the `s3` heading), 20261116T230421Z-lambda-s3-stepfunctions-a-cloudformation-deployed-s3-objectcreated.md and 20261205T200624Z-iam-lambda-s3-the-event-driven-csv-to--r4.md.

Traces: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.

## Evidence
Replay of simparity-behavioral-aws-v1 against this checkout. Report heading `### lambda__s3`; of the ten failing checks under it this is the only one marked neither ALREADY FILED nor OWNED:

  #### [mismatch] lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
  Error: Check timed out after 60.0s

The check's own contract, from its docstring: "An object uploaded under raw/ once the notification is armed converts with no further API call, and a case-mismatched suffix (.CSV vs filter suffix=.csv) is suppressed by S3's literal, case-sensitive filter even though the handler's own .lower().endswith('.csv') would accept it."

Expected (AWS):
- PutBucketNotificationConfiguration with one LambdaFunctionConfigurations entry {LambdaFunctionArn: <converter arn>, Events: ['s3:ObjectCreated:*'], Filter.Key.FilterRules: [{Name:'prefix',Value:'raw/'},{Name:'suffix',Value:'.csv'}]} is accepted: HTTP 200, empty body.
- A PutObject of a key matching both rules invokes the function once with an s3 ObjectCreated record naming that bucket and key; the handler writes the converted object under `converted/`.
- A key nested deeper under the prefix (raw/nested/...) also matches, because `prefix` is a literal leading-substring match, not a directory boundary.
- A key ending `.CSV` matches no `suffix=.csv` rule, is stored, and produces NO invocation and NO converted object.

Actual (emulator):
- No verdict at all: 'Check timed out after 60.0s'. Nothing is written under the `converted/` prefix while the check polls ListObjectsV2 every 5 s and re-uploads a fresh matching key every 15 s round. The assertion that would otherwise report it is the check's own 'no CSV uploaded under raw/ produced any object under converted/ within 600.0s over N round(s) — the notification never armed'.

Per-run values that are NOT part of the requirement: the generated bucket, function and role names/ARNs, the `sim2real-xsvc-probe-*` token embedded in the object keys, the measured PutObject->output latency, the number of arming rounds, and the 60 s cap figure itself. The requirements are that a matching PutObject invokes the Lambda destination, that the handler's output appears under the configured prefix, that a deeper key under the prefix also matches, and that a `.CSV` key is suppressed.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. iam CreateRole trusted by lambda.amazonaws.com, with AWSLambdaBasicExecutionRole attached and an inline policy allowing s3:GetObject/s3:PutObject on arn:aws:s3:::<bucket>/*.
3. s3 CreateBucket (with CreateBucketConfiguration.LocationConstraint outside us-east-1).
4. lambda CreateFunction (python3.12, inline ZipFile package) for a handler that, for each event Records entry, reads the named object and — for keys starting `raw/` and ending `.csv` case-INsensitively in the handler — writes `converted/<stem>.xlsx`. Poll GetFunctionConfiguration until State == Active.
5. lambda AddPermission: StatementId s3invoke, Action lambda:InvokeFunction, Principal s3.amazonaws.com, SourceArn arn:aws:s3:::<bucket>.
6. s3 PutBucketNotificationConfiguration with NotificationConfiguration.LambdaFunctionConfigurations = [{LambdaFunctionArn: <function arn>, Events: ['s3:ObjectCreated:*'], Filter: {Key: {FilterRules: [{Name:'prefix',Value:'raw/'},{Name:'suffix',Value:'.csv'}]}}}]. Expect HTTP 200 with an empty body.
7. Confirm ListObjectsV2 Prefix='converted/' is empty.
8. PutObject `raw/<token>-case1.CSV`, `raw/nested/<token>-deep1.csv` and `raw/<token>-fresh1.csv`. Poll ListObjectsV2 Prefix='converted/'.
9. On AWS the two matching keys each produce a converted object under `converted/`, and the `.CSV` key produces none even after the positive control has landed. On the emulator no object appears under `converted/` and the check is cut off at the harness cap.
10. Measure whether the dispatch is immediate when it does work; if it is, raise the per-check wall-clock budget this check is replayed under (its own source declares a 600 s propagation deadline and expects a 1800 s wrapper), otherwise fix the notification dispatch path.
11. Re-replay lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix to confirm.
