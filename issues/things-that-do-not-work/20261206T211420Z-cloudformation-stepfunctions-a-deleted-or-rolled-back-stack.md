Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__stepfunctions.deploy-cdk-choice-default-unknown-state-rejected cloudformation__stepfunctions.deploy-cdk-choice-into-fail-ends-execution-failed-with-declared-error-and-cause cloudformation__stepfunctions.deploy-pass-state-with-next-and-end-together-rejected-at-stack-create
Issue-Key: cloudformation__stepfunctions.deploy-cdk-choice-default-unknown-state-rejected|_error#48|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Key: cloudformation__stepfunctions.deploy-cdk-choice-into-fail-ends-execution-failed-with-declared-error-and-cause|_client_error#30|AssertionError|raise AssertionError("call succeeded but was expected to be refused")
Issue-Key: cloudformation__stepfunctions.deploy-pass-state-with-next-and-end-together-rejected-at-stack-create|_error#34|AssertionError|raise AssertionError(f"expected the call to be refused, it succeeded with {result!r}")
Issue-Commit: d5c4608db9a92913948a40baac4a356d79d4d0d4

# cloudformation__stepfunctions: a deleted (or rolled-back) stack's AWS::StepFunctions::StateMachine is never reaped — DescribeStateMachine keeps answering 200 in status DELETING instead of StateMachineDoesNotExist

> _Note: this issue was identified against the code base at commit `d5c4608db9a92913948a40baac4a356d79d4d0d4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStateMachine

## Description
Cause 1 of 1: whenever a CloudFormation stack that owns an AWS::StepFunctions::StateMachine is deleted (directly, via `cdk destroy`, or as the cleanup of a rejected deploy), the stack settles but the state machine record survives: DescribeStateMachine on its ARN keeps answering HTTP 200 with status "DELETING" for the whole polling window instead of being refused. Failing check ids: cloudformation__stepfunctions.deploy-cdk-choice-default-unknown-state-rejected, cloudformation__stepfunctions.deploy-cdk-choice-into-fail-ends-execution-failed-with-declared-error-and-cause, cloudformation__stepfunctions.deploy-pass-state-with-next-and-end-together-rejected-at-stack-create. All three matched their definition-validation / execution assertions and fail only on the post-delete read, so this is one shared cause rather than three.

AWS: a stack delete that removes an AWS::StepFunctions::StateMachine calls DeleteStateMachine, which the Smithy model (services/service-com-amazonaws-sfn-awsstepfunctions) documents as asynchronous: it sets the status to DELETING and the machine is deleted once all its executions are complete — with none in flight, at once. The stack reaches DELETE_COMPLETE only after the resource is gone, and DescribeStateMachine then fails with the modeled StateMachineDoesNotExist (Smithy: DescribeStateMachine errors, errorKind client, httpError 400), message "State Machine Does Not Exist: '<stateMachineArn>'" — fixed text "State Machine Does Not Exist: " plus the quoted ARN from the request. StateMachineStatus DELETING is transient only.

Emulator: after the stack settles, DescribeStateMachine returns 200 with status "DELETING" plus the full definition, roleArn, type STANDARD and encryptionConfiguration of the deleted resource; the helpers that require a ClientError raise "expected the call to be refused, but it succeeded: {... 'status': 'DELETING' ...}" and "call succeeded but was expected to be refused". The required 400 / StateMachineDoesNotExist / "State Machine Does Not Exist: '<arn>'" response never appears, at any point in the wait.

Why: no client can confirm a stack teardown removed its workflow. `cdk destroy` and stack-delete waiters followed by a resource read hang or report a resource that AWS has deleted; drift checks see a phantom machine; a redeploy under the same name collides with a record that should be gone; and because the read always succeeds, "still DELETING" is indistinguishable from "deleted".

Fix: the Step Functions state-machine delete path and the state it mutates, together with CloudFormation's AWS::StepFunctions::StateMachine delete handler — the DELETING status must be a transition that completes and removes the record, DescribeStateMachine must resolve a removed ARN to StateMachineDoesNotExist (400, "State Machine Does Not Exist: '<arn>'"), and a stack must not settle DELETE_COMPLETE/ROLLBACK_COMPLETE while the resource it deleted still answers reads. The open issue 20261204T043914Z-stepfunctions-deletestatemachine-never-completes-describestatemachine-keeps-answering-200.md reports the same missing terminal transition for a direct DeleteStateMachine call and carries only stepfunctions check ids; it does not cover these CloudFormation teardown paths.

Traces: the three cloudformation__stepfunctions checks listed above; each fails in its post-stack-delete "machine is gone" assertion.

## Evidence
Expected (AWS): once the stack is deleted, DescribeStateMachine(stateMachineArn=<stack's machine ARN>) is refused with HTTP 400, Error.Code "StateMachineDoesNotExist", Error.Message "State Machine Does Not Exist: '<stateMachineArn>'" (fixed sentence + ARN from the request).

Actual (emulator): HTTP 200, e.g. {'stateMachineArn': 'arn:aws:states:<region>:<account>:stateMachine:<generated name>', 'status': 'DELETING', 'definition': '{"StartAt": "CheckTotal", "States": {"CheckTotal": {"Type": "Choice", ...}}}', 'roleArn': 'arn:aws:iam::<account>:role/<stack role>', 'type': 'STANDARD', 'encryptionConfiguration': {'type': 'AWS_OWNED_KEY'}}.

Stacks:
  - deploy-cdk-choice-default-unknown-state-rejected: run() line 174 -> _error() line 189: AssertionError: expected the call to be refused, but it succeeded: {... 'status': 'DELETING' ...}
  - deploy-cdk-choice-into-fail-ends-execution-failed-with-declared-error-and-cause: _assert_state_machine_absent() line 129 -> _client_error() line 147: AssertionError: call succeeded but was expected to be refused
  - deploy-pass-state-with-next-and-end-together-rejected-at-stack-create: run() line 196 -> _error() line 106: AssertionError: expected the call to be refused, it succeeded with {... 'status': 'DELETING' ...}

## Steps to Reproduce
1. Deploy a stack (plain CreateStack or `cdk deploy`) containing an AWS::IAM::Role trusted by states.amazonaws.com and an AWS::StepFunctions::StateMachine with any valid definition, e.g. {"StartAt":"Only","States":{"Only":{"Type":"Pass","End":true}}}; wait for CREATE_COMPLETE and record the state machine ARN.
2. Delete the stack (DeleteStack or `cdk destroy`) and poll DescribeStacks until DELETE_COMPLETE.
3. Call DescribeStateMachine with the recorded ARN. AWS refuses it with 400 StateMachineDoesNotExist "State Machine Does Not Exist: '<arn>'"; the emulator answers 200 with status DELETING indefinitely.
4. Equivalently, replay cloudformation__stepfunctions.deploy-cdk-choice-default-unknown-state-rejected, cloudformation__stepfunctions.deploy-cdk-choice-into-fail-ends-execution-failed-with-declared-error-and-cause and cloudformation__stepfunctions.deploy-pass-state-with-next-and-end-together-rejected-at-stack-create.
