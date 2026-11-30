Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance
Issue-Key: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance|_run_shell#20|AssertionError|raise AssertionError(f"command on {instance_id} never succeeded within {timeout_s}s: {last!r}")
Issue-Commit: e5456a73fe6c15b2c3614654f6e8f5aea9953757

# cloudformation__ec2__ssm: in-guest SSM Run Command probes never reach Success on the stack's instances, so the security-group rename flow never gets a probe result

> _Note: this issue was identified against the code base at commit `e5456a73fe6c15b2c3614654f6e8f5aea9953757`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCommandInvocation

## Description
One root cause, filed from one failing behavioral check.

Cause 1 of 1: SSM Run Command invocations sent to the CloudFormation-provisioned, SSM-Online EC2 guests of this flow never reach a Success invocation, so every in-guest network probe the flow depends on is unanswered and the flow consumes its whole budget. Failing check: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance.

AWS: Smithy (com.amazonaws.ssm): SendCommand with DocumentName=AWS-RunShellScript and Parameters.commands returns Command.CommandId; GetCommandInvocation(CommandId, InstanceId) returns Status, a CommandInvocationStatus enum (Pending, InProgress, Delayed, Success, Cancelled, TimedOut, Failed, Cancelling), plus StandardOutputContent and StandardErrorContent. On AWS, a node that DescribeInstanceInformation reports with PingStatus "Online" runs the script and the invocation moves Pending/InProgress -> Success within seconds, with the script's stdout in StandardOutputContent (here a single `RESULT=OPEN <token>` / `RESULT=TIMEOUT` line printed by a python3 socket probe written into the guest). That is what makes a security-group decision observable from inside the guest: an admitted flow returns OPEN, a flow the group does not admit is DROPPED and returns TIMEOUT. Recorded behavior only for the per-guest timing.

Emulator: the same SendCommand/GetCommandInvocation pair never yields a Success invocation for these guests. The check's probe helper loops SendCommand + GetCommandInvocation and returns only on Status=="Success"; it never did, and it never even observed a terminal non-Success status (its `last` diagnostic is None), so no StandardOutputContent and no RESULT line ever came back. Because each probe is unanswered, the earlier legs of the flow (the target's own listener probe, the source-guest baseline fetch and the unrelated-guest drop check) consume the entire time budget, and by the time the next probe is entered the remaining budget has collapsed to ~2 s — the check fails with "command on <instance-id> never succeeded within <remaining>s: None". The instances themselves were accepted as Online by DescribeInstanceInformation beforehand, so the emulator advertises a managed node that then executes nothing.

Why: a client cannot use Run Command as a data-plane probe at all. Every tool that drives work inside an instance this way — connectivity and security-group verification, configuration, log or state collection, CI smoke tests — hangs on GetCommandInvocation polling instead of receiving Success with stdout, and a node reported Online that never completes an invocation makes the Online signal untrustworthy. Downstream, a whole CloudFormation lifecycle (create, SecurityGroup GroupName replacement, SG-to-SG ingress differential, delete) cannot be exercised because nothing inside the guests can be observed.

Fix: the SSM Run Command execution path for EC2 guests — the agent-side execution of AWS-RunShellScript on a node the emulator reports Online, and the invocation state machine behind GetCommandInvocation that must advance the invocation to a terminal CommandInvocationStatus and populate StandardOutputContent/StandardErrorContent.

Note: the open issues 20261115T003554Z-cloudformation-ec2-ssm-ssm-run-command-on-a-cloudformation-provisioned-ec2.md, 20261114T135329Z-cloudformation-ec2-ssm-6-net-new-causes-ssm.md and 20261120T094145Z-cloudformation-ec2-ssm-cloudformation-ssm-on-ec2-flows-never-settle-the.md describe the same family, but none of them carries this check's replay key, so it is filed here; whoever fixes those should re-replay this check too.

Traces: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance.

## Evidence
Failing check: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance [mismatch]

Replay output:
  File "check_...deploy_ec2_3_group_rename...py", line 460, in _probe
    out = _run_shell(ctx, ssm, from_id, [...])
  File "check_...deploy_ec2_3_group_rename...py", line 455, in _run_shell
    raise AssertionError(f"command on {instance_id} never succeeded within {timeout_s}s: {last!r}")
  AssertionError: command on i-010bc063cb871e5e4 never succeeded within 2.0252276659998643s: None

(The instance id and the 2.02 s remainder are per-run values; the requirement is the invocation reaching Success with its stdout, not those numbers.)

Expected (AWS), for each guest the stack provisions and DescribeInstanceInformation reports PingStatus "Online":
  SendCommand(InstanceIds=[<id>], DocumentName="AWS-RunShellScript", Parameters={"commands": [...], "executionTimeout": ["120"]}, TimeoutSeconds=120) -> Command.CommandId
  GetCommandInvocation(CommandId, InstanceId) -> Status "Success" with StandardOutputContent containing exactly one line of the form "RESULT=OPEN <token>" (flow admitted) or "RESULT=TIMEOUT" (flow dropped by the group)

Actual (emulator): no invocation for these instances ever reports Status "Success", and none reports a terminal non-Success CommandInvocationStatus either (the helper's last-seen status stays None) — so no StandardOutputContent and no RESULT line is ever produced. The unanswered probes drain the flow's budget, leaving ~2 s for the next probe, which fails as above. DescribeInstanceInformation had already reported every one of the three instances Online.

## Steps to Reproduce
1. CreateStack with a template that builds a VPC, subnet, internet gateway + default route, an SSM instance profile, three t3.micro AWS::EC2::Instance resources (target, source, unrelated) and their security groups; the target's group has an ingress rule on TCP 8080 whose UserIdGroupPairs names the source group. Wait for CREATE_COMPLETE.
2. Poll DescribeInstanceInformation for each instance until PingStatus == "Online" (all three do become Online).
3. SendCommand(DocumentName="AWS-RunShellScript") to the target to start a listener on port 8080, then SendCommand to the source and unrelated guests running a python3 socket probe against the target's PrivateIpAddress that prints a single "RESULT=..." line.
4. Poll GetCommandInvocation(CommandId, InstanceId) for each of those commands: no invocation reaches Status "Success" and none reaches any other terminal CommandInvocationStatus, so no StandardOutputContent/RESULT line is returned.
5. The flow's remaining legs (UpdateStack renaming the target security group, the SG-to-SG ingress differential, the repair probe, DeleteStack) are never reached because the probe loops consume the budget.

Replay: run_behavioral_suite and re-run check cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance.
