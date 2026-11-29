Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ec2__events__sqs.xsvc-autoscaling-1-filtered-by-group-name
Issue-Key: autoscaling__ec2__events__sqs.xsvc-autoscaling-1-filtered-by-group-name|_drain_raw#20|Timeout|msgs = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10,
Issue-Commit: dcb0807f5237a994ea8358a0bc9b0b1710b627de

# autoscaling__ec2__events__sqs: the AutoScalingGroupName-filtered launch-event differential reaches no verdict — the check is killed at its 60 s cap with no launch event and no group instance observed

> _Note: this issue was identified against the code base at commit `dcb0807f5237a994ea8358a0bc9b0b1710b627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAutoScalingGroup

## Description
ONE root cause, grounded in the only failing check under the `autoscaling__ec2__events__sqs` heading (4/5 passed). The replay marks it neither ALREADY FILED nor OWNED by an open issue.

=== Cause 1 of 1: a group created with DesiredCapacity=1 produces no observable launch and no aws.autoscaling launch event, so the group-name-filtered vs. prefix-filtered delivery differential never reaches a verdict ===

AWS: CreateAutoScalingGroup(AutoScalingGroupName=<g>, MinSize=0, MaxSize=1, DesiredCapacity=1, LaunchTemplate=..., VPCZoneIdentifier=<subnet>) makes the group launch one instance, which DescribeAutoScalingGroups reports under AutoScalingGroups[0].Instances[].InstanceId, and Auto Scaling publishes one EventBridge event per launch with `source` `aws.autoscaling`, `detail-type` `EC2 Instance Launch Successful`, `detail.AutoScalingGroupName` equal to the group's name, `detail.EC2InstanceId` equal to the launched instance, and `resources` exactly {the group's AutoScalingGroupARN, `arn:aws:ec2:<region>:<account>:instance/<instance-id>`}. A rule whose pattern pins `detail.AutoScalingGroupName` to ONE group name must receive that group's launch and never a sibling group's; a rule pinning the same member with a `{"prefix": ...}` operand that both names share must receive both; and the one event that matches both rules must reach both SQS targets as ONE event (same envelope `id`). Recorded behavior only for the end-to-end convergence — no Smithy model states a deadline — but what the recording shows is that each awaited state (the group listing its instance, the control queue holding both groups' launch events, the filtered queue holding only the named group's) becomes observable well inside a client-sized budget.

Emulator: no awaited state becomes observable at all. The replay ends with `Check timed out after 60.0s`: the rules are created and confirmed live by a control event on each queue, both groups are created, and then neither the prefix-filtered control queue nor the group-name-filtered queue ever yields an `EC2 Instance Launch Successful` envelope and no group instance observation is reached, so neither the positive delivery nor the negative (sibling-group non-delivery) half of the differential is ever judged. The harness's 60 s cap is the only diagnosis the replay carries; which component stalls is not distinguishable from the report. Hypothesis: the group does not materialise its instance promptly, so no `aws.autoscaling` lifecycle event is emitted for either rule to match.

Why: a client cannot rely on either half of EventBridge pattern matching for Auto Scaling lifecycle events — it can neither confirm that a sibling group's launch is filtered out by an `AutoScalingGroupName` operand nor that its own group's launch is delivered, and it cannot confirm that one event reaching two rules keeps one envelope id. Automation that waits on `EC2 Instance Launch Successful` hangs instead of either succeeding or failing fast.

Fix: whichever awaited component does not advance inside a client-sized budget — the instance-launch reconciliation behind CreateAutoScalingGroup/DescribeAutoScalingGroups in the autoscaling group state, and/or the EventBridge publication of `aws.autoscaling` `EC2 Instance Launch Successful` events (with their `detail.AutoScalingGroupName`, `detail.EC2InstanceId` and two-element `resources` list) to SQS rule targets.

Related already-filed work, none of which carries this check's replay key: 20261129T000556Z-autoscaling-ecs-elbv2-the-asg-launch-eventbridge-pattern.md reports the same stalled `EC2 Instance Launch Successful` publication with the same 60 s timeout, but for a SetDesiredCapacity-driven check under the `autoscaling__ecs__elbv2` heading, so it is a different work item and a different service token; 20261128T230008Z-autoscaling-ec2-events-sqs-a-launching-lifecycle-hook.md is under this same heading but is about a launching LIFECYCLE HOOK publishing no notification, not about the group's own launch event reaching an EventBridge rule. A fix to either closes neither this cause nor its differential, though they plausibly share the launch-simulation seam.

Traces: autoscaling__ec2__events__sqs.xsvc-autoscaling-1-filtered-by-group-name.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1641/1931 passed (85.0%), 247 mismatched, 43 errored, 0 skipped, bootstrap_signal false. Per-service line `autoscaling__ec2__events__sqs 4/5 (80%) 1 failed`; this check [mismatch], not ALREADY FILED and not OWNED.

[mismatch] autoscaling__ec2__events__sqs.xsvc-autoscaling-1-filtered-by-group-name
  Error: Check timed out after 60.0s

The check gets as far as standing up its fixture and proving both rules live (each rule carries an `$or` branch on a control event with a per-run nonce, and the check waits for those control events on both queues before scaling), then creates two groups <base>-a and <base>-b with MinSize=0/MaxSize=1/DesiredCapacity=1 from per-group launch templates, and polls:
  - the prefix-filtered control queue for launch events whose detail.AutoScalingGroupName covers BOTH groups,
  - the group-name-filtered queue for the launch event of <base>-a only.

EXPECTED (AWS): the control queue holds one `EC2 Instance Launch Successful` envelope per group (detail.AutoScalingGroupName in {<base>-a, <base>-b}); the filtered queue holds ONLY <base>-a's; for each group DescribeAutoScalingGroups lists exactly one instance whose id equals the envelope's detail.EC2InstanceId; the envelope's `resources` is exactly {the group's AutoScalingGroupARN, arn:aws:ec2:<region>:<account>:instance/<that-instance>}; and the envelope id seen on the filtered queue equals the one the control queue saw for <base>-a.
ACTUAL (emulator): the replay is cut off at the 60 s cap having produced none of these observations — no launch envelope on either queue and no instance listed for either group. Group names, subnet/VPC ids, instance ids and envelope ids are per-run values; the requirement is that each awaited state becomes observable.

No Smithy error or shape is implicated: every API call the check makes before the wait (CreateVpc/CreateSubnet, CreateLaunchTemplate, CreateQueue/SetQueueAttributes, PutRule/PutTargets, CreateAutoScalingGroup) is accepted, and the control-event barrier on both queues proves the EventBridge→SQS target path itself works for a PutEvents-sourced event. What is missing is the service-sourced `aws.autoscaling` launch event (and the instance that would cause it).

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1 and re-run the check id in trace_ids (report heading `autoscaling__ec2__events__sqs`).
2. Or directly, against the emulator:
   a. CreateVpc + CreateSubnet in an AZ that offers t3.micro; read the AMI id from the public SSM parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 and CreateLaunchTemplate (t3.micro, that AMI) once per group.
   b. CreateQueue Qf and Qc; SetQueueAttributes on each with a Policy allowing events.amazonaws.com sqs:SendMessage for the rule ARN that targets it.
   c. PutRule Rf with EventPattern {"$or":[{"source":["aws.autoscaling"],"detail-type":["EC2 Instance Launch Successful"],"detail":{"AutoScalingGroupName":["<base>-a"]}},{"source":["sim2real.control"],"detail":{"nonce":["<n1>"]}}]} → PutTargets Qf; PutRule Rc with the same shape but detail.AutoScalingGroupName [{"prefix":"<base>-"}] and nonce <n2> → PutTargets Qc. PutEvents the two control events and confirm each queue receives its own, so the rule/target path is proven live.
   d. CreateAutoScalingGroup for <base>-a and <base>-b, each MinSize=0, MaxSize=1, DesiredCapacity=1, VPCZoneIdentifier=<subnet>.
   e. Poll ReceiveMessage on Qc expecting one `EC2 Instance Launch Successful` envelope for EACH group, and on Qf expecting ONLY <base>-a's; poll DescribeAutoScalingGroups for each group expecting exactly one entry under Instances. Observed: none of these ever becomes observable, and the replay is killed at the 60 s cap.
3. Once launches and launch events are produced, assert the differential: Qf must never hold an envelope whose detail.AutoScalingGroupName is <base>-b; each control envelope's detail.EC2InstanceId must equal the id its group lists; `resources` must be exactly the group ARN plus arn:aws:ec2:<region>:<account>:instance/<instance-id>; and <base>-a's envelope id must be identical on Qf and Qc (one event, two rules).
