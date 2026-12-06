Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__stepfunctions.task-credentials-external-id-mismatch-and-too-short-rejected
Issue-Key: lambda__stepfunctions.task-credentials-external-id-mismatch-and-too-short-rejected|_run_past_assume_race#26|Timeout|return last
Issue-Commit: ca5f0d3b83172047e6d59fbfd3abdd064864aa65

# lambda__stepfunctions: a Task Credentials role assumption never succeeds — every sync execution keeps answering the trust-propagation denial, so the check exhausts its budget instead of settling

> _Note: this issue was identified against the code base at commit `ca5f0d3b83172047e6d59fbfd3abdd064864aa65`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSyncExecution

## Description
One root cause. Related open issue: 20261109T210043Z-lambda-stepfunctions-8-net-new-causes-step-functions-ignores-task.md lists this check id under its Cause 1 (Task `Credentials` unimplemented, failing fast with `States.Runtime` / "carries the member 'Credentials', which this emulator does not interpret"), but that is NOT the behavior now observed and the suite does not report this failure as owned by it: the emulator no longer fails fast, it never settles at all. Filing it so the non-settling behavior is a tracked work item; close it together with that issue if one change fixes both.

Cause 1 of 1 — a Task state's `Credentials.RoleArn` assumption never becomes authorized, so a positive-control execution is retried to the end of the check's budget and the check times out after 60s with no terminal answer.

AWS: `StartSyncExecution` on an EXPRESS state machine whose Task carries `Credentials: {"RoleArn.$": "$.roleArn"}` assumes the named task role (default ExternalId = the state machine ARN) and performs the integration call under it. With the task role trusting the execution role and granting `lambda:InvokeFunction` on the target function, the execution returns `status: SUCCEEDED` with the function's response in `output` (`output.Payload.ok == true` here). While IAM trust is still propagating, AWS answers `status: FAILED`, `error: States.TaskFailed`, `cause: "The role <execution role ARN> is not authorized to assume the task state's role, <task role ARN>."` — a TRANSIENT window that clears within seconds; AWS words a permanent denial identically, which is why the check retries that exact cause a bounded number of times and then takes the last answer. AWS's negative cases in the same check: an ExternalId not granted by the role's `sts:ExternalId` trust condition fails with `States.TaskFailed` and that same `not authorized to assume the task state's role` cause and NO `output`; a 1-character ExternalId is rejected before any assumption with `error: States.Runtime` and cause `An error occurred while executing the state '<state name>' (entered at the event id #<id>). The Credentials '<the Credentials map as JSON>' could not be used to start the Task: ['ExternalId' must be between 2 and 1224 characters, containing only letters, numbers, plus (+), equals (=), comma (,), period (.), at (@), colon (:), forward slash (/), and hyphen (-)]` — the fixed text is that sentence and the bracketed STS constraint; the state name, event id, role ARN and ExternalId value come from the request and the definition.

Emulator: the check never reaches a terminal assertion — it is killed by its 60s budget. The only loop that can consume that budget is the bounded retry of the trust-propagation answer (20 rounds x 3s sleep), entered only while every `StartSyncExecution` keeps answering `FAILED` with `not authorized to assume the task state's role` in its `cause` (or `UnrecognizedClientException`, the assumed-session propagation window). Hypothesis: the emulator treats the task-role assumption as permanently unauthorized — the role created moments earlier is never seen as assumable by the execution role, or the assumed session's credentials are never recognized by Lambda — so the positive control that AWS settles SUCCEEDED on its first call never settles at all.

Why: a Task with `Credentials` is unusable, and worse, it is unusable in the shape a client cannot work around: the answer is the SAME wording AWS uses for a transient race, so every SDK/retry wrapper and every operator will keep retrying a condition that will never clear, and the call hangs instead of failing. The two negative behaviors the operation must distinguish (a trust-condition ExternalId mismatch vs. an ExternalId violating STS's 2..1224 bound) can never be observed, so neither classification nor message can be verified.

Fix: the Task-state interpreter's `Credentials` handling — assume the role named by `Credentials.RoleArn`/`RoleArn.$` against the emulator's IAM/STS state (default ExternalId = the state machine ARN, honoring an `ExternalId`/`ExternalId.$` override), make the integration call under the assumed session so a role that trusts the execution role and grants `lambda:InvokeFunction` SUCCEEDS, and reserve the `not authorized to assume the task state's role` cause for an actual trust/permission denial. Validate the ExternalId against STS's 2..1224 character bound BEFORE attempting the assumption and fail that case as `States.Runtime` with AWS's Credentials sentence.

Traces: lambda__stepfunctions.task-credentials-external-id-mismatch-and-too-short-rejected.

## Evidence
Check lambda__stepfunctions.task-credentials-external-id-mismatch-and-too-short-rejected:
  Error: Check timed out after 60.0s
(no terminal assertion reached; no stack frame, the check was killed)

The check's only budget-consuming loop is _run_past_assume_race(rounds=20, interval_s=3.0), which continues ONLY while a StartSyncExecution answer satisfies: status == "FAILED" and ("not authorized to assume the task state's role" in cause or "UnrecognizedClientException" in cause). 20 x 3.0s = 60s, exactly the budget consumed.

Expected (recorded AWS), in order:
  - POSITIVE CONTROL, state machine with Credentials {"RoleArn.$": "$.roleArn"} and a task role trusting the execution role with lambda:InvokeFunction on the function: status SUCCEEDED, json.loads(output)["Payload"]["ok"] is true.
  - MISMATCH, same machine against a task role whose trust carries Condition StringEquals sts:ExternalId=<other value>: status FAILED, error "States.TaskFailed", cause "The role <exec role arn> is not authorized to assume the task state's role, <task role arn>.", and NO output member.
  - TOO SHORT, machine with Credentials {"RoleArn.$": "$.roleArn", "ExternalId.$": "$.extid"} and extid "a": status FAILED, error "States.Runtime", cause "An error occurred while executing the state 'Invoke' (entered at the event id #2). The Credentials '{\"ExternalId\":\"a\",\"RoleArn\":\"<task role arn>\"}' could not be used to start the Task: ['ExternalId' must be between 2 and 1224 characters, containing only letters, numbers, plus (+), equals (=), comma (,), period (.), at (@), colon (:), forward slash (/), and hyphen (-)]", and NO output member.
(role ARNs, the state name and the event id are per-run values; the classifications and the message templates are the requirements.)
Actual: the control never settles — the emulator keeps returning the transient-looking denial, the bounded retry exhausts, and the check is killed at 60s having asserted nothing.

## Steps to Reproduce
1. Create an IAM role trusting lambda.amazonaws.com with logs write permissions; create a python3.12 function returning {'ok': True} with it and wait for Active.
2. Create an execution role trusting states.amazonaws.com.
3. Create a task role trusting that execution role's ARN (Principal AWS) with an inline policy allowing lambda:InvokeFunction on the function ARN, and give the execution role sts:AssumeRole on it.
4. Create an EXPRESS state machine: StartAt Invoke, Task Resource arn:aws:states:::lambda:invoke, Credentials {"RoleArn.$": "$.roleArn"}, Parameters {FunctionName: <fn arn>, "Payload.$": "$"}.
5. Call StartSyncExecution with input {"roleArn": "<task role arn>"}. AWS returns SUCCEEDED (after at most a few seconds of trust propagation) with output.Payload.ok == true. The emulator keeps returning FAILED / States.TaskFailed with cause "The role ... is not authorized to assume the task state's role, ..." on every retry, so the call never settles.
6. Then repeat against a task role whose trust adds Condition {"StringEquals": {"sts:ExternalId": "<other>"}} (expect States.TaskFailed, no output), and against a second machine carrying "ExternalId.$": "$.extid" with extid "a" (expect States.Runtime with AWS's Credentials/ExternalId 2..1224 sentence, no output).
