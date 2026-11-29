Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic
Issue-Key: autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance|_drain#3|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10,
Issue-Key: autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic|_drain#3|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10,
Issue-Commit: eb0e57278aff1e9d4d65bb616d1670c4dcbffccf

# autoscaling__ec2__sns__sqs: Auto Scaling notifications never reach the configured SNS topic's SQS subscriber, so neither TEST_NOTIFICATION nor the launch/terminate notifications are ever observed

> _Note: this issue was identified against the code base at commit `eb0e57278aff1e9d4d65bb616d1670c4dcbffccf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutNotificationConfiguration

## Description
=== Cause 1 of 1: nothing is delivered on the Auto Scaling -> SNS -> SQS notification path ===
AWS: Auto Scaling's PutNotificationConfiguration(AutoScalingGroupName, TopicARN, NotificationTypes) is confirmed by DescribeNotificationConfigurations (which the emulator does answer correctly here) AND immediately publishes one autoscaling:TEST_NOTIFICATION to the named topic; thereafter each scaling activity publishes the configured types — autoscaling:EC2_INSTANCE_LAUNCH and autoscaling:EC2_INSTANCE_TERMINATE. Recorded behavior for the body: each notification is a JSON document carrying Event (the notification type), AutoScalingGroupName (the group named in the request), AutoScalingGroupARN (that group's ARN), and, for the lifecycle types, EC2InstanceId (the exact instance the group moved) and ActivityId (an id that also appears in DescribeScalingActivities). With an SQS queue subscribed to the topic (Protocol=sqs) and a queue policy granting sns.amazonaws.com sqs:SendMessage for that topic ARN, the notification arrives on the queue wrapped in the standard SNS envelope, whose TopicArn is the publishing topic; a topic that is NOT named by any notification configuration receives nothing.
Emulator: neither check reaches a graded assertion. Both exhaust the run budget ("Check timed out after 60.0s") inside the queue-receive loops, which long-poll SQS 20 s at a time and would return as soon as any message existed — so the stall is an absence of delivery, not slow polling. Hypothesis for the exact stage: the checks first prove the pipe with a plain SNS Publish -> SQS canary and only then configure the group, so the missing delivery is either (a) SNS Publish to an sqs-protocol subscription not reaching the subscribed queue, or (b) the Auto Scaling notification not being published to the topic at all. Neither the model nor the recording distinguishes them from the replay output; both stages are the emulator's.
Why: a client that wires ASG lifecycle notifications to a queue (the standard way to react to instances joining and leaving a group, and the way an operator smoke-tests the wiring via TEST_NOTIFICATION) receives nothing at all, while DescribeNotificationConfigurations reports the configuration as live. The absence is silent: no refusal, no dead-letter, just an empty queue. It also makes every negative assertion on this path (an unconfigured topic's queue must stay empty) vacuously true, so an over-broad fan-out would go unnoticed.
Fix: the Auto Scaling notification publication path — the PutNotificationConfiguration handler and the scaling-activity hook that publishes to the configured topic — and, if the canary stage is the one that stalls, SNS's sqs-protocol subscription delivery.
Traces: the two failing checks listed in trace_ids; both are the only checks under this service heading and both fail the same way.

## Evidence
autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance [mismatch]:
  Error: Check timed out after 60.0s
autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic [mismatch]:
  Error: Check timed out after 60.0s

expected: _publish_until_delivered() sees its canary marker on the subscribed queue, then _await_event() returns a body whose Event is "autoscaling:TEST_NOTIFICATION" / "autoscaling:EC2_INSTANCE_LAUNCH" / "autoscaling:EC2_INSTANCE_TERMINATE", naming the group, the group ARN and (for the lifecycle types) the instance the group moved.
actual:  no message ever arrives; the helpers block on sqs.receive_message(WaitTimeSeconds=20) until the run budget ends, so no notification assertion is ever graded. DescribeNotificationConfigurations itself answers (the check's configuration-listing assertions are not what fails).

## Steps to Reproduce
1. sns.CreateTopic; sqs.CreateQueue; set the queue's Policy to allow Principal Service sns.amazonaws.com Action sqs:SendMessage on the queue ARN with Condition ArnEquals aws:SourceArn = the topic ARN; sns.Subscribe(TopicArn, Protocol="sqs", Endpoint=<queue ARN>).
2. sns.Publish(TopicArn, Message="canary") and sqs.ReceiveMessage on the queue — the canary envelope must arrive.
3. CreateLaunchTemplate from the AL2023 AMI, create a VPC with one subnet, CreateAutoScalingGroup(min=0, max=1, desired=0).
4. autoscaling.PutNotificationConfiguration(AutoScalingGroupName, TopicARN, NotificationTypes=["autoscaling:TEST_NOTIFICATION"]) and ReceiveMessage on the queue — a TEST_NOTIFICATION naming the group and its ARN must arrive.
5. SetDesiredCapacity 1 then 0 with NotificationTypes ["autoscaling:EC2_INSTANCE_LAUNCH", "autoscaling:EC2_INSTANCE_TERMINATE"] configured — each notification must arrive naming the exact instance and an ActivityId from DescribeScalingActivities.
