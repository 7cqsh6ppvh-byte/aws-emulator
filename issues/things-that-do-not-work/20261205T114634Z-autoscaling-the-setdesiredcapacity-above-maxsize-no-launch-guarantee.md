Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched|_holds_for#13|Timeout|raise AssertionError(f"{description} stopped holding; observed {val!r}")
Issue-Commit: d0942557a215cf08f60bfda7df5c25c69c0bf30b

# autoscaling: the SetDesiredCapacity-above-MaxSize no-launch guarantee still reaches no verdict — neither the inert refusal nor the legal scale-out is observable

> _Note: this issue was identified against the code base at commit `d0942557a215cf08f60bfda7df5c25c69c0bf30b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetDesiredCapacity

## Description
One net-new root cause in the autoscaling crate, grounded in the only autoscaling-family failing check of this run that is NOT marked "ALREADY FILED" and NOT marked "OWNED by" an open issue.

=== Cause 1 of 1: a group's SetDesiredCapacity capacity bound is unobservable end-to-end — the group never reaches its initial InService capacity, so neither the above-MaxSize refusal's inertness nor the legal scale-out can be graded. Failing check: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched ===

AWS: SetDesiredCapacity (Smithy, com.amazonaws.autoscaling#AutoScaling_2011_01_01: input SetDesiredCapacityType — required AutoScalingGroupName XmlStringMaxLen255 @length 1..255, required DesiredCapacity AutoScalingGroupDesiredCapacity (integer), optional HonorCooldown; empty output; modeled errors ScalingActivityInProgressFault errorKind client httpError 400 awsQueryError ScalingActivityInProgress, ResourceContentionFault errorKind server httpError 500 awsQueryError ResourceContention). A requested capacity above the group's stored MaxSize is refused — recorded behavior only, since ValidationError is the service's common query-protocol client refusal and is not modeled on this operation: HTTP 400, Error Code "ValidationError", Message "New SetDesiredCapacity value <DesiredCapacity> is above max value <MaxSize> for the AutoScalingGroup." The fixed text is "New SetDesiredCapacity value " … " is above max value " … " for the AutoScalingGroup."; its only two variable parts are the DesiredCapacity the request carried and the group's stored MaxSize — never numbers copied from one recording. That refusal is INERT: DescribeAutoScalingGroups keeps reporting the previous DesiredCapacity and the identical set of instance ids, and no launch or termination is started at any later instant. The same call one unit lower (DesiredCapacity == MaxSize) must really scale out: a NEW instance id appears, reaches Instances[].LifecycleState "InService", the pre-existing id is retained (an addition, not a replacement), and EC2 DescribeInstances reports the new id with State.Name "running". The group's setup capacity (MinSize=0/MaxSize=2/DesiredCapacity=1) must itself converge to one InService instance before any of that.

Emulator: the whole scenario produces no verdict. The replay reports only "Check timed out after 60.0s" — no DescribeAutoScalingGroups observation of the setup instance reaching InService, no 400/ValidationError body, no post-refusal state read, and no second InService instance after the legal change appear anywhere in the output. The refusal sentence itself exists in the crate (capacity_outside_bounds_message in src/state.rs, called from src/ops/set_desired_capacity.rs), and the crate settles instance moves on a ZERO span (LIFECYCLE_TRANSITION = Duration::ZERO, LAUNCH_TRANSITION = LIFECYCLE_TRANSITION in src/state.rs), so every move in this scenario is meant to be readable on the very next describe — nothing here waits on a real provisioning clock. Hypothesis: the group's capacity reconciliation does not materialise the launch onto the next DescribeAutoScalingGroups (or keeps re-deriving it so a read never reaches a steady "DesiredCapacity=N, one InService id"), and that stall consumes the window before the refusal is ever issued.

Why: a client relying on AWS's behavior cannot establish the one property the bound exists for — that a mis-sized capacity change changed nothing. An operator retrying SetDesiredCapacity after a 400 must know the group did not partially scale, and must know a legal change still scales out by adding an instance rather than replacing the existing one. Against this emulator a client polling for the first or the second InService instance hangs indefinitely, and cannot distinguish a correctly-refusing group from a group that has stopped reconciling capacity at all.

Fix: the autoscaling crate's group capacity-reconciliation component plus the SetDesiredCapacity handler's bound check — the refused path must leave group state (DesiredCapacity, Instances) untouched and start no launch/termination activity, and an accepted capacity change must materialise its launch and the instance's Pending→InService move so the FIRST following DescribeAutoScalingGroups reports it, with the launched id resolvable in the EC2 store as "running".

Related but NOT covering (neither carries this run's replay key for this check): open issues 20261205T095925Z-autoscaling-3-net-new-causes-the-two-launching.md and 20261126T012541Z-autoscaling-the-setdesiredcapacity-capacity-bound-rejection-scenarios-never.md. The FIXED issue 20261204T113224Z-autoscaling-2-net-new-causes-the-lifecycle-hook.md also claimed this scenario; it is failing again with the identical "Check timed out after 60.0s", so that fix did not make the cycle observable (the call is not refused here — it is never reached, so this is not a reopened refusal).

Traces: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched.

## Evidence
Behavioral replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 472/486 checks passed (97.1%), 13 mismatched + 1 errored, 0 unloadable; the emulator is up and answering (autoscaling 278/282, autoscaling__ec2 35/35, autoscaling__ec2__elbv2 61/61). Every other autoscaling-family failure in this run is marked "OWNED by" an open issue; this check is the only one that is not.

[mismatch] autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched
Replay error: "Check timed out after 60.0s" — no assertion verdict and no response body produced.

Expected (AWS):
  - CreateAutoScalingGroup(MinSize=0, MaxSize=2, DesiredCapacity=1) converges to exactly one instance with Instances[].LifecycleState == "InService"; DescribeAutoScalingGroups reports MaxSize == 2.
  - SetDesiredCapacity(DesiredCapacity=5, HonorCooldown=false) -> HTTP 400, Error Code "ValidationError", Message "New SetDesiredCapacity value 5 is above max value 2 for the AutoScalingGroup." Fixed text: "New SetDesiredCapacity value " / " is above max value " / " for the AutoScalingGroup."; variable parts: the request's DesiredCapacity (5 in this run) and the group's stored MaxSize (2 in this run).
  - After the refusal, repeated reads over a 120 s absence window: DesiredCapacity stays 1 and the id set in InService/Pending/Pending:Wait stays exactly the pre-refusal set (no launch, no termination).
  - SetDesiredCapacity(DesiredCapacity=2, HonorCooldown=false) -> two instances reach "InService"; the original id is still present and the new id is "running" in ec2.DescribeInstances.

Actual (emulator): none of those observations is produced — the check is killed at the 60 s replay cap. The refusal wording is implemented in the crate (capacity_outside_bounds_message, src/state.rs; call site src/ops/set_desired_capacity.rs), so the divergence is in the surrounding group state never becoming observable, not in the message text.

Supporting source facts (for the fixer, not requirements): services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/state.rs declares LIFECYCLE_TRANSITION = Duration::ZERO and LAUNCH_TRANSITION = LIFECYCLE_TRANSITION, i.e. the crate intends every instance move in this scenario to be readable on the next describe, yet the replay never reaches the first InService observation.

## Steps to Reproduce
Setup: ssm.GetParameter(Name=/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64) for the AMI; ec2.CreateLaunchTemplate(LaunchTemplateData={ImageId=<that AMI>, InstanceType=t3.micro}); two "available" subnets of the shared-network VPC in AZs offering t3.micro for VPCZoneIdentifier.

1. autoscaling.CreateAutoScalingGroup(AutoScalingGroupName=<name>, LaunchTemplate={LaunchTemplateName=<template>, Version=$Latest}, MinSize=0, MaxSize=2, DesiredCapacity=1, VPCZoneIdentifier="<subnet-a>,<subnet-b>", HealthCheckGracePeriod=0).
2. Poll autoscaling.DescribeAutoScalingGroups(AutoScalingGroupNames=[<name>]) until exactly one Instances[] entry reports LifecycleState "InService"; assert MaxSize == 2.
3. autoscaling.SetDesiredCapacity(AutoScalingGroupName=<name>, DesiredCapacity=5, HonorCooldown=false) -> expect HTTP 400 Error Code "ValidationError", Message "New SetDesiredCapacity value 5 is above max value 2 for the AutoScalingGroup."
4. Re-read DescribeAutoScalingGroups repeatedly for ~120 s: DesiredCapacity must stay 1 and the set of ids in InService/Pending/Pending:Wait must stay exactly the pre-refusal set.
5. autoscaling.SetDesiredCapacity(AutoScalingGroupName=<name>, DesiredCapacity=2, HonorCooldown=false) -> poll until TWO instances report "InService"; the original id must still be present and the new id must report State.Name "running" from ec2.DescribeInstances.

Against the emulator the run reaches no verdict and is killed at the 60 s replay cap.
