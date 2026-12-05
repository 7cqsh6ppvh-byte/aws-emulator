Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting|_holds_for#18|Timeout|raise AssertionError(f"{description} stopped holding; observed {val!r}")
Issue-Commit: 0760762c435f673ebe411dd18207329bc600d4e6

# autoscaling: the two-launching-hook CompleteLifecycleAction reuse round trip is still not observable — no Pending:Wait hold, no consumed-action ValidationError, no InService admission inside a client's budget

> _Note: this issue was identified against the code base at commit `0760762c435f673ebe411dd18207329bc600d4e6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteLifecycleAction

## Description
Cause 1 of 1: a launch held by TWO autoscaling:EC2_INSTANCE_LAUNCHING lifecycle hooks never becomes observable, so neither the hold, nor the refusal of a CompleteLifecycleAction replayed on the action it already consumed, nor the final admission of the SAME instance is ever reached. Failing check id for this cause: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting (reported by this replay only as "Check timed out after 60.0s" — the emulator produced no HTTP status, no error code and no message for any step of the scenario).

AWS: PutLifecycleHook(LifecycleHookName, AutoScalingGroupName, LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE") installs a launching hook on the group, and DescribeLifecycleHooks lists it. With two such hooks installed, a SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False)-driven launch parks the new instance at DescribeAutoScalingGroups Instances[].LifecycleState == "Pending:Wait" and holds it there until EVERY outstanding launching action is resolved (or its heartbeat elapses). CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName, LifecycleActionResult="CONTINUE", InstanceId=<instance>) answers HTTP 200 with an empty body and satisfies ONLY hook A's action, so the instance stays "Pending:Wait" while hook B's action is outstanding. Repeating that identical call on the action it already consumed is REFUSED: HTTP 400, Error Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" — the fixed text is "No active Lifecycle Action found with instance ID " ... " and HookName ", and the two variable parts are the request's InstanceId and LifecycleHookName members (never one recording's generated ids). Smithy (autoscaling, AutoScaling_2011_01_01 / awsQuery) models for CompleteLifecycleAction only ResourceContentionFault (HTTP 500, awsQueryError ResourceContention), and for PutLifecycleHook only LimitExceededFault (400) and ResourceContentionFault (500); ValidationError is the query protocol's common client refusal, so the status/code/message above are recorded behavior. The refusal releases nothing: the instance must still report "Pending:Wait" for the whole observation window, and hook B's own CompleteLifecycleAction(CONTINUE) must then admit that SAME instance id (no replacement launch) to "InService", with EC2 DescribeInstances reporting it State.Name == "running".

Emulator: the scenario reaches no verdict at all — it is cut off at the replay's 60 s cap. Nothing downstream of installing the two hooks is observable: no instance parked at "Pending:Wait", no 200 for the first callback, no ValidationError (and no message) for the replayed callback, no stay-held observation and no InService admission. Hypothesis: the group's launch/hold reconciliation (parking the instance at Pending:Wait after a capacity change, and releasing it only when the last outstanding action resolves) does not settle on the timescale the service's other transitions settle on, so the scenario's very first poll never completes; the refusal path itself is never reached, so its code and wording are ungraded.

Why: a client that bootstraps instances with launching hooks relies on exactly this round trip — the instance is visibly held while its hooks run, each callback releases only its own hook, a duplicated callback (routine under at-least-once notification delivery) is cleanly refused as ValidationError instead of silently advancing the instance, and the last callback admits that same instance into service. Against the emulator none of it is observable and such tooling hangs.

Fix: the autoscaling lifecycle-hook hold machinery plus the group capacity-reconciliation clock — the launch path that must place a new instance at Pending:Wait while any EC2_INSTANCE_LAUNCHING hook is installed, the per-action bookkeeping the CompleteLifecycleAction handler consumes (so a consumed action is refused with that exact ValidationError sentence and mutates nothing), and the settle step that admits the instance to InService once the LAST outstanding action resolves. Each transition must become observable to a following DescribeAutoScalingGroups on the same timescale as this service's other transitions. Named but NOT covering this run: 20261201T221632Z-autoscaling-the-two-launching-hook-completelifecycleaction-reuse-scenario.md and 20261204T113224Z-autoscaling-2-net-new-causes-the-lifecycle-hook.md describe the same scenario but do not carry this run's replay key (the run was marked neither OWNED nor ALREADY FILED), and 20261130T023848Z-autoscaling-the-suspended-launch-scenario-reaches-no-verdict.md / 20261126T012541Z-autoscaling-the-setdesiredcapacity-capacity-bound-rejection-scenarios-never.md cover neighbouring reconciliation symptoms only.

Traces: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting.

## Evidence
Failing check (service heading: ### autoscaling), marked neither OWNED nor ALREADY FILED by this replay:
  [mismatch] autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting — Error: Check timed out after 60.0s

Expected (AWS):
- Two PutLifecycleHook calls (EC2_INSTANCE_LAUNCHING, HeartbeatTimeout=3600, DefaultResult=CONTINUE) are listed by DescribeLifecycleHooks; after SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False) DescribeAutoScalingGroups reports exactly ONE instance with LifecycleState "Pending:Wait".
- CompleteLifecycleAction(hook A, CONTINUE, InstanceId=<that id>) -> HTTP 200, empty body; the instance is STILL "Pending:Wait".
- The identical call repeated -> HTTP 400, Error Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" (quoted text is fixed; both values are interpolated from the request members).
- The instance STAYS "Pending:Wait" for the whole post-refusal observation window (the refusal releases nothing).
- CompleteLifecycleAction(hook B, CONTINUE, same InstanceId) -> that SAME instance id reaches LifecycleState "InService" and ec2.DescribeInstances reports it State.Name == "running".

Actual (emulator): no step of the above is observed — the check is killed at the 60 s cap with no HTTP status, no error code, no message and no instance-state observation.

(Group names, hook names, instance ids and per-run timings are per-run values, not requirements.)

## Steps to Reproduce
1. ssm.GetParameter(Name=/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64); ec2.CreateLaunchTemplate with that ImageId and InstanceType t3.micro.
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=1, DesiredCapacity=0, LaunchTemplate=<that template>, VPCZoneIdentifier=<two usable subnets>).
3. autoscaling.PutLifecycleHook twice (hook A, hook B) with LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE"; confirm DescribeLifecycleHooks lists both.
4. autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False); poll DescribeAutoScalingGroups until exactly one instance reports LifecycleState "Pending:Wait" — against the emulator this never happens inside a client budget.
5. autoscaling.CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName=<group>, LifecycleActionResult="CONTINUE", InstanceId=<that id>) -> expect HTTP 200 and the instance still "Pending:Wait".
6. Repeat that identical call -> expect HTTP 400, "ValidationError", "No active Lifecycle Action found with instance ID <id> and HookName <hook A>".
7. Re-read the group repeatedly (~120 s) and confirm the instance STAYS "Pending:Wait".
8. autoscaling.CompleteLifecycleAction(hook B, CONTINUE, same InstanceId) -> poll until that SAME id reports "InService" and ec2.DescribeInstances reports it "running".
Re-replay autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting to confirm the fix.
