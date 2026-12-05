Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic
Issue-Key: autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance|_drain#3|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10,
Issue-Key: autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic|_drain#3|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10,
Issue-Commit: f9fd4bcb4f68e841c47c6e6730ec655d2aadd9e5

# autoscaling__ec2__sns__sqs: 2 net-new causes — ASG lifecycle (EC2_INSTANCE_LAUNCH/_TERMINATE) notifications and the PutNotificationConfiguration TEST_NOTIFICATION never settle, so both notification-delivery scenarios reach no verdict

> _Note: this issue was identified against the code base at commit `f9fd4bcb4f68e841c47c6e6730ec655d2aadd9e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutNotificationConfiguration

## Description
Two net-new root causes in the Auto Scaling -> SNS notification path. Both are observed as the check being cut at the harness ceiling with not one step of the scenario asserted: the emulator's answer is 'no answer', which is worse for a client than a wrong answer. The 60 s figure is the harness ceiling, not a requirement; the defect is that these flows never settle.

Neither cause is covered by any open issue. RELATED BUT NOT COVERING: 20261126T012541Z-autoscaling-the-setdesiredcapacity-capacity-bound-rejection-scenarios-never.md and 20261204T113224Z-autoscaling-2-net-new-causes-the-lifecycle-hook.md both concern SetDesiredCapacity scenarios that reach no verdict, but they are grounded in capacity-bound REJECTION and lifecycle-hook checks under the `autoscaling` heading and carry neither check id below; 20261107T075601Z-autoscaling-ec2-s3-an-asg-launched-instance-never-boots-a-guest.md concerns an ASG instance not booting a guest OS, which is not what is awaited here (these checks only read EC2 instance state and the SNS/SQS pipe, never the guest). Nothing filed covers the Auto Scaling notification surface (PutNotificationConfiguration / DescribeNotificationConfigurations / DeleteNotificationConfiguration and the messages they must publish).

Cause 1 of 2: a scale 0 -> 1 -> 0 round trip publishes no observable autoscaling:EC2_INSTANCE_LAUNCH / autoscaling:EC2_INSTANCE_TERMINATE notification, and the scenario never settles.
AWS:      Smithy (com.amazonaws.autoscaling, model com-amazonaws-autoscaling-autoscaling-2011-01-01.json): PutNotificationConfiguration input AutoScalingGroupName, TopicARN and NotificationTypes are all required, errors LimitExceeded (400) / ResourceContention (500) / ServiceLinkedRoleFailure (500); NotificationConfiguration.NotificationType documents exactly five types — autoscaling:EC2_INSTANCE_LAUNCH, autoscaling:EC2_INSTANCE_LAUNCH_ERROR, autoscaling:EC2_INSTANCE_TERMINATE, autoscaling:EC2_INSTANCE_TERMINATE_ERROR, autoscaling:TEST_NOTIFICATION; PutNotificationConfiguration's own documentation is 'Configures an Auto Scaling group to send notifications when specified events take place. Subscribers to the specified topic can have messages delivered to an endpoint such as a web server or an email address.' SetDesiredCapacity input AutoScalingGroupName + DesiredCapacity required, errors ScalingActivityInProgress (400) / ResourceContention (500). The published message document itself is recorded behavior only (the JSON body SNS carries is not modeled). Against AWS the whole round trip completes promptly and every step is observable: SetDesiredCapacity to 1 brings exactly one instance to LifecycleState InService in DescribeAutoScalingGroups, and ONE message reaches the configured topic whose body names Event autoscaling:EC2_INSTANCE_LAUNCH, EC2InstanceId equal to that launched instance, AutoScalingGroupName and AutoScalingGroupARN equal to the group's name and ARN, and an ActivityId that is one of the group's own DescribeScalingActivities ActivityIds; SetDesiredCapacity back to 0 then publishes autoscaling:EC2_INSTANCE_TERMINATE for the SAME EC2InstanceId with a DIFFERENT ActivityId, also present in DescribeScalingActivities, and EC2 DescribeInstances reports that instance in state shutting-down or terminated. The requirement is the member names, the Event type strings and those relations; the instance id, group name/ARN, ActivityIds and timestamps are per-run values taken from the request and the emulator's own state, never literals from one recording.
Emulator: the check produces no verdict at all. The replay reports, for autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance (verdict mismatch): `Error: Check timed out after 60.0s`. No launch notification, no terminate notification, no InService instance and no EC2 instance state are ever asserted — the check spins on one of its polls (the group reaching 1 InService instance, or the awaited notification on the subscribed queue) until the budget ends. Hypothesis: the awaited step is the scaling activity itself or the publish it must trigger, since every control-plane call the check makes (CreateTopic/Subscribe/CreateQueue, CreateLaunchTemplate, CreateAutoScalingGroup, PutNotificationConfiguration, SetDesiredCapacity) returns synchronously and its canary SNS->SQS publish is verified before the group is built.
Why:      a client cannot react to capacity changes at all. Everything built on ASG lifecycle notifications — draining a node on terminate, registering it on launch, alarming on LAUNCH_ERROR — receives nothing and hangs on its poll rather than failing fast, and the invariants the integration relies on (the notification names the exact instance the group moved, and its ActivityId is a real scaling activity of that group) cannot be exercised in either direction.
Fix:      the Auto Scaling scaling-activity engine and its notification publisher: the code that executes a desired-capacity change into launch/terminate activities recorded by DescribeScalingActivities, and the notification path that must publish one message per configured NotificationType to the configured TopicARN with the Event / EC2InstanceId / AutoScalingGroupName / AutoScalingGroupARN / ActivityId members; plus whatever drives an ASG-launched instance to InService and to shutting-down/terminated in the EC2 state store.
Traces:   autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance.

Cause 2 of 2: PutNotificationConfiguration delivers no autoscaling:TEST_NOTIFICATION to the topic it configures, so the configured/unconfigured delivery differential and the configuration round trip reach no verdict.
AWS:      Smithy as above (PutNotificationConfiguration requires AutoScalingGroupName/TopicARN/NotificationTypes; DescribeNotificationConfigurations answers a required NotificationConfigurations list of {AutoScalingGroupName, TopicARN, NotificationType} and is paginated on NextToken/MaxRecords; autoscaling:TEST_NOTIFICATION is one of the five documented types). The TEST_NOTIFICATION message body is recorded behavior only. Against AWS, configuring autoscaling:TEST_NOTIFICATION for one topic publishes a message to THAT topic alone, naming the group in AutoScalingGroupName and its ARN in AutoScalingGroupARN, and nothing reaches a topic no configuration names; configuring a second topic then delivers to it too and DescribeNotificationConfigurations lists both (topic, type) pairs; DeleteNotificationConfiguration for one topic leaves exactly the other listed, and deleting the last leaves the group with none.
Emulator: no verdict. The replay reports, for autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic (verdict mismatch): `Error: Check timed out after 60.0s`. Neither the delivery to the configured topic, nor the absence on the unconfigured one, nor any of the four DescribeNotificationConfigurations round trips is ever asserted; the check spins awaiting the TEST_NOTIFICATION on the configured topic's queue. Note this scenario never scales the group (min 0 / max 1 / desired 0), so it needs no instance to launch — only the publish PutNotificationConfiguration must trigger.
Why:      the one self-test AWS gives an operator for an ASG notification wiring never fires, so a client cannot tell a correctly configured topic from a silent one, and the targeting guarantee (only configured topics receive) is unverifiable.
Fix:      the PutNotificationConfiguration handler and the same Auto Scaling notification publisher: storing the (TopicARN, NotificationType) set for the group, publishing one autoscaling:TEST_NOTIFICATION to the just-configured topic only, and the DescribeNotificationConfigurations / DeleteNotificationConfiguration state it must agree with.
Traces:   autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic.

## Evidence
Failing checks as reported by the behavioral suite (service heading ### autoscaling__ec2__sns__sqs, 0/2 passed):

  [mismatch] autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-launch-and-terminate-name-the-exact-instance
  Error: Check timed out after 60.0s

  [mismatch] autoscaling__ec2__sns__sqs.deep-autoscaling-3-asg-notify-test-notification-reaches-only-the-configured-topic
  Error: Check timed out after 60.0s

Cause 1 — the steps the first check never gets through (abridged, from the replayed check source):
  asg.put_notification_configuration(AutoScalingGroupName=group, TopicARN=topic,
      NotificationTypes=["autoscaling:EC2_INSTANCE_LAUNCH", "autoscaling:EC2_INSTANCE_TERMINATE"])
  assert sorted(_configs(ctx, group)) == sorted((topic, t) for t in types)
  asg.set_desired_capacity(AutoScalingGroupName=group, DesiredCapacity=1)
  launched = _poll(... [i["InstanceId"] for i in _group(ctx, group)["Instances"] if i["LifecycleState"] == "InService"] ...)
  launch = _await_event(ctx, queue, topic, "autoscaling:EC2_INSTANCE_LAUNCH", timeout_s=300)
  assert launch["EC2InstanceId"] == instance_id and launch["AutoScalingGroupName"] == group
  assert launch["AutoScalingGroupARN"] == group_arn
  assert launch["ActivityId"] in {a["ActivityId"] for a in _activities(ctx, group)}
  asg.set_desired_capacity(AutoScalingGroupName=group, DesiredCapacity=0)
  terminate = _await_event(ctx, queue, topic, "autoscaling:EC2_INSTANCE_TERMINATE", timeout_s=900)
  assert terminate["EC2InstanceId"] == instance_id and terminate["ActivityId"] != launch["ActivityId"]
  assert _ec2_state(ctx, instance_id) in ("shutting-down", "terminated")

Expected (AWS): every one of those steps completes well inside the budget — one InService instance appears, a message with Event autoscaling:EC2_INSTANCE_LAUNCH naming that exact instance, the group name and the group ARN plus an ActivityId from DescribeScalingActivities arrives on the subscribed queue, the reverse scale publishes autoscaling:EC2_INSTANCE_TERMINATE for the same instance under a different ActivityId, and EC2 reports the instance shutting-down/terminated.
Actual (emulator): none of those observations is produced; the check is killed at the ceiling.

Cause 2 — the steps the second check never gets through (abridged):
  _publish_until_delivered(ctx, lit_topic, lit_queue, canary)   # both SNS->SQS pipes proven live first
  _publish_until_delivered(ctx, dark_topic, dark_queue, canary)
  asg.put_notification_configuration(AutoScalingGroupName=group, TopicARN=lit_topic,
      NotificationTypes=["autoscaling:TEST_NOTIFICATION"])
  assert _configs(ctx, group) == [(lit_topic, "autoscaling:TEST_NOTIFICATION")]
  first = _await_event(ctx, lit_queue, lit_topic, "autoscaling:TEST_NOTIFICATION", timeout_s=300)
  assert first["AutoScalingGroupName"] == group and first["AutoScalingGroupARN"] == group_arn
  assert _drain(ctx, dark_queue, wait_s=20) == []            # the unconfigured topic receives nothing
  asg.put_notification_configuration(..., TopicARN=dark_topic, NotificationTypes=[...])
  repaired = _await_event(ctx, dark_queue, dark_topic, "autoscaling:TEST_NOTIFICATION", timeout_s=300)
  asg.delete_notification_configuration(AutoScalingGroupName=group, TopicARN=lit_topic)
  assert _configs(ctx, group) == [(dark_topic, "autoscaling:TEST_NOTIFICATION")]
  asg.delete_notification_configuration(AutoScalingGroupName=group, TopicARN=dark_topic)
  assert _configs(ctx, group) == []

Expected (AWS): the TEST_NOTIFICATION reaches the configured topic's queue naming the group and its ARN, the unconfigured topic's queue stays empty, and the four DescribeNotificationConfigurations round trips list exactly the configured pairs.
Actual (emulator): the check is cut at the 60 s ceiling with no delivery and no listing asserted. This scenario keeps desired capacity at 0, so no instance launch is involved — the awaited publish is the one PutNotificationConfiguration itself must make.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Prove the transport first: sns CreateTopic, sqs CreateQueue, sns Subscribe the queue to the topic (and set the queue policy), sns Publish a canary and receive it from the queue. This succeeds, so any later absence is not the SNS->SQS pipe.
3. ec2 CreateVpc + CreateSubnet, ec2 CreateLaunchTemplate for a t3.micro with an AL2023 image id, then autoscaling CreateAutoScalingGroup --min-size 0 --max-size 1 --desired-capacity 0 in that subnet.
Cause 2:
4. autoscaling PutNotificationConfiguration --auto-scaling-group-name <g> --topic-arn <lit topic> --notification-types autoscaling:TEST_NOTIFICATION.
5. Receive from the lit topic's queue. Against AWS a message arrives whose body names Event autoscaling:TEST_NOTIFICATION, AutoScalingGroupName <g> and AutoScalingGroupARN <g's ARN>; against the emulator nothing arrives and a caller polling for it spins (the suite cuts the check at 60 s).
6. Also poll a SECOND live topic->queue pipe no configuration names: against AWS it stays empty.
7. autoscaling PutNotificationConfiguration for the second topic, then DescribeNotificationConfigurations --auto-scaling-group-names <g>: against AWS both (TopicARN, NotificationType) pairs are listed and the second queue now receives too. DeleteNotificationConfiguration for one topic leaves exactly the other listed; deleting the last leaves none.
Cause 1:
8. autoscaling PutNotificationConfiguration --notification-types autoscaling:EC2_INSTANCE_LAUNCH autoscaling:EC2_INSTANCE_TERMINATE, then autoscaling SetDesiredCapacity --desired-capacity 1.
9. Poll DescribeAutoScalingGroups until one instance has LifecycleState InService, and receive from the queue. Against AWS a message with Event autoscaling:EC2_INSTANCE_LAUNCH arrives naming that instance id, the group name, the group ARN and an ActivityId that DescribeScalingActivities also lists.
10. autoscaling SetDesiredCapacity --desired-capacity 0 and receive again: against AWS autoscaling:EC2_INSTANCE_TERMINATE arrives for the SAME instance id with a DIFFERENT ActivityId, and ec2 DescribeInstances reports that instance shutting-down or terminated.
11. Against the emulator neither notification nor the capacity transition is ever observed: the poll never completes and the suite reports 'Check timed out after 60.0s'.
12. Or replay the two check ids in trace_ids.
