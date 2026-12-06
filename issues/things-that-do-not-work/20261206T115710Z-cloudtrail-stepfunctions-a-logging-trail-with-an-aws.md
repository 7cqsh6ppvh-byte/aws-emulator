Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__stepfunctions.get-activity-task-on-deleted-activity-rejected-and-trail-records-its-error-code cloudtrail__stepfunctions.trail-activity-selector-records-get-activity-task-only-for-the-selected-activity
Issue-Key: cloudtrail__stepfunctions.get-activity-task-on-deleted-activity-rejected-and-trail-records-its-error-code|run#47|AssertionError|raise AssertionError(
Issue-Key: cloudtrail__stepfunctions.trail-activity-selector-records-get-activity-task-only-for-the-selected-activity|_claim_task#41|Timeout|raise AssertionError(f"GetActivityTask returned no task three times for {activity_arn!r}")
Issue-Commit: 28372637157b84b903939e87d270fb19088b625e

# cloudtrail__stepfunctions: a logging trail with an AWS::StepFunctions::Activity advanced selector delivers no log file, so GetActivityTask data events (served and refused) never reach the trail's bucket (1 cause)

> _Note: this issue was identified against the code base at commit `28372637157b84b903939e87d270fb19088b625e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEventSelectors

## Description
Cause 1 of 1: a trail created on an S3 bucket, configured with an advanced event selector for Step Functions activity data events, and switched on with StartLogging reports IsLogging=true but never writes any CloudTrail log file to the bucket, so no GetActivityTask data event — neither the served call on a live activity nor the refused call on a deleted one — is ever delivered. Failing checks: cloudtrail__stepfunctions.get-activity-task-on-deleted-activity-rejected-and-trail-records-its-error-code, cloudtrail__stepfunctions.trail-activity-selector-records-get-activity-task-only-for-the-selected-activity.

AWS: Smithy (CloudTrail 2013-11-01) models PutEventSelectors with AdvancedEventSelectors/AdvancedFieldSelector, whose Field member is documented as "A field in a CloudTrail event record on which to filter events to be logged" (members Equals/StartsWith/EndsWith/NotStartsWith/NotEndsWith); a selector of eventCategory=Data, resources.type=AWS::StepFunctions::Activity, resources.ARN=<activityArn> selects Step Functions activity data events. Per https://docs.aws.amazon.com/step-functions/latest/dg/procedure-cloud-trail.html, GetActivityTask on an activity named by such a selector is recorded as a data event with eventSource states.amazonaws.com, eventCategory Data, managementEvent false, readOnly false, requestParameters.activityArn/workerName, responseElements.taskToken for a served call, and resources listing the activity as AWS::StepFunctions::Activity; a refused call carries errorCode/errorMessage equal to what the caller received (here ActivityDoesNotExist with the message "Activity Does Not Exist: '<activityArn asked for>'" — the lead-in "Activity Does Not Exist: '" is fixed text and the quoted ARN is the value from the request). After StartLogging, the trail writes gzip-compressed log files under <S3KeyPrefix>/AWSLogs/<accountId>/... and GetTrailStatus reports no LatestDeliveryError.

Emulator: GetActivityTask itself behaves (the refusal check's assertion on code ActivityDoesNotExist and its message passed), but the trail delivers nothing. The first check polls the bucket prefix and fails with: "the trail did not deliver both GetActivityTask data events in 1s: refused seen=False, served seen=False, after 1 round(s); LatestDeliveryError=None" — zero matching records, and GetTrailStatus reports no delivery error to explain the absence. The second check, which polls for the first GetActivityTask data event of the selected activity before it can assert record contents and the exclusion of the unselected activity, never gets a record and runs to the harness cap. So the selector is accepted and IsLogging is true, yet no log object is ever produced.

Why: a client that audits Step Functions activity usage through a trail sees an empty bucket. Nothing links a claimed task to its worker, a refused GetActivityTask leaves no errorCode/errorMessage record, and selector scoping (one activity ARN selected, another not) cannot be observed at all — code that waits for a data event to appear hangs, and compliance tooling concludes no activity calls occurred.

Fix: CloudTrail's trail delivery path — the component that evaluates advanced event selectors against recorded events and writes the batched log objects into the trail's S3 bucket under its S3KeyPrefix, plus the Step Functions side that must emit GetActivityTask as a Data-category event with resources.type AWS::StepFunctions::Activity (served and refused alike) for that evaluator to pick up.

Related open issues report the same empty-bucket symptom for other selector types and are not this one: 20261206T061242Z-cloudtrail-s3-a-logging-trail-with-an-aws--r3.md (AWS::S3::Object selectors), 20261204T130159Z-cloudtrail-cognito-identity-a-trail-that-reports-islogging--r2.md (identity-pool data events) and 20261202T125404Z-cloudtrail-events-s3-a-widened-advanced-event-selector.md (EventBridge PutEvents). If the delivery pipeline is the shared root cause, fixing it must still be confirmed against the two Step Functions activity checks listed here.

Traces: the two failing checks named above.

## Evidence
Expected (AWS): after StartLogging on a trail whose AdvancedEventSelectors are [{eventCategory Equals [Data]}, {resources.type Equals [AWS::StepFunctions::Activity]}, {resources.ARN Equals [<selected activity arn(s)>]}], the bucket accumulates <prefix>/AWSLogs/<account>/.../*.json.gz objects containing Records with eventName GetActivityTask, eventSource states.amazonaws.com, eventCategory Data, managementEvent false, readOnly false, requestID equal to the caller's request id, requestParameters {activityArn, workerName}, responseElements.taskToken for a served call, resources [{type AWS::StepFunctions::Activity, ARN <activity>}], recipientAccountId/awsRegion of the caller; for the call on the deleted activity the same record plus errorCode ActivityDoesNotExist and errorMessage identical to the caller's ("Activity Does Not Exist: '<arn>'"). No GetActivityTask record for an activity the selector does not name, and no SendTaskSuccess data event.

Actual (emulator): zero log objects / zero GetActivityTask records. Check 1 assertion: "the trail did not deliver both GetActivityTask data events in 1s: refused seen=False, served seen=False, after 1 round(s); LatestDeliveryError=None" (AssertionError raised from the delivery poll loop). CreateTrail, PutEventSelectors, StartLogging and GetTrailStatus (IsLogging=true) all succeeded beforehand, and the SFN calls succeeded/refused as expected, so the divergence is purely the absent delivery. Check 2 never obtains a record and is cut off at the harness cap, leaving its record-content and selector-scoping assertions unexercised.

## Steps to Reproduce
1. Create an S3 bucket and attach a bucket policy allowing cloudtrail.amazonaws.com s3:GetBucketAcl on the bucket and s3:PutObject under <prefix>/AWSLogs/<account>/*.
2. sfn.create_activity for two activities (one to be selected, one not); optionally delete one to exercise the refusal path.
3. cloudtrail.create_trail(Name=..., S3BucketName=bucket, S3KeyPrefix=<prefix>, IsMultiRegionTrail=False, IncludeGlobalServiceEvents=False).
4. cloudtrail.put_event_selectors(TrailName=..., AdvancedEventSelectors=[{Name: 'one-activity', FieldSelectors: [{Field: 'eventCategory', Equals: ['Data']}, {Field: 'resources.type', Equals: ['AWS::StepFunctions::Activity']}, {Field: 'resources.ARN', Equals: [<selected activity arn>]}]}]) then cloudtrail.start_logging(Name=...); confirm get_trail_status reports IsLogging true.
5. Start an execution with a Task state whose Resource is the selected activity, claim it with sfn.get_activity_task(activityArn=<selected>, workerName=...), then send_task_success. Also call sfn.get_activity_task on the deleted activity and capture the ClientError (ActivityDoesNotExist) and its request id.
6. Poll s3.list_objects_v2(Bucket=bucket, Prefix='<prefix>/AWSLogs/') and gunzip/parse each *.json.gz, looking for Records with eventName GetActivityTask and requestID equal to the ids from step 5.
Observed: no objects are ever listed and no GetActivityTask record appears, while get_trail_status returns LatestDeliveryError=None.
