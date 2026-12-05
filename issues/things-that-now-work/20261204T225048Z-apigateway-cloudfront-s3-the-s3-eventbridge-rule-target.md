Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative
Issue-Key: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative|run#13|Timeout|time.sleep(5)
Issue-Key: apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative|run#14|Timeout|time.sleep(5)
Issue-Commit: bd393192fcbc5a6861d7886e27b8de76cf9a2b9c

# apigateway__cloudfront__s3: the S3-EventBridge rule-target permission-boundary scenarios never reach a verdict — both checks are killed at the per-check cap with no graded assertion

> _Note: this issue was identified against the code base at commit `bd393192fcbc5a6861d7886e27b8de76cf9a2b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketNotificationConfiguration

## Description
One root cause, grounded in two failing checks the replay reported neither ALREADY FILED nor OWNED by an open issue.

Why this is not already covered: open issue 20261029T175823Z-apigateway-cloudfront-s3-29-more-cloudfront-api-gateway.md owns two other apigateway__cloudfront__s3 failures (cloudfront-apigw-viewer-request-header-passthrough and cloudfront-s3-origin-mismatched-bucket-region-negative) but carries neither of these two replay keys, so they would be closed unrun.

Cause 1 of 1: the S3-EventBridge-to-Lambda permission-boundary scenarios produce no observation at all — neither the negative leg (the Lambda target is NOT invoked, so no CloudFront invalidation appears, while the target carries no events.amazonaws.com invoke grant / while the rule's event pattern names the wrong bucket ARN) nor the positive control that follows it (granting the missing permission / fixing the pattern makes the identical wiring deliver) is ever evaluated.
AWS: recorded behavior — the event-pattern and resource-policy semantics are not expressible in the Smithy models of the services involved. With PutBucketNotificationConfiguration(NotificationConfiguration={"EventBridgeConfiguration": {}}) on a bucket, a PutObject raises an `aws.s3` / `Object Created` event whose detail carries bucket.name and object.key. An EventBridge rule whose pattern matches that event and whose target is a Lambda function invokes the function ONLY if the function's resource policy carries a lambda:InvokeFunction grant to Principal events.amazonaws.com with SourceArn set to that rule's ARN; without the grant the target is never invoked and the downstream effect (here CreateInvalidation on the CloudFront distribution, observable through ListInvalidations/GetInvalidation) never appears. Adding the grant with AddPermission, on the same rule and the same wiring, makes the next PutObject deliver and the invalidation appear with the object key as its path. A rule whose pattern names a bucket ARN other than the source bucket's matches nothing, so the same absence holds and correcting the pattern restores delivery.
Emulator: both checks end with `Check timed out after 60.0s` and no assertion is ever evaluated, so the emulator produces no status, no invocation and no invalidation that could be compared — the permission boundary is neither honoured nor violated observably. Hypothesis: the provisioning the two checks share (CreateDistribution, CreateBucket + PutBucketTagging + PutBucketNotificationConfiguration, CreateRole/AttachRolePolicy/PutRolePolicy, CreateFunction retried until the role is assumable then polled to State == 'Active', PutRule, PutTargets) consumes enough of the cap that the deliberate 60 s absence window that follows it cannot run; an unimplemented or non-converging step in that chain (most likely the Lambda function reaching 'Active', or the S3 EventBridge configuration being accepted) is what spends it.
Why: the whole S3 -> EventBridge -> Lambda delivery path and its permission boundary are unobservable for these scenarios. A client cannot confirm that an EventBridge target without an events.amazonaws.com grant is genuinely NOT invoked (the security-relevant negative), nor that adding the grant makes the identical wiring deliver — so an emulator-backed test of this very common S3-event fan-out pattern can neither pass nor fail meaningfully.
Fix: the S3 EventBridge notification producer and the EventBridge-to-Lambda target delivery path (the bucket's EventBridgeConfiguration handling in the s3 crate, the rule/target dispatch in the eventbridge crate, and the Lambda resource-policy check it must consult), together with whichever step of the shared provisioning chain above does not settle promptly — the negative leg must deliver nothing and the positive leg must invoke the target, each inside the per-check budget.
Traces: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative, apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative.

## Evidence
Behavioral suite replayed against the emulator built from this checkout: 2939/3407 checks passed (86.3%); 389 mismatched, 79 errored. apigateway__cloudfront__s3 scored 57/61 with 4 failures; two are OWNED, leaving these two.

Both report exactly:
  [mismatch] apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative
  Error: Check timed out after 60.0s
  [mismatch] apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative
  Error: Check timed out after 60.0s
with no assertion evaluated in either.

Expected (AWS), from the check bodies:
  negative leg — after PutTargets wires the Lambda function to the rule WITHOUT AddPermission(Principal=events.amazonaws.com, SourceArn=<rule arn>, Action=lambda:InvokeFunction), PutObject(Bucket=<bucket>, Key="no-permission/object.txt") must produce NO CloudFront invalidation whose InvalidationBatch.Paths.Items contains "/no-permission/object.txt" for the whole absence window;
  positive control — after AddPermission with exactly those arguments, PutObject(Key="with-permission/object.txt") must, within the delivery window, yield an invalidation on the same distribution whose Paths.Items contains "/with-permission/object.txt".
Actual (emulator): neither leg is reached; the run is killed at the cap, so no invocation, no invalidation and no refusal exist to compare. Bucket, function, role, rule and distribution names and ids are per-run values; the requirement is the delivery/non-delivery behaviour.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay simparity-behavioral-aws-v1, re-running the two check ids in trace_ids.
2. CreateDistribution with an S3 origin named by domain string; CreateBucket, PutBucketTagging, PutBucketNotificationConfiguration(NotificationConfiguration={"EventBridgeConfiguration": {}}).
3. CreateRole trusted by lambda.amazonaws.com, attach AWSLambdaBasicExecutionRole and an inline policy allowing cloudfront:CreateInvalidation on the distribution ARN; CreateFunction(Runtime=python3.12) whose handler calls CreateInvalidation for the event's detail.object.key, then poll GetFunctionConfiguration until State == 'Active' — time each of these steps and note which does not settle at once.
4. PutRule with EventPattern {"source":["aws.s3"],"detail-type":["Object Created"],"detail":{"bucket":{"name":[<bucket>]}}} and PutTargets naming the function, with NO AddPermission.
5. PutObject(Key="no-permission/object.txt"); poll ListInvalidations/GetInvalidation on the distribution for the absence window — no invalidation for "/no-permission/object.txt" may appear.
6. AddPermission(FunctionName=<fn>, StatementId=AllowEventBridgeInvoke, Action=lambda:InvokeFunction, Principal=events.amazonaws.com, SourceArn=<rule arn>); PutObject(Key="with-permission/object.txt") and poll again — an invalidation whose Paths.Items contains "/with-permission/object.txt" must appear.
7. Repeat with the rule's pattern naming a different bucket's ARN for the second check: the same absence must hold, and correcting the pattern must restore delivery.
Against the emulator the run is killed at the 60 s per-check cap before step 5 completes.
