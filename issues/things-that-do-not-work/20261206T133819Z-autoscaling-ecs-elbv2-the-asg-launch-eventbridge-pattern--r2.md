Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery
Issue-Key: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery|_poll_for_message#26|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: b7006c5d2650f6236489770cb7b89bbdfd23bbbf

# autoscaling__ecs__elbv2: the ASG-launch EventBridge pattern differential STILL reaches no verdict — the mismatched/corrected detail-type check is killed at its 60 s cap

> _Note: this issue was identified against the code base at commit `b7006c5d2650f6236489770cb7b89bbdfd23bbbf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetDesiredCapacity

## Description
Cause 1 of 1: the mismatched-pattern / corrected-pattern delivery differential for Auto Scaling lifecycle events makes no observable progress against the emulator. The replay ends with 'Check timed out after 60.0s', so neither the negative control (a rule pinned to the wrong detail-type must receive nothing) nor the positive control (the SAME rule, corrected, must deliver the next launch) is ever graded, where the recording completed both inside a client-sized budget.

This check was previously claimed fixed. The resolved issues 20261129T000556Z-autoscaling-ecs-elbv2-the-asg-launch-eventbridge-pattern.md, 20261122T172353Z-autoscaling-ecs-elbv2-the-asg-launch-event-delivery.md and 20261118T145001Z-autoscaling-ecs-elbv2-the-eventbridge-negative-delivery-differential-4fe289.md all carried this same check id and the same 60 s timeout, and all are marked fixed; the check still reaches no verdict and the replay report marks it neither ALREADY FILED nor OWNED. A resolved issue does not cover a failure, so this is filed as the current, still-open divergence. The open issue 20261130T023848Z-autoscaling-ecs-elbv2-the-eventbridge-sqs-target-permission.md owns only the ECS Task State Change permission-boundary check, and 20261205T022742Z-autoscaling-ec2-events-sqs-the-asg-launch-event.md owns only the AutoScalingGroupName-filtering check in a different service grouping; neither covers this one.

AWS: Smithy (autoscaling) models SetDesiredCapacity with required AutoScalingGroupName and DesiredCapacity plus optional HonorCooldown, an empty output, and the errors ScalingActivityInProgress and ResourceContentionFault; DescribeAutoScalingGroups returns AutoScalingGroups[].Instances. The model states nothing about event publication or convergence timing, so that part is recorded behavior only: SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=false) on a group at desired 0 makes the group launch an instance which DescribeAutoScalingGroups then reports under AutoScalingGroups[0].Instances, and Auto Scaling publishes onto the account's DEFAULT event bus an event with "source": "aws.autoscaling", "detail-type": "EC2 Instance Launch Successful" and detail.AutoScalingGroupName equal to the group's name (the group name is a value taken from the request, not a fixed part of the envelope). An EventBridge rule whose pattern pins detail-type to 'EC2 Instance Terminate Successful' does NOT match that launch event, so its SQS target stays empty; re-PutRule'ing the SAME rule with detail-type 'EC2 Instance Launch Successful' makes the next scale-out's launch envelope arrive at that queue. Each awaited state (instance present, message absent, message delivered) becomes observable well inside a client-sized budget in the recording.

Emulator: no awaited state becomes observable at all. The check is cut off with 'Check timed out after 60.0s' having produced no observation of a launched instance, no non-delivery verdict for the wrong detail-type and no delivery of a corrected-pattern launch envelope. Hypothesis: either the group never materialises its instance promptly behind SetDesiredCapacity, or no aws.autoscaling 'EC2 Instance Launch Successful' event is ever published to the default bus, so nothing downstream of the scale-out can ever be judged; the replay output cannot distinguish the two because the first observation already never arrives.

Why: a client cannot rely on either half of EventBridge pattern matching for Auto Scaling lifecycle events against this emulator — it can neither confirm that a wrong detail-type is filtered out nor that correcting the rule starts delivery. Automation or a test suite that waits on an 'EC2 Instance Launch Successful' event hangs to its own timeout instead of succeeding or failing fast, and a negative-delivery assertion passes vacuously because an inert bus is indistinguishable from correct filtering.

Fix: whichever awaited component does not advance inside a client-sized budget — the instance-launch reconciliation behind SetDesiredCapacity / DescribeAutoScalingGroups in the autoscaling group state, and/or the publication of aws.autoscaling 'EC2 Instance Launch Successful' lifecycle events onto the default event bus and their delivery through the EventBridge rule-matching and SQS-target delivery path. It belongs in the autoscaling scaling-activity/lifecycle-event emitter and the EventBridge target-delivery component, not in the check.

Traces: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery.

## Evidence
Failing check: [mismatch] autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery
Error reported by the replay: "Check timed out after 60.0s" — no assertion verdict was produced.

Expected (AWS):
- After SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=false), DescribeAutoScalingGroups reports at least one entry in AutoScalingGroups[0].Instances.
- ReceiveMessage on the SQS target of the rule pinned to detail-type 'EC2 Instance Terminate Successful' yields NO envelope whose detail.AutoScalingGroupName is the group under test, for the whole observation window.
- After PutRule rewrites the SAME rule with detail-type 'EC2 Instance Launch Successful', scaling 0 -> 1 again yields an envelope on that queue with "source": "aws.autoscaling", "detail-type": "EC2 Instance Launch Successful" and detail.AutoScalingGroupName equal to the group name from the request.

Actual (emulator): the scenario is killed at the 60 s cap before any of these observations is made — no instance is observed under AutoScalingGroups[0].Instances, no non-delivery window is established for the mismatched pattern, and no 'EC2 Instance Launch Successful' envelope is ever received after the pattern is corrected, so the positive control that separates 'correctly filtered out' from 'never published at all' is never reached.

## Steps to Reproduce
1. ec2.CreateLaunchTemplate (AL2023 AMI from the SSM public parameter, t3.micro).
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=2, DesiredCapacity=0, VPCZoneIdentifier=<a subnet of the shared VPC>, LaunchTemplate={LaunchTemplateId, Version: $Latest}).
3. sqs.CreateQueue, read QueueArn via GetQueueAttributes.
4. events.PutRule(EventPattern={"source":["aws.autoscaling"],"detail-type":["EC2 Instance Terminate Successful"],"detail":{"AutoScalingGroupName":["<group>"]}}, State=ENABLED); sqs.SetQueueAttributes with a Policy allowing events.amazonaws.com sqs:SendMessage on the queue ARN condition-scoped to the rule ARN; events.PutTargets(Rule=<rule>, Targets=[{Id:"1", Arn:<queue arn>}]).
5. autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=false); poll DescribeAutoScalingGroups until AutoScalingGroups[0].Instances is non-empty; then poll sqs.ReceiveMessage expecting NO matching envelope.
6. events.PutRule the SAME rule with detail-type 'EC2 Instance Launch Successful'; SetDesiredCapacity(0), wait for Instances to empty, drain the queue, SetDesiredCapacity(1) and poll ReceiveMessage for the delivered launch envelope with detail-type 'EC2 Instance Launch Successful'.
Against the emulator the check never reaches any of these observations and is killed at the 60 s cap.
