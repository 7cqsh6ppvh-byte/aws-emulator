Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__kinesis__lambda__logs.function-log-filter-to-stream-rejected-until-role-may-put-records
Issue-Key: iam__kinesis__lambda__logs.function-log-filter-to-stream-rejected-until-role-may-put-records|run#21|Timeout|time.sleep(min(2 ** attempt, 20))
Issue-Commit: da2975cde305cc29851a838d9ff131fdc048420b

# logs: the PutSubscriptionFilter refusal for a delivery role that may not PutRecord carries the generic "not ACTIVE" sentence instead of the authorization detail, so the configuring client never learns the role is the problem

> _Note: this issue was identified against the code base at commit `da2975cde305cc29851a838d9ff131fdc048420b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSubscriptionFilter

## Description
Cause 1 of 1: `logs:PutSubscriptionFilter` refuses a filter whose delivery role may not write to the Kinesis destination with ONE fixed sentence for the whole class, omitting the authorization detail AWS appends for the permission case.

AWS: PutSubscriptionFilter validates the wiring by assuming `roleArn` and test-delivering a record to `destinationArn`, and refuses with HTTP 400 `InvalidParameterException` (Smithy, logs: PutSubscriptionFilter models InvalidParameterException, errorKind client, httpError 400; `roleArn` is the role that "grants CloudWatch Logs permissions to deliver ingested log events to the destination stream"). The message distinguishes the two ways the test delivery can fail. Recorded behavior only for the exact text: when the role exists and can be assumed but its permissions do not allow the destination's write action, the message is the delivery sentence followed by the authorization sentence the destination service itself produced — fixed text `Could not deliver test message to specified Kinesis stream. User: ` + `<principal>` + ` is not authorized to perform: kinesis:PutRecord on resource: ` + `<stream>` + ` because no identity-based policy allows the kinesis:PutRecord action`. Its variable parts come from the request and state, not from any one run: `<principal>` is the session ARN of the filter's own delivery role, `arn:aws:sts::<account>:assumed-role/<delivery-role-name>/<session-name>`, and `<stream>` is the `destinationArn` of the request. Only when the stream itself is not usable (absent/not ACTIVE) is the message the stream-state sentence `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.`

Emulator: both outcomes answer the SAME sentence. `crate::state::subscription_delivery::undeliverable_under_role_message` decides the role case correctly (role allows only kinesis:DescribeStream -> NotStated, stream carries no resource policy -> refused) but then returns `not_active_sentence(destination_type)`, whose body is `format!("Could not deliver test message to specified {label} stream. Check if the given {label} stream is in ACTIVE state.")` — no principal, no action, no resource. The file's own doc comment states this deliberately ("One wording for the class, so the refusal a put answers is the same however the test delivery came to be undeliverable"). The grounding check retries the put while it sees that stream-state wording — it is the wording AWS uses for a stream that is not ready yet, which legitimately needs a retry — and so never reaches an answer inside its budget; the check ends `Check timed out after 60.0s` rather than reporting a message mismatch.

Why: a client wiring a log pipeline cannot tell a destination that is still coming up (retry) from a delivery role that is missing `kinesis:PutRecord` (fix the policy). Both answers say "check if the stream is ACTIVE", so automation retries a configuration that can never succeed, and operators go looking at the stream instead of at the role. The principal and action in AWS's message are the only thing that names what to grant.

Fix: the PutSubscriptionFilter validation path in the CloudWatch Logs crate — `undeliverable_under_role_message` must build the refusal from the authorization answer it already has (the delivery role's session ARN, the destination service's write action, the destination ARN) and keep `not_active_sentence` for the stream-state case only; the same split applies to the unassumable-role path that shares the sentence.

Related but not covering this: open issue 20261127T155721Z-iam-kinesis-logs-logs-4-net-new-causes-putdestination-and-putsubscriptionfilter.md reports PutDestination/PutSubscriptionFilter accepting mis-scoped roles under service `iam__kinesis__logs`; here the refusal DOES happen and only its message diverges, and that issue does not carry this check's replay key.

Traces: iam__kinesis__lambda__logs.function-log-filter-to-stream-rejected-until-role-may-put-records. Code read while diagnosing: services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/ops/put_subscription_filter.rs lines 328-352 and 575-583; services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/state/subscription_delivery.rs lines 568-613 (decision) and 750-763 (`not_active_sentence`).

## Evidence
Failing check: [mismatch] iam__kinesis__lambda__logs.function-log-filter-to-stream-rejected-until-role-may-put-records — reported detail: "Error: Check timed out after 60.0s".

Expected (the check's graded refusal, AWS wording): code `InvalidParameterException`, message `Could not deliver test message to specified Kinesis stream. User: <principal> is not authorized to perform: kinesis:PutRecord on resource: <stream> because no identity-based policy allows the kinesis:PutRecord action`, with `<principal>` matching `arn:aws:sts::<account>:assumed-role/<delivery-role>/<session>` and `<stream>` equal to the stream ARN passed as `destinationArn`; and `DescribeSubscriptionFilters` on the group returning `[]` because the refused filter is not stored.

Actual (emulator): the only refusal wording it can produce for this case is the class sentence `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` — `undeliverable_under_role_message` returns `not_active_sentence(destination_type)` for the denied/NotStated decision, so no principal, action or resource appears. The check treats that sentence as the retryable "role not yet propagated" wording (it is AWS's wording for an unready stream), backs off through its ten attempts and exhausts the 60 s budget instead of grading the refusal.

## Steps to Reproduce
1. Create a Kinesis data stream (1 shard, PROVISIONED) and wait for it to exist.
2. Create an IAM role trusted by logs.amazonaws.com whose only inline statement allows `kinesis:DescribeStream` on that stream ARN — i.e. no `kinesis:PutRecord`.
3. Create log group `/aws/lambda/<fn>` (any log group works).
4. Call `logs:PutSubscriptionFilter` with logGroupName=<group>, filterName="reports", filterPattern='"REPORT RequestId"', destinationArn=<stream ARN>, roleArn=<role ARN>.
5. Observe the refusal: code is `InvalidParameterException` (correct) but the message is `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` instead of the `User: arn:aws:sts::<account>:assumed-role/<role>/<session> is not authorized to perform: kinesis:PutRecord on resource: <stream ARN> because no identity-based policy allows the kinesis:PutRecord action` continuation.
6. Add `kinesis:PutRecord` on the stream to the role and repeat step 4 — the put then succeeds, confirming the role was the cause the message never named.
