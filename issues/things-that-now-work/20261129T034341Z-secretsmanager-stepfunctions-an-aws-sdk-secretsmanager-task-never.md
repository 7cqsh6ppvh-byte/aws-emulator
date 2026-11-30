Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: secretsmanager__stepfunctions.sdk-task-read-of-a-secret-marked-for-deletion-rejected-until-restored
Issue-Key: secretsmanager__stepfunctions.sdk-task-read-of-a-secret-marked-for-deletion-rejected-until-restored|run#17|Timeout|control = _execute(sfn, machine, secret_arn)
Issue-Commit: b9eb6cb7e8d021d7ced78d3d300eeb204b0ad1d6

# secretsmanager__stepfunctions: an aws-sdk:secretsmanager Task never completes, so the deletion-window read is neither served nor refused with SecretsManager.InvalidRequestException

> _Note: this issue was identified against the code base at commit `b9eb6cb7e8d021d7ced78d3d300eeb204b0ad1d6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSyncExecution

## Description
Cause 1 of 1: a Step Functions Task whose Resource is 'arn:aws:states:::aws-sdk:secretsmanager:getSecretValue' never produces a Secrets Manager result, so neither the success branch nor the modelled refusal branch is ever reached. Failing check id: secretsmanager__stepfunctions.sdk-task-read-of-a-secret-marked-for-deletion-rejected-until-restored.

NOTE: open issue 20261127T221043Z-secretsmanager-stepfunctions-the-aws-sdk-secretsmanager-task-integration.md describes the same area (the aws-sdk Task integration not dispatching Secrets Manager) and lists this check in its trace ids, but the replay report did NOT mark this check as OWNED by it, so it is filed here rather than dropped. If a fixer closes that issue, this check must be re-replayed before this one is closed.

AWS: a Task on 'arn:aws:states:::aws-sdk:secretsmanager:getSecretValue' invokes the Secrets Manager GetSecretValue API and places its output members (SecretString, VersionId, ...) in the state's result, and StartSyncExecution then returns status 'SUCCEEDED' with that output (Smithy: StartSyncExecution output members status: SyncExecutionStatus (required), output, error, cause; errors InvalidArn, StateMachineDoesNotExist, StateMachineTypeNotSupported, ... — a failing Task is NOT an API error, it is reported in status/error/cause). While the secret is scheduled for deletion, GetSecretValue is refused with InvalidRequestException (Smithy: secretsmanager InvalidRequestException — "A parameter value is not valid for the current state of the resource. Possible causes: The secret is scheduled for deletion."), HTTP 400, and the service message for this class is the fixed sentence "You can't perform this operation on the secret because it was marked for deletion." (no variable parts). Through the SDK integration that refusal surfaces as a Task failure whose error name is the service-qualified code 'SecretsManager.InvalidRequestException' and whose Cause leads with that same service message followed by ' (Service: SecretsManager; Status Code: 400; ...)' — the trailing parenthetical carries per-run values (request id) and only the leading sentence is a requirement. A Catch entry with ErrorEquals ['SecretsManager.InvalidRequestException'] therefore fires, and after RestoreSecret the identical execution again succeeds and reads the value.

Emulator: the execution never settles into either branch. Ten successive start_sync_execution calls on the same EXPRESS state machine yield an output containing neither '$.read' (the success branch's ResultPath) nor '$.caught' (the Catch branch's ResultPath), so the check's branch-polling loop exhausts and the check ends with 'Error: Check timed out after 60.0s'. The Task's integration call is not performed, so the Secrets Manager error code is never mapped to a 'SecretsManager.<ErrorCode>' task error name and the Catch never fires.

Why: a client cannot read a secret from a workflow at all through the AWS SDK service integration, and — worse for error handling — a secret scheduled for deletion is not reported as 'SecretsManager.InvalidRequestException'. Catch/Retry rules keyed on the service-qualified error name silently never match, so a workflow that is supposed to take its "secret unavailable" path instead fails the whole execution, and the post-RestoreSecret recovery path is never exercised.

Fix: the AWS SDK ('arn:aws:states:::aws-sdk:<service>:<operation>') Task integration dispatcher in the Step Functions execution engine — dispatch secretsmanager operations, put the API output in the state result, and map a service refusal onto a Task error named '<Service>.<ErrorCode>' with the service message as the leading text of Cause.

Traces: secretsmanager__stepfunctions.sdk-task-read-of-a-secret-marked-for-deletion-rejected-until-restored.

## Evidence
Expected: start_sync_execution returns status 'SUCCEEDED' with output containing $.read.value == 'kept-value' for the live secret; after DeleteSecret(RecoveryWindowInDays=7) the identical execution still SUCCEEDs but takes the Catch branch, with $.caught.Error == 'SecretsManager.InvalidRequestException' and $.caught.Cause leading with "You can't perform this operation on the secret because it was marked for deletion."; after RestoreSecret the execution reads the value again and $.caught is absent.
Actual: no execution ever yields $.read or $.caught; the branch-polling loop never breaks and the replay reports "[mismatch] secretsmanager__stepfunctions.sdk-task-read-of-a-secret-marked-for-deletion-rejected-until-restored / Error: Check timed out after 60.0s". The service-qualified error name 'SecretsManager.InvalidRequestException' never appears anywhere in the execution result.

## Steps to Reproduce
1. CreateSecret(Name=<unique>, SecretString='kept-value').
2. Create an IAM role trusted by states.amazonaws.com allowing secretsmanager:GetSecretValue on that secret ARN.
3. CreateStateMachine(type='EXPRESS') with one Task: Resource 'arn:aws:states:::aws-sdk:secretsmanager:getSecretValue', Parameters {"SecretId.$": "$.secret"}, ResultSelector {"value.$": "$.SecretString"}, ResultPath '$.read', and Catch [{ErrorEquals: ['SecretsManager.InvalidRequestException'], ResultPath: '$.caught', Next: 'Unavailable'}].
4. StartSyncExecution with input {"secret": <secret arn>}: expected SUCCEEDED with $.read.value == 'kept-value'; observed an output with no $.read (and no $.caught).
5. DeleteSecret(RecoveryWindowInDays=7), confirm a direct GetSecretValue is refused with InvalidRequestException, then StartSyncExecution again: expected the Catch branch with $.caught.Error == 'SecretsManager.InvalidRequestException'; observed neither branch.
6. RestoreSecret and repeat step 4: expected the value read again.
7. Or replay the check id in trace_ids.
