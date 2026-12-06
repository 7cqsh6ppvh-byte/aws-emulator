Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503
Issue-Key: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503|_assert_stays#30|Timeout|observed = probe()
Issue-Commit: ce4e647af9d024a580139dbf910245ec861daa74

# ecs__elbv2__logs: an ALB whose only target is unhealthy never fails open and an empty target group never answers 503 — the check reaches no verdict

> _Note: this issue was identified against the code base at commit `ce4e647af9d024a580139dbf910245ec861daa74`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
Cause 1 of 1: the Application Load Balancer's fail-open behaviour over an ECS ip target, and the HTTP 503 of a target group with no targets, are not reproduced; the check that grades them is cut off before it can compare any of the three outcomes. Failing check id: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503.

AWS: Smithy (com.amazonaws.elasticloadbalancingv2): DescribeTargetHealth returns TargetHealthDescriptions[].TargetHealth with State and Reason, where Reason takes values such as Target.ResponseCodeMismatch for a target whose health-check response code does not match the matcher. AWS's target-group health-check documentation states that when every target in a target group is unhealthy the load balancer fails open and routes the request to all targets regardless of health, and that a load balancer with no healthy registered targets answers the client with HTTP 503. Recorded behavior only for the end-to-end sequence: the recording shows (a) a target group whose single ip target reports State='unhealthy', Reason='Target.ResponseCodeMismatch' (only the health-check path is wrong; the container still serves on :80) answering GET / with HTTP 200 and the container's marker body; (b) with that target deregistered, the same GET answering HTTP 503; (c) after the health-check path is corrected, the target reporting State='healthy' and GETs still answering 200.

Emulator: none of the three outcomes is observed. The check is terminated with 'Error: Check timed out after 60.0s' while still converging the preconditions (the awsvpc ECS task reaching RUNNING with a private IP, its awslogs stream carrying the httpd start line, and the registered ip target reaching unhealthy/Target.ResponseCodeMismatch through DescribeTargetHealth). Consequently the fail-open 200, the empty-group 503, and the repaired-health-check 200 are all unverified.

Why: fail-open versus 503 is the difference between a degraded-but-serving application and a hard outage, and it is exactly what a client's resilience and chaos tests assert. A client cannot verify that a misconfigured health check still leaves traffic flowing, cannot verify that an emptied target group surfaces as 503 rather than a hang or a 502, and cannot observe a target's health transition at all — so capacity-loss runbooks and health-check rollout procedures written against AWS cannot be rehearsed.

Fix: the elbv2 listener's request-routing and target-health evaluation component — fail open to all targets when no target of the forwarded group is healthy, answer HTTP 503 when the group has no registered targets — together with the ECS-task-to-target-group registration and the health-check prober whose verdict must surface through DescribeTargetHealth as State/Reason. Open issue 20261111T010150Z-ecs-elbv2-logs-alb-fail-open-with-a-single-unhealthy-ecs.md describes this same behaviour but the replay report does not mark this check as owned by it (its recorded failure key no longer matches: the failure is now a bare 60 s cut-off with no traceback frame), and open issues 20261108T200250Z-ecs-elbv2-logs-an-alb-fronted-awsvpc-fargate.md and 20261110T220525Z-ecs-elbv2-logs-2-net-new-causes-the.md cover other checks of this service; this filing re-grounds the finding in the current replay.

Traces: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503.

## Evidence
Expected (AWS): with one registered ip target whose TargetHealth.State='unhealthy' and TargetHealth.Reason='Target.ResponseCodeMismatch' (wrong HealthCheckPath only), GET http://<alb-dns>/ answers HTTP 200 carrying the container's marker body (fail open); with that target deregistered so the group is empty, the same GET answers HTTP 503; after ModifyTargetGroup restores a served HealthCheckPath, DescribeTargetHealth reports State='healthy' and GETs continue to answer 200.

Actual (emulator): none of the three is reached — 'Error: Check timed out after 60.0s'. The polls for the task's RUNNING state with a private IP, for the awslogs start line, and for DescribeTargetHealth reporting unhealthy/Target.ResponseCodeMismatch never settle, so no HTTP status is ever compared.

## Steps to Reproduce
1. In the default VPC create two security groups (ALB open on 80 from the test CIDRs, task open on 80 from the ALB SG) and a CloudWatch Logs group.
2. ecs.RegisterTaskDefinition for an httpd container on port 80 with the awslogs driver, then ecs.RunTask in awsvpc mode on one subnet; wait for lastStatus=RUNNING and read the task's private IP from its ENI attachment.
3. elbv2.CreateTargetGroup(TargetType=ip, HealthCheckPath='/sim2real-no-such-path'), elbv2.CreateLoadBalancer, elbv2.CreateListener forwarding to it, then elbv2.RegisterTargets with the task IP on port 80.
4. Poll elbv2.DescribeTargetHealth until State='unhealthy' with Reason='Target.ResponseCodeMismatch', then GET http://<DNSName>/ — AWS answers 200 with the container marker.
5. elbv2.DeregisterTargets so the group is empty and GET again — AWS answers 503.
6. elbv2.ModifyTargetGroup back to a served HealthCheckPath, re-register, and confirm State='healthy' with GETs at 200. Against the emulator the run never gets past step 4 and is killed at its 60 s cap.
