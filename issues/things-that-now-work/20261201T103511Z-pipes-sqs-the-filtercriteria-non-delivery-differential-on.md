Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pipes__sqs.pipe-filter-criteria-non-matching-not-delivered
Issue-Key: pipes__sqs.pipe-filter-criteria-non-matching-not-delivered|_collect#31|Timeout|resp = sqs.receive_message(
Issue-Commit: 3b6d675e832baaaba666ab8dedc554583bd7d8fc

# pipes__sqs: the FilterCriteria non-delivery differential on an SQS→SQS pipe reaches no verdict — the check is killed at its 60 s cap with neither the matching envelope nor the drained source observed

> _Note: this issue was identified against the code base at commit `3b6d675e832baaaba666ab8dedc554583bd7d8fc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePipe

## Description
ONE root cause, grounded in the only failing check under the `pipes__sqs` heading (14/15 passed). The replay marks it neither ALREADY FILED nor OWNED by an open issue.

=== Cause 1 of 1: a RUNNING SQS→SQS pipe carrying FilterCriteria produces no observable outcome inside a client-sized budget — the matching record's envelope is never seen on the target and the source queue is never observed drained, so the filter's positive/negative differential is never judged ===

AWS: a pipe created with Source=<src queue ARN>, Target=<dst queue ARN> and SourceParameters={FilterCriteria:{Filters:[{Pattern:"{\"body\":{\"kind\":[\"wanted\"]}}"}]}, SqsQueueParameters:{BatchSize:10}} reaches CurrentState RUNNING and then, with no client action, polls the source queue and decides every record against its patterns. Smithy (com-amazonaws-pipes-pipes): `FilterCriteria` is documented as "The collection of event patterns used to filter events", `FilterCriteria$Filters` is a list `@length(min:0,max:5)` of `Filter`, and `Filter$Pattern` is an `EventPattern` `@length(0,4096)`, `@sensitive`, documented as "Filter events using an event pattern" referring to EventBridge Events and Event Patterns; `PipeSourceSqsQueueParameters$BatchSize` is "The maximum number of records to include in each batch" `@range(1,10000)`. The model states nothing about latency or about the envelope's shape, so for those the requirement is recorded behavior only, and what the recording shows is: (a) the record whose body matches the pattern is delivered to the target queue as the SQS RECORD ENVELOPE — a JSON object whose key set is exactly {attributes, awsRegion, body, eventSource, eventSourceARN, md5OfBody, md5OfMessageAttributes, messageAttributes, messageId, receiptHandle}, with `body` the source body VERBATIM as a string, `messageId` and `md5OfBody`/`md5OfMessageAttributes` equal to what the source SendMessage returned, `eventSource` "aws:sqs", `eventSourceARN` the SOURCE queue's ARN (not the target's), `awsRegion` the request region, `messageAttributes` lowercase-keyed (dataType/stringValue) carrying the source message's attributes, `attributes` exactly the four SQS system attributes {ApproximateFirstReceiveTimestamp, ApproximateReceiveCount, SenderId, SentTimestamp} with ApproximateReceiveCount the STRING "1", and no MessageAttributes of the target message's own; (b) the record whose body does NOT match never reaches the target under any shape or messageId; and (c) the filtered-out record is nevertheless CONSUMED from the source — the source queue drains to ApproximateNumberOfMessages "0" and ApproximateNumberOfMessagesNotVisible "0". Each of those states becomes observable well inside a client-sized budget.

Emulator: none of the three states is reached. The replay ends with `Check timed out after 60.0s`: the IAM role, both queues and the pipe are created and accepted, and the check is then cut off while waiting — the target queue is never observed holding the matching record's envelope, the bounded negative window over the target never completes, and the source queue is never observed drained. Consequently neither the positive half (the envelope's identity and content) nor the negative half (the non-matching record's suppression and its consumption from the source) is ever judged. The harness's 60 s cap is the only diagnosis the replay carries; which stage stalls is not distinguishable from the report. Hypothesis: the awaited states are not produced promptly for a pipe that carries FilterCriteria over an SQS source — either the pipe takes too long to reach RUNNING and begin its first poll, or the filter stage admits/consumes records only after a delay, so the first delivery and the source drain fall outside the budget. Sibling checks under the same heading that exercise SQS→SQS delivery without this filter differential do converge (14/15 pass), which places the suspicion on the bring-up + filter/consume seam rather than on SQS delivery itself.

Why: a client cannot rely on EventBridge Pipes FilterCriteria for an SQS source at all. It can neither confirm that a matching record arrives as the SQS record envelope with the SOURCE record's identity (messageId, md5OfBody, md5OfMessageAttributes, eventSourceARN) nor that a non-matching record is withheld from the target yet still consumed from the source. Automation that waits on the first filtered delivery, or that relies on the filtered-out record not piling up on the source queue, hangs instead of succeeding or failing fast.

Fix: whichever awaited component does not advance inside a client-sized budget in the pipes data plane — the poller's bring-up and first source read, and the filter stage that decides a polled SQS record against the pipe's patterns and then finishes the non-matching record with its source (the filter/admit and SQS-source poll/consume seam of the pipes data-plane module, reached from CreatePipe's start of the poller), together with the poller-side construction of the SQS record envelope that carries the source record's identity to the target.

Related already-filed work, none of which carries this check's replay key or this service token: 20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md (heading `pipes`) reports UpdatePipe's re-installed FilterCriteria never being applied by the live poller; 20261129T175725Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r3.md and 20261128T174652Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes-fc22db.md (heading `lambda__pipes__sqs`) report a CFN-deployed pipe with a Lambda target never delivering; 20261127T102144Z-pipes-sns-sqs-2-net-new-causes-a.md (heading `pipes__sns__sqs`) reports an SNS-target pipe publishing nothing. None of them is an SQS-source→SQS-target pipe whose FilterCriteria differential is the thing under test, so a fix to any of them closes neither this cause nor this check, though they plausibly share the poller seam.

Traces: pipes__sqs.pipe-filter-criteria-non-matching-not-delivered.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 175/189 passed (92.6%), 14 mismatched, 0 errored, 0 skipped, 0 unloadable, bootstrap_signal false. Per-service line `pipes__sqs 14/15 (93%) 1 failed`; this check is [mismatch], not ALREADY FILED and not OWNED.

[mismatch] pipes__sqs.pipe-filter-criteria-non-matching-not-delivered
  Error: Check timed out after 60.0s

The check stands up its fixture (two SQS queues — the source with VisibilityTimeout=60 — plus an IAM role trusted by pipes.amazonaws.com with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source and sqs:SendMessage on the target), creates the pipe with FilterCriteria Pattern {"body":{"kind":["wanted"]}} and SqsQueueParameters.BatchSize 10, waits for CurrentState RUNNING, then sends two messages to the source, each with a `probe` String message attribute:
  - bad : {"kind":"unwanted","marker":"suppressed"}  (must NOT reach the target)
  - good: {"kind":"wanted","marker":"control"}        (must reach the target)

EXPECTED (AWS): the target queue receives one message whose body is the SQS record envelope with key set exactly {attributes, awsRegion, body, eventSource, eventSourceARN, md5OfBody, md5OfMessageAttributes, messageAttributes, messageId, receiptHandle}; envelope.body is the good body verbatim as a string; envelope.messageId == SendMessage's MessageId for the good message; envelope.md5OfBody == its MD5OfMessageBody and envelope.md5OfMessageAttributes == its MD5OfMessageAttributes; envelope.eventSource == "aws:sqs"; envelope.eventSourceARN == the SOURCE queue ARN; envelope.awsRegion == the request region; envelope.messageAttributes.probe == {dataType:"String", stringValue:"attr-good"} (lowercase keys, not the SQS API's DataType/StringValue); envelope.attributes has exactly {ApproximateFirstReceiveTimestamp, ApproximateReceiveCount, SenderId, SentTimestamp} with ApproximateReceiveCount == "1"; the target message itself carries no MessageAttributes. The suppressed record's payload and its messageId never appear at the target over the bounded negative window. The source queue then reports ApproximateNumberOfMessages "0" and ApproximateNumberOfMessagesNotVisible "0", proving the filtered-out record was consumed rather than left behind.
ACTUAL (emulator): the replay is cut off at the 60 s cap having produced none of these observations — no envelope on the target to assert against, the negative window never completed, and the source queue never observed drained. Queue names, role names, message ids, MD5s and timestamps are per-run values; the requirement is that each awaited state becomes observable and then matches the shape above.

No Smithy error or shape is implicated on the control plane: CreateQueue/GetQueueAttributes/SendMessage, CreateRole/PutRolePolicy and CreatePipe/DescribePipe are all accepted. What is missing is the data-plane outcome of a RUNNING pipe that carries FilterCriteria over an SQS source.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1 and re-run the check id in trace_ids (report heading `pipes__sqs`).
2. Or directly, against the emulator:
   a. CreateQueue Qsrc with Attributes {VisibilityTimeout: "60"} and CreateQueue Qdst; read each QueueArn with GetQueueAttributes(AttributeNames=[QueueArn]).
   b. CreateRole with a trust policy allowing pipes.amazonaws.com sts:AssumeRole, and PutRolePolicy allowing sqs:ReceiveMessage/sqs:DeleteMessage/sqs:GetQueueAttributes on Qsrc's ARN and sqs:SendMessage on Qdst's ARN.
   c. CreatePipe(Name=<p>, RoleArn=<role>, Source=<Qsrc ARN>, Target=<Qdst ARN>, SourceParameters={FilterCriteria:{Filters:[{Pattern:"{\"body\":{\"kind\":[\"wanted\"]}}"}]},SqsQueueParameters:{BatchSize:10}}), then poll DescribePipe(Name=<p>) until CurrentState == RUNNING.
   d. SendMessage to Qsrc twice, each with MessageAttributes {probe:{DataType:"String",StringValue:...}}: body {"kind":"unwanted","marker":"suppressed"} and body {"kind":"wanted","marker":"control"}; keep both MessageId/MD5OfMessageBody/MD5OfMessageAttributes.
   e. Long-poll ReceiveMessage on Qdst (MaxNumberOfMessages=10, WaitTimeSeconds=5, MessageAttributeNames=[All]) expecting, promptly, exactly one message whose parsed body is the SQS record envelope described in Evidence. Observed: nothing arrives before the replay is killed at the 60 s cap.
3. Once a delivery exists, assert the differential: the envelope's key set, body verbatim, messageId/md5OfBody/md5OfMessageAttributes equal to the source SendMessage's values, eventSource "aws:sqs", eventSourceARN == Qsrc's ARN (never Qdst's), awsRegion, lowercase-keyed messageAttributes, the four system attributes with ApproximateReceiveCount "1", and no MessageAttributes on the target message; then drain Qdst over a bounded window and assert the suppressed body and the suppressed MessageId never appear; then poll GetQueueAttributes on Qsrc until ApproximateNumberOfMessages and ApproximateNumberOfMessagesNotVisible are both "0".

## Resolution note

One divergence from the recorded envelope was found and fixed: a record envelope reported each of
the polled message's message attributes with two members AWS does not put there —
`stringListValues` and `binaryListValues`, both empty — so the attribute read
`{"binaryListValues": [], "dataType": "String", "stringListValues": [], "stringValue": "attr-good"}`
where this report's recording has `{"dataType": "String", "stringValue": "attr-good"}`. A pipe now
reports an attribute with exactly the members that attribute carries: its `dataType` and the value
member its type names. `core/router/tests/all/pipes_record_attribute_members.rs` pins that over the
attribute forms a send can take, with the filter differential asserted around it.

The other three states this report waits for are produced, and promptly. Driven exactly as "Steps
to Reproduce" asks — source queue with `VisibilityTimeout` 60, a role trusting
`pipes.amazonaws.com` carrying receive/delete/get-attributes on the source and send on the target,
`CreatePipe` with that `FilterCriteria` and `SqsQueueParameters` `BatchSize` 10 and no
`DesiredState`, polled to `RUNNING`, then the suppressed body sent before the admitted one — the
admitted record reaches the target about a tenth of a second after its send as the ten-member
envelope (identity, digests, `eventSource`, the SOURCE queue's ARN, the Region, the four system
attributes with `ApproximateReceiveCount` `"1"`, no message attribute on the delivery itself), the
suppressed record reaches no target over the quiet window, and both are consumed, so the source
reports `ApproximateNumberOfMessages` and `ApproximateNumberOfMessagesNotVisible` at 0. That holds
in process (`services/service-com-amazonaws-pipes-pipes/tests/all/pipe_filtered_batch_envelope.rs`,
`core/router/tests/all/pipes_filtered_sqs_delivery.rs`) and on the emulator a client STARTS — the
built binary, request authentication on, SigV4 over TLS, every service mounted
(`core/router/tests/all/pipes_filtered_sqs_source_is_drained.rs`).

What is NOT green is this report's own replay key (`_collect#31|Timeout`): replaying the recorded
unit still ends in the harness's "Check timed out after 60.0s" inside the check's collect step, with
no call answering an error. The narrative above ("none of the three states is reached") is the
report's own hypothesis from that cap — it says so ("which stage stalls is not distinguishable from
the report") — and the runs above refute it. The sibling reports
`20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md` and
`20261201T210032Z-pipes-3-net-new-causes-the-tagresource-and.md` record the same cap for the same
check family, the first noting that such a check's own protocol carries unconditional idle-drain
windows sized from AWS's own latency; no emulator change shortens an unconditional idle window. A
later reader should not take the key as verified.
