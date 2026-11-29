Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__s3__stepfunctions.lambda-sdk-startexecution-denied-without-permission events__lambda__s3__stepfunctions.sfn-task-token-lambda-missing-sendtask-permission-blocks-resume
Issue-Key: events__lambda__s3__stepfunctions.lambda-sdk-startexecution-denied-without-permission|run#12|AssertionError|assert result["message"] == expected, f"expected {expected!r}, got {result['message']!r}"
Issue-Key: events__lambda__s3__stepfunctions.sfn-task-token-lambda-missing-sendtask-permission-blocks-resume|run#15|AssertionError|assert evidence.get("error_message") == expected_message, evidence
Issue-Commit: ab3f0f1a29ad73dc8a4e30aac329bc621b247bb9

# events__lambda__s3__stepfunctions: the states:* AccessDeniedException appends an authorization-details trailer these recordings do not carry (1 cause)

> _Note: this issue was identified against the code base at commit `ab3f0f1a29ad73dc8a4e30aac329bc621b247bb9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
REOPENS 20261127T173710Z-iam-stepfunctions-stepfunctions-the-startexecution-accessdeniedexception-message-omits-the-getrequestauthorizationdetails.md: its fix left the call refused.

That issue recorded ONE Step Functions denial class (an assumed-role session holding states:StartExecution scoped to a different state-machine ARN) whose AWS message carries the authorization-details pointer sentence, and asked for that sentence to be appended. The fix appends it to every states:* authorization refusal instead of only to the class that records it. These two checks exercise a different denial class, and their recordings carry NO trailer, so the refusal is still wrong — the same call is refused with a message AWS does not word that way.

=== Cause 1 of 1: the authorization-details trailer is appended to states:* denials whose recordings carry none ===

AWS: recorded behavior only — no Smithy member carries this text. Smithy (com-amazonaws-sfn-awsstepfunctions): AccessDeniedException is not a modeled error of StartExecution (modeled: ExecutionAlreadyExists, ExecutionLimitExceeded, InvalidArn, InvalidExecutionInput, InvalidName, KmsAccessDeniedException, KmsInvalidStateException, KmsThrottlingException, StateMachineDeleting, StateMachineDoesNotExist, ValidationException) nor of SendTaskSuccess (modeled: InvalidOutput, InvalidToken, Kms*, TaskDoesNotExist, TaskTimedOut) — it is the service framework's identity-based authorization refusal, HTTP 400 with error code AccessDeniedException. When the caller is a Lambda execution-role session calling from inside a function and that role carries no states grant at all, AWS's message is exactly ONE sentence and stops there: `User: <caller assumed-role session arn> is not authorized to perform: <states action> on resource: <state machine arn> because no identity-based policy allows the <states action> action`. Fixed text: `User: `, ` is not authorized to perform: `, ` on resource: `, ` because no identity-based policy allows the `, ` action`. Variable parts, taken from the request and the emulator's state: the caller's assumed-role session ARN, the action (states:StartExecution, states:SendTaskSuccess), and the resource ARN — which for BOTH actions is the state-machine ARN (SendTaskSuccess names the state machine, not the execution or the task token). No console URL, no authorization id, no second sentence.

Emulator: the first sentence is served correctly, with the right code (AccessDeniedException) and the right resource ARN, and then an extra sentence is appended that the recording does not carry: `. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authorization-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authorization-id>`. It is appended for both states:StartExecution and states:SendTaskSuccess. It is NOT a per-run-value difference: the whole sentence is surplus, not just the id inside it.

That the emulator can already tell these classes apart elsewhere is visible in the sibling check events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions, where the SAME function role is denied events:PutEvents and states:StartExecution in one run: the EventBridge refusal is served as the bare one-sentence form and matches, while only the Step Functions refusal carries the trailer.

Why: a client that compares, logs or asserts on the refusal message — IAM troubleshooting tooling, a permission-boundary test harness, or any handler that branches on the denial text — reads a message AWS never sends for this class, and a per-request console URL and authorization id are presented as if the emulator had an authorization record to look up. The pointer is also self-inconsistent across services in one run, so callers cannot rely on either shape.

Fix: the Step Functions authorization-refusal serializer / its AccessDeniedException message builder. The trailer must be emitted only for the denial class whose recordings carry it (the one the reopened issue documents) and withheld for this class — in-function Lambda-execution-role sessions denied states:StartExecution and states:SendTaskSuccess — rather than appended unconditionally to every states:* denial.

Traces: events__lambda__s3__stepfunctions.lambda-sdk-startexecution-denied-without-permission (states:StartExecution from a function whose role grants only s3:PutObject); events__lambda__s3__stepfunctions.sfn-task-token-lambda-missing-sendtask-permission-blocks-resume (states:SendTaskSuccess from a waitForTaskToken Lambda whose role lacks it).

## Evidence
From one replay of the behavioral suite (service heading `### events__lambda__s3__stepfunctions`).

[mismatch] events__lambda__s3__stepfunctions.lambda-sdk-startexecution-denied-without-permission
  File "check_events__lambda__s3__stepfunctions_lambda_sdk_startexecution_denied_without_permission.py", line 62, in run
    assert result["message"] == expected, f"expected {expected!r}, got {result['message']!r}"
  AssertionError: expected 'User: arn:aws:sts::<account>:assumed-role/<lambda-role>/<function> is not authorized to perform: states:StartExecution on resource: arn:aws:states:<region>:<account>:stateMachine:<machine> because no identity-based policy allows the states:StartExecution action', got that same string with the surplus suffix '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>'

[mismatch] events__lambda__s3__stepfunctions.sfn-task-token-lambda-missing-sendtask-permission-blocks-resume
  File "check_events__lambda__s3__stepfunctions_sfn_task_token_lambda_missing_sendtask_permission_blocks_resume.py", line 118, in run
    assert evidence.get("error_message") == expected_message, evidence
  AssertionError: error_code 'AccessDeniedException', error_message 'User: arn:aws:sts::<account>:assumed-role/<lambda-role>/<function> is not authorized to perform: states:SendTaskSuccess on resource: arn:aws:states:<region>:<account>:stateMachine:<machine> because no identity-based policy allows the states:SendTaskSuccess action. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>'

Expected vs actual, stated as a requirement:
  HTTP status: 400 — matches.
  Error code: AccessDeniedException — matches.
  Error message: AWS ends at '... because no identity-based policy allows the <action> action'. The emulator appends a second sentence. The fixed text of the required message is 'User: ', ' is not authorized to perform: ', ' on resource: ', ' because no identity-based policy allows the ', ' action'; the variable parts are the caller's assumed-role session ARN, the states action and the state-machine ARN, all taken from the request and the emulator's state. The account id, region, role/function/machine names and the authorization id in the quoted text are per-run values, not part of the requirement; the presence of the trailing sentence is.

Control in the same suite run: the EventBridge leg of events__lambda__sqs__stepfunctions.lambda-sdk-denied-without-role-permissions produced 'User: <same session arn> is not authorized to perform: events:PutEvents on resource: arn:aws:events:<region>:<account>:event-bus/default because no identity-based policy allows the events:PutEvents action' with no trailer — so the surplus sentence is specific to the Step Functions refusal path.

## Steps to Reproduce
1. Create an IAM role trusted by lambda.amazonaws.com whose only inline policy grants s3:PutObject on one bucket (no states:* action at all), and a Lambda function using that role.
2. Create a state machine. Set the function's SM_ARN environment variable to its ARN.
3. Have the handler call stepfunctions:StartExecution(stateMachineArn=$SM_ARN) with the in-function SDK and return the ClientError's Error.Code and Error.Message.
4. Invoke the function. Expect code AccessDeniedException and message exactly 'User: arn:aws:sts::<account>:assumed-role/<role>/<function> is not authorized to perform: states:StartExecution on resource: <state machine arn> because no identity-based policy allows the states:StartExecution action'. Observed: that sentence followed by '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>'.
5. Repeat for the callback path: a state machine with a Task state using .waitForTaskToken that invokes a function whose role lacks states:SendTaskSuccess; have the handler call SendTaskSuccess with the token it received. Expect the same one-sentence message with action states:SendTaskSuccess and the STATE MACHINE ARN as the resource, and no trailer; the execution must stay RUNNING. Observed: the same surplus trailer.
6. Re-replay both check ids in trace_ids to confirm.
