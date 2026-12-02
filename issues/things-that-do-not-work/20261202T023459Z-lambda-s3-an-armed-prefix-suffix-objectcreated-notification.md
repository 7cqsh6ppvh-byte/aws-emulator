Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
Issue-Key: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix|_watch_absent#26|Timeout|return found
Issue-Commit: 814223794590206ce66cb4d1a202b821479f5785

# lambda__s3: an armed prefix+suffix ObjectCreated notification never converts an uploaded object, so the case-sensitive suffix-filter contract reaches no verdict

> _Note: this issue was identified against the code base at commit `814223794590206ce66cb4d1a202b821479f5785`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
Cause 1 of 1: a bucket whose LambdaFunctionConfigurations notification is armed with a prefix+suffix key filter never produces the handler's output object, so neither the positive delivery nor S3's literal, case-sensitive suffix filtering is ever observed.

AWS: Smithy (com.amazonaws.s3) PutBucketNotificationConfiguration accepts LambdaFunctionConfigurations[*] {LambdaFunctionArn, Events:["s3:ObjectCreated:*"], Filter.Key.FilterRules [{Name:prefix,Value:raw/},{Name:suffix,Value:.csv}]} and is accepted only once lambda AddPermission has granted s3.amazonaws.com InvokeFunction for the bucket ARN. Recorded behavior: once the configuration is armed, an object PUT under raw/ whose key ends in the literal ".csv" (including a nested key raw/nested/<name>.csv, because prefix is a string match and not a directory boundary) invokes the function with no further API call and the handler's derived output object appears under converted/; a sibling key that differs only in suffix CASE (".CSV") is suppressed by S3's filter and produces no output, even though the handler itself would accept it.
Emulator: the replay reaches no verdict — the suite reports only "Check timed out after 60.0s". The configuration is accepted, but no converted/ object ever appears within the check's propagation loop, so both the delivery assertion and the case-sensitivity (absence) assertion are unmeasured.
Why: an event-driven pipeline wired exactly as AWS documents produces nothing: the caller sees an accepted notification configuration, an uploaded object and no invocation and no output, with no error to attribute it to — and the suppression guarantee it relies on (a .CSV upload must NOT be processed) is equally unobservable, so a client cannot tell "filtered out" from "never delivered".
Fix: the S3 bucket-notification delivery path that must invoke a LambdaFunctionConfigurations target on ObjectCreated, and the key-filter evaluation (prefix as a plain string match, suffix matched literally and case-sensitively) in front of it.
Traces: lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix. Open issues that describe the same undelivered S3->Lambda notification on OTHER checks and do not carry this check's replay key: 20261118T064915Z-lambda-s3-stepfunctions-a-bucket-s-lambdafunctionconfigurations-notification.md, 20261116T230421Z-lambda-s3-stepfunctions-a-cloudformation-deployed-s3-objectcreated.md and 20261103T093042Z-cloudformation-iam-lambda-s3-a-corrected-bucket-lambda.md.

## Evidence
Replay output (simparity-behavioral-aws-v1, section ### lambda__s3):
  [mismatch] lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix
  Error: Check timed out after 60.0s

Expected (AWS): after AddPermission (Principal s3.amazonaws.com, SourceArn arn:aws:s3:::<bucket>) and PutBucketNotificationConfiguration with LambdaFunctionConfigurations [{Events:["s3:ObjectCreated:*"], Filter.Key.FilterRules prefix=raw/, suffix=.csv}], a PUT of raw/<name>.csv (and raw/nested/<name>.csv) yields converted/<stem>.xlsx with no further call, while a PUT of raw/<name>.CSV yields nothing.
Actual (emulator): the notification configuration is accepted (the check logs it), then nothing is ever delivered — the output prefix stays empty until the check is cut off; the only detail carried is the timeout. Bucket, function and key names are per-run values.

## Steps to Reproduce
1. Build and boot the emulator from this checkout (lambda and s3 are bootstrapped and serving).
2. CreateBucket; create an execution role and a converter function (env OUTPUT_PREFIX=converted/) and wait for it to be Active.
3. lambda AddPermission: Principal s3.amazonaws.com, Action lambda:InvokeFunction, SourceArn arn:aws:s3:::<bucket>.
4. s3 PutBucketNotificationConfiguration with one LambdaFunctionConfigurations entry: Events ["s3:ObjectCreated:*"], Filter.Key.FilterRules prefix=raw/ and suffix=.csv.
5. PutObject raw/<token>.CSV, raw/nested/<token>.csv and raw/<token>.csv with a small CSV body; poll ListObjectsV2 under converted/.
6. Expect converted/<token>.xlsx for both .csv keys (nested included) and NO object for the .CSV key; observe the output prefix empty for the whole window.
7. Equivalently: re-replay lambda__s3.armed-notification-converts-csv-and-suppresses-uppercase-suffix.
