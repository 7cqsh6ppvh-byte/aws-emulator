Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
Issue-Key: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix|_watch_absent#26|Timeout|return found
Issue-Commit: e71db81bff402508519195951f45356aa3ed3d97

# lambda__s3: an armed s3:ObjectCreated:* -> Lambda notification with a prefix+suffix key filter produces no converted object, so the case-sensitive-suffix scenario reaches no verdict and is killed at the harness cap

> _Note: this issue was identified against the code base at commit `e71db81bff402508519195951f45356aa3ed3d97`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One net-new root cause.

Cause 1 of 1: a bucket notification whose LambdaFunctionConfiguration matches an uploaded key never results in the target function running (or at least never in the object that function writes), so neither the positive nor the negative leg of the filter-case scenario can be observed. Failing check id: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.

AWS: recorded behavior only — S3 event delivery is not a modelled response, so the requirement comes from the recording and from S3's documented filter semantics. The recording's shape: lambda:AddPermission grants s3.amazonaws.com lambda:InvokeFunction with SourceArn arn:aws:s3:::<bucket>; s3:PutBucketNotificationConfiguration then stores one LambdaFunctionConfigurations entry with Events ["s3:ObjectCreated:*"] and Filter.Key.FilterRules prefix="raw/" and suffix=".csv" (AWS validates the destination against that resource policy at Put time and otherwise refuses with InvalidArgument, so acceptance means the destination is reachable). Once the configuration is armed (the recording measures 300-330 s, and AWS documents only "usually about five minutes"), EVERY subsequent PutObject whose key matches the rules invokes the function with an s3:ObjectCreated record, with no further API call from the client: both a flat key raw/<token>-freshN.csv and a nested key raw/nested/<token>-deepN.csv match, because prefix is a literal string match and not a directory boundary. The function reads the object and writes converted/<basename-stem>.xlsx with content type application/vnd.openxmlformats-officedocument.spreadsheetml.sheet. A sibling key raw/<token>-caseN.CSV must NOT be delivered, because S3 key filter rules are literal and case-SENSITIVE — suffix ".csv" cannot match ".CSV" — even though the handler's own key.lower().endswith(".csv") guard would have accepted it; that key is what isolates the filter from the handler.

Emulator: nothing ever appears under the converted/ prefix. The check uploads a fresh matching key every 15 s against a 600 s propagation deadline and polls ListObjectsV2 for ANY new key under converted/; no new key is ever seen, and the whole check is killed by the harness with "Check timed out after 60.0s" without reaching a single assertion. Every other setup call in the scenario succeeded: the role, the function (Active), AddPermission and PutBucketNotificationConfiguration were all accepted, and the pre-flight assertion that converted/ is empty passed — so the emulator accepts the whole wiring and then delivers nothing observable from it. Hypothesis: the ObjectCreated -> LambdaFunctionConfigurations dispatch is not performed at all (or is performed but never matches the stored prefix/suffix rules); the emulator reports no error anywhere, so the two legs cannot be told apart from the outside.

Why: this is the canonical S3-triggered-Lambda pipeline. A client relying on AWS's behavior uploads an object and expects the derived object to appear with no further call; against the emulator the upload succeeds, the configuration reads back, the function stays Active, and nothing happens — a silent no-op with no error code, status or log to key off. It also makes the case-sensitivity contract untestable: a client cannot learn that ".CSV" is suppressed by the filter when ".csv" is not delivered either.

Fix: the S3 bucket-notification dispatch path in the s3 service — emit an s3:ObjectCreated:* event for every PutObject, evaluate the stored Filter.Key.FilterRules as literal, case-sensitive prefix/suffix string matches (prefix spanning '/' rather than stopping at a path segment), and invoke each matching LambdaFunctionConfigurations target through lambda Invoke under the s3.amazonaws.com principal. Note three adjacent OPEN issues, none of which carries this check's replay key and none of which covers it: 20261205T200624Z-iam-lambda-s3-the-event-driven-csv-to--r4.md (the same CSV-to-XLSX scenario filed under the iam__lambda__s3 heading), 20261121T221736Z-s3-2-net-new-causes-a-prefix-suffix.md (a prefix+suffix-filtered bucket notification never delivering its matching key, filed under s3), and cause 3 of 20261027T052624Z-lambda-s3-an-s3-sourced-layer-version-omits.md (GetBucketNotificationConfiguration echoing filter rule NAMES in the submitted lowercase casing instead of canonical Prefix/Suffix), which may be the same storage path that makes the rules unmatchable here.

Traces: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.

## Evidence
Replay verdict [mismatch] for lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix with the single detail "Error: Check timed out after 60.0s" — the check was killed inside its propagation loop, so no assertion in it was reached.

Expected (AWS): within the check's 600 s propagation deadline, ListObjectsV2 on prefix "converted/" gains exactly the derived keys converted/<token>-freshN.xlsx and converted/nested-derived <token>-deepN.xlsx for the uploaded raw/*.csv keys; each is an OPC package whose xl/worksheets/sheet1.xml rows equal the uploaded CSV's rows; and over a 60 s absence window opened AFTER that first arrival, converted/<token>-caseN.xlsx (derived from the raw/<token>-caseN.CSV upload) never appears.
Actual (emulator): converted/ stays empty for the whole run — no positive delivery, so the negative window never opens; the check produces no verdict at all.
Everything upstream succeeded: CreateRole, CreateFunction (State=Active), AddPermission(Principal=s3.amazonaws.com, SourceArn=arn:aws:s3:::<bucket>), PutBucketNotificationConfiguration(Events=["s3:ObjectCreated:*"], FilterRules prefix="raw/" + suffix=".csv") were all accepted, and the pre-flight "converted/ is empty" assertion passed.

## Steps to Reproduce
1. Create a bucket (with LocationConstraint outside us-east-1) and a role trusted by lambda.amazonaws.com with AWSLambdaBasicExecutionRole plus inline s3:GetObject/s3:PutObject on arn:aws:s3:::<bucket>/*.
2. Create a python3.12 function with that role whose handler, for each Records[] entry, unquotes the S3 key, skips keys not starting with "raw/" or not ending (case-insensitively) in ".csv", reads the object and writes converted/<basename-stem>.xlsx. Wait for State=Active.
3. lambda:AddPermission StatementId=s3invoke, Action=lambda:InvokeFunction, Principal=s3.amazonaws.com, SourceArn=arn:aws:s3:::<bucket>.
4. s3:PutBucketNotificationConfiguration with one LambdaFunctionConfigurations entry: LambdaFunctionArn=<function arn>, Events=["s3:ObjectCreated:*"], Filter.Key.FilterRules = [{Name: prefix, Value: "raw/"}, {Name: suffix, Value: ".csv"}].
5. Confirm ListObjectsV2(Prefix="converted/") is empty.
6. In a loop, PutObject three keys per round — raw/<token>-caseN.CSV, raw/nested/<token>-deepN.csv and raw/<token>-freshN.csv (same CSV body) — and poll ListObjectsV2(Prefix="converted/") every 5 s for any new key.
7. AWS: a new key appears within seconds of the round in which the configuration has armed. Emulator: no key ever appears under converted/ and the scenario never reaches a verdict.
8. After the first arrival, watch for 60 s that converted/<token>-caseN.xlsx (the key derived from the ".CSV" upload) does NOT appear — S3's filter rules are literal and case-sensitive.
