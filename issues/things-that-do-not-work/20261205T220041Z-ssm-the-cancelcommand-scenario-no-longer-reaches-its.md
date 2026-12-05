Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.cancel-command-ends-an-in-progress-shell-script-as-cancelled
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.cancel-command-ends-an-in-progress-shell-script-as-cancelled|_wait_for#15|Timeout|time.sleep(2)
Issue-Commit: 792acd2963c842c794e6473c84820c45ba27f671

# ssm: the CancelCommand scenario no longer reaches its verdict at all — the Run Command leg never settles, so the check is killed at its 60 s budget

> _Note: this issue was identified against the code base at commit `792acd2963c842c794e6473c84820c45ba27f671`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelCommand

## Description
Cause 1 of 1: the Run Command leg the cancellation scenario is built on never settles, so the check reaches no observable step before the harness budget kills it.
AWS: recorded behavior only for the end-to-end flow, with the operations modeled as follows. A t3.micro launched from the AL2023 AMI resolved via the SSM public parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64, with an instance profile carrying AmazonSSMManagedInstanceCore, becomes an Online managed node. SendCommand(DocumentName='AWS-RunShellScript') with a long-running script is accepted (HTTP 200 with Command.CommandId, a UUID). CancelCommand(CommandId, InstanceIds) is then accepted with an empty body (Smithy: ssm CancelCommand input CommandId @required @length 36..36, InstanceIds @length 0..50; errors InvalidCommandId, InvalidInstanceId, DuplicateInstanceId, all HTTP 400), and the in-progress invocation ends in the terminal status Cancelled: GetCommandInvocation reports Status='Cancelled' (Smithy: GetCommandInvocation output Status is CommandInvocationStatus, which includes Cancelled) rather than Success.
Emulator: the check is terminated with 'Error: Check timed out after 60.0s' — it never reaches the CancelCommand assertion, so not even the previously recorded wrong answer (the invocation ending 'Success') is produced. The waits that absorb the budget are the instance becoming an Online managed node and the SendCommand/GetCommandInvocation polling, i.e. the Run Command leg never settles for a launched node.
Why: a client cannot stop a long-running command, and worse, it gets no answer at all: the poll neither settles nor fails, so automation that cancels a command and then waits for the Cancelled status hangs indefinitely instead of reporting an outcome.
Fix: the managed-node registration and invocation runner behind SendCommand / GetCommandInvocation (so an invocation reaches a terminal status for a launched instance), and then the cancellation path in the CancelCommand handler that must mark the running invocation Cancelled. Nearest open issue: 20261127T125407Z-ssm-8-causes-run-command-never-settles-for.md (its Cause 2) lists this check and records the cancel as a no-op ending 'Success'; its replay key no longer matches because the check now never reaches that assertion, and the suite does not report the check as owned — the observable has changed from a wrong status to no status at all.
Traces: ssm.cancel-command-ends-an-in-progress-shell-script-as-cancelled.

## Evidence
Expected: SendCommand of a long sleep returns a CommandId; CancelCommand is accepted; GetCommandInvocation/ListCommandInvocations report the invocation Status='Cancelled' (StatusDetails 'Cancelled').
Actual: [mismatch] Error: Check timed out after 60.0s — the check reaches no assertion; the invocation never settles to any terminal status within the budget.

## Steps to Reproduce
1. ssm GetParameter(/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64), RunInstances a t3.micro from it with an instance profile granting AmazonSSMManagedInstanceCore, and wait for it to appear as an Online managed node.
2. ssm SendCommand(DocumentName='AWS-RunShellScript', InstanceIds=[id]) with a script that sleeps for a long, distinctive duration; note the returned CommandId.
3. ssm CancelCommand(CommandId=<id>, InstanceIds=[id]).
4. Poll GetCommandInvocation for a terminal status: the invocation never settles (the scenario is still waiting when its budget expires) instead of reporting Status='Cancelled'.
