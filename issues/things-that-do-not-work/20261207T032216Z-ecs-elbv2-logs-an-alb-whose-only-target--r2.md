Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503
Issue-Key: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503|_assert_stays#30|Timeout|observed = probe()
Issue-Commit: 534997cef0326c5e349135937db36dc96d924382

# ecs__elbv2__logs: an ALB whose only target is unhealthy never fails open, and an emptied target group never answers HTTP 503 — the scenario still reaches no verdict

> _Note: this issue was identified against the code base at commit `534997cef0326c5e349135937db36dc96d924382`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
Cause 1 of 1: the Application Load Balancer's fail-open routing over a single unhealthy ECS ip target, and the HTTP 503 a target group with no registered targets answers, are not reproduced. The only non-owned failing check of this service is cut off before it can compare any of the three graded outcomes. Failing check id: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503.

AWS: Smithy (com.amazonaws.elasticloadbalancingv2): DescribeTargetHealth returns TargetHealthDescriptions[].TargetHealth{State,Reason,Description}; TargetHealthStateEnum = initial|healthy|unhealthy|unhealthy.draining|unused|draining|unavailable and TargetHealthReasonEnum includes Target.ResponseCodeMismatch, documented on TargetHealth$Reason as "The health checks did not return an expected HTTP code" (no Reason and no Description when State=healthy). AWS's target-group health-check documentation states that when no target of a target group is healthy the load balancer fails open and routes to all registered targets regardless of health, and that a load balancer with no healthy registered target answers the client HTTP 503 from the load balancer itself. Recorded behavior only for the end-to-end sequence: the recording shows (a) a group whose single ip target reports State='unhealthy', Reason='Target.ResponseCodeMismatch' (only HealthCheckPath is wrong; the container still serves on :80) answering GET / with HTTP 200 and the container's marker body; (b) with that target deregistered so the group is empty, the same GET answering HTTP 503; (c) after HealthCheckPath is restored, the target reporting State='healthy' and GETs still answering 200. The marker string, task IP, load-balancer name and port are per-run values, not part of the requirement.

Emulator: none of the three outcomes is observed. The check is terminated with 'Error: Check timed out after 60.0s' while still converging the preconditions it polls for — the awsvpc ECS task reaching lastStatus=RUNNING with a private IP on its ENI attachment, its awslogs stream carrying the httpd start line, and the registered ip target reaching State='unhealthy'/Reason='Target.ResponseCodeMismatch' through DescribeTargetHealth. No HTTP status is ever compared, so neither the fail-open 200, nor the empty-group 503, nor the repaired-health-check 200 is served.

Why: fail-open versus 503 is the difference between a degraded-but-serving application and a hard outage, and it is exactly what a client's resilience and chaos tests assert. A client cannot verify that a misconfigured health check still leaves traffic flowing, cannot verify that an emptied target group surfaces as 503 rather than a hang or a 502, and cannot observe a target's health transition at all, so capacity-loss runbooks and health-check rollout procedures written against AWS cannot be rehearsed against the emulator.

Fix: the elbv2 listener's request-routing and target-health-evaluation component (fail open to all registered targets when none of the forwarded group is healthy; answer HTTP 503 when the group holds no registered target), together with the ECS-task-to-target-group registration and the health-check prober whose verdict must surface through DescribeTargetHealth as State/Reason. Related issues: resolved issue 20261206T090528Z-ecs-elbv2-logs-an-alb-whose-only-target.md claimed this same scenario, but the check still times out identically at its 60 s cap, so its fix did not make the behaviour observable; open issues 20261111T010150Z-ecs-elbv2-logs-alb-fail-open-with-a-single-unhealthy-ecs.md (stale replay key: _poll_until#18) and 20261206T172155Z-ecs-elbv2-logs-the-alb-s-published-dnsname.md (unserved .elb.localhost DNSName) describe the same area but the replay report does not mark this check as owned by either, so this filing re-grounds it in the current replay.

Traces: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503 (the only failing check of this service not marked OWNED/ALREADY FILED in this run).

## Evidence
Expected (AWS): with one registered ip target whose TargetHealth.State='unhealthy' and TargetHealth.Reason='Target.ResponseCodeMismatch' (only HealthCheckPath unserved), GET http://<alb-dns>/ answers HTTP 200 carrying the container's marker body (fail open); with that target deregistered so the group is empty, the same GET answers HTTP 503; after ModifyTargetGroup restores a served HealthCheckPath and the target re-registers, DescribeTargetHealth reports State='healthy' (no Reason, no Description) and GETs continue to answer 200.

Actual (emulator): no graded comparison is reached — 'Error: Check timed out after 60.0s' (verdict: mismatch). The polls for the awsvpc task's RUNNING state with a private IP, for the awslogs start line, and for DescribeTargetHealth reporting unhealthy/Target.ResponseCodeMismatch never settle, so no HTTP status, no fail-open 200 and no empty-group 503 is ever produced.

## Steps to Reproduce
1. In the default VPC create two security groups (ALB open on 80 from the test ingress CIDRs, task open on 80 from the ALB SG) and a CloudWatch Logs group.
2. ecs.RegisterTaskDefinition for an httpd container on port 80 using the awslogs driver, then ecs.RunTask in awsvpc mode on one subnet; wait for lastStatus=RUNNING and read the task's private IP from its ENI attachment.
3. elbv2.CreateTargetGroup(TargetType=ip, HealthCheckPath=<a path the container does not serve>), elbv2.CreateLoadBalancer (application, internet-facing), elbv2.CreateListener :80 forwarding to that group, then elbv2.RegisterTargets with the task IP on port 80.
4. Poll elbv2.DescribeTargetHealth until State='unhealthy' with Reason='Target.ResponseCodeMismatch', then GET http://<DNSName>/ — AWS answers 200 with the container marker (fail open).
5. elbv2.DeregisterTargets so the group is empty and GET again — AWS answers 503.
6. elbv2.ModifyTargetGroup back to a served HealthCheckPath, re-register the target, and confirm State='healthy' with GETs at 200.
Against the emulator the run never gets past step 4 and is killed at the 60 s cap with no observable target-health transition and no served response.
