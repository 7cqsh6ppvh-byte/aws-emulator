Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative
Issue-Key: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative|run#13|Timeout|time.sleep(5)
Issue-Key: apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative|run#14|Timeout|time.sleep(5)
Issue-Commit: b085cd2373fa1af30d279937f42274107f3c8d6d

# apigateway__cloudfront__s3: the S3 ObjectCreated → EventBridge → Lambda → CreateInvalidation pipeline is inert, so both negative-delivery checks and their positive controls never observe an invalidation

> _Note: this issue was identified against the code base at commit `b085cd2373fa1af30d279937f42274107f3c8d6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateInvalidation

## Description
This issue carries 1 net-new root cause in the apigateway__cloudfront__s3 behavioral service. Neither failing check was marked ALREADY FILED or OWNED by the replay report. Open issues that look adjacent but do NOT carry these checks' current replay keys: 20261101T214154Z-apigateway-cloudfront-s3-three-more-edge-eventing-root.md (it names this same pipeline as its Cause 3, but the replay keys it stored for these two checks no longer match where they now fail, so the report did not mark them owned), 20261029T175823Z-apigateway-cloudfront-s3-29-more-cloudfront-api-gateway.md, 20261125T174119Z-apigateway-cloudfront-s3-the-distribution-domainname-published-for.md — named only so a fixer can see the family; they do not cover these checks.

=== Cause 1 of 1: an S3 Object Created event is never delivered through an EventBridge rule to a Lambda target, so no CloudFront invalidation is ever created ===
AWS: a bucket whose NotificationConfiguration carries EventBridgeConfiguration emits an event with source "aws.s3", detail-type "Object Created", envelope resources = ["arn:aws:s3:::<bucket>"] and detail.object.key = the written key (recorded behavior only for the event envelope — the emission is not described by a Smithy model). An ENABLED rule whose EventPattern matches that envelope, whose Lambda target carries a resource-based grant (lambda:AddPermission, Action lambda:InvokeFunction, Principal events.amazonaws.com, SourceArn = the rule ARN), invokes the function. The function's CreateInvalidation call (Smithy: CreateInvalidation, POST /2020-05-31/distribution/{DistributionId}/invalidation, success HTTP 201, output Invalidation; modelled errors AccessDenied 403, BatchTooLarge 413, InconsistentQuantities 400, InvalidArgument 400, MissingBody 400, NoSuchDistribution 404, TooManyInvalidationsInProgress 400) then makes ListInvalidations (GET /2020-05-31/distribution/{DistributionId}/invalidation, 200) and GetInvalidation (GET .../invalidation/{Id}, 200) return an entry whose InvalidationBatch.Paths.Items contains "/<key>" and whose Status is "InProgress" or "Completed". The fixed text is the strings "aws.s3", "Object Created" and the Status enum values; the variable parts (bucket name, object key, distribution id, rule ARN, function ARN) come from the request and from state.
Emulator: no invalidation ever appears for any key written to the bucket. In both checks the deliberately-broken leg (target without the events.amazonaws.com grant; rule pattern scoped to a different bucket ARN) produces no invalidation — which is the right outcome but for the wrong reason, because nothing is ever delivered — and the run is cut off at the suite's 60 s per-check cap ("Error: Check timed out after 60.0s") before the positive control can be observed. The positive control is the leg that must produce the effect: after AddPermission grants Principal events.amazonaws.com on the same rule ARN (resp. after PutRule corrects the pattern's resources to arn:aws:s3:::<bucket>), a PutObject of a new key must yield an invalidation for "/<new key>". No invalidation is listed for that key either, so the delivery path is inert on both legs.
Why: a client wiring CloudFront cache invalidation off S3 uploads gets no invalidation at all, and — worse — a misconfigured wiring (missing invoke permission, pattern scoped to the wrong bucket ARN) is indistinguishable from a correct one. The emulator silently validates broken infrastructure: the permission boundary and the pattern-scoping these negative checks exist to prove cannot be told apart from an always-inert pipeline.
Fix: S3's EventBridge notification emission for Object Created (the PutObject path / bucket notification state), plus the EventBridge rule-target delivery path for Lambda targets and its evaluation of the target function's resource-based policy, so the invoked function's CreateInvalidation lands in the distribution's invalidation state and is visible through ListInvalidations/GetInvalidation.
Traces: apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative, apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative

## Evidence
Suite: simparity-behavioral-aws-v1, service apigateway__cloudfront__s3 — 56/61 passed (92%), 5 failed; 3 of those are OWNED by open issues, these 2 are not marked owned or already filed.

[mismatch] apigateway__cloudfront__s3.s3-eventbridge-missing-rule-target-permission-negative
  Expected: with the Lambda target lacking the events.amazonaws.com invoke grant, PutObject of key "no-permission/object.txt" produces NO invalidation; then after lam.add_permission(StatementId=..., Action="lambda:InvokeFunction", Principal="events.amazonaws.com", SourceArn=<rule arn>), PutObject of "with-permission/object.txt" produces an invalidation whose InvalidationBatch.Paths.Items contains "/with-permission/object.txt".
  Actual: no invalidation is listed for any key on either leg; the check never reaches its positive control and ends "Error: Check timed out after 60.0s".

[mismatch] apigateway__cloudfront__s3.s3-eventbridge-wrong-bucket-arn-pattern-negative
  Expected: with the rule's EventPattern resources scoped to arn:aws:s3:::<decoy-bucket>, PutObject of "wrong-arn/object.txt" produces NO invalidation; then after PutRule corrects resources to arn:aws:s3:::<real-bucket>, PutObject of "correct-arn/object.txt" produces an invalidation whose Status is "InProgress" or "Completed" and whose InvalidationBatch.Paths.Items contains "/correct-arn/object.txt".
  Actual: no invalidation is listed for any key; the corrected-pattern positive control is never observed and the check ends "Error: Check timed out after 60.0s".

Both checks are negative-delivery checks with a positive control, so the inert pipeline makes the negative leg pass vacuously and the positive leg unobservable — the suite cannot distinguish a correctly-enforced permission boundary / pattern scope from no delivery at all.

## Steps to Reproduce
1. CreateBucket, then PutBucketNotificationConfiguration with NotificationConfiguration {"EventBridgeConfiguration": {}}.
2. CreateDistribution with a single S3OriginConfig origin whose DomainName is <bucket>.s3.<region>.amazonaws.com.
3. Create an IAM role trusted by lambda.amazonaws.com with a policy allowing cloudfront:CreateInvalidation on the distribution ARN; create a Lambda function that calls CreateInvalidation(DistributionId=<id>, InvalidationBatch={Paths:{Quantity:1, Items:["/"+detail.object.key]}, CallerReference:<unique>}).
4. PutRule(Name=<rule>, State="ENABLED", EventPattern={"source":["aws.s3"],"detail-type":["Object Created"],"resources":["arn:aws:s3:::<bucket>"]}) and PutTargets with the function ARN.
5. Negative leg A: do NOT call AddPermission for Principal events.amazonaws.com. PutObject a key and poll ListInvalidations/GetInvalidation — expect no entry. Then AddPermission(Action="lambda:InvokeFunction", Principal="events.amazonaws.com", SourceArn=<rule arn>), PutObject a NEW key, and poll again — expect an entry whose InvalidationBatch.Paths.Items contains "/<new key>".
6. Negative leg B: with the grant in place, PutRule the same rule with resources scoped to a DIFFERENT bucket ARN, PutObject a key — expect no entry; then PutRule back to arn:aws:s3:::<bucket>, PutObject a NEW key, and poll — expect an entry with Status "InProgress" or "Completed" containing "/<new key>".
7. Observe that in the emulator step 5's and step 6's positive controls never produce an invalidation, so neither check reaches a verdict.
