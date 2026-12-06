Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__lambda__stepfunctions.deploy-lambda-memorysize-over-the-maximum-rejected-at-stack-create
Issue-Key: cloudformation__lambda__stepfunctions.deploy-lambda-memorysize-over-the-maximum-rejected-at-stack-create|_error#42|AssertionError|raise AssertionError(f"expected the call to be refused, it succeeded with {result!r}")
Issue-Commit: d5c4608db9a92913948a40baac4a356d79d4d0d4

# cloudformation__lambda__stepfunctions: after DeleteStack the stack's AWS::StepFunctions::StateMachine stays describable in status DELETING instead of refusing with StateMachineDoesNotExist

> _Note: this issue was identified against the code base at commit `d5c4608db9a92913948a40baac4a356d79d4d0d4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStateMachine

## Description
Cause 1 of 1: in the Lambda MemorySize boundary scenario, the control stack that deploys a valid AWS::Lambda::Function plus an AWS::StepFunctions::StateMachine is deleted and reaches DELETE_COMPLETE, but the state machine is never reaped: DescribeStateMachine on the ARN keeps answering HTTP 200 with status "DELETING". Failing check id: cloudformation__lambda__stepfunctions.deploy-lambda-memorysize-over-the-maximum-rejected-at-stack-create. (The MemorySize-over-10240 refusal and its resource-handler reason were matched; only the post-delete read diverges.)

AWS: deleting a stack that owns an AWS::StepFunctions::StateMachine calls DeleteStateMachine, documented in the Smithy model (services/service-com-amazonaws-sfn-awsstepfunctions) as an asynchronous operation that sets status DELETING and completes the deletion once all executions are complete — immediately when there are none. Afterwards DescribeStateMachine answers with the modeled StateMachineDoesNotExist (Smithy: DescribeStateMachine errors, errorKind client, httpError 400) and the message form "State Machine Does Not Exist: '<stateMachineArn>'": fixed text "State Machine Does Not Exist: " plus the quoted ARN taken from the request. DELETING is a transient status, not a resting one.

Emulator: once the stack is DELETE_COMPLETE, DescribeStateMachine for the stack's machine returns 200 with status "DELETING", its definition, the stack's (now deleted) roleArn and encryptionConfiguration {'type': 'AWS_OWNED_KEY'}. The check's helper, which requires a ClientError, raises: AssertionError: expected the call to be refused, it succeeded with {...'status': 'DELETING'...}. No 400 and no StateMachineDoesNotExist code/message are ever produced.

Why: a client that deletes a stack and then verifies its Step Functions resource is gone — CI teardown, `cdk destroy`/`aws cloudformation wait stack-delete-complete` followed by a resource read, drift detection, or re-deploying the same stack name — sees a resource that AWS would have removed, and no amount of polling converges. Stale machines also keep names and ARNs occupied for the next deploy.

Fix: the Step Functions state-machine delete path and the state it mutates, plus CloudFormation's AWS::StepFunctions::StateMachine delete handler: the DELETING transition must complete and remove the record (immediately when no executions remain), DescribeStateMachine must resolve a removed ARN to StateMachineDoesNotExist (400, "State Machine Does Not Exist: '<arn>'"), and the stack must not reach DELETE_COMPLETE while the resource still exists. The open issue 20261204T043914Z-stepfunctions-deletestatemachine-never-completes-describestatemachine-keeps-answering-200.md describes the same missing terminal transition for a direct DeleteStateMachine; it is keyed to stepfunctions checks only and does not cover this stack-delete path.

Traces: cloudformation__lambda__stepfunctions.deploy-lambda-memorysize-over-the-maximum-rejected-at-stack-create.

## Evidence
Expected (AWS): after the control stack reaches DELETE_COMPLETE, DescribeStateMachine(stateMachineArn=<good machine ARN>) is refused with HTTP 400, Error.Code "StateMachineDoesNotExist", Error.Message "State Machine Does Not Exist: '<stateMachineArn>'".

Actual (emulator): HTTP 200, e.g. {'stateMachineArn': 'arn:aws:states:<region>:<account>:stateMachine:<name>', 'status': 'DELETING', 'definition': '{"StartAt": "Only", "States": {"Only": {"Type": "Pass", "End": true}}}', 'roleArn': 'arn:aws:iam::<account>:role/<stack role>', 'type': 'STANDARD', 'encryptionConfiguration': {'type': 'AWS_OWNED_KEY'}}.

Stack: check_cloudformation__lambda__stepfunctions_deploy_lambda_memorysize_over_the_maximum_rejected_at_stack_create.py run() line 228 -> _error() line 122:
  AssertionError: expected the call to be refused, it succeeded with {... 'status': 'DELETING' ...}

## Steps to Reproduce
1. CreateStack with an AWS::IAM::Role for lambda.amazonaws.com, an AWS::Lambda::Function (python3.13, inline ZipFile handler, MemorySize within range), an AWS::IAM::Role for states.amazonaws.com and an AWS::StepFunctions::StateMachine with definition {"StartAt":"Only","States":{"Only":{"Type":"Pass","End":true}}}; wait for CREATE_COMPLETE and note the state machine ARN.
2. DeleteStack on that stack and poll DescribeStacks until DELETE_COMPLETE.
3. Call DescribeStateMachine with the noted ARN. AWS refuses it 400 StateMachineDoesNotExist "State Machine Does Not Exist: '<arn>'"; the emulator answers 200 with status DELETING.
4. Equivalently, replay cloudformation__lambda__stepfunctions.deploy-lambda-memorysize-over-the-maximum-rejected-at-stack-create.
