Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503
Issue-Key: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503|_assert_stays#30|Timeout|observed = probe()
Issue-Commit: b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19

# ecs__elbv2__logs: the ALB fail-open / empty-target-group 503 lifecycle still reaches no verdict — no RUNNING Fargate task, no awslogs stream and no unhealthy target health converge in budget

> _Note: this issue was identified against the code base at commit `b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTargetHealth

## Description
One net-new root cause, grounded in the single failing check the suite report lists under `### ecs__elbv2__logs` (3/6, 1 failed, 2 unloadable) and marks neither "ALREADY FILED" nor "OWNED by" any open issue.

SCOPE NOTE (read before changing code): the check reports only `Error: Check timed out after 60.0s`. Its own budgets (a 720 s RunTask→RUNNING wait, a 300 s awslogs-stream wait, a 300 s httpd-start-line poll, a 420 s 'target goes unhealthy' poll, a 60 s fail-open hold, a 300 s drain-to-empty poll and a 300 s 503 poll) exceed the replay ceiling, so the replay proves only that nothing the check awaited had happened while it ran. NO HTTP status, error code or error message of the emulator diverges here: every call it was asked it answered, and no refusal is being graded. Statements about WHICH wait blocks are labelled Hypothesis.

PRIOR WORK (none covers this failure; the report marks the check neither OWNED nor ALREADY FILED): 20261127T093558Z-ecs-elbv2-logs-the-alb-fail-open-empty--r2.md is RESOLVED and carries exactly this check's id and the same symptom; related earlier resolved issues on the same substrate include 20261115T045707Z and 20261115T051243Z (an ALB-attached awsvpc Fargate service never serves HTTP) and 20261120T095328Z. This is not a call that fix left refused — it is the same asynchronous lifecycle still not converging, so it is recorded as a continuation rather than a new defect class. Related OPEN issues that do NOT carry this check's replay key, named so one fix can be shared: 20261126T174146Z-ecs-logs-the-health-check-deployment-circuit-breaker.md and 20261204T044208Z-autoscaling-ecs-elbv2-the-cloudformation-deployed-fargate-execution.md.

Cause 1 of 1: the chain this behavior is read from never advances — a standalone awsvpc Fargate task serving HTTP on :80, its awslogs stream, and an ALB ip target registered by the task's private IP whose health check path the container 404s — so neither the documented fail-open routing, nor the exact unhealthy Reason/Description, nor the empty-target-group 503 is ever produced.
Failing check ids for this cause: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503.

AWS: Smithy (elasticloadbalancingv2) TargetHealth{State, Reason, Description}; TargetHealthStateEnum = initial, healthy, unhealthy, unhealthy.draining, unused, draining, unavailable; TargetHealthReasonEnum = Elb.RegistrationInProgress, Elb.InitialHealthChecking, Target.ResponseCodeMismatch, Target.Timeout, Target.FailedHealthChecks, Target.NotRegistered, Target.NotInUse, Target.DeregistrationInProgress, Target.InvalidState, Target.IpUnusable, Target.HealthCheckDisabled, Elb.InternalError. The model documents Target.ResponseCodeMismatch as 'The health checks did not return an expected HTTP code', and that Reason and Description are omitted when State is healthy. The rest is recorded behavior plus AWS's documented health-check semantics (https://docs.aws.amazon.com/elasticloadbalancing/latest/application/target-group-health-checks.html): RunTask places the task, DescribeTasks reports lastStatus 'RUNNING' with an attachment detail privateIPv4Address, the container's start line appears in its awslogs stream 'ecs/app/<task-id>'; after RegisterTargets([{Id:<task ip>, Port:80}]) with HealthCheckPath pointing at a path the container answers 404 for, DescribeTargetHealth reports State 'unhealthy', Reason 'Target.ResponseCodeMismatch' and Description 'Health checks failed with these codes: [404]' — 'Health checks failed with these codes: [' and ']' are AWS's fixed text and the code list is the status the health check actually observed. With that single target unhealthy the ALB FAILS OPEN, still serving HTTP 200 from the container while DescribeTargetHealth keeps reporting unhealthy; a target group with NO registered targets returns HTTP 503 and cannot carry the container's bytes; and correcting HealthCheckPath returns the target to 'healthy' with 200s. The marker, task id, private IP, ALB DNS name and ARNs in any one run are per-run values, not requirements.

Emulator: no assertion is reached; the check ends on the replay ceiling (`Error: Check timed out after 60.0s`). Its first graded step is `assert task['lastStatus'] == 'RUNNING'` after the 720 s _await_task poll, itself preceded by VPC/security-group/log-group/role/cluster creation and RegisterTaskDefinition. Hypothesis (not attributable from this replay): the task never reaches RUNNING with a private IP, so the awslogs stream, the health transition and the routing observations downstream are never reached; the resolved issues above recorded the same non-convergence for this flow.

Why: a client cannot distinguish an ALB that fails open (AWS's documented behavior when no target is healthy) from one that 503s, and cannot see WHY a target is unhealthy. Load-balancer troubleshooting that keys off Reason 'Target.ResponseCodeMismatch' and the 'Health checks failed with these codes: [...]' description gets nothing, and a wrong routing decision — 503 instead of a fail-open 200, or a 200 served from an empty target group — would go unnoticed.

Fix: the ecs Fargate task runtime and its ENI/private-IP reporting (the RunTask handler, the DescribeTasks projection and the task state they are served from) together with the elbv2 target-health evaluation and listener routing (the DescribeTargetHealth handler and the target-group state behind it), which must produce State 'unhealthy' with Reason 'Target.ResponseCodeMismatch' and the 'Health checks failed with these codes: [<observed codes>]' Description for a 404ing health-check path, fail open while no target is healthy, and answer 503 for an empty target group.

Traces: ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503 ('Check timed out after 60.0s').

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 1156/1450 passed (79.7%), 229 mismatched, 65 errored, 0 skipped, bootstrap_signal false. Service heading '### ecs__elbv2__logs': 3/6 (50%), 1 failed (2 unloadable, which say nothing about fidelity). The one failing check is marked neither OWNED nor ALREADY FILED.

Failing check, verbatim from the report:
[mismatch] ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503 — Error: Check timed out after 60.0s

Expected (AWS):
- RunTask (FARGATE, awsvpc, container serving :80 and printing '<marker> httpd-start', awslogs with stream prefix 'ecs') -> DescribeTasks reports lastStatus 'RUNNING' and an attachment detail privateIPv4Address.
- The awslogs stream 'ecs/app/<task-id>' contains the '<marker> httpd-start' line.
- CreateTargetGroup with HealthCheckPath set to a path the container 404s, an ALB and a forwarding listener; RegisterTargets([{Id:<task ip>, Port:80}]) -> DescribeTargetHealth reports State 'unhealthy', Reason 'Target.ResponseCodeMismatch', Description 'Health checks failed with these codes: [404]'.
- GET http://<alb-dns>/ returns HTTP 200 carrying the marker for the whole 60 s observation window WHILE that same target still reports unhealthy (fail open).
- DeregisterTargets drains the group to no targets at all, and GET http://<alb-dns>/ then returns HTTP 503 with the marker absent from the body, while DescribeTasks still reports the task RUNNING.
- ModifyTargetGroup(HealthCheckPath='/') plus RegisterTargets returns the target to 'healthy' with continued 200s.

Actual (emulator): none of the above is graded. The check is cut off at the 60 s replay ceiling inside the RunTask->RUNNING wait, so no lastStatus, no private IP, no log line, and no TargetHealth State/Reason/Description is ever produced to compare, and neither the fail-open 200 nor the empty-group 503 is observed. No HTTP status, error code or error message diverges — the emulator refused nothing. The marker, task id, private IP, ALB DNS name and ARNs in any single run are per-run values and are not requirements.

Smithy consulted (elasticloadbalancingv2): TargetHealth{State: TargetHealthStateEnum, Reason: TargetHealthReasonEnum, Description}; TargetHealthStateEnum = initial|healthy|unhealthy|unhealthy.draining|unused|draining|unavailable; TargetHealthReasonEnum includes Target.ResponseCodeMismatch ('The health checks did not return an expected HTTP code'), Target.Timeout, Target.FailedHealthChecks, Elb.InitialHealthChecking, Elb.RegistrationInProgress; Reason and Description are not provided when State is healthy. The 'Health checks failed with these codes: [...]' Description text and the ALB fail-open / empty-group 503 routing are recorded behavior plus AWS's documented target-group health-check semantics.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay ecs__elbv2__logs.alb-unhealthy-only-target-fails-open-empty-group-returns-503; it reproduces as 'Check timed out after 60.0s'.
2. In a VPC with two subnets, create an ALB security group open on 80 to the ingress CIDRs and a task security group open on 80 from the ALB SG; create a log group and an ECS execution role allowing logs:CreateLogStream and logs:PutLogEvents.
3. ecs RegisterTaskDefinition (FARGATE/awsvpc, awslogs driver with stream prefix 'ecs') for a container serving HTTP 200 with a marker on :80 and printing '<marker> httpd-start'.
4. ecs RunTask it in one subnet with the task SG, then poll ecs DescribeTasks for lastStatus 'RUNNING' plus the attachment's privateIPv4Address; record the latency and the lastStatus/stopCode/stoppedReason actually reached.
5. Poll the awslogs stream 'ecs/app/<task-id>' for the '<marker> httpd-start' line.
6. elbv2 CreateTargetGroup(target-type ip, HealthCheckPath='/sim2real-no-such-path'), CreateLoadBalancer, CreateListener forwarding to it, then RegisterTargets(Targets=[{Id:<task ip>,Port:80}]).
7. Poll elbv2 DescribeTargetHealth until the target is 'unhealthy'; assert Reason == 'Target.ResponseCodeMismatch' and Description == 'Health checks failed with these codes: [404]'.
8. For 60 s, repeatedly GET http://<alb-dns>/ while re-reading target health: expect HTTP 200 carrying the marker (fail open) while the target stays unhealthy.
9. elbv2 DeregisterTargets and poll until DescribeTargetHealth reports no targets at all; then GET http://<alb-dns>/ until it answers 503, assert the marker is absent from the body, and confirm DescribeTasks still reports the task RUNNING.
10. elbv2 ModifyTargetGroup(HealthCheckPath='/') and RegisterTargets again; expect the target to return to 'healthy' with 200s.
11. Re-replay the check id in trace_ids with per-wait timing recorded, to confirm the fix and to settle which wait blocks.
