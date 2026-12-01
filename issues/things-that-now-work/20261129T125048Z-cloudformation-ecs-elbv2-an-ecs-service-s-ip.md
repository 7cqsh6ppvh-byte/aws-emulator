Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive
Issue-Key: cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive|run#16|AssertionError|assert victim_before["TargetHealth"]["State"] == "healthy"
Issue-Commit: 7d82dbfde246c310b5fe4e0c6ed99f2c9bec19bf

# cloudformation__ecs__elbv2: an ECS service's ip target is still not `healthy` in DescribeTargetHealth after the service reaches steady state, so the stop-task drain/deregister path is never reached

> _Note: this issue was identified against the code base at commit `7d82dbfde246c310b5fe4e0c6ed99f2c9bec19bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
Cause 1 of 1: a Fargate service (desiredCount 2, launchType FARGATE, awsvpc) is created with a `loadBalancers` entry pointing at an ip-type HTTP:80 target group (HealthCheckProtocol HTTP, HealthCheckPath /, HealthCheckIntervalSeconds 10, HealthCheckTimeoutSeconds 5, HealthyThresholdCount 2, UnhealthyThresholdCount 2, deregistration_delay.timeout_seconds 20) behind an active internet-facing ALB with a forward default action. After the ECS `services_stable` waiter returns and ListTasks reports exactly 2 RUNNING tasks, DescribeTargetHealth on the target group DOES contain a TargetHealthDescription whose Target.Id is the task's ENI privateIPv4Address — but its TargetHealth.State is not `healthy`.

AWS: Smithy: DescribeTargetHealth returns TargetHealthDescriptions[].TargetHealth.State of enum TargetHealthStateEnum = initial|healthy|unhealthy|unhealthy.draining|unused|draining|unavailable, with Reason (TargetHealthReasonEnum) and Description present only while the state is not `healthy` (`If the target state is healthy, a reason code is not provided`). On AWS an ECS service wired to a target group only completes its deployment and reach steady state (what `services_stable` waits for) once the tasks it registered pass the target group's health checks, so by the time that waiter returns, each running task's ENI IP target reports State `healthy` with no Reason — the registered ip target's health must converge to `healthy` for a container that serves the health-check path, not stay pinned at its registration-time state.

Emulator: the registration itself happens (the task's ENI IP is present in TargetHealthDescriptions), but its TargetHealth.State is some other value (initial/unused/unhealthy) at the moment the service is already reported stable, so `assert victim_before["TargetHealth"]["State"] == "healthy"` fails with a bare AssertionError. Hypothesis: ECS-driven target registration never runs a health evaluation for ip targets (the state is written once at registration and never advanced), and/or the ECS `services_stable`/steady-state signal does not depend on the target group's health at all, so it reports stable while the target is still pre-healthy.

Why: a client that waits for its ECS service to be stable and then reads target health — the standard deploy gate — sees a service AWS would call in service with no healthy target, and concludes its rollout failed or its targets are broken. Because the check cannot get past that gate, the whole downstream contract is unobservable: stopping a task must move its target to `draining` (honouring deregistration_delay.timeout_seconds) and then remove it from DescribeTargetHealth entirely, and none of that drain/deregister behaviour can be exercised while the target never becomes healthy.

Fix: the ELBv2 target-health evaluation for ip-type target groups registered by an ECS service (the health-check state machine that must advance initial -> healthy after HealthyThresholdCount successful checks), together with the ECS service steady-state/deployment-completion signal that must not report a load-balanced service stable before its registered targets are healthy.

Related open issues that do NOT cover this check (none carries its replay key): 20261107T183213Z-cloudformation-ecs-elbv2-an-ecs-service-s-tasks.md reports DescribeTargetHealth staying EMPTY for wired services (here the target IS registered), 20261120T072425Z-cloudformation-ecs-elbv2-3-net-new-causes-a.md reports a port-mismatched target group reporting healthy (the opposite polarity), and 20261104T045949Z-cloudformation-ecs-elbv2-cloudformation-provisioned-ecs-elbv2-resources.md is about CFN-provisioned resources being absent from their owning services.

Traces: cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive (assertion at check line 40, before StopTask is issued).

## Evidence
Failing check: [mismatch] cloudformation__ecs__elbv2.elbv2-deregisters-targets-on-ecs-task-stop-positive

Traceback (from the replay report):
  File "check_cloudformation__ecs__elbv2_elbv2_deregisters_targets_on_ecs_task_stop_positive.py", line 40, in run
    assert victim_before["TargetHealth"]["State"] == "healthy"
  AssertionError

Expected: after `ecs.get_waiter("services_stable")` returns for the 2-task Fargate service and ListTasks(desiredStatus=RUNNING) returns 2 task ARNs, DescribeTargetHealth(TargetGroupArn=<tg>) contains a TargetHealthDescription with Target.Id == the task's attachments[ElasticNetworkInterface].details[privateIPv4Address] and TargetHealth.State == "healthy" (and, per the model, no Reason/Description member for a healthy target).

Actual: that description exists for the task's private IP, but TargetHealth.State is a value other than "healthy" — the state never advances past its registration-time value even though ECS already reports the service stable.

The subsequent contract the check could therefore never grade: after StopTask on that task, the target's state must become "draining" (deregistration_delay.timeout_seconds = 20) and then disappear from TargetHealthDescriptions altogether; it must never stay "healthy" while the task is STOPPING/STOPPED.

## Steps to Reproduce
1. Create a VPC (10.42.0.0/16) with an internet gateway, two public subnets in two AZs, a route table with a default route, and a security group with a self-referencing tcp 0-65535 ingress rule.
2. CreateCluster; RegisterTaskDefinition (networkMode awsvpc, FARGATE, cpu 256, memory 512, one container `web` from a plain HTTP image with containerPort 80).
3. CreateLoadBalancer (application, internet-facing, ipv4, the two subnets, that SG) and poll DescribeLoadBalancers until State.Code == "active".
4. CreateTargetGroup (Protocol HTTP, Port 80, TargetType ip, HealthCheckProtocol HTTP, HealthCheckPath /, HealthCheckIntervalSeconds 10, HealthCheckTimeoutSeconds 5, Healthy/UnhealthyThresholdCount 2) and ModifyTargetGroupAttributes deregistration_delay.timeout_seconds=20; CreateListener HTTP:80 with a forward default action to it.
5. CreateService with desiredCount 2, launchType FARGATE, awsvpcConfiguration over the two subnets with assignPublicIp ENABLED, loadBalancers=[{targetGroupArn, containerName web, containerPort 80}], healthCheckGracePeriodSeconds 120.
6. Wait for the ECS `services_stable` waiter, then ListTasks(desiredStatus=RUNNING) (2 ARNs) and DescribeTasks to read one task's ENI privateIPv4Address.
7. DescribeTargetHealth(TargetGroupArn) and read the description whose Target.Id is that IP.
   AWS: TargetHealth.State == "healthy". Emulator: some other state, so the assertion fails before StopTask is ever issued.
8. (Blocked by step 7) StopTask that task and poll DescribeTargetHealth: the target must go "draining" and then vanish from the list.
