Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative
Issue-Key: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative|run#13|Timeout|time.sleep(5)
Issue-Key: apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative|run#14|Timeout|time.sleep(5)
Issue-Commit: 60ff3ed686c4cd15ff77d9b3870b2ce41971ffb9

# apigateway__cloudfront__s3: the S3 ObjectCreated → EventBridge → Lambda → CreateInvalidation chain still never converges, so both rule-target permission-boundary checks are killed at the per-check cap with no graded assertion

> _Note: this issue was identified against the code base at commit `60ff3ed686c4cd15ff77d9b3870b2ce41971ffb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One root cause, grounded in two failing checks that the replay reported neither ALREADY FILED nor OWNED by an open issue.

Why this is not already covered: open issue 20261029T175823Z-apigateway-cloudfront-s3-29-more-cloudfront-api-gateway.md owns the other two apigateway__cloudfront__s3 failures in this replay (cloudfront-apigw-viewer-request-header-passthrough, cloudfront-s3-origin-mismatched-bucket-region-negative) but carries neither of these two replay keys, so they would be closed unrun. Resolved issues 20261127T025125Z-apigateway-cloudfront-s3-the-s3-object-created-eventbridge.md, 20261129T120120Z-apigateway-cloudfront-s3-the-s3-objectcreated-eventbridge-lambda.md and 20261204T225048Z-apigateway-cloudfront-s3-the-s3-eventbridge-rule-target.md each carried exactly these two check ids and claimed the pipeline had been made to deliver; all three are now status fixed, so they no longer own these checks, and the replay shows both ending identically. This is a convergence failure (no response and no assertion at all), not a refusal of a call the recording served, so it is reported as the live defect it is rather than as a reopened refusal.

Cause 1 of 1: the S3-EventBridge-to-Lambda permission-boundary scenarios produce no observation at all — neither the negative leg (the Lambda target is NOT invoked, so no CloudFront invalidation appears, while the target carries no events.amazonaws.com invoke grant, or while the rule's event pattern names a different bucket's ARN) nor the positive control that follows it (granting the missing permission / correcting the pattern makes the identical wiring deliver) is ever evaluated.
AWS: recorded behavior only — the event-pattern and resource-policy semantics are not expressible in the Smithy models of the services involved. With PutBucketNotificationConfiguration(NotificationConfiguration={"EventBridgeConfiguration": {}}) set on a bucket, a PutObject raises an `aws.s3` / `Object Created` event on the default bus whose detail carries bucket.name and object.key and whose `resources` holds the bucket ARN. An EventBridge rule whose pattern matches that event and whose target is a Lambda function invokes the function ONLY if the function's resource policy carries a lambda:InvokeFunction grant to Principal events.amazonaws.com with SourceArn equal to that rule's ARN; without the grant the target is never invoked and the downstream effect (here cloudfront:CreateInvalidation, observable through ListInvalidations/GetInvalidation) never appears. AddPermission with exactly those arguments, on the same rule and the same wiring, makes the next PutObject deliver, and the invalidation appears with "/" + the object key in InvalidationBatch.Paths.Items. A rule whose pattern's `resources` names a bucket ARN other than the source bucket's matches nothing, so the same absence holds, and correcting the ARN restores delivery. Each of the setup calls the chain needs (CreateDistribution, CreateBucket/PutBucketTagging/PutBucketNotificationConfiguration, CreateRole/AttachRolePolicy/PutRolePolicy, CreateFunction then GetFunctionConfiguration State=='Active', PutRule, PutTargets) settles promptly in the recording.
Emulator: both checks end with `Check timed out after 60.0s` and not one assertion is evaluated, so the emulator produces no invocation, no invalidation and no refusal that can be compared — the permission boundary is neither honoured nor violated observably. Hypothesis: a step of the shared provisioning chain above does not settle at once (most likely the function reaching State=='Active', or the bucket's EventBridgeConfiguration being accepted), so the deliberate absence window that follows it never runs to completion inside the per-check budget.
Why: the whole S3 → EventBridge → Lambda delivery path and its permission boundary are unobservable for these scenarios. A client cannot confirm the security-relevant negative (an EventBridge target with no events.amazonaws.com grant is genuinely NOT invoked), nor that adding the grant makes the identical wiring deliver, so an emulator-backed test of this very common S3 event fan-out pattern can neither pass nor fail meaningfully.
Fix: the S3 EventBridge notification producer and the EventBridge-to-Lambda target dispatch — the bucket's EventBridgeConfiguration handling in the s3 crate, the rule/target delivery path in the eventbridge crate, and the Lambda resource-policy check it must consult — together with whichever step of the shared provisioning chain does not settle promptly (Lambda CreateFunction/GetFunctionConfiguration state transition, and CloudFront CreateDistribution/CreateInvalidation state). The negative leg must deliver nothing and the positive leg must invoke the target, each inside the per-check budget.
Traces: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative, apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative.

## Evidence
Behavioral suite replayed against the emulator built from this checkout: 2979/3407 checks passed (87.4%); 351 mismatched, 77 errored. apigateway__cloudfront__s3 scored 57/61 with 4 failures; two are OWNED by 20261029T175823Z-apigateway-cloudfront-s3-29-more-cloudfront-api-gateway.md, leaving these two.

Both report exactly:
  [mismatch] apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative
  Error: Check timed out after 60.0s
  [mismatch] apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative
  Error: Check timed out after 60.0s
with no assertion evaluated in either, so no HTTP status, error code or message exists for either leg.

Expected (AWS), from the check bodies:
  negative leg — after PutTargets wires the Lambda function to the rule WITHOUT AddPermission(Principal=events.amazonaws.com, SourceArn=<rule arn>, Action=lambda:InvokeFunction), PutObject(Bucket=<bucket>, Key="no-permission/object.txt") must produce NO invalidation on the distribution whose InvalidationBatch.Paths.Items contains "/no-permission/object.txt" for the whole absence window;
  positive control — after AddPermission with exactly those arguments, PutObject(Key="with-permission/object.txt") must yield an invalidation on the same distribution whose Paths.Items contains "/with-permission/object.txt" and whose Status is InProgress or Completed;
  second check — a rule whose pattern is {"source":["aws.s3"],"detail-type":["Object Created"],"resources":["arn:aws:s3:::<a different bucket>"]} must match nothing, and re-PutRule with the real bucket's ARN must restore delivery.
Actual (emulator): neither leg is reached; the run is killed at the cap. Bucket, function, role, rule and distribution names and ids are per-run values and are not part of the requirement; the requirement is the delivery / non-delivery behaviour and the invalidation path derived from the request's object key.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay simparity-behavioral-aws-v1, re-running the two check ids in trace_ids.
2. CreateDistribution with an S3 origin named by domain string; CreateBucket, PutBucketTagging, PutBucketNotificationConfiguration(NotificationConfiguration={"EventBridgeConfiguration": {}}).
3. CreateRole trusted by lambda.amazonaws.com, attach AWSLambdaBasicExecutionRole and an inline policy allowing cloudfront:CreateInvalidation on the distribution ARN; CreateFunction(Runtime=python3.12) whose handler calls CreateInvalidation for the event's detail.object.key, then poll GetFunctionConfiguration until State == 'Active'. Time each of these steps and note which does not settle at once.
4. PutRule with EventPattern {"source":["aws.s3"],"detail-type":["Object Created"],"detail":{"bucket":{"name":[<bucket>]}}} and PutTargets naming the function, with NO AddPermission.
5. PutObject(Key="no-permission/object.txt"); poll ListInvalidations/GetInvalidation on the distribution for the absence window — no invalidation for "/no-permission/object.txt" may appear.
6. AddPermission(FunctionName=<fn>, StatementId=AllowEventBridgeInvoke, Action=lambda:InvokeFunction, Principal=events.amazonaws.com, SourceArn=<rule arn>); PutObject(Key="with-permission/object.txt") and poll again — an invalidation whose Paths.Items contains "/with-permission/object.txt" must appear.
7. Repeat with the rule's pattern naming a different bucket's ARN in `resources`: the same absence must hold, and correcting the ARN with PutRule must restore delivery.
Against the emulator the run is killed at the 60 s per-check cap before step 5 completes.
