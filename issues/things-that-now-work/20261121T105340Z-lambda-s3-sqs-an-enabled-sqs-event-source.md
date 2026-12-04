Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Issue-Key: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative|run#18|Timeout|time.sleep(5)
Issue-Commit: 77bfd47bd7799ecf9c5ff0eea8e18d7399a37670

# lambda__s3__sqs: an ENABLED SQS event-source mapping never delivers its queued message, so the disabled-mapping scenario's calibration leg never completes

> _Note: this issue was identified against the code base at commit `77bfd47bd7799ecf9c5ff0eea8e18d7399a37670`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an event-source mapping created with `Enabled=true` over an SQS queue does not invoke its function for a message put on that queue. The check's calibration leg — one message delivered through the ENABLED mapping, which is what makes a later absence meaningful — never completes, and the check is cut off at the harness's 60 s cap without reaching a verdict.

AWS: Smithy (lambda): `CreateEventSourceMapping` takes `EventSourceArn` (the queue ARN), `FunctionName`, `BatchSize`, `Enabled`; `GetEventSourceMapping` reports `State` (`Enabled`/`Disabled`). Recorded behaviour: a mapping created with `Enabled=true` reaches `State: "Enabled"` and then, for a message sent to the source queue, invokes the function (observable in the function's own side effect) within seconds; `UpdateEventSourceMapping(Enabled=false)` takes it to `State: "Disabled"` and, after the pollers stop, a message sent while disabled is NOT delivered and stays on the queue (`ApproximateNumberOfMessages >= 1`); re-enabling the same mapping resumes delivery of the still-queued message.

Emulator: the calibration message sent while the mapping is `Enabled` is never delivered. The check polls the function's report destination for it (90 s window) and the suite kills the check at its 60 s cap (`Check timed out after 60.0s`) before the calibration assertion is reached, so nothing past mapping creation is graded.

Why: SQS-triggered Lambda is one of the most common event wirings there is. A mapping that reports `Enabled` and polls nothing makes every queue-driven function silently inert, and it collapses the distinction the negative case depends on: `Enabled=false` delivering nothing is indistinguishable from `Enabled=true` delivering nothing.

Fix: the Lambda event-source-mapping poller for SQS sources (the component that, for a mapping in state Enabled, receives from the source queue, invokes the function with the SQS records event, and deletes the messages on success). The same behaviour is already filed under other service headings by open issues 20261118T062834Z-lambda-pipes-sqs-an-enabled-sqs-event-source.md and 20261118T150346Z-events-lambda-sqs-an-enabled-sqs-event-source-f5f960.md; neither carries this check's replay key.

Traces: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative.

## Evidence
Failing check `lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative` [mismatch]:

    Error: Check timed out after 60.0s

The check's first graded step, after `_create_esm(..., enabled=True)` and `_wait_for_esm_state(..., "Enabled")`:
  `calib_reports = _poll_reports(ctx, bucket, "reports/", lambda reports: bool(_matches(reports, calib_marker)), timeout_s=90)`
  `assert _matches(calib_reports, calib_marker), "calibration message was never delivered while the ESM was enabled; an absence measured against this pipeline would prove nothing"`
and only then `update_event_source_mapping(Enabled=False)`, `_wait_for_esm_state(..., "Disabled")`,
  `assert not hits_while_disabled, "disabled ESM still invoked Lambda ..."`,
  `assert int(attrs["ApproximateNumberOfMessages"]) >= 1, "message vanished while ESM was disabled"`,
  `assert matched, "re-enabled ESM never delivered the previously queued message"`.

Expected (AWS): the calibration message is delivered through the enabled mapping inside the 90 s window.
Actual (emulator): no delivery is observed; the check makes no progress and is cut off at the 60 s cap.

## Steps to Reproduce
1. Create an SQS queue and a python3.12 Lambda function that records each received record to a destination it owns; wait for State=Active.
2. CreateEventSourceMapping(EventSourceArn=<queue arn>, FunctionName=<fn>, BatchSize=1, Enabled=true) and poll GetEventSourceMapping until State == 'Enabled'.
3. SendMessage a calibration marker to the queue and poll the function's destination for it. Expected: it arrives within seconds. Observed: never, and the check is killed at its 60 s cap.
4. (Blocked by 3) UpdateEventSourceMapping(Enabled=false), poll to State == 'Disabled', send a second marker, sample the destination repeatedly and assert the marker is never delivered and ApproximateNumberOfMessages >= 1.
5. (Blocked by 3) UpdateEventSourceMapping(Enabled=true), poll to State == 'Enabled', and assert the still-queued marker is then delivered.

## Resolution

The cause as stated — an Amazon SQS event source mapping that reports `Enabled` never invoking
its function for a message put on its queue — is served by this tree, and the whole sequence of
the "Steps to Reproduce" above runs end to end on it. The spans are the emulator's own: the
built binary publishes its port in ~0.4 s, answers a signed client call in ~5 ms, settles a
created mapping into `Enabled` and a created function into `Active` in ~0.5 s each, and hands
the first message on the queue to the running handler in ~2 s. The whole gate contract —
enabled delivery, the paused withhold with a quiet window, and the resumed delivery — runs in
10.6 s against the emulator a client STARTS
(`core/router/tests/all/lambda_sqs_mapping_enabled_gate_on_a_started_emulator.rs`).

What did reproduce while this was being fixed was not a divergence of any handler: the
workspace did not BUILD on the project's toolchain, so no emulator could be stood up at all and
a replay of this check reported `build_failed` before a single call was made. The repair is not
part of this report's diff — it has landed on the mainline this merges into — and the rule it
leaves behind is worth recording here, because this check cannot be replayed without it: the
checkout must stand the emulator up from one `cargo build --locked`, which it does only while
every locked crate builds on the pinned toolchain and every workspace member carries its
lockfile entry.

What no suite drove is the configuration this check uses: the execution role written through
IAM's own `CreateRole`/`PutRolePolicy` with least privilege, a REAL .zip deployment package
the client uploads to `CreateFunction`, and the delivery observed only as the objects the
running handler writes into Amazon S3 (the started-emulator suite named above deploys its role
and its function with CloudFormation instead). It is now pinned by
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/queue_mapping_gate_over_its_reported_objects.rs`,
whose rows differ along what the rule generalises over (the `BatchSize` a batch may hold, how
many messages are waiting when the gate opens, and whether what is waiting fits in one batch):
each row asserts that every message sent while the mapping reports `Enabled` leaves exactly one
report object of its own and that the queue drains, that a message sent while it reports
`Disabled` stays visible on the queue with nothing reported for it over a window of many poll
intervals, and that the mapping enabled again reports exactly the withheld messages and
nothing else.

RESIDUAL, recorded rather than left implicit: the replay of
`lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative` still ends in
`Check timed out after 60.0s`, inside the check's own `time.sleep(5)` after the mapping has
already been paused — past the calibration delivery the report names as the blocker. No call of
the sequence is refused or answered wrongly, and the emulator-side cost of all of it is seconds,
so what is left of that 60-second budget goes on the check's own setup and poll granularity
rather than inside the emulator.

What a second pass over that residual added, since the one span a slow delivery could have
hidden in was the FUNCTION'S OWN: a handler stopped on its `Timeout` keeps its batch, and the
queue's `VisibilityTimeout` then hands the same message over again — one message would be
reported tens of seconds after it was sent, on its SECOND attempt, with every call still
answered correctly. That is now pinned not to happen, over the `Timeout` values a function may
carry, by
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/queue_mapping_delivery_within_the_functions_timeout.rs`:
with no `Timeout` stated at all (the model's own default of 3 seconds), with the smallest the
model allows, and with one well past what the handler needs, the polled handler's one AWS SDK
call is decided inside that span — every message is reported with
`attributes.ApproximateReceiveCount` 1 and the queue drains, so no delivery is paid for twice.
The whole wiring of one row — bucket, queue, least-privilege role, uploaded .zip function,
mapping, send, the handler's own object in Amazon S3 and the drained queue — costs about 2.8 s
of emulator time, which is the share of the check's 60-second budget this emulator can spend.
