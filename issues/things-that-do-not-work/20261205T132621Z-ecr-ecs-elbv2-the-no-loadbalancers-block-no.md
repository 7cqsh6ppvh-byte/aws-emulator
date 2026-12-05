Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config
Issue-Key: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config|run#14|Timeout|while time.monotonic() < deadline:
Issue-Commit: 4d97da6ee8f91223680f966b51ec923ea0fdfc83

# ecr__ecs__elbv2: the 'no loadBalancers block ⇒ no target registration' differential reaches no verdict — the check is killed at its 60 s cap before either ECS service runs a task

> _Note: this issue was identified against the code base at commit `4d97da6ee8f91223680f966b51ec923ea0fdfc83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
Cause 1 of 1: the ECS → ELBv2 registration lifecycle never converges, so the negative control (a service with no `loadBalancers` block registers nothing) cannot be distinguished from a service that simply never runs.

AWS: an ECS service created WITH a `loadBalancers` entry registers each RUNNING task of its awsvpc network configuration as an `ip` target in the named target group, so DescribeTargetHealth on that target group returns one TargetHealthDescription per task (Smithy: DescribeTargetHealth input TargetGroupArn required, output TargetHealthDescriptions; errors TargetGroupNotFound / InvalidTarget / HealthUnavailable). An otherwise identical service created WITHOUT a `loadBalancers` block registers with no target group at all, so an unrelated target group in the same VPC stays empty — DescribeTargetHealth returns TargetHealthDescriptions: [] and keeps returning [] for as long as it is polled. DescribeServices must meanwhile report runningCount == desiredCount for both services. The check needs the positive control (the wired target group reaching one target) before the sustained absence on the unwired target group means anything.

Emulator: the check produces no verdict. The only output recorded for the replay is `Error: Check timed out after 60.0s` — the entire per-check budget is consumed before the positive control is satisfied, i.e. before `_wait_running_count` for either service and `_wait_target_count` on the wired target group complete. Because the control never passes, the emptiness of the unwired target group proves nothing: an emulator that registers no targets for any service and an emulator that correctly omits registration only for the unwired service are indistinguishable. Related but NOT covering this check: 20261105T143800Z-cloudwatch-ecs-elbv2-logs-3-net-new-causes.md and 20261107T183213Z-cloudformation-ecs-elbv2-an-ecs-service-s-tasks.md (ECS tasks never become ELBv2 targets in other service groupings), and 20261110T220525Z-ecr-ecs-elbv2-the-ecs-container-health-alb.md (the ECR/ECS/ALB convergence check reaching no verdict).

Why: a client that waits for its service's tasks to appear in the target group before shifting traffic waits forever, and a client that uses an empty DescribeTargetHealth as proof that a service is correctly unwired draws that conclusion from an emulator in which nothing ever registers. Both the convergence signal (runningCount) and the registration signal are unusable.

Fix: the ECS service-to-ELBv2 registration path — the service scheduler that must drive desiredCount to runningCount for an awsvpc/Fargate service and, when the service carries a `loadBalancers` entry, register each RUNNING task's ip as a target so elbv2 DescribeTargetHealth reports it (and register nothing when that entry is absent).

Traces: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config (mismatch, 'Check timed out after 60.0s').

## Evidence
Expected: DescribeServices reports runningCount 1 for both the service created with a `loadBalancers` entry and the one created without it; DescribeTargetHealth on the wired target group returns exactly one TargetHealthDescription for the running task (positive control); DescribeTargetHealth on the unrelated, unwired target group returns TargetHealthDescriptions: [] on every poll across the sustained window.

Actual: no assertion is ever reached. The replay reports only `Error: Check timed out after 60.0s` for ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config — the scenario burns its whole per-check budget before the positive control (one target registered for the wired service) is ever satisfied, so the negative differential is unobservable.

## Steps to Reproduce
1. ec2: create_vpc 10.99.0.0/16, internet gateway, two subnets (10.99.0.0/24, 10.99.1.0/24) with MapPublicIpOnLaunch, route table with 0.0.0.0/0 to the IGW, and a security group.
2. ecs.create_cluster and ecs.register_task_definition (awsvpc / Fargate).
3. elbv2.create_target_group (target-type ip) in that VPC and leave it unattached; separately create an ALB + listener + target group in the same VPC/subnets.
4. ecs.create_service twice with desiredCount 1 — once with no `loadBalancers` block, once with `loadBalancers` pointing at the ALB's target group.
5. Poll ecs.describe_services until runningCount == 1 for both, then poll elbv2.describe_target_health on the wired target group until it reports 1 target — observe the check is cut off at 60 s before these are satisfied.
6. Intended continuation: poll describe_target_health on the unattached target group for 60 s and assert it stays [].
