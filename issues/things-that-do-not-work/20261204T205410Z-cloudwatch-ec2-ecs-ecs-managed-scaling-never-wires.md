Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ec2__ecs.managed-scaling-target-capacity-above-100-rejected-and-tracking-alarm-unchanged
Issue-Key: cloudwatch__ec2__ecs.managed-scaling-target-capacity-above-100-rejected-and-tracking-alarm-unchanged|run#39|Timeout|w = _wiring()
Issue-Commit: d2984a87a201b7836aef6ce7dde001992451cf52

# cloudwatch__ec2__ecs: ECS managed scaling never wires a capacity provider into a target-tracking policy with its CapacityProviderReservation AlarmHigh, so the targetCapacity>100 refusal check never reaches a verdict

> _Note: this issue was identified against the code base at commit `d2984a87a201b7836aef6ce7dde001992451cf52`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateCapacityProvider

## Description
One net-new root cause, grounded in the failing check listed under `### cloudwatch__ec2__ecs` that is marked neither ALREADY FILED nor OWNED (the service's other failure is OWNED by 20261203T013225Z-cloudwatch-ec2-ecs-aws-ecs-cpureservation-and-memoryreservation.md). The open issue 20261115T073242Z-cloudformation-ecs-2-net-new-causes-managed-scaling.md records the same managed-scaling wiring defect for the `cloudformation__ecs` check set and does not carry this check's replay key, so it does not cover this check; a fixer should dedupe against it (and against the issue it itself names, 20261111T064629Z-cloudwatch-ec2-ecs-ecs-managed-scaling-never-creates-the-target-tracking.md).

Cause 1 of 1: an EC2_AUTOSCALING capacity provider with managedScaling ENABLED is never wired into the ECS-owned Auto Scaling target-tracking policy and its CloudWatch alarms, so the replay blocks on that wiring and the out-of-range targetCapacity refusal it exists to grade is never reached.

AWS: Smithy (ecs, AmazonEC2ContainerServiceV20141113) — CreateCapacityProvider/UpdateCapacityProvider take autoScalingGroupProvider (AutoScalingGroupProviderUpdate, carrying managedScaling.status and managedScaling.targetCapacity) and declare ClientException (client error, HTTP 400, defaulted); DescribeCapacityProviders is @readonly and returns capacityProviders including autoScalingGroupProvider.managedScaling, updateStatus and updateStatusReason. Recorded behavior: with managedScaling.status ENABLED, ECS itself creates exactly one TargetTrackingScaling policy on the referenced Auto Scaling group whose TargetTrackingConfiguration.TargetValue is the capacity provider's targetCapacity, and that policy owns a CloudWatch AlarmHigh with ComparisonOperator GreaterThanThreshold, Namespace "AWS/ECS/ManagedScaling", MetricName "CapacityProviderReservation", Dimensions exactly {CapacityProviderName: <capacity provider name>, ClusterName: <cluster name>} and Threshold equal to the targetCapacity; a valid UpdateCapacityProvider targetCapacity propagates to both the policy TargetValue and that alarm Threshold, and DescribeCapacityProviders then reports updateStatus "UPDATE_COMPLETE" with the new targetCapacity. targetCapacity must be an integer greater than 0 and at most 100: targetCapacity=101 is refused with error code ClientException and the message "The managed scaling target capacity value is invalid. Specify an integer greater than 0 and less than or equal to 100 and try again." — that whole sentence is fixed text with no variable parts — and the refusal leaves the capacity provider's stored targetCapacity and the downstream policy/alarm unchanged at the previous value with updateStatus "UPDATE_COMPLETE".

Emulator: the check is killed with `Error: Check timed out after 60.0s`, with no assertion reported, so nothing after the first bounded wait is exercised. That first wait polls autoscaling DescribePolicies for exactly one TargetTrackingScaling policy on the capacity provider's ASG with TargetValue 100 and a GreaterThanThreshold alarm at Threshold 100. Hypothesis (consistent with the related open issues above, which observed DescribePolicies returning an empty list for an ASG behind a managed-scaling capacity provider): the emulator creates no ECS-managed scaling policy and no CapacityProviderReservation alarm, so the poll can never satisfy, and the graded parts — the ClientException code and message for targetCapacity=101, the held targetCapacity of 80 with updateStatus UPDATE_COMPLETE, and the unchanged downstream policy/alarm during the watch window — are never reached.

Why: a client that enables managed scaling on a capacity provider gets no scaling at all — the ASG is never scaled by ECS, the AWS/ECS/ManagedScaling CapacityProviderReservation alarms it would monitor or alert on do not exist, and nothing in CloudWatch or Auto Scaling reflects the configured targetCapacity. A client that also relies on the 1..100 validation cannot distinguish a refused update from an accepted one, because the propagation path it would inspect does not exist.

Fix: the ECS CreateCapacityProvider/UpdateCapacityProvider handler and its capacity-provider state — when managedScaling.status is ENABLED, create (and on update retarget, on disable remove) the ECS-managed target-tracking policy on the referenced Auto Scaling group and its CapacityProviderReservation AlarmHigh/AlarmLow in the CloudWatch alarm state with the documented namespace, metric and dimensions — plus that handler's targetCapacity range validation emitting ClientException with AWS's exact message and leaving the stored configuration untouched.

Traces: cloudwatch__ec2__ecs.managed-scaling-target-capacity-above-100-rejected-and-tracking-alarm-unchanged.

## Evidence
Suite: service token `cloudwatch__ec2__ecs` 2/4 (50%), 2 failed; the other failure is OWNED, this one carries no OWNED/ALREADY FILED marker.

Expected (AWS): after CreateCapacityProvider with managedScaling {status: ENABLED, targetCapacity: 100} and association to the cluster, autoscaling DescribePolicies on the ASG returns exactly one TargetTrackingScaling policy with TargetValue 100.0, whose AlarmHigh (ComparisonOperator GreaterThanThreshold) reads Threshold 100.0, (Namespace, MetricName) == ("AWS/ECS/ManagedScaling", "CapacityProviderReservation") and Dimensions {CapacityProviderName: <cp>, ClusterName: <cluster>}; UpdateCapacityProvider to 80 propagates to both; UpdateCapacityProvider to 101 is refused with code "ClientException" and message "The managed scaling target capacity value is invalid. Specify an integer greater than 0 and less than or equal to 100 and try again.", DescribeCapacityProviders still reports targetCapacity 80 with updateStatus "UPDATE_COMPLETE", and every read during the watch window still reads 80.0/80.0; a later update to 90 propagates again.

Actual (mismatch, no assertion reached): `Error: Check timed out after 60.0s`. The 60 s budget is a per-run harness value, not a requirement; the requirement is that the managed-scaling wiring exists so the poll answers and the refusal can be graded.

## Steps to Reproduce
1. Create an EC2 Auto Scaling group from a launch template in a private subnet, then ecs CreateCapacityProvider with autoScalingGroupProvider {autoScalingGroupArn: <asg arn>, managedScaling: {status: ENABLED, targetCapacity: 100}, managedTerminationProtection: DISABLED} and associate it to a cluster with PutClusterCapacityProviders.
2. Poll autoscaling DescribePolicies(AutoScalingGroupName=<asg>) for exactly one TargetTrackingScaling policy, then cloudwatch DescribeAlarms on that policy's Alarms and read the GreaterThanThreshold alarm's Threshold, Namespace, MetricName and Dimensions. Observed: the wiring never appears.
3. ecs UpdateCapacityProvider(name=<cp>, autoScalingGroupProvider={managedScaling: {status: ENABLED, targetCapacity: 80}}) and confirm the policy TargetValue and the alarm Threshold both reach 80.
4. ecs UpdateCapacityProvider with targetCapacity=101 and read the error code and message (expect ClientException and "The managed scaling target capacity value is invalid. Specify an integer greater than 0 and less than or equal to 100 and try again.").
5. ecs DescribeCapacityProviders(capacityProviders=[<cp>]) and confirm targetCapacity is still 80 with updateStatus UPDATE_COMPLETE, and that repeated DescribePolicies/DescribeAlarms reads over the next minute still show 80.0/80.0.
6. Re-replay check cloudwatch__ec2__ecs.managed-scaling-target-capacity-above-100-rejected-and-tracking-alarm-unchanged.
