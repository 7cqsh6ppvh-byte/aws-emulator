Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config
Issue-Key: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config|run#14|Timeout|while time.monotonic() < deadline:
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# ecr__ecs__elbv2: an ECS service with a loadBalancers block never registers its task in the target group, so the no-loadBalancers differential reaches no verdict

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateService

## Description
Cause 1 of 1: a Fargate/awsvpc ECS service created WITH a loadBalancers block (targetGroupArn + containerName + containerPort) never registers its running task as a target in that target group, so DescribeTargetHealth on the wired target group stays empty. The check uses that registration as its positive control for the negative case (an identical service created WITHOUT loadBalancers must leave an unrelated target group empty), so with the control unreachable the check is terminated by its budget without a verdict.

AWS: Smithy ECS CreateServiceRequest.loadBalancers documents that for Application/Network Load Balancers the object 'must contain the load balancer target group ARN, the container name, and the container port', and that 'when a task from this service is placed ... the container instance and port combination is registered as a target in the target group that's specified here'; it further documents that awsvpc-mode services (Fargate) are associated with an elastic network interface, so their target groups must use target type 'ip'. So the observable is: once the wired service's task is RUNNING (describe_services runningCount == 1), elbv2.DescribeTargetHealth(TargetGroupArn=<wired tg>) returns exactly one TargetHealthDescription whose Target.Id is the task ENI's private IP and Target.Port is the container port — values taken from the task's ENI and the service's loadBalancers entry, never fixed literals. A target group that no service references stays empty (TargetHealthDescriptions == []) for as long as nothing registers into it.

Emulator: the replay is cut off at the harness per-check budget ('Check timed out after 60.0s') with no verdict. The check waits, in order, for runningCount == 1 on the service without loadBalancers and on the service with loadBalancers (describe_services polls), then for the wired target group to report exactly 1 target (elbv2.describe_target_health poll, 180 s), and only then enters the 60 s sustained window that asserts the unwired target group is still empty. The graded assertion is never reached. Hypothesis: the ECS service→ELBv2 registration effect is absent — CreateService stores the loadBalancers block but nothing ever calls through to the target group — so the positive-control poll can never be satisfied; the open issue 20261104T060239Z-cloudwatch-ecr-ecs-fargate-tasks-never-leave-running.md concerns ECS task lifecycle under a different service token and does not carry this check's replay key, so this is filed separately and should be reconciled with it and with 20261126T174146Z-ecs-elbv2-logs-a-container-whose-healthcheck-command.md.

Why: a client that deploys the standard ALB-fronted ECS service pattern gets a load balancer with a permanently empty target group: the listener has nothing to forward to, health never becomes healthy, and rollout/health gating built on DescribeTargetHealth never converges. Negative-delivery tests ('a service without loadBalancers must not register') also pass vacuously, because nothing registers under any configuration.

Fix: the ECS service/deployment state that owns task placement must, when the service carries a loadBalancers entry, register each running task's awsvpc ENI address and container port into the named target group (and deregister on task stop / service delete); the ELBv2 DescribeTargetHealth path must then report those registrations. A service with no loadBalancers entry must keep registering nothing.

Traces: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config. Note for the fixer: the check's own waits plus its 60 s sustained window exceed the 60 s per-check budget, so the only replay signal is budget exhaustion plus the never-satisfied observable named above; confirm the fix by checking that DescribeTargetHealth on the wired target group lists one ip target shortly after the wired service's task reaches RUNNING, while the unreferenced target group stays empty.

## Evidence
Suite report, ### ecr__ecs__elbv2: '[mismatch] ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config / Error: Check timed out after 60.0s'. Expected: after create_service(..., launchType='FARGATE', networkConfiguration={awsvpcConfiguration:{...}}, loadBalancers=[{'targetGroupArn': TG_WIRED, 'containerName': 'app', 'containerPort': 80}]) and the task reaching runningCount 1, elbv2.describe_target_health(TargetGroupArn=TG_WIRED)['TargetHealthDescriptions'] has length 1 (Target.Id = task ENI private IP, Target.Port = 80), while describe_target_health on the separately created, unreferenced target group returns [] throughout. Actual: the wired target group's target count never reaches 1 within the poll, so the check never evaluates the negative assertion and is killed at the 60 s budget.

## Steps to Reproduce
1. Create a VPC with two subnets, an IGW/route table and a security group (ec2).
2. elbv2.create_target_group(Name=TG_UNUSED, Protocol='HTTP', Port=80, VpcId=vpc, TargetType='ip') — referenced by nothing.
3. elbv2.create_load_balancer(Type='application', Subnets=[...], SecurityGroups=[sg]) + create_target_group(TG_WIRED, TargetType='ip') + create_listener(forward to TG_WIRED).
4. ecs.create_cluster; ecs.register_task_definition(networkMode='awsvpc', requiresCompatibilities=['FARGATE'], cpu='256', memory='512', one container 'app' with portMappings containerPort 80).
5. ecs.create_service(... desiredCount=1, launchType='FARGATE', awsvpcConfiguration with the subnets/sg, NO loadBalancers).
6. ecs.create_service(... same, plus loadBalancers=[{'targetGroupArn': TG_WIRED, 'containerName': 'app', 'containerPort': 80}], healthCheckGracePeriodSeconds=120).
7. Poll describe_services until runningCount == 1 for both services, then poll elbv2.describe_target_health(TargetGroupArn=TG_WIRED): on AWS one ip target appears; on the emulator it stays empty.
8. Poll describe_target_health(TargetGroupArn=TG_UNUSED): must stay [] on both.

## Resolution
Cause 1 of 1 is DECLINED: the registration effect it reports as absent is present, and the
evidence that it is present — over a set of inputs, not the recorded one — is now in the tree.

Driving this very flow through the real operations over one shared engine
(`core/router/tests/all/ecs_service_registers_its_task_in_every_bound_group.rs`, four rows) gives:
every Fargate/awsvpc service reaches `runningCount` 1, and every target group its own
`loadBalancers` bindings name reports exactly one `TargetHealthDescription` whose `Target.Id` is
that service's task's ENI private IPv4 address and whose `Target.Port` is the bound
`containerPort`, settled `healthy`; the group no service binds reports `[]` on every pass of the
window the tasks come up in and on every read after; and the service created with no
`loadBalancers` member reports `loadBalancers: []` and is a target of no group. The rows differ
along the number of target groups ONE service binds — one, two, and the five a service may bind —
which is the axis the recorded single-binding case is one row of. It converges in about 7 s.
The same observable is already pinned by
`core/router/tests/all/ecs_target_registration_over_every_path_to_the_registry.rs`,
`core/router/tests/all/elbv2_unbound_group_stays_empty_beside_its_registered_ecs_task.rs` and
`core/router/tests/all/ecs_targets_follow_the_services_own_bindings.rs`.

The path that performs it:
`services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/load_balancer_targets.rs`
(`load_balancer_target_registrations`, `reconcile_target_group_registrations`,
`settle_load_balancer_targets`), settled after the clock pass by every door that moves a task
(`ops/create_service.rs`, `ops/update_service.rs`, `ops/delete_service.rs`,
`ops/describe_services.rs`, `ops/list_tasks.rs`, `ops/describe_tasks.rs`, `ops/stop_task.rs`) and
between calls by the clock pump (`state/task_events.rs`).

Why the replay key cannot clear, and why a later scan should not re-file this as the same defect:
the check body ENDS with a 60 s sustained-emptiness window over the unreferenced group
(`_wait_running_count(...,360)` -> `_wait_target_count(tg_wired,1,180)` -> a 60 s loop asserting
`describe_target_health(tg_unused) == []`, with `time.sleep(2)` between looks), while the replay
harness kills a check at 60.0 s. The check therefore cannot complete inside its own budget however
fast the emulator converges, and the timeout lands in that trailing loop of the check body
(`run#14`) rather than in the poll helpers the earlier filings of this same check named
(`_poll_until#9`, `_poll_until#11`) — i.e. both `runningCount` waits and the positive-control
target poll are already satisfied before the budget runs out. Budget exhaustion on this check is
therefore not evidence of a missing registration.
