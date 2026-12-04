Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config
Issue-Key: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config|run#14|Timeout|time.sleep(2)
Issue-Commit: 018e003d652017986d0cb289c60a0ab4e5ad2628

# ecr__ecs__elbv2: an ECS service with a loadBalancers block never registers its awsvpc task in the target group, so the no-loadBalancers negative control reaches no verdict

> _Note: this issue was identified against the code base at commit `018e003d652017986d0cb289c60a0ab4e5ad2628`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateService

## Description
Cause 1 of 1: a Fargate/awsvpc ECS service created WITH a `loadBalancers` block (targetGroupArn + containerName + containerPort) never registers its RUNNING task as a target in that target group, so elbv2.DescribeTargetHealth on the wired target group stays empty forever. The check uses that registration as the positive control for its negative case (an otherwise identical service created WITHOUT `loadBalancers` must leave an unrelated target group empty), so with the control unreachable the whole check is cut off by the harness budget with no verdict.

AWS: Smithy (ECS model, shape `LoadBalancer`) documents the ELB association as an effect on the load balancer, not merely stored config: "When you add, update, or remove a load balancer configuration, Amazon ECS starts a new deployment with the updated Elastic Load Balancing configuration. This causes tasks to register to and deregister from load balancers." `LoadBalancer.targetGroupArn` documents "The full Amazon Resource Name (ARN) of the Elastic Load Balancing target group or groups associated with a service or task set" and that "If your service's task definition uses the `awsvpc` network mode, you must choose `ip` as the target type, not `instance` ... because tasks that use the `awsvpc` network mode are associated with an elastic network interface, not an Amazon EC2 instance. This network mode is required for the Fargate launch type." So the observable requirement is: once the wired service reports runningCount == 1 (ecs.DescribeServices), elbv2.DescribeTargetHealth(TargetGroupArn=<wired target group>) returns exactly one TargetHealthDescription whose Target.Id is the task ENI's private IPv4 address and whose Target.Port is the containerPort from the service's loadBalancers entry — both taken from the request and from the emulator's own task/ENI state, never fixed literals — and a target group that no service references stays empty (TargetHealthDescriptions == []) indefinitely.

Emulator: the replay never reaches the graded assertion; the check is terminated at the per-check budget with 'Error: Check timed out after 60.0s' and no verdict. The check's order of waits is: runningCount == 1 for the service without loadBalancers, runningCount == 1 for the service with loadBalancers, then a poll (180 s) for the wired target group to report exactly 1 target, and only then the sustained 60 s window asserting the unwired target group is still []. The wired target group's target count is the gate that is never satisfied. Hypothesis: the ECS service → ELBv2 registration effect is absent — CreateService accepts and stores the loadBalancers block but no component ever registers the placed task's ENI address/port into the named target group (and nothing deregisters on task stop / service delete), so DescribeTargetHealth has nothing to report. Note that the open issue 20261128T225213Z-ecr-ecs-elbv2-an-ecs-service-with-a.md describes the same behaviour but does not carry this run's replay key for this check (the suite did not mark the check OWNED), so it is filed here and should be reconciled with it and with the related open issues 20261107T183213Z-cloudformation-ecs-elbv2-an-ecs-service-s-tasks.md and 20261105T143800Z-cloudwatch-ecs-elbv2-logs-3-net-new-causes.md.

Why: a client deploying the standard ALB-fronted ECS service pattern gets a load balancer whose target group is permanently empty — the listener has nothing to forward to, target health never leaves empty/initial, and any rollout or health gating built on DescribeTargetHealth never converges. Worse, negative-delivery assertions ('a service without loadBalancers must not register') pass vacuously, because nothing registers under any configuration, so the emulator cannot distinguish wired from unwired services at all.

Fix: the ECS service/deployment state that owns task placement must, when the service carries a loadBalancers entry, register each running task's awsvpc ENI address and the entry's containerPort into the named target group as an `ip` target, and deregister it when the task stops or the service is deleted; the ELBv2 DescribeTargetHealth path must then report those registrations with their health state. A service with no loadBalancers entry must keep registering nothing, so the unreferenced target group still answers an empty TargetHealthDescriptions list.

Traces: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config. Fixer note: this check's own waits plus its trailing 60 s sustained window exceed the 60 s per-check budget, so budget exhaustion alone is not the diagnosis — confirm the fix by the observable named above (one ip target in the wired group shortly after the wired service's task reaches RUNNING, the unreferenced group still empty).

## Evidence
Suite report, '### ecr__ecs__elbv2': '[mismatch] ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config / Error: Check timed out after 60.0s' (the only failing check in this run not already marked OWNED or ALREADY FILED).

Expected (AWS): after ecs.create_service(..., desiredCount=1, launchType='FARGATE', networkConfiguration={'awsvpcConfiguration': {...}}, loadBalancers=[{'targetGroupArn': <TG_WIRED>, 'containerName': 'app', 'containerPort': 80}], healthCheckGracePeriodSeconds=120) and ecs.describe_services reporting runningCount == 1, elbv2.describe_target_health(TargetGroupArn=<TG_WIRED>)['TargetHealthDescriptions'] has length 1, with Target.Id = the task ENI's private IP and Target.Port = 80 (values from the emulator's task state and the request, not literals); elbv2.describe_target_health(TargetGroupArn=<TG_UNUSED>)['TargetHealthDescriptions'] == [] throughout a sustained window.

Actual (emulator): the wired target group's target count never reaches 1 — the positive-control poll is never satisfied — so the negative assertion on the unreferenced target group is never evaluated and the check is killed at its budget. No status code or error code diverges here: the control-plane calls succeed and the divergence is the missing registration effect (an empty TargetHealthDescriptions where AWS lists one ip target).

## Steps to Reproduce
1. ec2: create a VPC (10.99.0.0/16) with DNS support/hostnames, an internet gateway attached, two subnets in two AZs with MapPublicIpOnLaunch, a route table with a 0.0.0.0/0 route to the IGW associated to both subnets, and a security group allowing TCP 0-65535 from itself.
2. elbv2.create_target_group(Name=TG_UNUSED, Protocol='HTTP', Port=80, VpcId=<vpc>, TargetType='ip') — referenced by nothing.
3. elbv2.create_load_balancer(Type='application', Scheme='internet-facing', Subnets=[both subnets], SecurityGroups=[sg]); elbv2.create_target_group(Name=TG_WIRED, Protocol='HTTP', Port=80, VpcId=<vpc>, TargetType='ip', HealthCheckProtocol='HTTP', HealthCheckPath='/'); elbv2.create_listener(Protocol='HTTP', Port=80, DefaultActions=[forward to TG_WIRED]).
4. ecs.create_cluster; ecs.register_task_definition(networkMode='awsvpc', requiresCompatibilities=['FARGATE'], cpu='256', memory='512', one container 'app' serving HTTP on containerPort 80).
5. ecs.create_service(desiredCount=1, launchType='FARGATE', awsvpcConfiguration with both subnets + sg + assignPublicIp='ENABLED', NO loadBalancers).
6. ecs.create_service(same, plus loadBalancers=[{'targetGroupArn': TG_WIRED, 'containerName': 'app', 'containerPort': 80}], healthCheckGracePeriodSeconds=120).
7. Poll ecs.describe_services until runningCount == 1 for both services.
8. Poll elbv2.describe_target_health(TargetGroupArn=TG_WIRED): on AWS one ip target (task ENI IP, port 80) appears; on the emulator it stays [] until the budget ends.
9. Poll elbv2.describe_target_health(TargetGroupArn=TG_UNUSED) for a sustained window: must stay [] on both.

## Resolution
Cause 1 of 1 — "no component ever registers the placed task's ENI address/port into the named
target group" — is DECLINED: the registration effect is present, and the ORDER the issue states as
its observable is now what the task lifecycle implements rather than something that happened to
hold.

What the registration effect is: `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/load_balancer_targets.rs`
(`load_balancer_target_registrations`, `reconcile_target_group_registrations`,
`settle_load_balancer_targets`), settled after the clock pass by every door that moves a task and
between calls by the clock pump (`state/task_events.rs`). It is pinned over sets of inputs by
`core/router/tests/all/ecs_service_registers_its_task_in_every_bound_group.rs`,
`core/router/tests/all/ecs_target_registration_over_every_path_to_the_registry.rs`,
`core/router/tests/all/elbv2_unbound_group_stays_empty_beside_its_registered_ecs_task.rs` and, as of
this change, `core/router/tests/all/ecs_load_balanced_task_runs_once_its_target_is_registered.rs`.

What WAS wrong, and is fixed here: a load-balanced task was held in `ACTIVATING` until the load
balancer had reached a health VERDICT about the target Amazon ECS registered for it, so
`Service$runningCount` lagged the start of the task by that group's whole checking run — up to the
span the Elastic Load Balancing v2 crate bounds a verdict by, and with a client's own cadence and
threshold deciding it. AWS does not gate the status on the verdict:
`CreateServiceRequest$healthCheckGracePeriodSeconds` is "the period of time, in seconds, that the
Amazon ECS service scheduler ignores unhealthy Elastic Load Balancing, VPC Lattice, and container
health checks after a task has first started", and "if your service has more running tasks than
desired, unhealthy tasks in the grace period might be stopped to reach the desired count" — a task
that has STARTED while its target is still being checked or already failing. The `ACTIVATING` stage
now ends when the registration has been MADE (the group HOLDS the target), which is the task-level
work that stage is for, so the issue's observable — "once the wired service reports runningCount ==
1, DescribeTargetHealth on the wired group returns exactly one TargetHealthDescription" — holds by
construction, and a load-balanced service converges in about 1.5 s instead of 24 s.

Why the replay key cannot clear, and why a later scan should not re-file this as a missing
registration: the check body ENDS with a sustained-emptiness window over the unreferenced group
(`_wait_running_count` -> `_wait_target_count(tg_wired, 1, 180)` -> a 60 s loop asserting
`describe_target_health(tg_unused) == []`, with `time.sleep(2)` between looks), while the replay
harness kills a check at 60.0 s, so the check cannot complete inside its own budget however fast the
emulator converges. The replay confirms where the budget goes: the kill lands in that trailing loop
(`run#14`, moving between its `while time.monotonic() < deadline:` and its `time.sleep(2)` lines
between runs) and never in the poll helpers earlier filings of this same check named
(`_poll_until#9`, `_poll_until#11`) — i.e. both `runningCount` waits and the positive-control target
poll are satisfied first. Earlier filings of the same check reached the same conclusion
(`issues/things-that-now-work/20261128T225213Z-ecr-ecs-elbv2-an-ecs-service-with-a.md`,
`issues/things-that-now-work/20261121T212846Z-ecr-ecs-elbv2-the-no-loadbalancers-target-registration.md`).
