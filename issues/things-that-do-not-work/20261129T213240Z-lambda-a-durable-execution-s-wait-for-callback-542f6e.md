Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.callback-heartbeat-extends-deadline lambda.heartbeat-extends-callback-window
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.callback-heartbeat-extends-deadline|run#9|AssertionError|raise _never_ready(
Issue-Key: lambda.heartbeat-extends-callback-window|_poll_until#9|AssertionError|raise AssertionError(f"{description} not met within {timeout_s}s. Last result: {last!r}")
Issue-Commit: 5017cea16dca06bfe28405f03dafcc775cc5d1cc

# lambda: a durable execution's wait_for_callback never mints a CallbackId to its notify function, so the heartbeat and callback-success legs are unreachable

> _Note: this issue was identified against the code base at commit `5017cea16dca06bfe28405f03dafcc775cc5d1cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendDurableExecutionCallbackHeartbeat

## Description
Cause 1 of 1: a durable-execution handler that suspends on `context.wait_for_callback(notify, config=WaitForCallbackConfig(...))` never has its `notify` function invoked, so the minted CallbackId never reaches the handler and never leaves it. Everything downstream — a heartbeat extending the callback deadline, and SendDurableExecutionCallbackSuccess resolving the wait — is therefore unobservable. Two checks are grounded in this one cause and both are listed below; both must pass before it is closed.

AWS: when a durable execution reaches a wait_for_callback step, Lambda mints a CallbackId and invokes the handler-supplied notify function exactly once, passing that CallbackId plus the wait-for-callback context, so the handler can hand it to whatever will eventually resolve the wait (in both checks, an SQS SendMessage whose body is the CallbackId). Smithy (lambda) SendDurableExecutionCallbackHeartbeat is POST /2025-12-01/durable-execution-callbacks/{CallbackId}/heartbeat with CallbackId as a required httpLabel (length 1..1024, pattern ^[A-Za-z0-9+/]+={0,2}$), an empty output and HTTP 200; its modelled errors are CallbackTimeoutException (400), InvalidParameterValueException (400), ResourceNotFoundException (404), TooManyRequestsException (429) and ServiceException (500). Each accepted heartbeat resets the heartbeat deadline, so a heartbeat sent past the original heartbeat_timeout but inside the window a prior heartbeat extended is accepted with 200 rather than refused CallbackTimeoutException, and GetDurableExecution keeps reporting Status RUNNING throughout. SendDurableExecutionCallbackSuccess (POST /2025-12-01/durable-execution-callbacks/{CallbackId}/succeed, Result as the httpPayload blob, max 1048576 bytes) then resolves the wait, the execution ends Status SUCCEEDED, and GetDurableExecution(IncludeExecutionData=true).Result carries the handler's return value with the callback payload round-tripped into it. The rule is the requirement; the specific ARNs, queue URLs, execution names and timeout numbers in any one run are per-run values.

Emulator: the notify function never fires. The first check fails with `AssertionError: durable execution <arn> never delivered a CallbackId over <queue url> (the notify callback passed to wait_for_callback never fired within the poll window)` — the quoted ARN and queue URL are per-run values. The second check fails waiting on the same delivery: `AssertionError: a message to arrive on <queue url> not met within 60s. Last result: None`. Because no CallbackId is ever produced, SendDurableExecutionCallbackHeartbeat and SendDurableExecutionCallbackSuccess cannot be called at all, and neither the deadline-extension semantics nor the SUCCEEDED terminal status with a round-tripped Result can be reached.

Why: wait_for_callback is the whole point of a durable execution that waits on an external actor (an approval, a human review, another system). A client's handler suspends and nothing is ever told how to wake it, so the execution sits in RUNNING until its execution timeout and the callback plane is dead code. A caller cannot heartbeat, cannot succeed or fail the callback, and never sees the handler's result.

Fix: the lambda durable-execution engine's callback plane — the component that, on reaching a wait_for_callback step, mints the CallbackId, records the callback with its timeout and heartbeat_timeout, and invokes the handler's notify function; plus the heartbeat handler that must reset the recorded heartbeat deadline, and the callback-success handler that resolves the wait and drives the execution to SUCCEEDED with the handler's Result.

Traces: the two failing checks below. Open issues 20261028T044902Z-lambda-a-durable-execution-s-wait-for-callback.md, 20261128T011751Z-lambda-durable-execution-is-unusable-end-to-end.md and 20261128T180400Z-lambda-durable-execution-callback-failure-flow-never-settles.md describe the same plane, and the resolved issue 20261114T170500Z-lambda-durable-execution-callback-plane-never-fires.md previously covered it; the replay report does not mark either of these checks as owned, and neither failure is a refusal, so this is filed as a fresh never-fires defect with those issues named for cross-reference.

## Evidence
Expected (AWS): after Invoke starts a durable execution of a handler that calls context.wait_for_callback(notify, config=WaitForCallbackConfig(timeout=..., heartbeat_timeout=...)), the notify function runs once and publishes the CallbackId (here to SQS). SendDurableExecutionCallbackHeartbeat(CallbackId=<that id>) answers 200; a second heartbeat sent after the original heartbeat_timeout has elapsed but inside the window the first extended also answers 200 (not CallbackTimeoutException 400), and GetDurableExecution reports Status RUNNING at each poll in between. SendDurableExecutionCallbackSuccess(CallbackId, Result=<payload>) then drives the execution to Status SUCCEEDED, and GetDurableExecution(IncludeExecutionData=True).Result carries the handler's return with the callback payload inside it.

Actual (emulator): no CallbackId is ever delivered, so no heartbeat or success call can be made. Replay details:
  check_lambda_callback_heartbeat_extends_deadline.py, line 85: AssertionError: durable execution arn:aws:lambda:us-west-2:000000000000:function:<fn>:$LATEST/durable-execution/<name>/<id> never delivered a CallbackId over https://<host>/<account>/<queue> (the notify callback passed to wait_for_callback never fired within the poll window)
  check_lambda_heartbeat_extends_callback_window.py, line 118: AssertionError: a message to arrive on https://<host>/<account>/<queue> not met within 60s. Last result: None
(ARNs, hosts, queue names and ids above are per-run values, not requirements.)

## Steps to Reproduce
1. CreateRole trusting lambda.amazonaws.com with AWSLambdaBasicExecutionRole and AWSLambdaBasicDurableExecutionRolePolicy attached, plus sqs:SendMessage.
2. CreateQueue to receive the CallbackId.
3. CreateFunction (python3.13) whose handler is decorated @durable_execution and calls context.wait_for_callback(notify, name=..., config=WaitForCallbackConfig(timeout=Duration.from_seconds(T), heartbeat_timeout=Duration.from_seconds(H))), where notify(callback_id, ctx) does sqs.send_message(QueueUrl=<queue>, MessageBody=callback_id); give it a DurableConfig and wait for State Active.
4. Invoke the function to start a named durable execution and take the DurableExecutionArn.
5. ReceiveMessage on the queue to pick up the CallbackId — no message ever arrives.
6. (Unreachable) SendDurableExecutionCallbackHeartbeat(CallbackId) inside H; then again after H has elapsed but inside the extended window, expecting 200 both times with GetDurableExecution Status RUNNING; then SendDurableExecutionCallbackSuccess(CallbackId, Result=...) expecting the execution to end SUCCEEDED with the handler's Result.
