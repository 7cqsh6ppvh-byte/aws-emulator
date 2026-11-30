Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ec2__events__sqs.lifecycle-hook-sqs-target-without-role-rejected-and-with-role-notifies-queue-and-eventbridge
Issue-Key: autoscaling__ec2__events__sqs.lifecycle-hook-sqs-target-without-role-rejected-and-with-role-notifies-queue-and-eventbridge|_first#34|AssertionError|raise AssertionError(f"no {what} arrived; other messages were {seen!r}")
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# autoscaling__ec2__events__sqs: a launching lifecycle hook with an SQS target publishes no lifecycle notification when the group scales out

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutLifecycleHook

## Description
Cause 1 of 1: a lifecycle hook registered for LifecycleTransition autoscaling:EC2_INSTANCE_LAUNCHING with both NotificationTargetARN and RoleARN is stored and publishes its test notification, but the subsequent scale-out publishes no lifecycle notification to the target at all. Failing check: autoscaling__ec2__events__sqs.lifecycle-hook-sqs-target-without-role-rejected-and-with-role-notifies-queue-and-eventbridge.

AWS: Smithy (services/service-com-amazonaws-autoscaling-autoscaling) declares PutLifecycleHook with NotificationTargetARN and RoleARN as optional input members and models no notification payload, so the message itself is recorded behavior only. What the recording and the Auto Scaling user guide (prepare-for-lifecycle-notifications) show: PutLifecycleHook with a target and a role publishes exactly one message carrying Event = autoscaling:TEST_NOTIFICATION naming the group; thereafter a scale-out (SetDesiredCapacity raising DesiredCapacity to 1) holds the new instance in LifecycleState Pending:Wait and publishes ONE further message to the same target whose LifecycleTransition is autoscaling:EC2_INSTANCE_LAUNCHING and which carries LifecycleActionToken (UUID-shaped), AutoScalingGroupName (the group named in the hook), LifecycleHookName, EC2InstanceId (an i-<hex> id), NotificationMetadata, Origin, Destination, AccountId and RequestId. The same fields appear in the EventBridge "EC2 Instance-launch Lifecycle Action" event from source aws.autoscaling, and CompleteLifecycleAction with that token moves the instance to InService. Those field names are the contract; the token value, instance id, account id and request id are per-run values, never part of it.

Emulator: the refusal for a NotificationTargetARN with no RoleARN and the test notification both now behave (DescribeLifecycleHooks lists the hook carrying both NotificationTargetARN and RoleARN, and the autoscaling:TEST_NOTIFICATION arrives naming the group), so the check gets past those barriers. SetDesiredCapacity(DesiredCapacity=1) is then accepted but publishes nothing: the hook's queue receives ZERO further messages for the whole of the check's in-check 600 s budget. Replay detail: AssertionError: no launch notification on the hook's queue arrived; other messages were [] — an empty 'seen' list, i.e. not merely a wrongly-shaped notification but no message of any kind. Because no notification arrives there is no LifecycleActionToken, no Pending:Wait observation, no CompleteLifecycleAction and no EventBridge lifecycle event.

Why: the notification and its token ARE the lifecycle hook. A client that bootstraps, registers or drains an instance during Pending:Wait is never woken, and CompleteLifecycleAction has no token to pass, so the launch either hangs on the heartbeat or is abandoned by DefaultResult without the client ever learning a hook fired. Workflows built on launching hooks stall indefinitely against this emulator instead of failing visibly.

Fix: the Auto Scaling scaling/launch engine's lifecycle-hook notification publication — on a launch that matches a registered autoscaling:EC2_INSTANCE_LAUNCHING hook, hold the instance in Pending:Wait, publish the notification (with the fields listed above) to the hook's NotificationTargetARN under its RoleARN, and emit the matching EventBridge "EC2 Instance-launch Lifecycle Action" event; CompleteLifecycleAction with that token must release the instance to InService.

Related open issue, which does NOT own this failure: issues/things-that-do-not-work/20261127T094414Z-autoscaling-ec2-events-sqs-2-net-new-causes.md describes the same silence as its Cause 1, but it recorded this check id under a different replay key (its Cause 2, the PutLifecycleHook RoleARN refusal, which now passes), so the replay did not mark this failure OWNED and it is filed here. A fixer closing either issue should re-replay both check ids.

Traces: autoscaling__ec2__events__sqs.lifecycle-hook-sqs-target-without-role-rejected-and-with-role-notifies-queue-and-eventbridge.

## Evidence
From the behavioral replay (### autoscaling__ec2__events__sqs):

[mismatch] autoscaling__ec2__events__sqs.lifecycle-hook-sqs-target-without-role-rejected-and-with-role-notifies-queue-and-eventbridge
Error: File "check_autoscaling__ec2__events__sqs_lifecycle_hook_sqs_target_without_role_rejected_and_with_role_notifies_queue_and_eventbridge.py", line 221, in run
  note, between = _first(ctx, sqs, hook_url, ...)
File "...", line 146, in _first
  raise AssertionError(f"no {what} arrived; other messages were {seen!r}")
AssertionError: no launch notification on the hook's queue arrived; other messages were []

Expected (recorded AWS behavior): after put_lifecycle_hook(LifecycleHookName='to-queue', AutoScalingGroupName=<group>, LifecycleTransition='autoscaling:EC2_INSTANCE_LAUNCHING', NotificationTargetARN=<queue arn>, RoleARN=<role arn>, HeartbeatTimeout=600, DefaultResult='ABANDON') and set_desired_capacity(DesiredCapacity=1), the hook's queue receives a message with LifecycleTransition == 'autoscaling:EC2_INSTANCE_LAUNCHING', a UUID-shaped LifecycleActionToken, EC2InstanceId matching i-[0-9a-f]+, and (AutoScalingGroupName, LifecycleHookName) == (<group>, 'to-queue'); describe_auto_scaling_instances shows the instance Pending:Wait until complete_lifecycle_action with that token moves it to InService; the rule on source aws.autoscaling / detail-type 'EC2 Instance-launch Lifecycle Action' filtered on that group delivers an event whose detail names the same group, hook, instance and token.

Actual (emulator): the queue received nothing after the hook's autoscaling:TEST_NOTIFICATION — the collected 'other messages' list is empty — for the full 600 s in-check budget, so the token, the Pending:Wait state, CompleteLifecycleAction and the EventBridge event are all unreachable. Earlier barriers in the same check pass: the no-RoleARN call is refused and stores no hook, and DescribeLifecycleHooks lists [('to-queue', <queue arn>, <role arn>)].

## Steps to Reproduce
1. Create a VPC and one subnet in a zone that offers t3.micro; create a launch template for the AL2023 AMI the SSM public parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 resolves; create an Auto Scaling group with MinSize=0, MaxSize=1, DesiredCapacity=0 over that subnet.
2. Create two SQS queues (the hook target and an EventBridge target) and an IAM role trusting autoscaling.amazonaws.com with sqs:SendMessage on the hook queue. Create an ENABLED default-bus rule on {"source":["aws.autoscaling"],"detail-type":["EC2 Instance-launch Lifecycle Action"],"detail":{"AutoScalingGroupName":[<group>]}} targeting the second queue, with a queue policy admitting events.amazonaws.com for that rule ARN.
3. put_lifecycle_hook(LifecycleHookName='to-queue', AutoScalingGroupName=<group>, LifecycleTransition='autoscaling:EC2_INSTANCE_LAUNCHING', NotificationTargetARN=<hook queue arn>, HeartbeatTimeout=600, DefaultResult='ABANDON') with NO RoleARN — expect the ValidationError refusal and no stored hook (this passes today).
4. Repeat the identical call WITH RoleARN=<role arn>; poll the hook queue for the autoscaling:TEST_NOTIFICATION (this passes today) and confirm DescribeLifecycleHooks lists the hook with both members.
5. set_desired_capacity(AutoScalingGroupName=<group>, DesiredCapacity=1) and poll the hook queue for a message whose LifecycleTransition is 'autoscaling:EC2_INSTANCE_LAUNCHING'. Observed: no message of any kind arrives; expected: one notification carrying the UUID token, the instance id, the group and the hook name, with the instance in Pending:Wait until CompleteLifecycleAction, and the matching EventBridge event on the second queue.
Replay: autoscaling__ec2__events__sqs.lifecycle-hook-sqs-target-without-role-rejected-and-with-role-notifies-queue-and-eventbridge.
