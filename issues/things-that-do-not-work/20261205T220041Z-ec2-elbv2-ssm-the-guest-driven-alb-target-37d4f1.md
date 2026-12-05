Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__elbv2__ssm.dtgthealth-guest-health-endpoint-decides-alb-target-rotation ec2__elbv2__ssm.dtgthealth-guest-stalled-health-response-times-out-and-withdraws-the-target
Issue-Key: ec2__elbv2__ssm.dtgthealth-guest-health-endpoint-decides-alb-target-rotation|_poll#14|Timeout|time.sleep(interval_s)
Issue-Key: ec2__elbv2__ssm.dtgthealth-guest-stalled-health-response-times-out-and-withdraws-the-target|_poll#14|Timeout|time.sleep(interval_s)
Issue-Commit: 792acd2963c842c794e6473c84820c45ba27f671

# ec2__elbv2__ssm: the guest-driven ALB target-health scenarios still reach no verdict — both dtgthealth checks are killed at their 60 s budget with no phase reporting

> _Note: this issue was identified against the code base at commit `792acd2963c842c794e6473c84820c45ba27f671`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendCommand

## Description
Cause 1 of 1: the in-guest leg of the ALB target-health scenarios never completes, so neither check ever reaches an ELBv2 target-health assertion — both are terminated at the harness budget (now 60 s) with no observable step.
AWS: recorded behavior only for the end-to-end flow. An instance launched from the AL2023 AMI resolved from the SSM public parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64, with an instance profile carrying AmazonSSMManagedInstanceCore, becomes an Online managed node; SendCommand(DocumentName=AWS-RunShellScript) is accepted (HTTP 200 with Command.CommandId) and GetCommandInvocation reaches Status='Success' with the script's StandardOutputContent (Smithy, ssm GetCommandInvocation: Status is CommandInvocationStatus, StandardOutputContent is returned on the invocation). With the guest's two HTTP servers up on ports 80 and 8080 and both registered as targets of one group, DescribeTargetHealth reports both 'healthy'; once one port answers 503 the target moves to State 'unhealthy' with Reason 'Target.ResponseCodeMismatch' and a Description naming the observed code, and when the guest stalls /health past HealthCheckTimeoutSeconds the target is withdrawn with Reason 'Target.Timeout' (Smithy, elasticloadbalancingv2 TargetHealth.Reason documents Target.ResponseCodeMismatch and Target.Timeout). The withdrawn target then receives no further forwarded requests while its healthy sibling keeps serving.
Emulator: both checks consume the whole per-check budget and are killed — 'Error: Check timed out after 60.0s'. No phase after the guest step ever reports: the load balancer reaching 'active', the instance reaching 'running' and the Run Command leg (SendCommand + GetCommandInvocation polled to a terminal status) are the waits that absorb the budget, and the emulator never produces a Run Command result for the launched node, so no DescribeTargetHealth transition is ever produced either.
Why: a client cannot drive or probe anything inside a guest, and because the call never fails but never settles, automation hangs instead of erroring. The health-verdict behavior the scenario grades — an unhealthy target losing traffic, a timed-out probe withdrawing a target — stays entirely unverifiable.
Fix: the SSM Run Command path and the managed-node registration it depends on (the SendCommand / GetCommandInvocation handlers and the EC2-instance-to-managed-node state), and then the ELBv2 target-health evaluator that must move a target to unhealthy with Target.ResponseCodeMismatch / Target.Timeout and stop forwarding to it. Nearest open issue: 20261110T143849Z-ec2-elbv2-ssm-the-guest-driven-alb-target.md describes the same stalled leg, but its replay keys were recorded against the earlier 600 s budget and the suite does not report these checks as owned by it; they still reach no verdict.
Traces: ec2__elbv2__ssm.dtgthealth-guest-health-endpoint-decides-alb-target-rotation, ec2__elbv2__ssm.dtgthealth-guest-stalled-health-response-times-out-and-withdraws-the-target.

## Evidence
Both checks fail [mismatch] with: Error: Check timed out after 60.0s — no assertion in either check was ever reached.
Expected (per phase): RunInstances from the SSM-resolved AL2023 AMI reaches 'running'; SendCommand(AWS-RunShellScript) returns a CommandId and GetCommandInvocation reaches Status='Success' with the guest's stdout; DescribeTargetHealth reports both targets 'healthy', then the 503-serving target 'unhealthy' with Reason 'Target.ResponseCodeMismatch' (and, in the stalled variant, 'Target.Timeout' past HealthCheckTimeoutSeconds) while the sibling keeps serving.
Actual: no phase reports; the scenario produces nothing before the budget kills it.

## Steps to Reproduce
1. ssm GetParameter(/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64) and RunInstances a t3.micro from it with an instance profile granting AmazonSSMManagedInstanceCore, in a VPC with two subnets.
2. Create an internet-facing ALB in those subnets and wait for State.Code 'active'; create a target group with HealthCheckPath=/health, Matcher.HttpCode=200, HealthCheckIntervalSeconds=5, HealthCheckTimeoutSeconds=2, healthy/unhealthy thresholds 2; register the instance twice, on port 80 and on port 8080.
3. Wait for the instance to reach 'running', then ssm SendCommand(DocumentName='AWS-RunShellScript', InstanceIds=[id]) with a script that starts two HTTP servers and prints their loopback /health status, and poll GetCommandInvocation to a terminal status.
4. The invocation never reaches Status='Success', so no DescribeTargetHealth transition follows and the scenario hangs until its budget expires.
