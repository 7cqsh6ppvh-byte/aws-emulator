Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting|_holds_for#18|Timeout|time.sleep(interval_s)
Issue-Commit: 051d585a67fa7981d9e875b9afb1b5c38c59c064

# autoscaling: the two-launching-hook CompleteLifecycleAction reuse scenario reaches no verdict — the held instance / consumed-action refusal is never observable inside the replay window

> _Note: this issue was identified against the code base at commit `051d585a67fa7981d9e875b9afb1b5c38c59c064`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteLifecycleAction

## Description
Cause 1 of 1: the "complete a lifecycle action twice while a second launching hook still holds the instance" scenario never reaches a verdict against the emulator. Failing check: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting, reported by the replay only as "Check timed out after 60.0s" — no assertion verdict and no response body were produced, so none of the contract below was graded.

AWS: PutLifecycleHook(LifecycleHookName, AutoScalingGroupName, LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE") installs a launching hook on the group (Smithy: PutLifecycleHook input members LifecycleHookName AsciiStringMaxLen255 pattern ^[A-Za-z0-9\-_\/]+$, LifecycleTransition, HeartbeatTimeout, DefaultResult LifecycleActionResult; modeled errors LimitExceededFault 400 / ResourceContentionFault 500 only). With TWO such hooks installed, a SetDesiredCapacity-driven launch parks the new instance at DescribeAutoScalingGroups Instances[].LifecycleState == "Pending:Wait" and holds it there until EVERY outstanding launching action is completed (or its heartbeat elapses). CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName, LifecycleActionResult="CONTINUE", InstanceId=<i-...>) answers HTTP 200 with an empty body and satisfies ONLY hook A's action; the instance therefore stays at "Pending:Wait" because hook B's action is still outstanding. Repeating that exact call on the action it already consumed is REFUSED: HTTP 400, Error Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" — the fixed text is "No active Lifecycle Action found with instance ID " ... " and HookName " ..., and the two variable parts are taken verbatim from the request's InstanceId and LifecycleHookName members (never from one recording's ids). Smithy models for CompleteLifecycleAction only ResourceContentionFault (HTTP 500, awsQueryError ResourceContention); ValidationError is the service's common query-protocol client refusal, so the status/code/message above are recorded behavior. The refusal has NO effect: the instance must remain at "Pending:Wait" for as long as hook B's action is outstanding, and hook B's own CompleteLifecycleAction(CONTINUE) must then admit the SAME instance id (no replacement launch) to LifecycleState "InService", with EC2 DescribeInstances reporting that id State.Name == "running".

Emulator: the whole scenario is cut off at the 60 s replay cap with no verdict. Nothing downstream of installing the two hooks is observable: whether a launch under two launching hooks is parked at "Pending:Wait" at all, whether one CompleteLifecycleAction leaves the second hook's hold in place, whether the reused call is refused with ValidationError and the exact sentence above, whether the refusal leaves the hold intact, and whether hook B's callback admits the same instance to InService. Hypothesis: the group's launch/hold reconciliation (parking the instance at Pending:Wait after SetDesiredCapacity, and then releasing it only once the last outstanding action is resolved) does not settle on the timescale the rest of this service's transitions settle on, so the scenario's first poll and its subsequent stay-held observation cannot complete; the handler itself (src/ops/complete_lifecycle_action.rs) does locate and resolve an action and does have a ValidationError refusal path, so the divergence is in when the state it reads becomes observable, not in the presence of the operation.

Why: a client using launching lifecycle hooks to bootstrap instances relies on exactly this contract — the instance is visibly held while its hooks run, each callback releases only its own hook, a replayed/duplicated callback is cleanly refused as ValidationError rather than silently advancing the instance, and the last callback admits that same instance into service. Against the emulator none of that is observable, so bootstrap tooling (and at-least-once callback delivery, which makes the duplicate-callback refusal routine) cannot be validated and a client that waits for Pending:Wait or for InService hangs.

Fix: the autoscaling lifecycle-hook hold machinery and the group capacity-reconciliation clock — the launch path that must place a new instance at Pending:Wait when one or more EC2_INSTANCE_LAUNCHING hooks are installed, the per-action bookkeeping that CompleteLifecycleAction consumes (locate_lifecycle_action / resolve_lifecycle_action in the crate's lifecycle-action state) so that a consumed action is refused with the exact ValidationError sentence and releases nothing, and the settle step that admits the instance to InService once the LAST outstanding action is resolved. Each of those transitions must become observable to a following DescribeAutoScalingGroups on the same timescale as the service's other clock-owed transitions. Related but not covering: 20261130T023848Z-autoscaling-the-suspended-launch-scenario-reaches-no-verdict.md (suspend/resume launch reconciliation) and 20261126T012541Z-autoscaling-the-setdesiredcapacity-capacity-bound-rejection-scenarios-never.md (capacity-change observability) — neither names this check or the lifecycle-hook hold.

Traces: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting (the only failing autoscaling check in this run not already owned by an open issue or filed as a stub).

## Evidence
Failing check: [mismatch] autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting
Replay error: "Check timed out after 60.0s" — no assertion verdict, no response body.

Expected (AWS):
- After PutLifecycleHook for two EC2_INSTANCE_LAUNCHING hooks (HeartbeatTimeout=3600, DefaultResult=CONTINUE) and SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False), DescribeAutoScalingGroups reports exactly one instance with LifecycleState "Pending:Wait".
- CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName=<group>, LifecycleActionResult="CONTINUE", InstanceId=<that id>) -> HTTP 200, empty body; the instance is STILL "Pending:Wait".
- The same call repeated -> HTTP 400, Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" (fixed text as quoted; the instance id and hook name come from the request).
- The instance remains "Pending:Wait" after that refusal (the refusal releases nothing).
- CompleteLifecycleAction for hook B (CONTINUE) -> the SAME instance id reaches LifecycleState "InService" and EC2 DescribeInstances reports it State.Name == "running".

Actual (emulator): the check is killed at the 60 s cap before any of the above is observed; no Pending:Wait observation, no 200, no ValidationError refusal and no InService admission were produced.

## Steps to Reproduce
1. ssm.GetParameter(/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64) and ec2.CreateLaunchTemplate with that AMI and t3.micro.
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=1, DesiredCapacity=0, LaunchTemplate=<that template>, VPCZoneIdentifier=<two subnets>).
3. autoscaling.PutLifecycleHook twice (hook A, hook B) with LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE"; confirm DescribeLifecycleHooks lists both.
4. autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False) and poll DescribeAutoScalingGroups until exactly one instance reports LifecycleState "Pending:Wait".
5. autoscaling.CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName=<group>, LifecycleActionResult="CONTINUE", InstanceId=<that id>) -> expect 200; re-read the group and expect the instance still "Pending:Wait".
6. Repeat the identical CompleteLifecycleAction call -> expect HTTP 400 ValidationError with message "No active Lifecycle Action found with instance ID <id> and HookName <hook A>".
7. Re-read the group repeatedly and confirm the instance STAYS "Pending:Wait" (hook B still holds it).
8. autoscaling.CompleteLifecycleAction for hook B (CONTINUE, same InstanceId) -> poll until that SAME instance id reports LifecycleState "InService" and ec2.DescribeInstances reports it "running".
Against the emulator the run never reaches a verdict: it is killed at the 60 s cap.
