Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs__logs.logs-subscription-filter-without-permission-does-not-deliver
Issue-Key: cloudwatch__ecr__ecs__logs.logs-subscription-filter-without-permission-does-not-deliver|run#17|AssertionError|assert bad_msg.startswith(prefix) and bad_msg.endswith(suffix), (
Issue-Commit: 5f2a13023bdab07e8341a01264bf2e15fd5b14aa

# logs PutSubscriptionFilter's refusal for a delivery role without kinesis:PutRecord carries the generic "not ACTIVE" sentence instead of the authorization detail

> _Note: this issue was identified against the code base at commit `5f2a13023bdab07e8341a01264bf2e15fd5b14aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSubscriptionFilter

## Description
One root cause (Cause 1 of 1), grounded in a failing check the replay report binds to no open issue.

Cause 1 of 1: `logs:PutSubscriptionFilter` refuses a filter whose delivery role cannot write to the Kinesis destination, but answers ONE fixed sentence for the whole undeliverable class and omits the authorization detail AWS appends when the role is the problem. Failing check: cloudwatch__ecr__ecs__logs.logs-subscription-filter-without-permission-does-not-deliver.

AWS: PutSubscriptionFilter validates the wiring by assuming `roleArn` and test-delivering a record to `destinationArn`, and refuses with HTTP 400 `InvalidParameterException` (Smithy, service-com-amazonaws-cloudwatchlogs-logs-20140328: PutSubscriptionFilter input logGroupName/filterName/filterPattern/destinationArn required, roleArn optional; modeled errors include InvalidParameterException, errorKind client, httpError 400 defaulted). The message distinguishes the two ways the test delivery can fail; the exact text is recorded behavior only. When the role exists and can be assumed but its policies do not allow the destination's write action, the message is the delivery sentence followed by the authorization sentence the destination service produced. Its FIXED text is `Could not deliver test message to specified Kinesis stream. User: ` ... ` is not authorized to perform: kinesis:PutRecord on resource: ` ... ` because no identity-based policy allows the kinesis:PutRecord action`. Its VARIABLE parts come from the request and from state, never from one run: the principal between `User: ` and ` is not authorized` is the session ARN of the filter's own delivery role, `arn:aws:sts::<account-id>:assumed-role/<delivery-role-name>/<session-name>` (the session name is minted per call), and the resource is exactly the `destinationArn` of the request. Only when the destination stream itself is unusable (absent or not ACTIVE) is the message the stream-state sentence `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.`
Emulator: both outcomes answer the same stream-state sentence. The code is correct (`InvalidParameterException`) and the filter is correctly not stored, but the message the replay captured is `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` for a role that holds no kinesis:PutRecord at all on an existing, usable stream — no principal, no action, no resource anywhere in the text. The check's own positive control in the same run (an otherwise identical filter whose role DOES allow kinesis:PutRecord on its stream) is accepted and delivers, so the stream state is demonstrably not the cause of the refusal.
Why: a client wiring a log pipeline cannot tell a destination that is still coming up (retry and it will work) from a delivery role missing `kinesis:PutRecord` (retrying forever is useless; the policy must be changed). Because the emulator says "check if the stream is ACTIVE" for the permission case too, automation retries a configuration that can never succeed and operators investigate the stream instead of the role; the principal and action AWS names are the only thing that says what to grant.
Fix: the PutSubscriptionFilter validation/refusal path of the CloudWatch Logs service — the destination-probe decision must build the refusal message from the authorization answer it already has (the delivery role's assumed-role session ARN, the destination service's write action, the destination ARN) and keep the stream-state sentence for the absent/not-ACTIVE stream case only; the unassumable-role path that shares the sentence needs the same split.
Related but NOT covering this: open issue 20261129T174326Z-iam-kinesis-lambda-logs-logs-the-putsubscriptionfilter-refusal-for-a-delivery-role.md reports the same wording defect under service `iam__kinesis__lambda__logs`; the replay report does not bind it to this check (it does not carry this check's replay key), so this failure is unowned. If that one is fixed, re-replay this check to confirm.
Traces: cloudwatch__ecr__ecs__logs.logs-subscription-filter-without-permission-does-not-deliver.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against this checkout:

### cloudwatch__ecr__ecs__logs
[mismatch] cloudwatch__ecr__ecs__logs.logs-subscription-filter-without-permission-does-not-deliver
Error: AssertionError: PutSubscriptionFilter must say 'Could not deliver test message to specified Kinesis stream. User: arn:aws:sts::<account>:assumed-role/<delivery-role>/'<session>' is not authorized to perform: kinesis:PutRecord on resource: <stream-arn> because no identity-based policy allows the kinesis:PutRecord action', got 'Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.'

Expected (AWS): HTTP 400, code `InvalidParameterException`, message = fixed text `Could not deliver test message to specified Kinesis stream. User: ` + the delivery role's assumed-role session ARN + ` is not authorized to perform: kinesis:PutRecord on resource: ` + the request's `destinationArn` + ` because no identity-based policy allows the kinesis:PutRecord action`.
Actual (emulator): HTTP 400, code `InvalidParameterException` (correct), message `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` — the stream-state wording, although the stream exists and is usable (the permitted twin filter created in the same run delivers through it).

Per-run values are not requirements: the account id, role name, session name, stream name/ARN and log-group name in the recorded message are generated per run and only fill the template above.

## Steps to Reproduce
1. Create a Kinesis data stream (1 shard) and wait until it exists/ACTIVE.
2. Create an IAM role trusted by logs.amazonaws.com with NO inline or attached policy at all (so it cannot perform kinesis:PutRecord).
3. Create a log group and a log stream in it.
4. Call logs:PutSubscriptionFilter with logGroupName=<group>, filterName=<name>, filterPattern="", destinationArn=<stream ARN>, roleArn=<the unpermitted role ARN>.
5. Observe the refusal: code is InvalidParameterException (correct) but the message is `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` instead of the `User: arn:aws:sts::<account>:assumed-role/<role>/<session> is not authorized to perform: kinesis:PutRecord on resource: <stream ARN> because no identity-based policy allows the kinesis:PutRecord action` continuation.
6. Positive control: create a second stream and a second role whose inline policy allows kinesis:PutRecord on it, and repeat step 4 against that pair — the put is accepted and a PutLogEvents event is delivered to the stream, proving stream state was never the cause of the refusal in step 5.
7. Re-replay cloudwatch__ecr__ecs__logs.logs-subscription-filter-without-permission-does-not-deliver.
