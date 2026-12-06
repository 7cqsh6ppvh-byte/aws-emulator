Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudtrail.obs-cloudformation-1-stack-lifecycle-is-audited-as-the-caller-and-provisioning-as-the-service
Issue-Key: cloudformation__cloudtrail.obs-cloudformation-1-stack-lifecycle-is-audited-as-the-caller-and-provisioning-as-the-service|run#78|AssertionError|assert qi.get("invokedBy") == _CFN_SOURCE, (
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# cloudformation__cloudtrail: a CloudFormation-provisioned resource call is audited with no service actor — userIdentity.invokedBy is absent on the stack's CreateQueue record

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
LookupEvents

## Description
This issue carries ONE net-new root cause. The grounding check was NOT marked ALREADY FILED or OWNED by the replay report. The open issue 20261031T171713Z-cloudtrail-audit-records-are-attributed-to-the-ambient.md is adjacent (it covers userIdentity attribution for directly-signed calls and the missing sourceIPAddress) but does not carry this replay key and says nothing about the service-actor members of a call a service made on the caller's behalf; it is named here only so a fixer can see the neighbourhood.

Cause 1 of 1: a call CloudFormation makes while provisioning a stack resource is recorded without any service-actor attribution — userIdentity.invokedBy is not written at all.
AWS: CloudTrail's record-contents reference documents userIdentity.invokedBy as "The name of the Amazon Web Services service that made the request, such as cloudformation.amazonaws.com" — it is present on exactly those records where an AWS service, not the signer, issued the call. When a stack containing an AWS::SQS::Queue is created with a RoleARN, SQS records the provisioning CreateQueue with eventSource sqs.amazonaws.com, userIdentity.invokedBy = "cloudformation.amazonaws.com", sourceIPAddress = "cloudformation.amazonaws.com" (the service principal's DNS name in place of an IP), userIdentity.type = "AssumedRole" and a sessionContext.sessionIssuer.arn naming the stack's service role, with userIdentity.arn being a session of that role (arn:<partition>:sts::<account-id>:assumed-role/<RoleName>/<session-name>) and NOT the caller's own ARN. The fixed text here is the member names and the literal service principal "cloudformation.amazonaws.com"; the variable parts (role name, account id, partition, session name, queue name, attribute values) come from the CreateStack request and the emulator's own state. The CloudTrail Smithy model carries the record only as an opaque string (Event$CloudTrailEvent, "A JSON string that contains a representation of the event returned"), so the member contents are documented-behaviour requirements rather than model constraints — recorded behavior only for the exact JSON shape.
Emulator: the record for the stack's provisioning CreateQueue IS produced and carries eventSource sqs.amazonaws.com, but userIdentity.invokedBy is absent (reads back as None), so the record is indistinguishable from a queue the caller created by hand. The check fails at its first service-actor assertion, so the sibling members the same code path must fill (sourceIPAddress = cloudformation.amazonaws.com, userIdentity.type = AssumedRole, sessionContext.sessionIssuer.arn = the stack's RoleARN, a session ARN of that role) were not reached and are unverified — they belong to the same seam and must be emitted together.
Why: a client that uses CloudTrail to separate human/direct activity from infrastructure-as-code activity cannot. Every filter, metric filter, EventBridge rule or least-privilege review keyed on userIdentity.invokedBy = cloudformation.amazonaws.com (or on sourceIPAddress being a service principal) matches nothing, and the provisioning call looks like a direct API call from the caller — exactly the attribution mistake auditing exists to prevent.
Fix: the shared management-event recorder's caller resolution and userIdentity assembly (services/common/src/management_events.rs — recorded_caller() and ManagementEvent::to_cloudtrail_event_json()) must accept and emit a service-actor identity, and CloudFormation's resource-provisioning path must tag the calls it issues on a stack's behalf with the cloudformation.amazonaws.com service principal and the assumed session of the stack's RoleARN.
Traces: cloudformation__cloudtrail.obs-cloudformation-1-stack-lifecycle-is-audited-as-the-caller-and-provisioning-as-the-service

## Evidence
Check cloudformation__cloudtrail.obs-cloudformation-1-stack-lifecycle-is-audited-as-the-caller-and-provisioning-as-the-service (step 8 of the check, "the provisioning CreateQueue"):
  expected: json.loads(CloudTrailEvent)['userIdentity']['invokedBy'] == 'cloudformation.amazonaws.com' for the CreateQueue record of a stack whose only resource is an AWS::SQS::Queue, created with a RoleARN
  actual:   AssertionError: CreateQueue: userIdentity.invokedBy must name CloudFormation as the actor: expected 'cloudformation.amazonaws.com', actual None
  location: assert qi.get("invokedBy") == _CFN_SOURCE, ... (check file line 508)

The earlier legs of the same check passed, so the trail does deliver the stack's own management records (CreateStack, UpdateStack, DeleteStack, the duplicate-CreateStack refusal with errorCode AlreadyExistsException) and does record the provisioning CreateQueue with eventSource 'sqs.amazonaws.com'. Only the service-actor members of that provisioning record are missing. Not reached, same seam: sourceIPAddress == 'cloudformation.amazonaws.com', userIdentity.type == 'AssumedRole', sessionContext.sessionIssuer.arn == the RoleARN passed to CreateStack, and userIdentity.arn starting with arn:<partition>:sts::<account>:assumed-role/<RoleName>/.

## Steps to Reproduce
1. Create an IAM service role that CloudFormation can assume and that may call sqs:CreateQueue.
2. Create a trail over an S3 bucket (CreateTrail + StartLogging), or rely on event history.
3. cloudformation:CreateStack with RoleARN = that role and a template whose only resource is an AWS::SQS::Queue with QueueName and VisibilityTimeout = 30; wait for CREATE_COMPLETE.
4. cloudtrail:LookupEvents (paging) for the window covering the create and locate the record with eventName 'CreateQueue'.
5. json.loads(Events[i]['CloudTrailEvent']) and read userIdentity.invokedBy — observe the key is absent (None) instead of 'cloudformation.amazonaws.com'; also read sourceIPAddress, userIdentity.type and userIdentity.sessionContext.sessionIssuer.arn, which must name the service principal and the stack's role session.
