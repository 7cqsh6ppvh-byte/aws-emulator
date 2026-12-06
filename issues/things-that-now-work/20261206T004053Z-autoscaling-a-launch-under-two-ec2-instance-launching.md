Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting|_holds_for#18|Timeout|val = fn()
Issue-Commit: 81d0d972f3e03415448dae6838d43f0ebc1da2b0

# autoscaling: a launch under two EC2_INSTANCE_LAUNCHING hooks is never observably held at Pending:Wait, so the consumed-action CompleteLifecycleAction refusal and the final admission are never reachable

> _Note: this issue was identified against the code base at commit `81d0d972f3e03415448dae6838d43f0ebc1da2b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteLifecycleAction

## Description
One net-new root cause in the autoscaling crate, grounded in the only autoscaling-family failing check of this replay that is neither marked "ALREADY FILED" nor "OWNED by" an open issue.

=== Cause 1 of 1: a SetDesiredCapacity-driven launch on a group carrying TWO EC2_INSTANCE_LAUNCHING lifecycle hooks never becomes observable at LifecycleState "Pending:Wait", so neither the per-hook release, nor the refusal of a replayed CompleteLifecycleAction, nor the final admission to InService can be observed at all. Failing check: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting ===

AWS: PutLifecycleHook (Smithy: PutLifecycleHookType — required LifecycleHookName AsciiStringMaxLen255 @length 1..255 @pattern ^[A-Za-z0-9\-_\/]+$ and AutoScalingGroupName XmlStringMaxLen255, optional LifecycleTransition, HeartbeatTimeout, DefaultResult LifecycleActionResult; modeled errors LimitExceededFault 400 / ResourceContentionFault 500) installs a launching hook on the group. With two such hooks installed (HeartbeatTimeout=3600, DefaultResult=CONTINUE), a capacity increase parks the newly launched instance at DescribeAutoScalingGroups Instances[].LifecycleState == "Pending:Wait" and KEEPS it there until every outstanding launching action is resolved — one hook per outstanding action. CompleteLifecycleAction (Smithy: CompleteLifecycleActionType — required LifecycleHookName, AutoScalingGroupName and LifecycleActionResult, optional LifecycleActionToken @length 36..36 and InstanceId XmlStringMaxLen19 @length 1..19; only modeled error ResourceContentionFault, httpError 500, awsQueryError ResourceContention) answers HTTP 200 with an empty body and satisfies ONLY the named hook's action, so the instance must still read "Pending:Wait" while the second hook's action is outstanding. Repeating the identical call on the action it already consumed is REFUSED — recorded behavior only, since ValidationError is this service's common query-protocol client refusal and is not modeled on the operation: HTTP 400, Error Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>". The fixed text is "No active Lifecycle Action found with instance ID " … " and HookName " …; its two variable parts are the request's own InstanceId and LifecycleHookName members, taken from the request and the emulator's state — never values copied from a single run. That refusal has NO side effect: the instance must still read "Pending:Wait" afterwards and for as long as the remaining hook's action is outstanding. The SECOND hook's own CompleteLifecycleAction(CONTINUE) then admits that SAME instance id to "InService" (no replacement by a fresh id), with EC2 DescribeInstances reporting that id State.Name == "running".
Emulator: none of that is observable. The replay reports only "Check timed out after 60.0s": there is no "Pending:Wait" observation for the launched instance, no HTTP 200 for hook A's callback, no HTTP 400 ValidationError for the replayed callback, and no "InService" admission in the output — the scenario's first poll (DescribeAutoScalingGroups until exactly one instance reports LifecycleState "Pending:Wait") consumes the whole window. Hypothesis: the launch path does not park the instance at Pending:Wait while EC2_INSTANCE_LAUNCHING hooks are outstanding (or does not keep it parked for a second outstanding action), so the hold is never readable; the operation itself exists (services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/ops/complete_lifecycle_action.rs is a real handler with an action lookup, not a scaffold stub), so the divergence is in the hold/release bookkeeping and when it becomes observable, not in the presence of the operation. Note the crate settles instance moves on a zero span (src/state.rs: LIFECYCLE_TRANSITION = Duration::ZERO, LAUNCH_TRANSITION = LIFECYCLE_TRANSITION), so every move in this scenario is meant to be readable on the very next DescribeAutoScalingGroups — nothing here waits on a provisioning clock.
Why: a client that uses launching lifecycle hooks to bootstrap instances depends on exactly this contract — the instance is visibly held while its hooks run, each callback releases only its own hook, a duplicated/replayed callback (routine under at-least-once delivery) is cleanly refused with ValidationError instead of silently advancing the instance, and the last callback admits that same instance into service. Against the emulator a client waiting for Pending:Wait (or for InService after its callbacks) hangs, and duplicate-callback handling cannot be validated at all; an operator cannot distinguish a correctly held instance from a group that has stopped reconciling.
Fix: the autoscaling crate's lifecycle-hook hold machinery and group capacity-reconciliation pass — the launch path that must place a new instance at Pending:Wait while launching hooks are outstanding, the per-action bookkeeping CompleteLifecycleAction consumes (so a consumed action is refused with the exact sentence above, HTTP 400 / ValidationError, and releases nothing), and the settle step that admits the instance to InService once the LAST outstanding action resolves — each readable on the first following describe, on the same (zero) span the crate's other instance moves use. Relevant components: src/ops/complete_lifecycle_action.rs, src/ops/put_lifecycle_hook.rs, src/ops/set_desired_capacity.rs and the lifecycle/launch bookkeeping in src/state.rs.
Traces: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting.

Related but NOT covering: open issue 20261205T095925Z-autoscaling-3-net-new-causes-the-two-launching.md describes the same scenario but its recorded replay key for this check (…|_holds_for#18|Timeout|…) does not match this run's failure, which is why the replay does not report this check as OWNED by it; the stall now happens earlier, at the first Pending:Wait poll. Also related and not covering: 20261201T221632Z-autoscaling-the-two-launching-hook-completelifecycleaction-reuse-scenario.md.

## Evidence
Behavioral replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 474/486 checks passed (97.5%), 11 mismatched + 1 errored; the emulator is up and answering (autoscaling 278/282, autoscaling__ec2 35/35, autoscaling__ec2__elbv2 61/61), so this is a fidelity divergence and not a bootstrap gap.

[mismatch] autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting
  Replay error: "Check timed out after 60.0s" — no assertion verdict and no response body produced.
  Expected (AWS): PutLifecycleHook x2 (LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE") then SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False) -> DescribeAutoScalingGroups reports exactly one instance with LifecycleState "Pending:Wait"; CompleteLifecycleAction(hook A, CONTINUE, InstanceId=<that id>) -> HTTP 200, empty body, instance STILL "Pending:Wait"; the IDENTICAL call repeated -> HTTP 400, Error Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" (fixed text as quoted; the InstanceId and HookName parts are the request's own member values), and the instance must STAY "Pending:Wait" for the whole absence window; CompleteLifecycleAction(hook B, CONTINUE, same InstanceId) -> that SAME id reaches "InService" and ec2.DescribeInstances reports it State.Name == "running".
  Actual (emulator): no "Pending:Wait" observation, no 200, no ValidationError refusal, no "InService" admission — the run is cut off at the replay cap with the scenario still in its first poll.

Supporting source facts (for the fixer, not requirements): services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/ops/complete_lifecycle_action.rs is an implemented handler (225 lines), and services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/state.rs defines LIFECYCLE_TRANSITION = Duration::ZERO with LAUNCH_TRANSITION = LIFECYCLE_TRANSITION, so each move in this scenario is intended to be readable on the next describe.

## Steps to Reproduce
Setup: ssm.GetParameter(Name=/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64) for the AMI; ec2.CreateLaunchTemplate(LaunchTemplateData={ImageId=<that AMI>, InstanceType=t3.micro}); two available subnets of the shared-network VPC for VPCZoneIdentifier.

1. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=1, DesiredCapacity=0, LaunchTemplate=<template>/$Latest, VPCZoneIdentifier=<two subnets>, HealthCheckGracePeriod=0).
2. autoscaling.PutLifecycleHook twice (hook A, hook B) with LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE"; DescribeLifecycleHooks must list BOTH hooks before the launch.
3. autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False); poll DescribeAutoScalingGroups until exactly one instance reports LifecycleState "Pending:Wait". <-- against the emulator this poll never satisfies and the check is killed at the 60 s replay cap.
4. autoscaling.CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName=<group>, LifecycleActionResult="CONTINUE", InstanceId=<that id>) -> expect HTTP 200 with an empty body; re-read the group: the instance must still be "Pending:Wait".
5. Repeat the identical call from step 4 -> expect HTTP 400, Code "ValidationError", Message "No active Lifecycle Action found with instance ID <id> and HookName <hook A>"; re-read the group repeatedly for the absence window: the instance must STAY "Pending:Wait".
6. autoscaling.CompleteLifecycleAction(LifecycleHookName=<hook B>, LifecycleActionResult="CONTINUE", InstanceId=<same id>) -> poll until that SAME id reports "InService" (not a replacement id) and ec2.DescribeInstances reports it "running".

## Resolution

The report's hypothesis — that the launch path does not park the instance at `Pending:Wait`, or
does not keep it parked for a second outstanding action — does not hold. Driven by hand over one
emulator, every step of the scenario above is served and observable on the first read that
follows the call that decided it: the capacity change parks exactly one instance at
`Pending:Wait` under one lifecycle action per hook, hook A's `CompleteLifecycleAction(CONTINUE)`
answers HTTP 200 with no error and consumes only that hook's action (the group still reports the
instance `Pending:Wait`), the IDENTICAL call repeated is refused HTTP 400 `ValidationError`
`No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>`
and releases nothing, the instance goes on reading `Pending:Wait` across every later read, and
hook B's callback admits THAT SAME instance id to `InService` with Amazon EC2 reporting it
`running` and no replacement launched. Driven over a continuous 70 s window of reads the hold
does not lapse, and nothing of this service's clock moves a held instance.

What the check runs out of is BUDGET, not progress. Its own absent-effect window — the
`_holds_for` that proves the refused callback did NOT release the instance — is about 120 s of
harness polling on its own (recorded in `20261120T045442Z-autoscaling-lifecycle-hook-scenarios-never-converge-inside-a.md`,
which names that window, and in step 7 of `20261204T215718Z-autoscaling-the-two-launching-hook-completelifecycleaction-reuse-round.md`),
against this replay's 60 s per-check ceiling, so the check cannot reach a verdict however
faithful the emulator is. That is also why its recorded replay key wanders between the frames of
that one window loop (`val = fn()`, `time.sleep(interval_s)`, the window's own
`raise AssertionError` line) from run to run without the replay ever reporting an assertion
verdict: the harness is killed inside the window, not by it. The same arithmetic closed
`20261126T220251Z-emr-the-termination-protection-differential-reaches-no-verdict.md`.

So this report is closed on EVIDENCE rather than on a behaviour change:
`services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/tests/all/launching_hooks_hold_until_the_last_callback.rs`
drives the whole sequence over one emulator with Amazon EC2 beside it, as a table spanning one,
two and three launching hooks holding one launch and both halves of the address a callback may
name (the instance and the action's own token), and asserts each step — the per-hook hold and its
token width, the accepted callback, the refusal's status, code and exact sentence, the holds it
leaves untouched, a window of reads over which the instance stays `Pending:Wait`, and the
admission of that same instance with Amazon EC2 running it. The replay verdict for this check
stays `Check timed out after 60.0s`, for the budget reason above.
