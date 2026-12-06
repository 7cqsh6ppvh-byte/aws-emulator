Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__stepfunctions.refarch-sfn-e2e-job-poller-lifecycle
Issue-Key: events__lambda__stepfunctions.refarch-sfn-e2e-job-poller-lifecycle|phase#7|AssertionError|raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
Issue-Commit: b992aad2e117a67388d2a99ca98a1a7bf61a0b62

# events__lambda__stepfunctions: a destroyed stack's AWS::StepFunctions::StateMachine stays describable in status DELETING — DescribeStateMachine answers 200 instead of StateMachineDoesNotExist

> _Note: this issue was identified against the code base at commit `b992aad2e117a67388d2a99ca98a1a7bf61a0b62`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStateMachine

## Description
Cause 1 of 1 — the state machine record is never reaped once deletion is initiated; it is flipped to status=DELETING and left there, so DescribeStateMachine keeps serving it after the owning stack is gone.

AWS: DeleteStateMachine (Smithy: input stateMachineArn @required @length 1..256; empty output; errors InvalidArn, ValidationException, both errorKind client httpError 400) starts an asynchronous delete that CONVERGES — the machine is briefly in status DELETING and is then removed. From that point DescribeStateMachine (Smithy: errors InvalidArn, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDoesNotExist — errorKind client, httpError 400) refuses the ARN with StateMachineDoesNotExist and the message `State Machine Does Not Exist: '<stateMachineArn>'`; the fixed text is `State Machine Does Not Exist: '` + `'` and the only variable part is the stateMachineArn from the request. The same convergence is CloudFormation's own guarantee: once DeleteStack settles DELETE_COMPLETE, the stack's state machine is absent in Step Functions — which the check relies on, having already asserted that DescribeStackResources by stack NAME is refused with ValidationError `Stack with id <name> does not exist`.

Emulator: after the stack reaches DELETE_COMPLETE (that part passes, as does the CloudFormation absence assertion), DescribeStateMachine on the stack's StateMachineArn answers HTTP 200 with the full body — stateMachineArn, name, the complete definition — and `status: 'DELETING'`. The status never advances and the record is never removed, so StateMachineDoesNotExist never arrives and the destroy phase fails with `expected a rejection, but it succeeded`.

Why: a client cannot observe that a state machine was deleted. DELETING is not terminal, so a polling teardown never finishes; a re-create under the same name sees a live machine; and infrastructure tooling that reads a 200 as "still present" reports a leaked state machine for a stack CloudFormation already declared DELETE_COMPLETE. Any code that distinguishes "deleting" from "deleted" by catching StateMachineDoesNotExist loops forever instead.

Fix: the Step Functions DeleteStateMachine handler and its state-machine state — the delete must converge and remove the record, after which DescribeStateMachine refuses the ARN with StateMachineDoesNotExist; and the CloudFormation provider for AWS::StepFunctions::StateMachine must not settle its resource DELETE_COMPLETE on a record still in DELETING. This is the same shape as the already-open per-service cases 20261122T043035Z-cloudformation-eks-a-delete-complete-stack-leaves-its.md, 20261206T184940Z-scheduler-deleteschedulegroup-never-completes-the-group-stays-in.md and 20261114T080626Z-cloudformation-dynamodb-describetable-still-answers-200-with.md, none of which carries this check's replay key or touches Step Functions.

Traces: events__lambda__stepfunctions.refarch-sfn-e2e-job-poller-lifecycle, phase 4/4 destroy.

## Evidence
Expected (AWS): DescribeStateMachine(stateMachineArn=<the destroyed stack's output>) -> HTTP 400 StateMachineDoesNotExist, Message `State Machine Does Not Exist: '<stateMachineArn>'`.

Actual (emulator): `AssertionError: [phase 4/4 destroy] expected a rejection, but it succeeded: {'stateMachineArn': 'arn:aws:states:<region>:<account>:stateMachine:<name>', 'name': '<name>', 'status': 'DELETING', 'definition': '{ "StartAt": "SubmitJob", "TimeoutSeconds": 300, ... }', ...}` — HTTP 200 with status DELETING, served after `est["destroy"]()` returned 0 (DELETE_COMPLETE) and after DescribeStackResources by stack name was correctly refused with ValidationError. The ARNs, names and definition text above are this run's values; the requirement is the refusal, its code and its message template.

## Steps to Reproduce
1. CreateStack with the job-poller template (an AWS::StepFunctions::StateMachine plus the two Lambda functions and the EventBridge rule) and wait for CREATE_COMPLETE; record the StateMachineArn output.
2. Confirm DescribeStateMachine answers 200 with status ACTIVE.
3. DeleteStack and wait for DELETE_COMPLETE (DescribeStackResources by stack NAME is then refused with ValidationError `Stack with id <name> does not exist`).
4. Call DescribeStateMachine with the recorded stateMachineArn: it answers HTTP 200 with status DELETING instead of HTTP 400 StateMachineDoesNotExist `State Machine Does Not Exist: '<arn>'`.
5. Keep polling: the status never leaves DELETING.
6. Re-replay events__lambda__stepfunctions.refarch-sfn-e2e-job-poller-lifecycle to confirm the fix.
