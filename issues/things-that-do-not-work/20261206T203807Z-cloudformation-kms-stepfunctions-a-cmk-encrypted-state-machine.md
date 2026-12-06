Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__kms__stepfunctions.cfn-state-machine-encryption-configuration-round-trips-and-updates-in-place
Issue-Key: cloudformation__kms__stepfunctions.cfn-state-machine-encryption-configuration-round-trips-and-updates-in-place|_error#38|AssertionError|raise AssertionError(f"expected the call to be rejected, but it succeeded: {result!r}")
Issue-Commit: 273547f37c6706ea3c3e01cbe7b566b93949d081

# cloudformation__kms__stepfunctions: a CMK-encrypted state machine stays describable in status DELETING after its stack reaches DELETE_COMPLETE — DescribeStateMachine answers 200 instead of StateMachineDoesNotExist

> _Note: this issue was identified against the code base at commit `273547f37c6706ea3c3e01cbe7b566b93949d081`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStateMachine

## Description
Cause 1 of 1: the state-machine record is never reaped once deletion is initiated — it is flipped to status=DELETING and left there forever, so DescribeStateMachine keeps serving it after the owning CloudFormation stack has settled DELETE_COMPLETE. Failing check: cloudformation__kms__stepfunctions.cfn-state-machine-encryption-configuration-round-trips-and-updates-in-place.

AWS: DeleteStateMachine (Smithy: input stateMachineArn @required @length 1..256; empty output; errors InvalidArn, ValidationException, both errorKind client, httpError 400) is asynchronous but CONVERGES — its documentation states it "sets the state machine's status to DELETING and begins the deletion process", and the machine is then removed ("A state machine is deleted only when all its executions are completed. On the next state transition, the state machine's executions are terminated."). After that point DescribeStateMachine (Smithy: errors InvalidArn, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDoesNotExist — all errorKind client, httpError 400) refuses the ARN with HTTP 400, Error.Code StateMachineDoesNotExist and Error.Message `State Machine Does Not Exist: '<stateMachineArn>'`. In that message the fixed text is `State Machine Does Not Exist: '` and the closing `'`; the only variable part is the stateMachineArn taken from the request. CloudFormation gives the same convergence guarantee for AWS::StepFunctions::StateMachine: once DeleteStack settles DELETE_COMPLETE the stack's state machine is absent in Step Functions (here the check also asserts the stack's IAM role is gone, answering NoSuchEntity, which the emulator does reach).

Emulator: everything up to the delete passes — the stack creates CREATE_COMPLETE, DescribeStateMachine reports the template's EncryptionConfiguration, executions SUCCEED, the EncryptionConfiguration update applies in place with no replacement and the second execution SUCCEEDs. The stack then settles DELETE_COMPLETE, but DescribeStateMachine on the stack's StateMachineArn keeps answering HTTP 200 with the full body (stateMachineArn, name, definition, roleArn, revisionId, encryptionConfiguration) and `status: 'DELETING'`. The check polls that call for 120 s waiting for the ARN to describe as gone; the status never advances and the record is never removed, so StateMachineDoesNotExist never arrives and the check fails with `expected the call to be rejected, but it succeeded`.

Why: a client cannot observe that a state machine was deleted. DELETING is not a terminal status, so any teardown that polls until StateMachineDoesNotExist loops forever; a re-create under the same name sees a live machine; and infrastructure tooling that reads a 200 as "still present" reports a leaked state machine for a stack CloudFormation already declared DELETE_COMPLETE. Code that distinguishes "deleting" from "deleted" by catching StateMachineDoesNotExist can never make progress.

Fix: the Step Functions DeleteStateMachine handler and the state-machine state it mutates — the delete must converge and remove the record, after which DescribeStateMachine refuses the ARN with StateMachineDoesNotExist and the message template above; and the CloudFormation provider for AWS::StepFunctions::StateMachine must not settle its resource DELETE_COMPLETE while the record is still in DELETING. Two open issues describe the same shape but neither carries this check's replay key and neither is the CMK/CloudFormation encryption-configuration path replayed here: 20261204T043914Z-stepfunctions-deletestatemachine-never-completes-describestatemachine-keeps-answering-200.md (direct DeleteStateMachine) and 20261206T195342Z-events-lambda-stepfunctions-a-destroyed-stack-s-aws.md (a destroyed stack's state machine). Naming them so the fixer can close all three convergently.

Traces: cloudformation__kms__stepfunctions.cfn-state-machine-encryption-configuration-round-trips-and-updates-in-place — the final "describing as gone" poll after DELETE_COMPLETE.

## Evidence
Expected (AWS): after DeleteStack settles DELETE_COMPLETE, DescribeStateMachine(stateMachineArn=<the stack's StateMachineArn output>) -> HTTP 400, Error.Code `StateMachineDoesNotExist`, Error.Message `State Machine Does Not Exist: '<stateMachineArn>'` (fixed text plus the ARN from the request).

Actual (emulator): HTTP 200 with a full DescribeStateMachine body and `status: 'DELETING'`, repeated for the whole 120 s poll window, e.g. `AssertionError: expected the call to be rejected, but it succeeded: {'stateMachineArn': 'arn:aws:states:<region>:<account>:stateMachine:<name>', 'name': '<name>', 'status': 'DELETING', 'definition': '{"StartAt": "Hello", "States": {"Hello": {"Type": "Pass", "Result": {"ok": true}, "End": true}}}', 'roleArn': 'arn:aws:iam::<account>:role/<role>', 'type': 'STANDARD', 'revisionId': '<uuid>', 'encryptionConfiguration': {'kmsKeyId': '<key b arn>', 'kmsDataKeyReusePeriodSeconds': 900, 'type': 'CUSTOMER_MANAGED_KMS_KEY'}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}`. The names, ARNs, uuid and timestamps are this run's values; the requirement is the refusal, its status, its code and its message template. The surrounding assertions pass: the stack reports DELETE_COMPLETE, GetRole on the stack's role is refused NoSuchEntity, and both KMS keys the stack never owned stay Enabled.

## Steps to Reproduce
1. CreateKey twice (SYMMETRIC_DEFAULT / ENCRYPT_DECRYPT) to get key A and key B.
2. CreateStack with a template containing an AWS::IAM::Role for states.amazonaws.com and an AWS::StepFunctions::StateMachine (STANDARD, a one-state Pass definition) whose EncryptionConfiguration is {Type: CUSTOMER_MANAGED_KMS_KEY, KmsKeyId: <key A arn>, KmsDataKeyReusePeriodSeconds: 60}, with CAPABILITY_NAMED_IAM; wait for CREATE_COMPLETE and read the StateMachineArn output.
3. UpdateStack with the same template but KmsKeyId=<key B arn> and KmsDataKeyReusePeriodSeconds=900; wait for UPDATE_COMPLETE (this updates in place and passes).
4. DeleteStack and wait for DELETE_COMPLETE.
5. Call DescribeStateMachine with the recorded stateMachineArn: it answers HTTP 200 with status DELETING instead of HTTP 400 StateMachineDoesNotExist `State Machine Does Not Exist: '<arn>'`.
6. Keep polling for 120 s: the status never leaves DELETING and the record is never removed.
7. Re-replay cloudformation__kms__stepfunctions.cfn-state-machine-encryption-configuration-round-trips-and-updates-in-place to confirm the fix.
