Issue-Source: trace-sweep-divergence
Issue-Trace: resiliencehub-grouping-recommendation-task-refusals
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resiliencehub-grouping-recommendation-task-refusals resiliencehub-metrics-export-request-validation
Issue-Shape-Id: com.amazonaws.resiliencehub#AwsResilienceHub
Issue-Key: resiliencehub|StartResourceGroupingRecommendationTask|4xx->4xx|$.__type
Issue-Key: resiliencehub|DescribeApp|4xx->4xx|$.__type
Issue-Key: resiliencehub|DescribeMetricsExport|4xx->4xx|$.__type
Issue-Commit: 4267f6598fac7ac1fd3d582cbefbd58fc9998cad

# resiliencehub restJson1 error responses omit the __type discriminator

> _Note: this issue was identified against the code base at commit `4267f6598fac7ac1fd3d582cbefbd58fc9998cad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartResourceGroupingRecommendationTask

## Description
Shared fault, 3 causes: every modeled-exception response this service serves carries only the exception's `message` in its JSON body and NO `__type` member, so a client cannot read the error code out of the body. The HTTP status and the message text match the recording in all three causes — the ONLY diverging key is `$.__type`, which is absent from the emulator's body. All three causes are the same serializer defect reached through three different operations; fixing the serializer should close all three, but each must be re-replayed.

Cause 1 of 3: StartResourceGroupingRecommendationTask, refused for an app that does not exist.
  AWS: Smithy (AwsResilienceHub, protocol restJson1, version 2020-04-30): StartResourceGroupingRecommendationTask models error ResourceNotFoundException with @httpError 404 ("This exception occurs when the specified resource could not be found."). Under restJson1 the error body carries the error code in a `__type` member naming the modeled exception shape (the recorded response body has `$.__type`; the emulator's does not). Requirement: HTTP 404, error code ResourceNotFoundException, and the body's `__type` naming that shape. The message is the service's not-found wording, whose variable part is the `appArn` taken from the request — that part already matches.
  Emulator: answers HTTP 404 with a body that has the right message but no `__type` member at all ($.__type: missing, expected '<shaped-not-asserted>', got None).
  Why: a client that discriminates restJson1 errors from the response body (the documented fallback when the error code is not read from a header, and what every recorded AWS response here supplies) sees an error with no code. It cannot tell ResourceNotFoundException from ValidationException, ConflictException or ThrottlingException, so retry/not-found branches never fire and the failure surfaces as an unknown/generic error.
  Fix: the restJson1 error serializer on the path that renders a modeled exception for this service — the component that writes the error body must emit the `__type` member naming the exception shape alongside `message`. Not the three operation handlers: each already selects the correct exception and message.
  Traces: resiliencehub-grouping-recommendation-task-refusals#task#2.

Cause 2 of 3: DescribeApp, refused for an app that does not exist (teardown read after the app is gone).
  AWS: Smithy: DescribeApp models ResourceNotFoundException with @httpError 404. Requirement: HTTP 404, code ResourceNotFoundException, body `__type` naming that shape; message is the service's not-found wording with the request's `appArn` as its variable part.
  Emulator: HTTP 404 with the message but no `__type` ($.__type: missing, got None).
  Why: same as cause 1 — a teardown/poll loop that waits for a deleted application by matching the error code sees no code and cannot distinguish "gone" from "invalid request".
  Fix: same restJson1 error serializer.
  Traces: resiliencehub-grouping-recommendation-task-refusals#teardown#10.

Cause 3 of 3: DescribeMetricsExport, refused for a metricsExportId that does not exist.
  AWS: Smithy: DescribeMetricsExport (input metricsExportId, String255 @length 1..255, required) models ResourceNotFoundException with @httpError 404. Requirement: HTTP 404, code ResourceNotFoundException, body `__type` naming that shape; message is the service's not-found wording with the requested `metricsExportId` as its variable part.
  Emulator: HTTP 404 with the message but no `__type` ($.__type: missing, got None).
  Why: same as cause 1, on the metrics-export read path.
  Fix: same restJson1 error serializer.
  Traces: resiliencehub-metrics-export-request-validation#task#3.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200):
- resiliencehub|StartResourceGroupingRecommendationTask|status=404->404, fixture resiliencehub-grouping-recommendation-task-refusals step task#2: "$.__type: missing (expected '<shaped-not-asserted>', got None)" — verdict mismatch.
- resiliencehub|DescribeApp|status=404->404, fixture resiliencehub-grouping-recommendation-task-refusals step teardown#10: "$.__type: missing (expected '<shaped-not-asserted>', got None)" — verdict mismatch.
- resiliencehub|DescribeMetricsExport|status=404->404, fixture resiliencehub-metrics-export-request-validation step task#3: "$.__type: missing (expected '<shaped-not-asserted>', got None)" — verdict mismatch.
Expected (AWS, recorded): HTTP 404 with a JSON error body containing BOTH the exception's `message` and a `__type` member naming the modeled exception shape (ResourceNotFoundException). Actual (emulator): HTTP 404, message present and matching, `__type` absent. No other key diverges in any of the three steps, and no step is blocked by an unimplemented operation (stub_path empty) or owned by an existing issue (owned_by empty).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the resiliencehub wire fixtures.
2. resiliencehub-grouping-recommendation-task-refusals, step task#2: POST /start-resource-grouping-recommendation-task with an appArn that was never created (pattern-valid ARN). Observe HTTP 404 and inspect the JSON body: it carries `message` but no `__type`.
3. Same fixture, step teardown#10: POST /describe-app for an application that no longer exists. Observe HTTP 404 with no `__type` in the body.
4. resiliencehub-metrics-export-request-validation, step task#3: POST /describe-metrics-export with an unknown metricsExportId. Observe HTTP 404 with no `__type` in the body.
5. Compare against the recorded AWS responses, whose error bodies all carry `__type`.
