Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched
Issue-Shape-Id: com.amazonaws.autoscaling#AutoScaling_2011_01_01
Issue-Key: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting|_holds_for#18|Timeout|val = fn()
Issue-Key: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched|_holds_for#13|Timeout|val = fn()
Issue-Commit: 3644104c5d8a081e97a4626055cb105fcc2c1666

# autoscaling: 2 net-new causes — the lifecycle-hook hold (CompleteLifecycleAction reuse) and the SetDesiredCapacity above-MaxSize rejection scenarios still reach no verdict inside a client's budget

> _Note: this issue was identified against the code base at commit `3644104c5d8a081e97a4626055cb105fcc2c1666`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetDesiredCapacity

## Description
2 root causes on the Auto Scaling capacity/lifecycle reconciliation path. Both failing checks are cut off with `Check timed out after 60.0s`, so the emulator produces no HTTP status, no error code and no message for the refusals they grade. Neither check was marked OWNED or ALREADY FILED by this replay run (the replay keys the open issues carry do not match the frames these runs time out in), so both are filed here; the open issues 20261201T221632Z-autoscaling-the-two-launching-hook-completelifecycleaction-reuse-scenario.md, 20261126T012541Z-autoscaling-the-setdesiredcapacity-capacity-bound-rejection-scenarios-never.md and 20261130T023848Z-autoscaling-the-suspended-launch-scenario-reaches-no-verdict.md describe neighbouring reconciliation symptoms and may share the same underlying clock, but they do not carry these runs' replay keys.

Cause 1 of 2: a launch held by two EC2_INSTANCE_LAUNCHING lifecycle hooks never becomes observable, so neither the hold nor the consumed-action refusal of CompleteLifecycleAction is ever reached. Failing check id for this cause: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting.
AWS: PutLifecycleHook(LifecycleHookName, AutoScalingGroupName, LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout, DefaultResult) installs a launching hook (Smithy: PutLifecycleHook input LifecycleHookName -> AsciiStringMaxLen255 @length 1..255 @pattern ^[A-Za-z0-9\-_\/]+$, DefaultResult -> LifecycleActionResult; modeled errors LimitExceededFault 400 LimitExceeded and ResourceContentionFault 500 ResourceContention only). With two such hooks installed, a SetDesiredCapacity-driven launch parks the new instance at DescribeAutoScalingGroups Instances[].LifecycleState == "Pending:Wait" and holds it until EVERY outstanding launching action is resolved. CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName, LifecycleActionResult="CONTINUE", InstanceId=<instance>) answers HTTP 200 with an empty body and satisfies only hook A's action, so the instance stays "Pending:Wait". Repeating that identical call on the action it already consumed is refused: HTTP 400, Error Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" — the fixed text is "No active Lifecycle Action found with instance ID " ... " and HookName "; the two variable parts are the request's InstanceId and LifecycleHookName members (never one recording's ids). Smithy models for CompleteLifecycleAction only ResourceContentionFault (500, awsQueryError ResourceContention), so ValidationError is the query protocol's common client refusal and the status/code/message above are recorded behavior. The refusal releases nothing: the instance must remain "Pending:Wait" while hook B's action is outstanding, and hook B's own CompleteLifecycleAction(CONTINUE) must then admit that SAME instance id to "InService" (EC2 DescribeInstances reports it State.Name == "running").
Emulator: the scenario is killed at the 60 s cap with no verdict. Nothing past installing the two hooks is observable — no "Pending:Wait" parking, no 200 for the first callback, no ValidationError for the replayed callback, no InService admission.
Why: a client that bootstraps instances with launching hooks relies on the instance being visibly held, on each callback releasing only its own hook, on a duplicated callback (routine under at-least-once notification delivery) being cleanly refused as ValidationError instead of silently advancing the instance, and on the last callback admitting the same instance. Against the emulator that whole round trip is unobservable and such tooling hangs.
Fix: the autoscaling lifecycle-hook hold machinery and the group's capacity-reconciliation clock — the launch path that must place a new instance at Pending:Wait while any EC2_INSTANCE_LAUNCHING hook is installed, the per-action bookkeeping CompleteLifecycleAction consumes (so a consumed action is refused with the exact ValidationError sentence and mutates nothing), and the settle step that admits the instance to InService once the LAST outstanding action resolves — each transition must become observable to a following DescribeAutoScalingGroups on the same timescale as the service's other transitions.
Traces: autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting.

Cause 2 of 2: a group created inside its bounds does not reach its DesiredCapacity as InService instances inside a client's budget, so the above-MaxSize SetDesiredCapacity refusal and its no-effect guarantee are never graded. Failing check id for this cause: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched.
AWS: a group created with MinSize=0/MaxSize=2/DesiredCapacity=1 converges to one instance with LifecycleState "InService", reported by DescribeAutoScalingGroups promptly enough for a client to then observe a capacity call's effect. SetDesiredCapacity with a DesiredCapacity above the group's MaxSize is refused with HTTP 400, Error Code "ValidationError", Message "New SetDesiredCapacity value <requested> is above max value <MaxSize> for the AutoScalingGroup." — the sentence is fixed text, <requested> is the request's DesiredCapacity member and <MaxSize> is the group's stored MaxSize. Smithy autoscaling#SetDesiredCapacity models only ScalingActivityInProgressFault (400 ScalingActivityInProgress) and ResourceContentionFault (500 ResourceContention), so the bound violation is the protocol's common ValidationError and the message is recorded behavior. The refusal is a no-op: DesiredCapacity, the bounds and the instance set are unchanged and nothing is launched or terminated. An in-bounds SetDesiredCapacity on the same group does launch one additional instance that reaches "InService" at the group and "running" at EC2, without replacing the existing instance.
Emulator: no response is obtained at all — the replay reports only "Check timed out after 60.0s", so the ValidationError code, the message text, the no-effect guarantee and the in-bounds positive control are all unobservable.
Why: a client that guards capacity changes against a group's Min/Max bounds gets neither the refusal it codes against nor a group that converges; an out-of-bounds request cannot be distinguished from an accepted one and capacity management hangs.
Fix: the Auto Scaling group capacity reconciliation/state that drives instances to InService within a client's budget, plus the bound validation in the SetDesiredCapacity handler, which must emit that ValidationError without mutating group state.
Traces: autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched.

## Evidence
Failing checks from this replay run (service heading: ### autoscaling), neither marked OWNED nor ALREADY FILED:
  [mismatch] autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting — Error: Check timed out after 60.0s
  [mismatch] autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched — Error: Check timed out after 60.0s

Cause 1 — expected (AWS):
- With two EC2_INSTANCE_LAUNCHING hooks installed (HeartbeatTimeout=3600, DefaultResult=CONTINUE) and SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False), DescribeAutoScalingGroups reports exactly one instance with LifecycleState "Pending:Wait".
- CompleteLifecycleAction(hook A, CONTINUE, InstanceId=<that id>) -> HTTP 200, empty body; the instance is STILL "Pending:Wait".
- The identical call repeated -> HTTP 400, Code "ValidationError", Message "No active Lifecycle Action found with instance ID <InstanceId> and HookName <LifecycleHookName>" (fixed text as quoted; both values interpolated from the request).
- The instance stays "Pending:Wait" after that refusal; hook B's CompleteLifecycleAction(CONTINUE) then admits the SAME instance id to "InService" and EC2 reports it "running".
Actual (emulator): killed at the 60 s cap — no Pending:Wait observation, no 200, no ValidationError, no InService admission.

Cause 2 — expected (AWS):
- Group MinSize=0/MaxSize=2/DesiredCapacity=1 reaches 1 InService instance.
- SetDesiredCapacity(DesiredCapacity above MaxSize, HonorCooldown=False) -> HTTP 400 ValidationError, "New SetDesiredCapacity value <requested> is above max value <MaxSize> for the AutoScalingGroup."; DesiredCapacity and the instance set unchanged for the whole observation window.
- An in-bounds SetDesiredCapacity then launches one additional instance that becomes InService at the group and running at EC2, keeping the original instance.
Actual (emulator): killed at the 60 s cap — no HTTP status, no error code, no message, no instance-state observation.

(Group names, instance ids and per-run timings in any single replay are per-run values, not requirements.)

## Steps to Reproduce
Cause 1:
1. ssm.GetParameter(/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64); ec2.CreateLaunchTemplate with that AMI and t3.micro.
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=1, DesiredCapacity=0, LaunchTemplate=<that template>, VPCZoneIdentifier=<two subnets>, HealthCheckGracePeriod=0).
3. autoscaling.PutLifecycleHook twice (hook A, hook B) with LifecycleTransition="autoscaling:EC2_INSTANCE_LAUNCHING", HeartbeatTimeout=3600, DefaultResult="CONTINUE"; confirm DescribeLifecycleHooks lists both.
4. autoscaling.SetDesiredCapacity(DesiredCapacity=1, HonorCooldown=False); poll DescribeAutoScalingGroups until exactly one instance reports LifecycleState "Pending:Wait" — observe that it does not happen inside a client budget.
5. autoscaling.CompleteLifecycleAction(LifecycleHookName=<hook A>, AutoScalingGroupName=<group>, LifecycleActionResult="CONTINUE", InstanceId=<that id>) -> expect 200 and the instance still "Pending:Wait".
6. Repeat that identical call -> expect HTTP 400 ValidationError "No active Lifecycle Action found with instance ID <id> and HookName <hook A>".
7. Re-read the group for ~120 s and confirm the instance STAYS "Pending:Wait".
8. autoscaling.CompleteLifecycleAction for hook B (CONTINUE, same InstanceId) -> poll until that SAME id reports "InService" and ec2.DescribeInstances reports it "running".

Cause 2:
1. ec2.CreateLaunchTemplate with an Amazon Linux 2023 ImageId and InstanceType t3.micro.
2. autoscaling.CreateAutoScalingGroup(MinSize=0, MaxSize=2, DesiredCapacity=1, HealthCheckGracePeriod=0, VPCZoneIdentifier=<two available subnets>); poll DescribeAutoScalingGroups until one instance is InService — observe that it does not settle inside a client budget.
3. autoscaling.SetDesiredCapacity(AutoScalingGroupName=<group>, DesiredCapacity=5, HonorCooldown=False) -> expect HTTP 400 ValidationError "New SetDesiredCapacity value 5 is above max value 2 for the AutoScalingGroup." (values from the request and the group's MaxSize).
4. Re-read the group repeatedly for ~120 s: DesiredCapacity must stay 1 and the instance set unchanged.
5. autoscaling.SetDesiredCapacity(DesiredCapacity=2) -> poll until a second instance reaches InService and EC2 reports it running, with the original instance still present.

Re-replay autoscaling.complete-lifecycle-action-reused-on-a-consumed-action-rejected-and-the-instance-stays-waiting and autoscaling.set-desired-capacity-above-max-size-rejected-and-no-instance-is-launched to confirm the fix.
