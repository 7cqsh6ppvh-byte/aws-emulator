Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle
Issue-Key: iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle|_watch_absent#9|Timeout|return found
Issue-Commit: 60ff3ed686c4cd15ff77d9b3870b2ce41971ffb9

# iam__lambda__s3: the event-driven CSV-to-XLSX pipeline lifecycle still reaches no verdict — an s3:ObjectCreated:* notification to a Lambda never converges and the check is killed at the per-check cap

> _Note: this issue was identified against the code base at commit `60ff3ed686c4cd15ff77d9b3870b2ce41971ffb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One root cause, grounded in one failing check that the replay reported neither ALREADY FILED nor OWNED by an open issue.

Why this is not already covered: resolved issues 20261110T153718Z-iam-lambda-s3-the-event-driven-csv-to.md, 20261112T160256Z-iam-lambda-s3-the-event-driven-csv-to--r2.md, 20261123T111903Z-iam-lambda-s3-the-csv-to-xlsx-s3-notification-pipeline-lifecycle.md, 20261126T050240Z-iam-lambda-s3-the-event-driven-csv-to-xlsx-pipeline-never.md and 20261130T221842Z-iam-lambda-s3-the-event-driven-csv-to--r3.md each carried this same check id and claimed the pipeline had been made to deliver; all are status fixed, so none of them owns this check any longer, and the replay shows it ending the same way. Open issue 20261103T093042Z-cloudformation-iam-lambda-s3-a-corrected-bucket-lambda.md describes a neighbouring surface (a corrected bucket→Lambda notification never running the function) but is filed under a different service group and does not carry this replay key, so it would close without this check being replayed. This is a convergence failure (no response and no assertion at all), not a refusal of a call the recording served, so it is reported as the live defect it is rather than as a reopened refusal.

Cause 1 of 1: the bucket→Lambda ObjectCreated delivery path never arms, so the whole deploy/setup/pre_invoke/solve/post_invoke lifecycle of the pipeline is ungraded.
AWS: recorded behavior only — S3 event-notification delivery and its filter semantics are not expressible in the S3 Smithy model, which models only the configuration (PutBucketNotificationConfiguration/GetBucketNotificationConfiguration -> NotificationConfiguration.LambdaFunctionConfigurations[*].{LambdaFunctionArn, Events, Filter.Key.FilterRules}). AWS behaves as follows: after AddPermission(Principal=s3.amazonaws.com, Action=lambda:InvokeFunction, SourceArn=arn:aws:s3:::<bucket>) and PutBucketNotificationConfiguration with one LambdaFunctionConfigurations entry for Events=["s3:ObjectCreated:*"] and Filter.Key.FilterRules prefix=raw/ and suffix=.csv, (a) PutBucketNotificationConfiguration is accepted once S3's destination validation passes — until then it is refused with Code InvalidArgument and a message containing the fixed text "Unable to validate the following destination configurations"; (b) GetBucketNotificationConfiguration echoes exactly that one entry, with the filter-rule names capitalised ("Prefix"/"Suffix") whatever case was sent; (c) a later PutObject under raw/ ending in .csv invokes the function, and the notification config change "usually takes about five minutes to take effect" (S3 User Guide), with events that fire before it arms dropped and never redelivered; (d) the filter rules are literal and case-SENSITIVE, so a key ending ".CSV" and a key outside the raw/ prefix must NOT be delivered; (e) after the function is deleted, lambda:GetPolicy answers ResourceNotFoundException with the generic message "The resource you requested does not exist." while GetFunction answers "Function not found: arn:aws:lambda:<region>:<account>:function:<name>" — the fixed text being "Function not found: " with the ARN taken from the request and the caller's region/account.
Emulator: the check ends with `Check timed out after 60.0s` and not one of those assertions is evaluated, so the emulator produces no invocation, no output object, no notification read-back and no refusal that can be compared. Hypothesis: a step of the solve trajectory does not settle promptly — CreateFunction retried until the freshly created role is assumable, GetFunction polled to State=='Active', or PutBucketNotificationConfiguration's destination validation — and the propagation probe loop that follows (which re-uploads a NEW key each round because a dropped pre-arming event is never redelivered) therefore never reaches its first positive observation.
Why: the single most common serverless pattern on S3 — object upload triggers a Lambda that writes a derived object — is unverifiable. A client cannot confirm that the notification arms at all, that its prefix/suffix filter is applied case-sensitively (so nothing outside raw/*.csv is converted), that the handler's output carries the right ContentType and cell values, or that the teardown leg removes the notification and that the deleted function's GetPolicy/GetFunction answer AWS's not-found wording.
Fix: the S3 bucket-notification producer and its Lambda dispatch in the s3 crate (EventBridge-independent LambdaFunctionConfigurations path, including the case-sensitive prefix/suffix filter evaluation and the destination-validation check against the function's resource policy), plus the Lambda function lifecycle the trajectory waits on (CreateFunction's role-assumable refusal and the State transition to Active behind GetFunction/GetFunctionConfiguration). Each must settle promptly enough that the first propagation round observes a delivery.
Traces: iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle.

## Evidence
Behavioral suite replayed against the emulator built from this checkout: 2979/3407 checks passed (87.4%); 351 mismatched, 77 errored. iam__lambda__s3 reports exactly one failure, this one, and it is marked neither ALREADY FILED nor OWNED.

Verbatim from the replay:
  [mismatch] iam__lambda__s3.e2e-csv-to-xlsx-pipeline-lifecycle
  Error: Check timed out after 60.0s
No assertion was evaluated, so no HTTP status, error code or message exists to compare.

Expected (AWS), from the check body:
  GetBucketNotificationConfiguration(Bucket=<bucket>) returns exactly one LambdaFunctionConfigurations entry with LambdaFunctionArn == the ARN CreateFunction returned, Events == ["s3:ObjectCreated:*"], and filter rules {prefix: "raw/", suffix: ".csv"};
  GetPolicy(FunctionName=<fn>) holds exactly one statement with Principal.Service == "s3.amazonaws.com", Action == "lambda:InvokeFunction" and a SourceArn condition equal to arn:aws:s3:::<bucket>;
  a fresh PutObject of raw/<token>-fresh<n>.csv yields a new object under the output prefix within the propagation budget, which is a real OPC package (zip entries include [Content_Types].xml, xl/workbook.xml, xl/worksheets/sheet1.xml), has ContentType application/vnd.openxmlformats-officedocument.spreadsheetml.sheet, and whose sheet cells equal the CSV rows read back at run time;
  the keys raw/<token>-CASE<n>.CSV and staging/<token>-outside<n>.csv must produce NO output (literal, case-sensitive filter);
  after teardown, GetBucketNotificationConfiguration carries no LambdaFunctionConfigurations, GetPolicy answers ResourceNotFoundException "The resource you requested does not exist." and GetFunction answers "Function not found: arn:aws:lambda:<region>:<account>:function:<name>".
Actual (emulator): none of it is reached; the run is killed at the cap. Bucket, function, role and token names are per-run values; the requirement is the delivery behaviour, the filter's case-sensitivity, and the fixed text of the two not-found messages with the ARN/name taken from the request.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay simparity-behavioral-aws-v1, re-running the check id in trace_ids.
2. Deploy the ETL bucket (CreateStack with an AWS::S3::Bucket plus an AWS::S3::BucketPolicy denying aws:SecureTransport false) and seed three CSV objects under raw/.
3. CreateRole trusted by lambda.amazonaws.com, AttachRolePolicy AWSLambdaBasicExecutionRole, PutRolePolicy allowing s3:GetObject and s3:PutObject on arn:aws:s3:::<bucket>/*.
4. CreateFunction(Runtime=python3.12, Handler=lambda_function.handler, Code.ZipFile=<in-process zip>, Environment OUTPUT_PREFIX=converted/), retrying while it is refused InvalidParameterValueException "The role defined for the function cannot be assumed by Lambda"; then poll GetFunction until Configuration.State == 'Active'. Time both — note whether either needs more than one probe.
5. AddPermission(StatementId=s3invoke, Action=lambda:InvokeFunction, Principal=s3.amazonaws.com, SourceArn=arn:aws:s3:::<bucket>).
6. PutBucketNotificationConfiguration with one LambdaFunctionConfigurations entry (Events ["s3:ObjectCreated:*"], FilterRules prefix=raw/ and suffix=.csv), retrying only the InvalidArgument "Unable to validate the following destination configurations" lag; then read it back with GetBucketNotificationConfiguration and compare.
7. PutObject a NEW key raw/<token>-fresh1.csv and poll the output prefix — a derived .xlsx must appear. Also PutObject raw/<token>-CASE1.CSV and staging/<token>-outside1.csv and confirm neither produces output.
8. Clear the notification, delete the outputs, DeleteFunction, DeleteRole, then call GetPolicy and GetFunction on the deleted function and compare code and message.
Against the emulator the run is killed at the 60 s per-check cap before step 7 resolves.
