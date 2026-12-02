Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__stepfunctions.get-activity-task-on-deleted-activity-rejected-and-trail-records-its-error-code cloudtrail__stepfunctions.trail-activity-selector-records-get-activity-task-only-for-the-selected-activity
Issue-Key: cloudtrail|PutEventSelectors|InvalidEventSelectorsException
Issue-Commit: a7be0fc2a70d69ef9175bd91b93b87eae632cecb

# cloudtrail__stepfunctions: PutEventSelectors rejects the resources.type value AWS::StepFunctions::Activity with InvalidEventSelectorsException, so no Step Functions activity data-event trail can be configured (1 cause)

> _Note: this issue was identified against the code base at commit `a7be0fc2a70d69ef9175bd91b93b87eae632cecb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEventSelectors

## Description
Cause 1 of 1: CloudTrail's PutEventSelectors refuses an advanced event selector whose `resources.type` field names the Step Functions activity resource type, so a trail that logs Step Functions activity data events cannot be created at all. Failing checks: cloudtrail__stepfunctions.get-activity-task-on-deleted-activity-rejected-and-trail-records-its-error-code, cloudtrail__stepfunctions.trail-activity-selector-records-get-activity-task-only-for-the-selected-activity.

AWS: PutEventSelectors accepts an AdvancedEventSelectors list of AdvancedEventSelector, each with FieldSelectors of AdvancedFieldSelector (Smithy: PutEventSelectors input members TrailName (required), EventSelectors, AdvancedEventSelectors; modeled error InvalidEventSelectorsException, errorKind client, httpError 400, awsQueryError code InvalidEventSelectors). The Smithy model does not enumerate the permitted `resources.type` values — AdvancedFieldSelector.Field's documentation only points at the AdvancedFieldSelector API reference — so the set of valid values is a service-side rule, not a modeled constraint. AWS documents AWS::StepFunctions::Activity as one of the data-event resource types that may be selected via `resources.type`, and in the recordings PutEventSelectors ACCEPTS that selector: the call returns 200, echoes the submitted AdvancedEventSelectors, GetEventSelectors reads them back, and StartLogging then reports IsLogging true. InvalidEventSelectorsException is reserved by AWS for a selector that is actually malformed (an unknown Field, an unsupported resource type, a field combination the service does not allow) — not for this one.

Emulator: the same PutEventSelectors call is refused. The emulator answers HTTP 400 with error code `InvalidEventSelectorsException` and message `The resources.type field value is not valid.` — the whole message is fixed text with no variable part, and in particular it does not name which value was rejected. The refusal happens on the first PutEventSelectors of the check, against a trail the emulator had just created and whose S3 bucket policy it had already accepted, with a selector of exactly three field selectors: {Field: eventCategory, Equals: ["Data"]}, {Field: resources.type, Equals: ["AWS::StepFunctions::Activity"]}, {Field: resources.ARN, Equals: [<activity ARNs>]}. The emulator's accepted-value set for `resources.type` therefore omits the Step Functions activity type; selectors naming AWS::Events::EventBus and AWS::S3::Object are accepted in other checks in the same run, so the rejection is specific to this value and not to the advanced-selector path as a whole.

Why: a client that configures Step Functions activity data-event logging — the documented way to audit GetActivityTask / SendTaskSuccess / SendTaskFailure against a named activity — gets a hard 400 at setup time. The trail is never configured and never starts logging that category, so every downstream behavior depending on it is unreachable: the caller cannot audit activity data-plane calls, cannot scope auditing to a chosen activity ARN, and cannot observe a refused GetActivityTask with its error code. Because the failure is a client-error code, a well-written client will treat its own selector as malformed and will not retry, so this surfaces as an apparently invalid request rather than as missing emulator coverage.

Fix: the PutEventSelectors handler's advanced-event-selector validation in the cloudtrail service — specifically the allowlist of permitted `resources.type` values consulted when validating an AdvancedFieldSelector whose Field is `resources.type`. It must admit the Step Functions activity resource type (and should be reviewed against the full documented data-event resource-type list rather than extended one value at a time), and the InvalidEventSelectorsException it raises for a genuinely unsupported value should remain the 400/InvalidEventSelectorsException shape it already uses.

Traces: cloudtrail__stepfunctions.get-activity-task-on-deleted-activity-rejected-and-trail-records-its-error-code and cloudtrail__stepfunctions.trail-activity-selector-records-get-activity-task-only-for-the-selected-activity both die at their first ct.put_event_selectors(...) call, before any Step Functions call is made, so neither check says anything yet about activity auditing itself.

## Evidence
Expected (AWS / recording): PutEventSelectors with AdvancedEventSelectors=[{Name: <selector name>, FieldSelectors: [{Field: "eventCategory", Equals: ["Data"]}, {Field: "resources.type", Equals: ["AWS::StepFunctions::Activity"]}, {Field: "resources.ARN", Equals: [<activity ARNs>]}]}] returns HTTP 200 carrying TrailARN plus the submitted AdvancedEventSelectors echoed back; GetEventSelectors then returns the same selectors and StartLogging/GetTrailStatus report IsLogging true.

Actual (emulator): HTTP 400, error code InvalidEventSelectorsException, message "The resources.type field value is not valid." raised by botocore as:
  botocore.errorfactory.InvalidEventSelectorsException: An error occurred (InvalidEventSelectorsException) when calling the PutEventSelectors operation: The resources.type field value is not valid.
Identical refusal in both checks. Message anatomy: the entire sentence is AWS's fixed text for the unsupported-resource-type class; it carries no value from the request, so the only diverging part is that the emulator emits it at all for a supported value. The rejected value itself, "AWS::StepFunctions::Activity", comes from the request's resources.type Equals list, and the activity ARNs are per-run values that are not part of the requirement.

Supporting contrast from the same suite run: advanced selectors naming resources.type "AWS::Events::EventBus" (cloudtrail__events__s3) and "AWS::S3::Object" (cloudtrail__s3) are accepted by the same handler and read back by GetEventSelectors, so the advanced-selector code path works and only this resource-type value is missing from the accepted set.

## Steps to Reproduce
1. Create an S3 bucket and attach the CloudTrail service bucket policy to it.
2. CreateTrail with S3BucketName set to that bucket, IsMultiRegionTrail=false (retry on InsufficientS3BucketPolicyException until the policy is visible).
3. Create a Step Functions activity (CreateActivity) and note its ARN.
4. Call PutEventSelectors on the trail with AdvancedEventSelectors=[{"Name": "one-activity", "FieldSelectors": [{"Field": "eventCategory", "Equals": ["Data"]}, {"Field": "resources.type", "Equals": ["AWS::StepFunctions::Activity"]}, {"Field": "resources.ARN", "Equals": [<activity ARN>]}]}].
5. Observe HTTP 400 InvalidEventSelectorsException "The resources.type field value is not valid." instead of a 200 echoing the selector.
6. For contrast, repeat step 4 with resources.type "AWS::S3::Object" or "AWS::Events::EventBus" and observe that the call is accepted — only the Step Functions activity value is refused.
