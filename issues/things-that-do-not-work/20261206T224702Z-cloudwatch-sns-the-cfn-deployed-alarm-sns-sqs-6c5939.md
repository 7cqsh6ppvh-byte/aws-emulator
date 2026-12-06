Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__sns.cfn-alarm-missing-sns-topic-policy-no-delivery
Issue-Key: cloudwatch__sns.cfn-alarm-missing-sns-topic-policy-no-delivery|_poll_for_notification#21|Timeout|time.sleep(interval_s)
Issue-Commit: 7518cd54f744d5cd828da288b5bef99773186ba2

# cloudwatch__sns: the CFN-deployed alarm -> SNS -> SQS delivery/negative-delivery scenario still reaches no verdict — a SetAlarmState('ALARM') on a deployed alarm delivers no AlarmActions notification

> _Note: this issue was identified against the code base at commit `7518cd54f744d5cd828da288b5bef99773186ba2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetAlarmState

## Description
Cause 1 of 1: an AWS::CloudWatch::Alarm deployed by CloudFormation, whose AlarmActions name a topic the stack also creates and subscribes to an SQS queue, delivers nothing when the alarm is driven to ALARM, so the scenario that grades the SNS topic-policy permission boundary never reaches any assertion and the check is killed at the harness bound ("Check timed out after 60.0s").

NOTE on an existing issue: open issue 20261126T150900Z-cloudwatch-sns-the-cfn-deployed-alarm-sns-sqs.md carries this same check id in its Issue-Trace-Ids, but this replay was NOT marked as owned by it (its recorded replay key names a different stall point inside the check), so this filing records the failure as it stands on the current code base. A fixer should treat the two as the same defect and close both from one fix if that is what the code shows.

AWS: Smithy (com.amazonaws.cloudwatch) SetAlarmState — "Temporarily sets the state of an alarm for testing purposes. When the updated state differs from the previous value, the action configured for the appropriate state is invoked. For example, if your alarm is configured to send an Amazon SNS message when an alarm is triggered, temporarily changing the alarm state to ALARM sends an SNS message." Modeled errors: InvalidFormatFault (400), ResourceNotFound (404); success is HTTP 200 with an empty body. So on AWS, the control stack (topic with the default access policy) yields, within seconds, one SQS message whose Body is the SNS Notification envelope and whose envelope Message parses to alarm JSON with AlarmName = the alarm named in the request and NewStateValue = "ALARM"; the twin stack, whose AWS::SNS::TopicPolicy grants only SNS:Subscribe/SNS:Receive/SNS:GetTopicAttributes and omits Publish, yields nothing at all, because CloudWatch's publish to that topic is refused by the topic policy. The alarm name and topic/queue ARNs are values of the request and the stack's state; the fixed parts are the envelope Type "Notification", the member names AlarmName/NewStateValue and the state value "ALARM".
Emulator: both stacks reach CREATE_COMPLETE and both SetAlarmState calls are accepted, but no message is ever observed on either queue — the positive control's poll for a notification never returns one, so the check never reaches its first assertion ("positive control: expected the notification to be delivered") and is cut off at the 60.0 s bound. Because the control never delivers, whether the emulator honours or ignores the restrictive topic policy is also unobservable: an overly permissive publish and a wholly inert alarm-action path look identical.
Why: a client that wires AlarmActions to an SNS topic with an SQS subscriber — the standard CloudWatch alerting path — gets no alert at all, and a client that relies on a topic policy without Publish as a blast-radius control gets no evidence that the control works. Alerting looks configured and is silently dead.
Fix: the CloudWatch alarm state-transition/action-invocation path (SetAlarmState must, when the state changes, invoke the actions configured for the new state and publish to each ARN in AlarmActions) plus the SNS publish path's topic-policy authorization for the cloudwatch service principal, and the CloudFormation AWS::CloudWatch::Alarm / AWS::SNS::TopicPolicy handlers that must make the deployed alarm's actions and the deployed policy effective rather than merely stored.
Traces: cloudwatch__sns.cfn-alarm-missing-sns-topic-policy-no-delivery. Adjacent open issues cover other symptoms of the same area but not this check's path: 20261125T151059Z-cloudwatch-the-disablealarmactions-suppression-scenario-reaches-no-verdict.md and 20261125T205149Z-cloudwatch-sns-sqs-a-metric-alarm-on-a.md. Because the only diagnostic the suite produces is the timeout, re-replay this check id after each change rather than relying on a narrower repro.

## Evidence
Suite report, service heading `### cloudwatch__sns` (17/18 passed, 1 failed):

[mismatch] cloudwatch__sns.cfn-alarm-missing-sns-topic-policy-no-delivery — Error: Check timed out after 60.0s

Expected (AWS): after cloudwatch.SetAlarmState(AlarmName=<control stack's alarm>, StateValue='ALARM', StateReason='positive control') -> 200, sqs.ReceiveMessage on the control stack's QueueUrl returns, within seconds, a message whose Body is an SNS envelope (Type='Notification', TopicArn=<the stack's topic>) and whose Message parses to JSON with AlarmName=<that alarm> and NewStateValue='ALARM'; the twin stack's queue, whose AWS::SNS::TopicPolicy omits Publish, stays empty for the whole absence window.

Actual (emulator): the two stacks deploy and both SetAlarmState calls are accepted, but no message is ever delivered to either queue; the check is terminated by the harness at 60.0 s before its first assertion, so neither the required delivery nor the required absence is graded. No status, error code or message is produced to compare — the divergence is that the alarm-action path produces no answer at all.

## Steps to Reproduce
1. CreateStack with a template containing: AWS::SQS::Queue; AWS::SNS::Topic; AWS::SNS::Subscription (Protocol 'sqs', Endpoint = Fn::GetAtt Queue.Arn); AWS::SQS::QueuePolicy allowing sqs:SendMessage for Principal Service sns.amazonaws.com conditioned on aws:SourceArn = the topic; and AWS::CloudWatch::Alarm (Namespace 'sim2real/behavioral', MetricName 'check', Statistic Average, Period 60, EvaluationPeriods 1, Threshold 1, ComparisonOperator GreaterThanThreshold, TreatMissingData notBreaching, AlarmActions=[{Ref: Topic}]), with Outputs QueueUrl and TopicArn. Wait for CREATE_COMPLETE.
2. Deploy a second, identical stack that additionally declares an AWS::SNS::TopicPolicy on its topic granting only SNS:Subscribe, SNS:Receive and SNS:GetTopicAttributes (no SNS:Publish) to Principal AWS '*'.
3. cloudwatch.SetAlarmState(AlarmName=<restricted stack's alarm>, StateValue='ALARM', StateReason='negative: no publish permission').
4. cloudwatch.SetAlarmState(AlarmName=<control stack's alarm>, StateValue='ALARM', StateReason='positive control').
5. sqs.ReceiveMessage(QueueUrl=<control stack's queue>, MaxNumberOfMessages=10, WaitTimeSeconds=5) in a loop: expect one SNS envelope whose Message has AlarmName=<control alarm> and NewStateValue='ALARM'. Observed: nothing arrives, on either queue.
6. Then poll the restricted stack's queue for an absence window: expect it to stay empty (this half can only be graded once step 5 delivers).
