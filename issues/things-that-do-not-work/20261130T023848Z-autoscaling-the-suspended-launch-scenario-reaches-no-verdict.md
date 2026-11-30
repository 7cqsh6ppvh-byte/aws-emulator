Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling.suspended-launch-process-blocks-launch
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling.suspended-launch-process-blocks-launch|_assert_stays_false#19|Timeout|time.sleep(interval_s)
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# autoscaling: the suspended-Launch scenario reaches no verdict — suspend/record/resume/converge never completes inside the replay window

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SuspendProcesses

## Description
Cause 1 of 1: the Launch-process suspension scenario never reaches a verdict against the emulator.

AWS: SuspendProcesses(AutoScalingGroupName, ScalingProcesses=["Launch"]) suspends only the named process; DescribeAutoScalingGroups then reports it in SuspendedProcesses as {ProcessName: "Launch", SuspensionReason: ...}. While Launch is suspended, SetDesiredCapacity still RECORDS the intent — DescribeAutoScalingGroups reports the new DesiredCapacity — but Auto Scaling launches NO instance, so the group's Instances list stays empty for as long as the suspension holds. ResumeProcesses(["Launch"]) removes it from SuspendedProcesses and the group then launches to reach DesiredCapacity, the new instance settling at LifecycleState "InService". The Smithy model carries only the request/response shapes for this (ScalingProcesses, SuspendedProcesses{ProcessName, SuspensionReason}); the suppression/resume semantics are AWS documented behavior, so the ordering above is recorded/documented behavior rather than a modeled constraint.

Emulator: the check is killed with "Check timed out after 60.0s" and produces no verdict at all. That is the only observable: no assertion in the scenario ever reported. Consequently the part of the contract that can only be graded AFTER the suspension hold — ResumeProcesses clearing SuspendedProcesses and the group then actually launching one instance to InService — is never exercised, while every other autoscaling check in this suite settles inside the same window. Hypothesis: the emulator does not drive this group through suspend -> record -> resume -> launch promptly enough for the sequence to settle (the post-resume reconciliation in particular), so the scenario cannot be graded.

Why: a client that suspends Launch to freeze a group during maintenance, bumps DesiredCapacity, then resumes, relies on (a) the suspension being visible and suppressing launches and (b) the resume promptly reconciling the group to the recorded desired capacity. Against the emulator neither half of that round trip is observable, so deployment tooling that gates on "Launch resumed and capacity restored" cannot be validated and may hang on a group that never converges.

Fix: the autoscaling SuspendProcesses/ResumeProcesses handlers and the group's capacity-reconciliation path (the simulated launch loop that must skip a group whose Launch process is suspended and must create the missing instance, advancing it to InService, as soon as it is resumed). The reconciliation must settle on the same timescale as the rest of the service's state transitions.

Traces: autoscaling.suspended-launch-process-blocks-launch (the only failing autoscaling check in this run not already owned by an open issue).

## Evidence
Failing check: [mismatch] autoscaling.suspended-launch-process-blocks-launch
Error reported by the replay: "Check timed out after 60.0s" — no assertion verdict, no response body.

Expected (AWS): after SuspendProcesses(["Launch"]) DescribeAutoScalingGroups.SuspendedProcesses contains ProcessName "Launch"; SetDesiredCapacity(DesiredCapacity=1) leaves DesiredCapacity=1 with Instances == []; after ResumeProcesses(["Launch"]) "Launch" is gone from SuspendedProcesses and the group reports exactly one instance with LifecycleState "InService".

Actual (emulator): the scenario is cut off before any of those states can be confirmed; the post-resume convergence to one InService instance is never observed.

## Steps to Reproduce
1. ec2.CreateLaunchTemplate with an Amazon Linux 2023 AMI and t3.micro.
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=2, DesiredCapacity=0, LaunchTemplate=<that template>, VPCZoneIdentifier=<two subnets>).
3. autoscaling.SuspendProcesses(AutoScalingGroupName=<group>, ScalingProcesses=["Launch"]) and confirm DescribeAutoScalingGroups reports it under SuspendedProcesses.
4. autoscaling.SetDesiredCapacity(AutoScalingGroupName=<group>, DesiredCapacity=1) and confirm DesiredCapacity==1 while Instances stays empty.
5. autoscaling.ResumeProcesses(AutoScalingGroupName=<group>, ScalingProcesses=["Launch"]) and poll DescribeAutoScalingGroups until exactly one instance reports LifecycleState "InService".
Against the emulator the sequence never reaches step 5's verdict: the check is killed at the 60 s cap.
