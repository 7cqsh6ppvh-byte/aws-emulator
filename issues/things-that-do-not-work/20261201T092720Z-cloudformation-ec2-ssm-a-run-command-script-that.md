Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance
Issue-Key: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance|run#21|AssertionError|assert local == f"OPEN {token}", f"target's own listener did not serve the token: {local!r}"
Issue-Commit: 222e0aa519229c19c689dd395c29c8a335eed9ec

# cloudformation__ec2__ssm: a Run Command script that starts a background listener leaves nothing listening — the guest's own loopback connect to the port is refused

> _Note: this issue was identified against the code base at commit `222e0aa519229c19c689dd395c29c8a335eed9ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendCommand

## Description
One root cause, filed from one failing behavioral check. It is a NEW cause on a check that previously failed earlier in the same flow: the open issue 20261130T205630Z-cloudformation-ec2-ssm-in-guest-ssm-run-command.md carries this check's trace id but its replay key (_run_shell raising "command ... never succeeded") no longer matches — Run Command invocations on these guests now DO reach Success, and the flow now fails one leg later, on the guest's own listener. Whoever fixes that issue should re-replay this check too.

Cause 1 of 1: a shell script delivered by Run Command that launches a long-lived listener inside the guest reports Success, but no process is left listening, so the very next invocation on the SAME guest cannot connect to that port over loopback.

AWS: Smithy (com.amazonaws.ssm): SendCommand(DocumentName="AWS-RunShellScript", Parameters={"commands": [...], "executionTimeout": [...]}) returns Command.CommandId; GetCommandInvocation(CommandId, InstanceId) returns Status (CommandInvocationStatus) and StandardOutputContent. Beyond the wire contract the Smithy model says nothing about guest-process lifetime, so: recorded behavior only. The recording shows a script that runs `mkdir -p /srv/s2r`, writes a token file, and then `systemd-run --unit=<unit> python3 -m http.server <port> --bind 0.0.0.0 --directory /srv/s2r` — on a real managed node the invocation ends Success AND the transient unit keeps running after the invocation ends, so a later invocation on the same node that opens a TCP connection to 127.0.0.1:<port> and sends `GET /token HTTP/1.0` is ACCEPTED and reads back the token file's contents (the probe prints `RESULT=OPEN <token>`). The port, token and unit name are values the request supplies; the requirement is that the started process outlives the invocation and that the guest's loopback accepts a connection to a bound local port.

Emulator: the listener-starting invocation is reported Success (the check's helper only returns on Status=="Success", so it got one), but the immediately following in-guest probe to 127.0.0.1:<port> raises Python's ConnectionRefusedError and prints `RESULT=ERR ConnectionRefusedError`. The check fails with `AssertionError: target's own listener did not serve the token: 'ERR ConnectionRefusedError'`. So either the `systemd-run`-launched process is never started, or it is killed when the invocation ends, and nothing is bound to the port; note the guest answers with a REFUSAL on loopback, not with a timeout.

Why: a client cannot stand up anything inside an instance — no HTTP endpoint, no agent, no daemon, no test fixture — because every process a Run Command script starts dies with the invocation and the port stays closed. Worse for this flow's purpose: the whole point of the scenario is to tell a security-group DROP (connect timeout) from a working-but-closed peer (connection refused). With the guest refusing on its own loopback, a client cannot distinguish "the group did not admit the flow" from "the guest never ran my server", so security-group, NACL and routing verification done from inside a guest is unusable, and the remaining legs of the CloudFormation lifecycle (SecurityGroup GroupName replacement, the SG-to-SG ingress differential, the repair probe, DeleteStack) are never exercised.

Fix: the EC2 guest execution environment behind SSM Run Command — process lifetime for detached/transient launches (`systemd-run`, `nohup ... &`, service units) must survive the invocation that started them, and the guest's local TCP stack must accept a connection to a port a guest process has bound (loopback included) rather than refusing it.

Traces: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance.

## Evidence
Failing check [mismatch]: cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance

Replay output (tail):
  File "check_cloudformation__ec2__ssm_deploy_ec2_3_group_rename_replaces_the_group_and_source_group_rule_still_drops_an_unrelated_instance.py", line 99, in run
    assert local == f"OPEN {token}", f"target's own listener did not serve the token: {local!r}"
  AssertionError: target's own listener did not serve the token: 'ERR ConnectionRefusedError'

Sequence, on one guest the stack provisioned and DescribeInstanceInformation reported PingStatus "Online":
  1. SendCommand(AWS-RunShellScript) with commands ["mkdir -p /srv/s2r", "echo <token> > /srv/s2r/token", "systemd-run --unit=s2r-listener-<id> python3 -m http.server <port> --bind 0.0.0.0 --directory /srv/s2r"] -> invocation Status "Success".
  2. SendCommand(AWS-RunShellScript) on the SAME guest running a python3 socket probe against 127.0.0.1:<port>.

Expected (AWS): step 2 prints exactly one line `RESULT=OPEN <token>` — the connection is accepted and the HTTP body is the token file's contents.
Actual (emulator): step 2 prints `RESULT=ERR ConnectionRefusedError` — nothing is bound to the port after step 1 reported Success.

(The token, the unit name, the port and the instance id are per-run values from the request; the requirement is that the process started by the invocation outlives it and that the bound port accepts a loopback connection.)

## Steps to Reproduce
1. CreateStack with a template that builds a VPC, subnet, internet gateway + default route, an SSM instance profile and three t3.micro AWS::EC2::Instance resources (target, source, unrelated) with their security groups; the target's group has a TCP ingress rule on the probe port whose UserIdGroupPairs names the source group. Wait for CREATE_COMPLETE.
2. Poll DescribeInstanceInformation for each instance until PingStatus == "Online" (all three do).
3. On the target, SendCommand(DocumentName="AWS-RunShellScript") with commands that create /srv/s2r, write a token into /srv/s2r/token, and start a background listener on the probe port via `systemd-run --unit=<unit> python3 -m http.server <port> --bind 0.0.0.0 --directory /srv/s2r`. Poll GetCommandInvocation until Status == "Success" (it does reach Success).
4. On the SAME target instance, SendCommand(DocumentName="AWS-RunShellScript") running a python3 script that opens a TCP connection to 127.0.0.1:<port>, sends `GET /token HTTP/1.0`, and prints `RESULT=OPEN <body>` / `RESULT=TIMEOUT` / `RESULT=ERR <ExceptionName>`.
5. Read StandardOutputContent: the emulator prints `RESULT=ERR ConnectionRefusedError`; AWS prints `RESULT=OPEN <token>`.

Replay: run_behavioral_suite and re-run check cloudformation__ec2__ssm.deploy-ec2-3-group-rename-replaces-the-group-and-source-group-rule-still-drops-an-unrelated-instance.
