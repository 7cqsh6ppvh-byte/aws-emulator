Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis__logs.kinesis-subscription-filter-rejected-until-role-may-put-records
Issue-Key: kinesis__logs.kinesis-subscription-filter-rejected-until-role-may-put-records|run#22|AssertionError|assert got == expected, f"a filter whose role may not put records answered {got!r}, expected {expected!r}"
Issue-Commit: 8a07424897204632e0325a5e3b4e62e4e7adfd00

# logs PutSubscriptionFilter answers the kinesis:PutRecord authorization sentence for a just-created delivery role, where AWS answers the stream-state sentence

> _Note: this issue was identified against the code base at commit `8a07424897204632e0325a5e3b4e62e4e7adfd00`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSubscriptionFilter

## Description
One root cause (Cause 1 of 1), grounded in a failing check the replay report binds to no open issue and does not mark ALREADY FILED.

Cause 1 of 1: `logs:PutSubscriptionFilter` refuses a filter to a Kinesis destination whose freshly created delivery role carries no `kinesis:PutRecord` grant with the destination service's AUTHORIZATION sentence, where the recording has AWS answer the stream-state sentence. Failing check: kinesis__logs.kinesis-subscription-filter-rejected-until-role-may-put-records.

AWS: PutSubscriptionFilter validates the wiring before storing anything, by assuming `roleArn` and test-delivering a record to `destinationArn`, and refuses the undeliverable case with HTTP 400 `InvalidParameterException` (Smithy, service-com-amazonaws-cloudwatchlogs-logs-20140328: PutSubscriptionFilter input logGroupName/filterName/filterPattern/destinationArn required and `roleArn` optional; modelled errors include InvalidParameterException, errorKind client, httpError 400 defaulted). The exact refusal text is recorded behavior only. For this scenario — a delivery role created moments earlier, trusted by logs.amazonaws.com, holding NO policy that allows the destination's write action, against an existing single-shard PROVISIONED stream — the recorded message is the whole sentence pair, all of it FIXED text with no variable part at all: `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` The status (400), the code (`InvalidParameterException`) and the fact that nothing is stored (DescribeSubscriptionFilters on the group answers an empty list) are also requirements, and the emulator already meets those three. This wording is also what a client must be able to retry on: the same check grants `kinesis:PutRecord` on the stream and re-puts up to ten times, treating this sentence as the not-yet-usable answer, and the put is then accepted and delivers.

Emulator: the same request is refused 400 `InvalidParameterException` (correct) but the message is the authorization continuation instead — fixed text `Could not deliver test message to specified Kinesis stream. User: ` + the delivery role's assumed-role session ARN + ` is not authorized to perform: kinesis:PutRecord on resource: ` + the request's `destinationArn` + ` because no identity-based policy allows the kinesis:PutRecord action`. The account id, role name, session name and stream name in the replayed message are per-run values that merely fill that template and are not themselves the defect; the defect is that the authorization sentence is served at all for this class, in place of the stream-state sentence. Note the direction: the emulator is now wrong the OTHER way round from fixed issue 20261129T174326Z-iam-kinesis-lambda-logs-logs-the-putsubscriptionfilter-refusal-for-a-delivery-role.md and open issue 20261129T191834Z-cloudwatch-ecr-ecs-logs-logs-putsubscriptionfilter-s-refusal-for-a-delivery-role.md, which reported the stream-state sentence being served where the authorization sentence was recorded. Neither of those issues covers this check (the report binds this check to no issue and does not mark it filed), and neither can be satisfied by the same blanket sentence that satisfies this one: the suite records BOTH wordings for a role that cannot PutRecord, so the destination probe has to discriminate the two cases rather than swap one class-wide sentence for another. What the recordings differ in, and so the discriminator a fix must find, is the delivery role's state at probe time — here a brand-new role with no policy at all, where AWS reports the delivery as simply not having gone through, versus a role whose policy is in force and demonstrably denies the write action, where AWS passes the destination service's authorization answer through.

Why: a client wiring a log pipeline branches on this message. The stream-state sentence is the retryable answer — grant the permission (or wait for the destination) and re-put — and automation written against AWS loops on exactly that text, as this check does. Getting the authorization continuation instead makes that loop fall through on its very first attempt and report a permanent policy error for a configuration that AWS says to retry, so a pipeline that would have come up never does.

Fix: the PutSubscriptionFilter destination-probe/refusal path of the CloudWatch Logs crate — the decision that chooses between the stream-state sentence and the authorization continuation. It must serve the stream-state sentence for the not-yet-deliverable case this check records (no usable grant in force on a just-created delivery role) and reserve the authorization continuation for the case the two sibling issues record, instead of answering one sentence for the whole undeliverable class in either direction. The code, the 400 status and not storing the filter are already right and must stay.

Traces: kinesis__logs.kinesis-subscription-filter-rejected-until-role-may-put-records.

## Evidence
Failing check: [mismatch] kinesis__logs.kinesis-subscription-filter-rejected-until-role-may-put-records

Reported detail:
AssertionError: a filter whose role may not put records answered ('InvalidParameterException', 'Could not deliver test message to specified Kinesis stream. User: arn:aws:sts::000000000000:assumed-role/sim2real-xsvc-sfk-3d70e6c10960/CloudWatchLogsSubscriptionDelivery is not authorized to perform: kinesis:PutRecord on resource: arn:aws:kinesis:us-west-2:000000000000:stream/sim2real-xsvc-sfk-8dbfc50518b5 because no identity-based policy allows the kinesis:PutRecord action'), expected ('InvalidParameterException', 'Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.')

Expected (AWS, recorded): HTTP 400, code `InvalidParameterException`, message exactly the fixed text `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.` — this message has no variable part. DescribeSubscriptionFilters on the log group then answers an empty list.

Actual (emulator): HTTP 400, code `InvalidParameterException` (correct), filter correctly not stored, but message = `Could not deliver test message to specified Kinesis stream. User: <assumed-role session ARN of the delivery role> is not authorized to perform: kinesis:PutRecord on resource: <the request's destinationArn> because no identity-based policy allows the kinesis:PutRecord action`.

Fixed text vs per-run values in the actual message: the fixed text is `Could not deliver test message to specified Kinesis stream. User: `, ` is not authorized to perform: kinesis:PutRecord on resource: `, ` because no identity-based policy allows the kinesis:PutRecord action`. The account id `000000000000`, role name `sim2real-xsvc-sfk-3d70e6c10960`, session name `CloudWatchLogsSubscriptionDelivery`, region and stream name `sim2real-xsvc-sfk-8dbfc50518b5` are values from the request and from state that only fill that template — none of them is the divergence.

## Steps to Reproduce
1. Create a Kinesis data stream (ShardCount=1, StreamModeDetails.StreamMode=PROVISIONED) and wait for it to exist; read its StreamARN from DescribeStreamSummary.
2. Create an IAM role whose trust policy allows sts:AssumeRole to Principal Service logs.amazonaws.com, and attach/inline NO permission policy at all.
3. Create a log group and a log stream in it.
4. Call logs:PutSubscriptionFilter with logGroupName=<group>, filterName=<name>, filterPattern="", destinationArn=<stream ARN>, roleArn=<the role from step 2>.
5. Observe the refusal: status 400 and code InvalidParameterException are correct, but the message is the `User: ... is not authorized to perform: kinesis:PutRecord on resource: ... because no identity-based policy allows the kinesis:PutRecord action` continuation instead of the recorded `Could not deliver test message to specified Kinesis stream. Check if the given Kinesis stream is in ACTIVE state.`
6. Confirm the filter was not stored: DescribeSubscriptionFilters on the group answers an empty list (the emulator already does this correctly).
7. Add an inline policy to the role allowing kinesis:PutRecord on that stream ARN and repeat step 4, retrying while the refusal is InvalidParameterException — the put is then accepted, which is the sequence the recorded stream-state wording is the retryable answer for.
8. Re-replay kinesis__logs.kinesis-subscription-filter-rejected-until-role-may-put-records.
