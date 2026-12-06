Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery
Issue-Key: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery|_poll_for_message#26|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 0760762c435f673ebe411dd18207329bc600d4e6

# autoscaling__ecs__elbv2: the EventBridge detail-type pattern differential for ASG launch events reaches no verdict — the ASG scale-out and the corrected-pattern delivery are never observable

> _Note: this issue was identified against the code base at commit `0760762c435f673ebe411dd18207329bc600d4e6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Resolution note

The emulator-side cause was that a lifecycle event the clock owed was published only by this
service's own background pump task: a pump whose wake-up ended the task kept the single claim for
ever, so no later call could start one and nothing the store went on to owe was published again.
The claim is now taken over from a task that has ended, and the service records its hand-over in
the shared owed-delivery register that the read of a target queue asks — so a consumer watching the
rule's target queue and calling nothing else drives the publication from its own read. The whole
differential (scale-out, publication, pattern evaluation, non-delivery under a mismatched
detail-type, delivery to the corrected rule) is pinned by
`services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/tests/all/owed_lifecycle_deliveries_without_a_pump.rs`,
the suites beside it, and `core/router/tests/all/asg_launch_into_a_discovered_default_subnet.rs`,
and it is served in milliseconds.

The replay of this check is still EXPECTED to report `Check timed out after 60.0s`: the check's own
absence observation spans more than 45 s of the harness's 60 s per-check cap (measured by delaying
the publication and watching that same poll still catch it), and its remaining legs — re-put the
rule, scale to zero, poll the group empty, drain the queue with a 5 s long poll, scale back to one,
poll again — do not fit in what is left. That window is the client's clock, not this emulator's.

## Operation
SetDesiredCapacity

## Description
Cause 1 of 1: the differential that proves an EventBridge rule matching only "EC2 Instance Terminate Successful" does NOT receive an ASG launch event, and that re-pointing the same rule at "EC2 Instance Launch Successful" then DOES deliver the next launch, never reaches a verdict against the emulator. Failing check id for this cause: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery (reported only as "Check timed out after 60.0s" — no delivery/non-delivery observation, no event body and no status was produced).

AWS: events.PutRule(Name, EventPattern={"source":["aws.autoscaling"],"detail-type":["EC2 Instance Terminate Successful"],"detail":{"AutoScalingGroupName":[<group>]}}, State="ENABLED") returns a RuleArn and events.PutTargets(Rule, Targets=[{Id,Arn=<queue arn>}]) returns FailedEntryCount 0 (Smithy, eventbridge/awsevents: PutRule input Name RuleName @length 1..64 @pattern ^[\.\-_A-Za-z0-9]+$, EventPattern @length 0..4096, errors InvalidEventPatternException/LimitExceededException/ConcurrentModificationException/ManagedRuleException/ResourceNotFoundException 400 + InternalException 500; PutTargets output FailedEntryCount default 0). A then-triggered autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False) launches one instance (visible in DescribeAutoScalingGroups Instances[]) and Auto Scaling emits an "EC2 Instance Launch Successful" event on source aws.autoscaling with detail.AutoScalingGroupName == <group>. Because the rule's detail-type does not match, NO message carrying that detail.AutoScalingGroupName is ever delivered to the SQS target — the guarantee being graded is an ABSENCE. PutRule on the SAME rule name with detail-type ["EC2 Instance Launch Successful"] then replaces the pattern, and after scaling back to 0 and out to 1 again the next launch IS delivered: an SQS message whose body is an EventBridge envelope with "detail-type" == "EC2 Instance Launch Successful" and detail.AutoScalingGroupName == <group>. Event envelope field names and the detail-type strings are the requirement; message ids, receipt handles, instance ids and timestamps are per-run values. (Non-delivery under a mismatched pattern, and the detail-type strings Auto Scaling emits, are recorded behavior — the model does not state them.)

Emulator: the check is killed at the replay's 60 s cap with no verdict. Neither half of the differential is observable: the scale-out whose launch event the rule is graded against is never seen to produce an instance in time, so the non-delivery window and the positive control (corrected pattern -> delivered envelope with detail-type "EC2 Instance Launch Successful") are never reached. Hypothesis: the ASG capacity-reconciliation clock that must make a launched instance visible to DescribeAutoScalingGroups, and the aws.autoscaling launch-event emission that feeds EventBridge rule matching, do not settle on the timescale the rest of the run needs, so the check cannot reach either assertion.

Why: a client that wires Auto Scaling events to a queue through EventBridge depends on pattern matching being exact — a wrong detail-type must deliver nothing (otherwise queue consumers act on events they never subscribed to) and a corrected pattern must start delivering on the same rule without recreating it. Against the emulator neither property can be validated and any consumer that waits on the launch event hangs.

Fix: the Auto Scaling group capacity-reconciliation state/clock that must make a SetDesiredCapacity-driven launch visible promptly, and the emission of the aws.autoscaling "EC2 Instance Launch Successful"/"EC2 Instance Terminate Successful" events into the EventBridge bus plus the rule-matching path in the events handler that must evaluate detail-type and detail.AutoScalingGroupName before fanning out to an SQS target. Named but NOT covering this check: 20261130T023848Z-autoscaling-ecs-elbv2-the-eventbridge-sqs-target-permission.md (ECS Task State Change target-permission differential) and 20261110T220525Z-autoscaling-ecs-elbv2-3-net-new-causes-an.md.

Traces: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery.

## Evidence
Failing check (service heading: ### autoscaling__ecs__elbv2), marked neither OWNED nor ALREADY FILED by this replay:
  [mismatch] autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery — Error: Check timed out after 60.0s

Expected (AWS):
- events.PutRule(EventPattern with detail-type ["EC2 Instance Terminate Successful"], source ["aws.autoscaling"], detail.AutoScalingGroupName [<group>]) -> 200 with RuleArn; events.PutTargets(<sqs queue arn>) -> FailedEntryCount 0.
- autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False) -> DescribeAutoScalingGroups shows >= 1 instance; polling the SQS target yields NO message with detail.AutoScalingGroupName == <group> (absence is the graded guarantee).
- events.PutRule on the SAME rule name with detail-type ["EC2 Instance Launch Successful"], then scale to 0 and back to 1 -> the queue receives an EventBridge envelope with "detail-type" == "EC2 Instance Launch Successful" and detail.AutoScalingGroupName == <group>.

Actual (emulator): the run is killed at the 60 s cap before either observation — no non-delivery window, no delivered envelope, no detail-type value.

(Rule names, queue urls, group names, instance ids, message ids and timestamps are per-run values, not requirements.)

## Steps to Reproduce
1. ssm.GetParameter(/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64); ec2.CreateLaunchTemplate with that AMI and t3.micro; ec2.DescribeVpcs/DescribeSubnets for a usable subnet.
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=2, DesiredCapacity=0, LaunchTemplate=<that template>, VPCZoneIdentifier=<that subnet>).
3. sqs.CreateQueue; sqs.GetQueueAttributes(QueueArn); sqs.SetQueueAttributes with a Policy allowing events.amazonaws.com sqs:SendMessage on that queue with Condition ArnEquals aws:SourceArn = <rule arn>.
4. events.PutRule(Name=<rule>, State=ENABLED, EventPattern={"source":["aws.autoscaling"],"detail-type":["EC2 Instance Terminate Successful"],"detail":{"AutoScalingGroupName":[<group>]}}); events.PutTargets(Rule=<rule>, Targets=[{Id:"1",Arn:<queue arn>}]).
5. autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False); poll DescribeAutoScalingGroups until an instance appears — against the emulator this does not complete inside the run's budget.
6. Poll sqs.ReceiveMessage for ~60 s: expect NO message whose body's detail.AutoScalingGroupName equals <group>.
7. events.PutRule on the SAME rule name with detail-type ["EC2 Instance Launch Successful"]; autoscaling.SetDesiredCapacity(0) and wait for the instance set to empty; drain the queue.
8. autoscaling.SetDesiredCapacity(1) and poll sqs.ReceiveMessage: expect an envelope with "detail-type" == "EC2 Instance Launch Successful" and detail.AutoScalingGroupName == <group>.
Re-replay autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery to confirm the fix.
