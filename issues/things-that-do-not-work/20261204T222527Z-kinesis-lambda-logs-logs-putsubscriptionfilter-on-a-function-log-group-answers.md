Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis__lambda__logs.function-group-subscription-rejected-while-feed-role-lacks-put-record
Issue-Key: kinesis__lambda__logs.function-group-subscription-rejected-while-feed-role-lacks-put-record|run#21|AssertionError|assert (code, message) == ("InvalidParameterException", expected), (
Issue-Commit: 8a07424897204632e0325a5e3b4e62e4e7adfd00

# logs PutSubscriptionFilter on a function log group answers the kinesis:PutRecord authorization sentence for a just-created feed role, where AWS answers the stream-state sentence

> _Note: this issue was identified against the code base at commit `8a07424897204632e0325a5e3b4e62e4e7adfd00`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSubscriptionFilter

## Description
One root cause (Cause 1 of 1), grounded in a failing check the replay report binds to no open issue and does not mark ALREADY FILED.

Cause 1 of 1: `logs:PutSubscriptionFilter` on a Lambda function's `/aws/lambda/<fn>` log group refuses a filter whose freshly created feed role carries no `kinesis:PutRecord` grant with the destination service's AUTHORIZATION sentence, where the recording has AWS answer the stream-state sentence. Failing check: kinesis__lambda__logs.function-group-subscription-rejected-while-feed-role-lacks-put-record.

AWS: PutSubscriptionFilter probes the wiring before storing anything, by assuming `roleArn` and test-delivering a record to `destinationArn`, and refuses the undeliverable case with HTTP 400 `InvalidParameterException` (Smithy, service-com-amazonaws-cloudwatchlogs-logs-20140328: PutSubscriptionFilter input logGroupName/filterName/filterPattern/destinationArn required, `roleArn` optional; modelled errors include InvalidParameterException, errorKind client, httpError 400 defaulted). The exact refusal text is recorded behavior only. For this scenario — a feed role created moments earlier, trusted by logs.amazonaws.com under an `ArnLike aws:SourceArn arn:aws:logs:<region>:<account>:*` condition, holding NO policy that allows the destination's write action, against an existing single-shard stream — the recorded message is the whole sentence pair, entirely FIXED text with no variable part: `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` The status (400), the code (`InvalidParameterException`) and storing nothing (DescribeSubscriptionFilters on the group does not list the refused filterName) are requirements too, and the emulator already meets those three. The wording is the one a client retries on: the check then grants `kinesis:PutRecord` on the stream and re-puts while the refusal is InvalidParameterException, after which the filter is accepted, the function is invoked and its REPORT line is delivered to the shard.

Emulator: the same request is refused 400 `InvalidParameterException` (correct) but the message is the authorization continuation — fixed text `Could not deliver test message to specified Kinesis stream. User: ` + the feed role's assumed-role session ARN + ` is not authorized to perform: kinesis:PutRecord on resource: ` + the request's `destinationArn` + ` because no identity-based policy allows the kinesis:PutRecord action`. The account id, role name, session name and stream name in the replayed text are per-run values filling that template, not the defect; the defect is serving the authorization sentence for this class at all, in place of the stream-state sentence. Direction matters here: the emulator is now wrong the OTHER way round from fixed issue 20261129T174326Z-iam-kinesis-lambda-logs-logs-the-putsubscriptionfilter-refusal-for-a-delivery-role.md and open issue 20261129T191834Z-cloudwatch-ecr-ecs-logs-logs-putsubscriptionfilter-s-refusal-for-a-delivery-role.md, which reported the stream-state sentence where the authorization sentence was recorded. Neither covers this check (the report binds it to no issue), and no single class-wide sentence can satisfy both sets of recordings: the destination probe must discriminate. The difference across the recordings, and so the discriminator a fix must find, is the feed role's state at probe time — a brand-new role with no policy in force, where AWS reports only that the test delivery did not go through, versus a role whose policy is in force and demonstrably denies the write action, where AWS passes the destination service's authorization answer through.

Why: a client wiring a function's log group to a stream branches on this message. The stream-state sentence is the retryable answer — grant the permission or wait for the destination and re-put — and automation written against AWS loops on exactly that text, as this check does. Receiving the authorization continuation instead breaks that loop on the first attempt and reports a permanent policy fault for a configuration AWS says to retry, so the function's log pipeline is never brought up.

Fix: the PutSubscriptionFilter destination-probe/refusal path of the CloudWatch Logs crate — the decision between the stream-state sentence and the authorization continuation. Serve the stream-state sentence for the not-yet-deliverable case recorded here (no usable grant in force on a just-created feed role) and reserve the authorization continuation for the case the two sibling issues record, rather than answering one sentence for the entire undeliverable class in either direction. The 400 status, the error code and not storing the refused filter are already correct and must stay.

Traces: kinesis__lambda__logs.function-group-subscription-rejected-while-feed-role-lacks-put-record.

## Evidence
Failing check: [mismatch] kinesis__lambda__logs.function-group-subscription-rejected-while-feed-role-lacks-put-record

Reported detail:
AssertionError: the filter was refused with ('InvalidParameterException', 'Could not deliver test message to specified Kinesis stream. User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-kp-feed-c76f97e38d8d/CloudWatchLogsSubscriptionDelivery is not authorized to perform: kinesis:PutRecord on resource: arn:aws:kinesis:us-west-2:000000000000:stream/sim2real-xsvc-kp-1232ae14a836 because no identity-based policy allows the kinesis:PutRecord action')

Expected (AWS, recorded): HTTP 400, code `InvalidParameterException`, message exactly the fixed text `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` — no variable part. The refused filterName must then not appear in DescribeSubscriptionFilters for the log group.

Actual (emulator): HTTP 400, code `InvalidParameterException` (correct), refused filter correctly not attached, but message = `Could not deliver test message to specified Kinesis stream. User: <assumed-role session ARN of the feed role> is not authorized to perform: kinesis:PutRecord on resource: <the request's destinationArn> because no identity-based policy allows the kinesis:PutRecord action`.

Fixed text vs per-run values in the actual message: fixed text is `Could not deliver test message to specified Kinesis stream. User: `, ` is not authorized to perform: kinesis:PutRecord on resource: `, ` because no identity-based policy allows the kinesis:PutRecord action`. The account id `000000000000`, role name `sim2real-xsvc-kp-feed-c76f97e38d8d`, session name `CloudWatchLogsSubscriptionDelivery`, region and stream name `sim2real-xsvc-kp-1232ae14a836` are request/state values that only fill that template and are not the divergence.

## Steps to Reproduce
1. Create an IAM role (the feed role) whose trust policy allows sts:AssumeRole to Principal Service logs.amazonaws.com with Condition ArnLike aws:SourceArn = arn:aws:logs:<region>:<account>:*, and give it NO permission policy.
2. Create a Kinesis data stream (ShardCount=1), wait for it to exist, and read its StreamARN from DescribeStreamSummary.
3. Create the log group /aws/lambda/<fn> for a function name <fn>.
4. Call logs:PutSubscriptionFilter with logGroupName=/aws/lambda/<fn>, filterName=<name>, filterPattern="", destinationArn=<stream ARN>, roleArn=<the feed role from step 1>.
5. Observe the refusal: status 400 and code InvalidParameterException are correct, but the message is the `User: ... is not authorized to perform: kinesis:PutRecord on resource: ... because no identity-based policy allows the kinesis:PutRecord action` continuation instead of the recorded `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.`
6. Confirm DescribeSubscriptionFilters on the group does not list <name> (the emulator already does this correctly).
7. Put an inline policy on the feed role allowing kinesis:PutRecord on that stream ARN and repeat step 4, retrying while the refusal is InvalidParameterException — the filter is then accepted, and invoking the function delivers its REPORT line to the shard; that retry loop is what the recorded stream-state wording exists for.
8. Re-replay kinesis__lambda__logs.function-group-subscription-rejected-while-feed-role-lacks-put-record.
