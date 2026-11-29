Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__dynamodb__events__sqs.xsvc-dynamodb-3-create-table-reaches-only-its-rule-not-the-delete-table-near-miss
Issue-Key: cloudtrail__dynamodb__events__sqs.xsvc-dynamodb-3-create-table-reaches-only-its-rule-not-the-delete-table-near-miss|_collect#66|Timeout|msgs = sqs.receive_message(
Issue-Commit: c949f3a981a566c79b70e8c69731720c19459847

# cloudtrail__dynamodb__events__sqs: the CloudTrail→EventBridge "AWS API Call via CloudTrail" fan-out delivers nothing, so the DynamoDB CreateTable/DeleteTable eventName-routing differential never reaches a verdict

> _Note: this issue was identified against the code base at commit `c949f3a981a566c79b70e8c69731720c19459847`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTable

## Description
One cause.

Cause 1 of 1: a trail that reports IsLogging=true publishes no "AWS API Call via CloudTrail" event to the default EventBridge bus, so no management-event-sourced rule ever fires.

AWS: recorded behavior only (CloudTrail's EventBridge integration: receiving detail-type "AWS API Call via CloudTrail" requires a trail that is currently logging management or data events; DynamoDB emits no native EventBridge events, so this fan-out is the ONLY path from a DynamoDB control-plane call to the default bus). With such a trail logging management writes, each audited management call is delivered to every matching rule on the default bus as an envelope whose `source` is `aws.<service>` (`aws.sqs` for an sqs:TagQueue, `aws.dynamodb` for dynamodb:CreateTable/DeleteTable), whose `detail-type` is the fixed string "AWS API Call via CloudTrail", whose `account` and `region` are the caller's account and the call's Region, and whose `detail` is the CloudTrail record itself — carrying `eventSource` ("dynamodb.amazonaws.com"), `eventName` ("CreateTable"/"DeleteTable"), `recipientAccountId`, `awsRegion`, `eventCategory` "Management", `readOnly` false for a write, and `requestParameters.tableName` equal to the table named in the request. Routing is by the pattern alone: a rule matching `detail.eventName: ["DeleteTable"]` must receive the DeleteTable and never the CreateTable, and vice versa. In the envelope above, every service/eventName/account/region/table value is taken from the request and the account under test; only the fixed strings "AWS API Call via CloudTrail", "Management" and the `aws.` source prefix are literal.

Emulator: the check creates the logging S3 bucket and bucket policy, CreateTrail, PutEventSelectors (ReadWriteType=WriteOnly, IncludeManagementEvents=true) and StartLogging all SUCCEED, and GetTrailStatus answers IsLogging=true. It then issues the positive-control management write sqs:TagQueue and long-polls the control rule's SQS target: nothing is ever delivered, and the check is killed by the harness's 60 s bound while still in that first control loop (the check's own budget for that leg is 1800 s). Because the control leg never goes live, the DynamoDB legs are never even issued, so the CreateTable/DeleteTable eventName partition (and the two absence assertions that depend on it) are unobservable.

Why: a client whose automation is triggered by CloudTrail-sourced EventBridge events — the only way to react to a DynamoDB control-plane change — never fires, and sees no way to distinguish "my rule pattern is wrong" from "the channel is dead": the trail reports itself healthy (IsLogging=true, no LatestDeliveryError) while delivering nothing.

Fix: the CloudTrail management-event recording path's fan-out to the EventBridge default bus (envelope construction: source/detail-type/account/region plus the CloudTrail record as `detail`), and the default-bus rule matching of those envelopes. The open issue 20261029T173328Z-cloudtrail-records-and-delivers-no-audit-record-for.md describes this fan-out for the cloudtrail__events__sqs read-only/ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS surface and does NOT carry this check's replay key; the aws.dynamodb source and the eventName-routing differential reported here are not covered by it, nor by 20261125T063152Z-cloudtrail-events-iam-sqs-no-aws-api-call.md (global IAM) or 20261127T111942Z-cloudtrail-eventbridgev2-events-no-cloudtrail-event-history-record.md (event history for EventBridge calls).

Traces: cloudtrail__dynamodb__events__sqs.xsvc-dynamodb-3-create-table-reaches-only-its-rule-not-the-delete-table-near-miss

## Evidence
Replay report (suite simparity-behavioral-aws-v1), one failing check, not marked ALREADY FILED and not marked OWNED:

  [mismatch] cloudtrail__dynamodb__events__sqs.xsvc-dynamodb-3-create-table-reaches-only-its-rule-not-the-delete-table-near-miss — Error: Check timed out after 60.0s

Expected (AWS): with the trail logging management writes, the control write sqs:TagQueue is delivered to the control rule's queue as {"source": "aws.sqs", "detail-type": "AWS API Call via CloudTrail", "detail": {"eventSource": "sqs.amazonaws.com", "eventName": "TagQueue", ...}}; then dynamodb:CreateTable is delivered ONLY to the rule matching detail.eventName ["CreateTable"], with source "aws.dynamodb", detail-type "AWS API Call via CloudTrail", detail.eventSource "dynamodb.amazonaws.com", detail.eventName "CreateTable", detail.recipientAccountId = the caller's account, detail.awsRegion = the call's Region, detail.eventCategory "Management", detail.readOnly false and detail.requestParameters.tableName = the created table; dynamodb:DeleteTable is delivered ONLY to the rule matching detail.eventName ["DeleteTable"]; neither rule's sink holds the other's eventName, and the aws.sqs control sink holds no aws.dynamodb envelope.

Actual (emulator): every setup call succeeds — CreateBucket/PutBucketPolicy, CreateTrail (TrailARN returned), PutEventSelectors, StartLogging, GetTrailStatus with IsLogging=true, CreateQueue x3, PutRule/PutTargets x3, SetQueueAttributes, TagQueue — and then ReceiveMessage on the control rule's queue returns no message for the whole time the harness allows, so the check dies inside its control-leg wait loop ("the CloudTrail->EventBridge channel never went live: none of N sqs:TagQueue control writes reached the control rule") and the dynamodb legs are never issued. No envelope with detail-type "AWS API Call via CloudTrail" is ever observed on the default bus for any source.

## Steps to Reproduce
Against the booted emulator, in one Region:
1. Create an S3 bucket and put the CloudTrail service bucket policy (s3:GetBucketAcl on the bucket, s3:PutObject on AWSLogs/<account>/* with s3:x-amz-acl=bucket-owner-full-control) on it.
2. cloudtrail:CreateTrail (IsMultiRegionTrail=false, IncludeGlobalServiceEvents=false) on that bucket, PutEventSelectors with [{ReadWriteType: "WriteOnly", IncludeManagementEvents: true}], StartLogging, and confirm GetTrailStatus reports IsLogging=true.
3. Create three SQS queues and three EventBridge rules on the default bus, each with its queue as target and a queue policy allowing events.amazonaws.com for that rule ARN:
   a. {"source": ["aws.sqs"], "detail-type": ["AWS API Call via CloudTrail"], "detail": {"eventSource": ["sqs.amazonaws.com"], "eventName": ["TagQueue"]}}
   b. {"source": ["aws.dynamodb"], "detail-type": ["AWS API Call via CloudTrail"], "detail": {"eventSource": ["dynamodb.amazonaws.com"], "eventName": ["CreateTable"]}}
   c. the same as (b) but eventName ["DeleteTable"].
4. Call sqs:TagQueue on the first queue and long-poll that queue. Expected: one envelope with source "aws.sqs" and detail-type "AWS API Call via CloudTrail". Actual: nothing, indefinitely.
5. (Unreachable today) dynamodb:CreateTable, wait for ACTIVE, then DeleteTable, and drain the two dynamodb queues: expected exactly the create in (b)'s sink and exactly the delete in (c)'s sink, each with detail.requestParameters.tableName equal to the table, and neither sink holding the other's eventName.
