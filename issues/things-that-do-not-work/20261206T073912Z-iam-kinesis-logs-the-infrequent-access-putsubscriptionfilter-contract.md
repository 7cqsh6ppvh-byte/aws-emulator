Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter
Issue-Key: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter|run#33|Timeout|time.sleep(3.0)
Issue-Commit: 80362eb9e19438fac062aefb677810824d3a08c7

# iam__kinesis__logs: the INFREQUENT_ACCESS PutSubscriptionFilter contract still reaches no verdict — the STANDARD control's Kinesis delivery does not complete inside the check budget (1 cause)

> _Note: this issue was identified against the code base at commit `80362eb9e19438fac062aefb677810824d3a08c7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSubscriptionFilter

## Description
ONE root cause, grounded in 1 failing check. This replay key was previously filed and closed as 20261201T135845Z-iam-kinesis-logs-the-infrequent-access-subscription-filter.md (status fixed) and as 20261127T155721Z-iam-kinesis-logs-logs-4-net-new-causes-putdestination-and-putsubscriptionfilter.md (status fixed); a resolved issue does not cover a failure, and the suite marks this check neither OWNED nor ALREADY FILED, so it is filed again here. No open issue carries this replay key.

Cause 1 of 1: the log-class gate on PutSubscriptionFilter is still never exercised, because the emulator does not carry the check's STANDARD positive control (filter accepted, then the ingested event delivered to the Kinesis destination) to completion inside the per-check budget; the check is killed with no assertion graded. Failing check for this cause: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter.

AWS: Smithy (logs-20140328, PutSubscriptionFilter) input logGroupName (required), filterName (required), filterPattern (required), destinationArn (required), roleArn; modelled errors InvalidParameterException, InvalidOperationException, LimitExceededException, OperationAbortedException, ResourceNotFoundException, ServiceUnavailableException — the model carries no log-class error for this operation, so the log-class rule below is recorded behavior only. Recorded behavior: subscription filters are a Standard-log-class-only feature. PutSubscriptionFilter naming a log group created with logGroupClass=INFREQUENT_ACCESS is refused HTTP 400 with Error.Code ValidationException and the message "This operation is only supported on the Standard log class." — that sentence is entirely fixed text, no part of it comes from the request — and the refused call stores no filter, so nothing from that group ever reaches the destination. The identical filter on a STANDARD log group is accepted, and events put into that group arrive on the Kinesis stream as gzip-compressed records whose payload has messageType=DATA_MESSAGE, logGroup equal to the group name, and one logEvents entry per event carrying the message as written.

Emulator: the replay reaches no verdict at all — verdict [mismatch] with the single detail "Error: Check timed out after 60.0s" and no assertion result. After CreateStream/ACTIVE, the delivery role and the two log groups, the check's first blocking observation is the positive control: PutSubscriptionFilter accepted on the STANDARD group (retried up to 90 s through IAM propagation), then GetRecords polled up to 120 s for the DATA_MESSAGE carrying the written marker. The budget is spent before that control completes, so neither the INFREQUENT_ACCESS refusal (status, code, message) nor the "a refused filter delivers nothing" absence is ever observed. Hypothesis (neither the model nor the recording states it, and the replay output does not narrow it): the logs-to-Kinesis subscription delivery pump does not place a DATA_MESSAGE on the stream, or places it only after a window no client-sized budget absorbs — that pump is exactly what the control measures. Note for the fixer: the check's own closing step holds a quiescence window of max(3x the measured control latency, 60 s), so this id can only be graded when the control arm settles quickly and the harness cap is raised above the check's internal budgets.

Why: a client that stores logs in the INFREQUENT_ACCESS class relies on PutSubscriptionFilter being refused with ValidationException and that exact sentence to learn it must move the group to the Standard class, and relies on a filter on a Standard group actually streaming events to Kinesis. Against this emulator the first is unverifiable and the second does not land in time, so log-streaming pipelines built on it neither fail fast nor deliver.

Fix: the logs PutSubscriptionFilter handler's validation (the log-class gate, which must refuse an INFREQUENT_ACCESS log group with that status, code and sentence before any filter is stored) and the subscription-delivery path that pushes ingested events to a Kinesis destination, including whatever makes the accept path slow to settle.

Traces: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter ([mismatch], "Check timed out after 60.0s").

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator: 1206/1450 passed (83.2%), 205 mismatched, 39 errored, bootstrap_signal false. Service heading iam__kinesis__logs: 4/5 (80%), 1 failed.

  #### [mismatch] iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter
  Error: Check timed out after 60.0s

Expected (AWS): PutSubscriptionFilter on a STANDARD log group is accepted and a PutLogEvents event reaches the Kinesis stream as a gzip DATA_MESSAGE whose logGroup is that group and whose logEvents[].message is the written marker; PutSubscriptionFilter on a group created with logGroupClass=INFREQUENT_ACCESS is refused HTTP 400 ValidationException "This operation is only supported on the Standard log class." and that group then delivers nothing to the stream.
Actual (emulator): no verdict. The check is killed inside a poll loop; the STANDARD control (PutSubscriptionFilter accept retried up to 90 s, then GetRecords polled up to 120 s for the DATA_MESSAGE) does not complete, so the INFREQUENT_ACCESS refusal is never issued or inspected. Log group names, role names, stream names and markers are per-run values and are not the requirement.

Smithy consulted: logs-20140328 PutSubscriptionFilter input members (logGroupName/filterName/filterPattern/destinationArn/roleArn) and its modelled error set, which contains no log-class error — the ValidationException sentence above is recorded behavior only.

## Steps to Reproduce
1. Boot the emulator and replay simparity-behavioral-aws-v1 with a cap above this check's internal budgets (> ~400 s) so it can reach a real verdict instead of the harness cap.
2. kinesis CreateStream (1 shard), wait ACTIVE; iam CreateRole trusting logs.amazonaws.com with kinesis:PutRecord on the stream ARN.
3. logs CreateLogGroup (default STANDARD class), then PutSubscriptionFilter(logGroupName=<std>, filterName="f", filterPattern="", destinationArn=<streamArn>, roleArn=<role>) — expect it accepted.
4. PutLogEvents one event into the standard group, then poll kinesis GetRecords from TRIM_HORIZON for a gzip DATA_MESSAGE whose logGroup is <std> and whose logEvents[].message is the written marker. Observe whether it arrives at all, and how long it takes.
5. logs CreateLogGroup(logGroupClass="INFREQUENT_ACCESS") and PutSubscriptionFilter with the same arguments: expect HTTP 400 ValidationException "This operation is only supported on the Standard log class."; then PutLogEvents into that group and confirm nothing is ever delivered to the stream.
6. Re-replay the id in trace_ids to confirm the fix.
