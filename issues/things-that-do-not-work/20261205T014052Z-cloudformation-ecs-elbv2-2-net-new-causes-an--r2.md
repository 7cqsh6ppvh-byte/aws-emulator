Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive cloudformation__ecs__elbv2.elbv2-target-group-deregistration-delay-respected-positive
Issue-Key: cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive|run#16|AssertionError|assert victim_before["TargetHealth"]["State"] == "healthy"
Issue-Key: cloudformation__ecs__elbv2.elbv2-target-group-deregistration-delay-respected-positive|_poll_until#25|AssertionError|raise AssertionError(f"condition not met within {timeout_s}s; last={last!r}")
Issue-Commit: 90ee554bdaf5212e62f20b6bdb7529f7b81d671c

# cloudformation__ecs__elbv2: 2 net-new causes — an ELBv2 target group's health does not follow the ECS task lifecycle: targets are not healthy when the service reaches steady state, and a stopped task's target is never deregistered after the deregistration delay

> _Note: this issue was identified against the code base at commit `90ee554bdaf5212e62f20b6bdb7529f7b81d671c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
Two net-new root causes in the ELBv2 target-health state machine as it is driven by the ECS task lifecycle (awsvpc/Fargate service with a `loadBalancers` registration, ip-type target group). Both are grounded in failing behavioral checks of this suite. Neither is covered by any open issue: the closest, `20261120T072425Z-cloudformation-ecs-elbv2-3-net-new-causes-a.md`, is about how health is *evaluated* for a port-mismatched target group and about listener fallback when all targets are unhealthy; `20261107T183213Z-cloudformation-ecs-elbv2-an-ecs-service-s-tasks.md` is about DescribeTargetHealth being *empty* for a wired service. Here the targets ARE present and ARE reported — their state simply does not track the task.

Cause 1 of 2: a load-balancer-wired ECS service reaches steady state while its registered targets are still not `healthy`.
AWS: ElasticLoadBalancingv2 `DescribeTargetHealth` returns, per target, `TargetHealthDescriptions[].TargetHealth.State` from the modeled enum `TargetHealthStateEnum` = [initial, healthy, unhealthy, unhealthy.draining, unused, draining, unavailable] (Smithy: elasticloadbalancingv2#TargetHealth.State -> TargetHealthStateEnum; `Reason` -> TargetHealthReasonEnum, documented as "If the target state is healthy, a reason code is not provided"). ECS gates completion of a rolling deployment of a service that declares `loadBalancers` on its new tasks passing the target group's health checks (the service only becomes stable/PRIMARY-deployment-complete after the registered targets are healthy; `healthCheckGracePeriodSeconds` — 120 s in this check — only suppresses *failing* checks during start-up, it does not let the deployment settle while targets are still `initial`). Consequently, at the instant `describe_services` reports the service stable with `runningCount == desiredCount`, every task target returned by `DescribeTargetHealth` reports `State: "healthy"` with no `Reason`. The waiter semantics are documented prose, not modeled, so: recorded behavior only for the gating, model-backed for the state/reason vocabulary.
Emulator: after the check waits for the service to be stable (desiredCount=2, grace period 120 s), `DescribeTargetHealth` on the target group does return a description for the task's ENI private IP, but `TargetHealth.State` is not `"healthy"` — i.e. the emulator declares the service stable before the target-health state machine has moved the newly registered ip targets out of their non-healthy state. The check's assertion `victim_before["TargetHealth"]["State"] == "healthy"` fails immediately, before any task is stopped.
Why: a client that uses the standard `services_stable` waiter as its "deployment is live" signal — every CDK/CFN/ECS deploy script, every blue/green or rolling-update orchestration — proceeds to cut traffic over, scale down the previous task set, or assert health, while the emulator still reports the fleet as not healthy. Health-gated orchestration therefore either stalls or tears down the wrong task set, and no test can use service stability as a precondition for target health.
Fix: the coupling between the ECS service/deployment controller and the ELBv2 target-group health state: ECS deployment completion (the state `DescribeServices` reports and the stable waiter reads) must not settle until the targets it registered report `healthy`, and conversely target registration must drive the target into `initial` -> `healthy` promptly. Belongs in the ECS service-deployment state transition plus the ELBv2 target-health state owner, not in the check.
Traces: cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive

Cause 2 of 2: a stopped ECS task's target is never fully deregistered — it reverts to `healthy` and stays in DescribeTargetHealth well past the configured deregistration delay.
AWS: when an ECS task that is registered as a target stops, ECS calls `DeregisterTargets` for that target. `DescribeTargetHealth` then reports that target with `TargetHealth.State: "draining"` and `TargetHealth.Reason: "Target.DeregistrationInProgress"` (both values are in the modeled enums — Smithy: elasticloadbalancingv2#TargetHealthStateEnum includes `draining`; TargetHealthReasonEnum includes `Target.DeregistrationInProgress`) for approximately the target group's `deregistration_delay.timeout_seconds` attribute (30 s here), and once the delay elapses the target is removed from the target group entirely, so `DescribeTargetHealth` no longer returns any `TargetHealthDescription` whose `Target.Id` is that address. A deregistering target never transitions back to `healthy`.
Emulator: after `StopTask`, the target does briefly read `draining`, but it then reverts to `State: "healthy"` and is still present in `DescribeTargetHealth` after the configured 30 s delay plus 60 s of slack. The check's final poll times out with the target still being returned as `{'TargetHealth': {'State': 'healthy'}, 'AdministrativeOverride': {'State': 'no_override', 'Reason': 'AdministrativeOverride.NoOverride', ...}}` — i.e. the target is never actually deregistered, and the draining window is not terminated by a removal. (The address in that recorded description is a per-run ENI IP and is not part of the requirement; the requirement is that the description for the stopped task's address disappears.)
Why: a client cannot observe connection draining or completion of a drain. Deployment and scale-in tooling that waits for `DescribeTargetHealth` to stop reporting an address before deleting the ENI/subnet/security group, or that counts live targets to decide a cutover is finished, waits forever; and because the stale target flips back to `healthy`, the load balancer keeps a stopped task in rotation, so requests are routed to a task that no longer exists. Target-group capacity accounting and `deregistration_delay` semantics are both unobservable.
Fix: the ELBv2 target-group membership and target-health state machine, driven from the ECS task-stop path: a task transition to STOPPING/STOPPED must deregister its target, a deregistering target must hold `draining` + `Target.DeregistrationInProgress` for the group's `deregistration_delay.timeout_seconds` and then be removed from the group's membership, and no deregistering target may ever be promoted back to `healthy`.
Traces: cloudformation__ecs__elbv2.elbv2-target-group-deregistration-delay-respected-positive

## Evidence
Check `cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive` — verdict [mismatch]:
  File "check_cloudformation__ecs__elbv2_elbv2_deregisters_targets_on_ecs_task_stop_positive.py", line 40, in run
    assert victim_before["TargetHealth"]["State"] == "healthy"
  AssertionError
  Expected (AWS): immediately after the ALB-wired ECS service (desiredCount=2, healthCheckGracePeriodSeconds=120) reaches steady state, DescribeTargetHealth reports every task target with TargetHealth.State == "healthy" and no Reason.
  Actual (emulator): the description for the task's ENI private IP is present but its TargetHealth.State is something other than "healthy" at that point.

Check `cloudformation__ecs__elbv2.elbv2-target-group-deregistration-delay-respected-positive` — verdict [mismatch]:
  File "check_...deregistration_delay_respected_positive.py", line 105, in run
    gone = _poll_until(lambda: _find_target(ctx, tg_arn, ip), lambda d: d is None, timeout_s=delay_s + 60, interval_s=5)
  AssertionError: condition not met within 90s; last={'Target': {'Id': '10.183.0.5', 'Port': 80, 'AvailabilityZone': 'us-west-2a'}, 'HealthCheckPort': '80', 'TargetHealth': {'State': 'healthy'}, 'AdministrativeOverride': {'State': 'no_override', 'Reason': 'AdministrativeOverride.NoOverride', 'Description': 'No override is currently active on target'}}
  Expected (AWS): with deregistration_delay.timeout_seconds = 30, the stopped task's target reports State="draining" / Reason="Target.DeregistrationInProgress" for roughly that delay and is then absent from DescribeTargetHealth (no TargetHealthDescription for that Target.Id).
  Actual (emulator): after the brief draining observation the same target is reported State="healthy" again and is still returned 90 s later (delay + 60 s), i.e. never deregistered. The IP 10.183.0.5 is a per-run value, not a requirement.

Model evidence (Smithy, service-com-amazonaws-elasticloadbalancingv2-elasticloadbalancing-v10):
  TargetHealthStateEnum = [initial, healthy, unhealthy, unhealthy.draining, unused, draining, unavailable]
  TargetHealthReasonEnum includes Elb.RegistrationInProgress, Elb.InitialHealthChecking, Target.DeregistrationInProgress, Target.NotRegistered, Target.NotInUse
  TargetHealth.Reason doc: "If the target state is healthy, a reason code is not provided."

## Steps to Reproduce
Both causes use the same setup; replay the two checks named in trace_ids.

Cause 1:
1. Create a VPC with two public subnets and a self-referencing security group; create an IAM task-execution role trusted by ecs-tasks.amazonaws.com.
2. Create an ECS cluster and register an awsvpc/FARGATE task definition with one container publishing containerPort 80.
3. Create an application load balancer in the two subnets and an ip-type target group in the VPC (deregistration_delay.timeout_seconds = 20), and a listener forwarding to it.
4. CreateService with desiredCount=2, loadBalancers = [{targetGroupArn, containerName: "web", containerPort: 80}], healthCheckGracePeriodSeconds=120.
5. Wait for the service to be stable (DescribeServices until runningCount == desiredCount and the deployment is complete).
6. ListTasks/DescribeTasks to get a running task's ENI private IP, then call DescribeTargetHealth on the target group.
   AWS: the description whose Target.Id is that IP has TargetHealth.State == "healthy".
   Emulator: its State is not "healthy".

Cause 2:
1. Same setup, but desiredCount=1 and the target group's deregistration_delay.timeout_seconds = 30.
2. Wait for the service to be stable and poll DescribeTargetHealth until the task's ENI IP reports State == "healthy".
3. StopTask on that task.
4. Poll DescribeTargetHealth for that Target.Id.
   AWS: it reports State="draining", Reason="Target.DeregistrationInProgress" for roughly 30 s, then no description for that Target.Id is returned at all.
   Emulator: it reports "draining" briefly, then "healthy" again, and is still returned 90 s after draining was first observed.
