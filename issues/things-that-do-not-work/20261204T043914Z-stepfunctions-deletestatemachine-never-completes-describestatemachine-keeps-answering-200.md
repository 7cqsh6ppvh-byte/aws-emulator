Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.retry-interval-seconds-above-ceiling-rejected-at-create-state-machine stepfunctions.retry-jitter-strategy-lowercase-value-rejected-at-create-state-machine stepfunctions.retry-max-attempts-above-ceiling-rejected-at-create-state-machine
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.retry-interval-seconds-above-ceiling-rejected-at-create-state-machine|_retire#19|AssertionError|raise AssertionError("the deleted state machine was still described when the wait ran out")
Issue-Key: stepfunctions.retry-jitter-strategy-lowercase-value-rejected-at-create-state-machine|_gone#24|AssertionError|raise AssertionError("the deleted state machine was still described when the wait ran out")
Issue-Key: stepfunctions.retry-max-attempts-above-ceiling-rejected-at-create-state-machine|_retire#19|AssertionError|raise AssertionError("the deleted state machine was still described when the wait ran out")
Issue-Commit: a4a840602130cde42b6be1cfcc8d8e575c91b8eb

# stepfunctions: DeleteStateMachine never completes — DescribeStateMachine keeps answering 200 for a deleted, execution-free state machine instead of StateMachineDoesNotExist

> _Note: this issue was identified against the code base at commit `a4a840602130cde42b6be1cfcc8d8e575c91b8eb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStateMachine

## Description
Cause 1 of 1: after a successful DeleteStateMachine on a state machine that has no executions, the emulator keeps serving DescribeStateMachine for that ARN indefinitely; the deletion never reaches the terminal, gone state. Failing check ids: stepfunctions.retry-interval-seconds-above-ceiling-rejected-at-create-state-machine, stepfunctions.retry-jitter-strategy-lowercase-value-rejected-at-create-state-machine, stepfunctions.retry-max-attempts-above-ceiling-rejected-at-create-state-machine. (All three checks got past their CreateStateMachine validation assertions — the retrier-boundary refusals matched — and fail only in their retire/teardown step.)

AWS: Smithy (services/service-com-amazonaws-sfn-awsstepfunctions) documents DeleteStateMachine as "an asynchronous operation. It sets the state machine's status to DELETING and begins the deletion process. A state machine is deleted only when all its executions are completed." For a STANDARD state machine with no executions there is nothing to wait for, so the machine is removed and DescribeStateMachine on that ARN then fails with the modeled StateMachineDoesNotExist (client error, HTTP 400), whose message is of the form "State Machine Does Not Exist: '<stateMachineArn>'" — fixed text "State Machine Does Not Exist: " plus the ARN taken from the request. DescribeStateMachine models StateMachineDoesNotExist exactly for this; while the removal is still in flight it may report status DELETING (StateMachineStatus), but that is a transient state, not a resting one.

Emulator: DeleteStateMachine is accepted (no error), but DescribeStateMachine for the same ARN keeps returning a successful response for the entire remaining budget of the check (the helpers poll every 2s until the check's remaining time minus 60s is exhausted, i.e. minutes), so the checks raise "the deleted state machine was still described when the wait ran out". The state machine is never reaped and never becomes not-found; the same is true for a second machine deleted in the same call (the jitter check retires two ARNs).

Why: a client cannot observe a deletion at all. Any code that deletes a state machine and waits for it to disappear — teardown in CI, CDK/CloudFormation stack deletes that poll the resource, IaC drift checks, or simply re-creating a machine under the same name after a delete — hangs or sees a resource that should be gone. Because DescribeStateMachine keeps answering 200, callers also cannot distinguish "still DELETING" from "deleted", and no amount of waiting converges to the AWS end state. Listing and name reuse are affected by the same stale record.

Fix: the Step Functions state-machine delete path and the state it mutates — DeleteStateMachine must put the record into DELETING and then actually remove it once no executions remain (immediately when there are none), and DescribeStateMachine must resolve a removed ARN to StateMachineDoesNotExist (400, message "State Machine Does Not Exist: '<arn>'") rather than the stored record. The reaper/terminal transition appears to be missing, not the delete acceptance.

Traces: the three stepfunctions retry-boundary checks listed above; each fails in its _retire/_gone helper after DeleteStateMachine returned successfully.

## Evidence
Expected (AWS): DeleteStateMachine on an execution-free STANDARD state machine sets status DELETING and removes it; a subsequent DescribeStateMachine answers HTTP 400 StateMachineDoesNotExist with message "State Machine Does Not Exist: '<stateMachineArn>'" (fixed text + the ARN from the request).

Actual (emulator): DescribeStateMachine keeps returning a successful (200) description of the deleted ARN for the whole polling window, so the helper raises:
  AssertionError: the deleted state machine was still described when the wait ran out

Stacks:
  - stepfunctions.retry-interval-seconds-above-ceiling-rejected-at-create-state-machine: run() line 170 -> _retire() line 123
  - stepfunctions.retry-jitter-strategy-lowercase-value-rejected-at-create-state-machine: _retire() line 116 -> _gone() line 129
  - stepfunctions.retry-max-attempts-above-ceiling-rejected-at-create-state-machine: run() line 173 -> _retire() line 126

The helper loop is: sfn.delete_state_machine(stateMachineArn=arn); then poll sfn.describe_state_machine(stateMachineArn=arn) every 2s and return only when it raises ClientError with code StateMachineDoesNotExist. It never did.

## Steps to Reproduce
1. Create an IAM role trusted by states.amazonaws.com.
2. CreateStateMachine (STANDARD) with any valid definition, e.g. {"StartAt":"Guarded","States":{"Guarded":{"Type":"Parallel","Branches":[{"StartAt":"Noop","States":{"Noop":{"Type":"Pass","End":true}}}],"Retry":[{"ErrorEquals":["Probe.Flaky"],"MaxAttempts":2,"JitterStrategy":"FULL"}],"End":true}}} and tags; start no executions.
3. Call DeleteStateMachine with the returned stateMachineArn (it succeeds).
4. Poll DescribeStateMachine on that ARN. On AWS it soon fails with StateMachineDoesNotExist (400); on the emulator it keeps returning a 200 description indefinitely.
5. Equivalently, replay stepfunctions.retry-interval-seconds-above-ceiling-rejected-at-create-state-machine, stepfunctions.retry-jitter-strategy-lowercase-value-rejected-at-create-state-machine and stepfunctions.retry-max-attempts-above-ceiling-rejected-at-create-state-machine.
