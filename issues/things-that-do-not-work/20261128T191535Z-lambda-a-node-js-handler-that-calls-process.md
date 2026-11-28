Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.nodejs-process-exit-reports-exit-error-and-reinitializes-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.nodejs-process-exit-reports-exit-error-and-reinitializes-rejected|run#13|AssertionError|assert body["errorMessage"] == f"RequestId: {request_id} Error: Runtime exited with error: exit status 3", (
Issue-Commit: 467168a1850c2885e3b3cbab2ac12803ce20e349

# lambda: a Node.js handler that calls process.exit(<non-zero>) reports errorMessage 'Runtime exited without providing a reason' instead of 'RequestId: <id> Error: Runtime exited with error: exit status <code>'

> _Note: this issue was identified against the code base at commit `467168a1850c2885e3b3cbab2ac12803ce20e349`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
One net-new root cause.

Cause 1 of 1: the Runtime.ExitError envelope Invoke serves when the runtime process exits carries neither the request-id prefix nor the exit status; it is always the zero-exit wording, so a crash and a clean exit(0) are indistinguishable.

AWS: recorded behavior plus AWS's invocation-troubleshooting contract (https://docs.aws.amazon.com/lambda/latest/dg/troubleshooting-invocation.html). When the runtime process exits during an invocation, Invoke still answers HTTP 200 with the header FunctionError=Unhandled and a JSON error envelope of exactly two members: errorType and errorMessage. errorType is the fixed string `Runtime.ExitError`. errorMessage is a template whose FIXED text is `RequestId: `, ` Error: Runtime exited with error: exit status ` (non-zero exit) or ` Error: Runtime exited without providing a reason` (exit status 0), and whose VARIABLE parts are (a) the request id of THIS invocation — the same id the response metadata carries — and (b) the process's exit status as the handler passed it to process.exit(). So for process.exit(3) AWS sends `RequestId: <request id> Error: Runtime exited with error: exit status 3`, and only for process.exit(0) does it send `RequestId: <request id> Error: Runtime exited without providing a reason`. The id and the number shown in any one recording fill that template; they are not part of it.

Emulator: for a nodejs handler invoked with {"exit": 3}, Invoke answers StatusCode 200 and FunctionError=Unhandled (both correct) and errorType `Runtime.ExitError` (correct), but errorMessage is the bare string `Runtime exited without providing a reason`. Two things are wrong in one message: the `RequestId: <request id> Error: ` prefix is missing entirely, and the non-zero exit status is discarded so the zero-exit wording is used for every exit code.

Why: a client cannot tell a crashed runtime from a deliberate clean exit, and cannot correlate the failure to a request id. Error-classification code that matches on `Runtime exited with error: exit status <n>` (or parses the trailing status to decide whether to retry, alarm, or surface the exit code) sees the clean-exit message instead and treats a hard runtime crash as benign; log/trace correlation that reads the request id out of the envelope finds none. Because the wording is identical for exit 0 and exit 3, the two cases AWS keeps apart collapse into one.

Fix: the Lambda Invoke data plane's runtime-exit error path — the runtime supervisor that notices the managed Node.js runtime process exiting and the Invoke error-envelope serializer that renders it. It must thread the invocation's request id and the observed process exit status into the errorMessage, choosing the `Runtime exited with error: exit status <status>` wording for a non-zero status and the `Runtime exited without providing a reason` wording only for status 0. errorType, the 200 status and FunctionError=Unhandled are already right and must not change.

Related but not the same: the open issue 20261119T000000Z-lambda-7-of-the-parent-reports-10-causes-remain-the-sandbox-filesystem-the-runtime-library-environment-reuse-memory-and-the-runtime-identity.md owns lambda.nodejs-unknown-node-options-flag-rejected-as-exit-error; it does not carry this check's replay key and does not cover the process.exit() errorMessage template.

Traces: lambda.nodejs-process-exit-reports-exit-error-and-reinitializes-rejected.

## Evidence
Check: lambda.nodejs-process-exit-reports-exit-error-and-reinitializes-rejected (verdict: mismatch).

Handler (nodejs, index.js): `exports.handler = async (event) => { ...; if (event.exit !== undefined) process.exit(event.exit); ... }`.

Call: Invoke(FunctionName=<fn>, Payload={"exit": 3}).

Expected (AWS): StatusCode 200, FunctionError='Unhandled', payload == {"errorType": "Runtime.ExitError", "errorMessage": "RequestId: <request id of this invoke> Error: Runtime exited with error: exit status 3"} — fixed text 'RequestId: ' / ' Error: Runtime exited with error: exit status '; variable parts: the invoke's request id and the exit status 3 taken from the handler's process.exit() argument.

Actual (emulator): StatusCode 200 and FunctionError='Unhandled' and errorType 'Runtime.ExitError' are correct, but
  AssertionError: exit(3): errorMessage 'Runtime exited without providing a reason'; request id 'b934f388-d338-4f98-9a65-0d1cb0ddfa4c'
i.e. errorMessage omitted the 'RequestId: <id> Error: ' prefix and used the exit-status-0 wording for exit status 3. (The request id quoted is one run's value, not part of the requirement.)

The same check then expects Invoke with {"exit": 0} to answer errorMessage 'RequestId: <request id> Error: Runtime exited without providing a reason' — the prefix is required there too, so the exit-0 wording alone is not sufficient.

## Steps to Reproduce
1. Create an execution role trusted by lambda.amazonaws.com.
2. CreateFunction with a nodejs managed runtime and index.js: `exports.handler = async (event) => { if (event.exit !== undefined) process.exit(event.exit); return {ok: true}; };` and wait for State=Active.
3. Invoke(FunctionName=<fn>, Payload='{"exit": 3}') and read the response's ResponseMetadata RequestId, FunctionError and Payload.
4. Observe errorMessage == 'Runtime exited without providing a reason'. AWS answers errorMessage == 'RequestId: <that request id> Error: Runtime exited with error: exit status 3' with errorType 'Runtime.ExitError'.
5. Invoke again with Payload='{"exit": 0}' and observe the message still lacks the 'RequestId: <id> Error: ' prefix.
6. Replay check lambda.nodejs-process-exit-reports-exit-error-and-reinitializes-rejected to confirm the fix.
