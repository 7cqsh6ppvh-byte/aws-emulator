Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config
Issue-Key: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config|run#14|Timeout|while time.monotonic() < deadline:
Issue-Commit: 1d325755acd9d8bf489e265f2dcfc84ab07a574a

# ecr__ecs__elbv2: an ECS service created with a loadBalancers block never registers its task as an ELBv2 target, so the no-loadBalancers negative control reaches no verdict inside its budget

> _Note: this issue was identified against the code base at commit `1d325755acd9d8bf489e265f2dcfc84ab07a574a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
Cause 1 of 1 — ECS→ELBv2 target registration never happens, so the positive control of the "no loadBalancers ⇒ no registration" differential never settles and the check is cut off at its 60 s budget with no verdict. Failing check: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config.

AWS: an ECS service whose CreateService request carries a `loadBalancers` entry (targetGroupArn + containerName + containerPort) has each of its running tasks registered as a target in that target group. Smithy (ECS, com-amazonaws-ecs-amazonec2containerservicev20141113): shape `LoadBalancer` — "The load balancer configuration to use with a service or task set. When you add, update, or remove a load balancer configuration, Amazon ECS starts a new deployment with the updated Elastic Load Balancing configuration. This causes tasks to register to and deregister from load balancers." For an `awsvpc`/FARGATE service against a `TargetType: ip` target group, elbv2 DescribeTargetHealth on that target group therefore returns one TargetHealthDescription per running task (Target.Id = the task ENI's private IP, Target.Port = the container port), transitioning initial → healthy once the health check passes. A target group that no service references stays empty: DescribeTargetHealth returns `TargetHealthDescriptions: []`. The pairing of those two facts is the behaviour under test — the emptiness of the unwired group only means something once the wired group is observed non-empty.

Emulator: the wired service's task never appears in its target group. The check drives the whole scenario against the emulator (VPC/subnets/SG, cluster, awsvpc FARGATE task definition, one target group left unwired, one ALB + target group + listener, then two identical services — one without `loadBalancers`, one with it), waits for both services to report runningCount == 1, and then polls DescribeTargetHealth on the WIRED target group for one target (budget 180 s). That positive control never becomes non-empty, so the check never reaches its sustained 60 s assertion on the unwired group and is killed: "Error: Check timed out after 60.0s". No elbv2 refusal and no ECS refusal is returned — the registration effect simply does not occur, which is the same shape of defect already open for other service groupings (e.g. 20261107T183213Z-cloudformation-ecs-elbv2-an-ecs-service-s-tasks.md, 20261105T143800Z-cloudwatch-ecs-elbv2-logs-3-net-new-causes.md); neither of those open issues carries this check's replay key, and this grouping (ecr__ecs__elbv2) is not covered by them.

Why: a client that wires an ECS service to a target group and then waits (directly, or via a CFN/CDK deploy, a deployment-circuit-breaker, or an ALB health gate) for its tasks to show up in DescribeTargetHealth waits forever against the emulator, and never sees the task's IP/port registered or its health transition. Negative controls built on the same signal are also unusable: because the wired group is empty too, an empty unwired group proves nothing, so a user cannot distinguish "my loadBalancers wiring is missing" from "registration is not implemented".

Fix: the ECS service/deployment reconciler that owns a service's `loadBalancers` list must, when a task reaches RUNNING, register that task's awsvpc ENI address and the mapped containerPort into the referenced target group's membership in ELBv2 state (and deregister it when the task stops or the loadBalancers entry is removed), so elbv2 DescribeTargetHealth serves one TargetHealthDescription per running task and continues to serve an empty list for target groups no service references.

Traces: ecr__ecs__elbv2.elbv2-no-target-registration-without-service-lb-config (mismatch; killed at the 60 s budget while polling DescribeTargetHealth on the wired target group).

## Evidence
Expected (AWS): after CreateService with loadBalancers=[{targetGroupArn: <wired TG>, containerName: app, containerPort: 80}] and runningCount == 1, elbv2.DescribeTargetHealth(TargetGroupArn=<wired TG>) returns exactly one TargetHealthDescription (Target.Id = the task's ENI private IPv4, Target.Port = 80), while DescribeTargetHealth on the target group no service references returns TargetHealthDescriptions: [] for the whole observation window.

Actual (emulator): DescribeTargetHealth(TargetGroupArn=<wired TG>) keeps returning TargetHealthDescriptions: [] — the positive control `_wait_target_count(ctx, tg_wired, 1, timeout_s=180)` never satisfies its predicate, the check's sustained 60 s assertion on the unwired group is never reached, and the run ends with "Error: Check timed out after 60.0s". Both services do report runningCount == 1, so the stall is specifically the registration effect, not task placement.

## Steps to Reproduce
1. ec2: create a VPC (10.99.0.0/16), two subnets in two AZs with MapPublicIpOnLaunch, an IGW + default route, and a security group allowing tcp 0-65535 from itself.
2. ecs: CreateCluster; RegisterTaskDefinition with networkMode=awsvpc, requiresCompatibilities=[FARGATE], cpu=256, memory=512 and one container `app` (busybox httpd) with portMappings containerPort 80/tcp.
3. elbv2: CreateTargetGroup A (HTTP:80, TargetType=ip, in that VPC) and leave it unreferenced. CreateLoadBalancer (application, internet-facing, both subnets) + CreateTargetGroup B (same settings, with an HTTP / health check) + CreateListener forwarding to B.
4. ecs: CreateService #1 with launchType=FARGATE, awsvpcConfiguration over those subnets/SG, desiredCount=1 and NO loadBalancers. CreateService #2 identical but with loadBalancers=[{targetGroupArn: B, containerName: app, containerPort: 80}] and healthCheckGracePeriodSeconds=120.
5. Poll DescribeServices until both services report runningCount == 1 (both do).
6. Poll elbv2 DescribeTargetHealth(TargetGroupArn=B) for one TargetHealthDescription: it stays [] until the budget ends, so the sustained check that DescribeTargetHealth(TargetGroupArn=A) stays [] is never graded.
