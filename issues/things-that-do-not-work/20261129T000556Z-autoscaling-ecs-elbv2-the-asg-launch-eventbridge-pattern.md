Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery
Issue-Key: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery|_poll_for_message#26|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 2b5b0d64805a8767f888b0844559aeef92832fb5

# autoscaling__ecs__elbv2: the ASG-launch EventBridge pattern differential still reaches no verdict — the check is killed at its 60 s cap

> _Note: this issue was identified against the code base at commit `2b5b0d64805a8767f888b0844559aeef92832fb5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetDesiredCapacity

## Description
Cause 1 of 1: the mismatched-pattern / corrected-pattern delivery differential for Auto Scaling lifecycle events makes no observable progress against the emulator — the replay ends with 'Check timed out after 60.0s' and neither the negative control (no delivery for a wrong detail-type) nor the positive control (delivery after the rule is corrected) is ever reached, where the recording completed.

AWS: SetDesiredCapacity(AutoScalingGroupName=<group>, DesiredCapacity=1, HonorCooldown=false) makes the group launch an instance, which DescribeAutoScalingGroups reports under AutoScalingGroups[0].Instances, and Auto Scaling publishes an event with source 'aws.autoscaling', detail-type 'EC2 Instance Launch Successful' and detail.AutoScalingGroupName == the group's name. An EventBridge rule whose pattern pins detail-type to 'EC2 Instance Terminate Successful' must NOT receive that launch event at its SQS target; re-PutRule'ing the SAME rule with detail-type 'EC2 Instance Launch Successful' must then deliver the next launch to the queue. Recorded behavior only for the end-to-end timing — the per-API shapes are the standard autoscaling/events/sqs ones and no Smithy model states a convergence deadline; what the recording shows is that each awaited state (instance present, message absent, message delivered) becomes observable well inside a client-sized budget.

Emulator: no awaited state becomes observable at all inside the replay budget — the check is cut off at 60 s with no delivery/non-delivery verdict and no observation of a launched instance, so nothing downstream of the scale-out can be judged.

Why: a client cannot rely on either half of EventBridge pattern matching for Auto Scaling lifecycle events: it can neither confirm that a wrong detail-type is filtered out nor that a corrected rule delivers. Automation that waits on an 'EC2 Instance Launch Successful' event hangs indefinitely instead of either succeeding or failing fast.

Fix: whichever of the awaited components does not advance inside a client-sized budget — the instance-launch simulation behind SetDesiredCapacity/DescribeAutoScalingGroups in the autoscaling group-reconciliation state, and/or the EventBridge publication of aws.autoscaling 'EC2 Instance Launch Successful' events to an SQS target. Hypothesis: the group does not materialise its instance promptly, so no lifecycle event is ever emitted for a rule to match.

Related already-filed work: the resolved issue 20261118T145001Z-autoscaling-ecs-elbv2-the-eventbridge-negative-delivery-differential-4fe289.md (and 20261122T172353Z-autoscaling-ecs-elbv2-the-asg-launch-event-delivery.md) covered this same check and the same 60 s timeout; both are marked fixed, yet the check still reaches no verdict, and the replay report marks it neither ALREADY FILED nor OWNED. A resolved issue does not cover this failure, so it is filed here as the current, still-open divergence.

Traces: autoscaling__ecs__elbv2.autoscaling-event-rule-mismatched-pattern-no-delivery.

## Evidence
Expected: after SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=false), DescribeAutoScalingGroups reports at least one entry in AutoScalingGroups[0].Instances; ReceiveMessage on the SQS target of the rule pinned to detail-type 'EC2 Instance Terminate Successful' yields no envelope whose detail.AutoScalingGroupName is the group; then, after PutRule re-writes the same rule with detail-type 'EC2 Instance Launch Successful' and the group is scaled 0 → 1 again, ReceiveMessage yields an envelope with detail-type == 'EC2 Instance Launch Successful' and detail.AutoScalingGroupName == the group.
Actual: Error: Check timed out after 60.0s — no instance observation and no delivery or non-delivery verdict was produced.

## Steps to Reproduce
1. CreateLaunchTemplate (AL2023 AMI, t3.micro); CreateAutoScalingGroup(MinSize=0, MaxSize=2, DesiredCapacity=0) in a subnet of the shared VPC.
2. CreateQueue and SetQueueAttributes with a Policy allowing events.amazonaws.com sqs:SendMessage for the rule ARN.
3. PutRule with EventPattern {"source":["aws.autoscaling"],"detail-type":["EC2 Instance Terminate Successful"],"detail":{"AutoScalingGroupName":["<group>"]}} and PutTargets with the queue ARN.
4. SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=false) and poll DescribeAutoScalingGroups for Instances, then ReceiveMessage for ~60 s expecting NO matching envelope.
5. PutRule the same rule with detail-type 'EC2 Instance Launch Successful', scale to 0, wait for the instance to go away, drain the queue, scale back to 1 and poll ReceiveMessage for the delivered launch envelope. Observe that the scenario never reaches any of these observations against the emulator.
