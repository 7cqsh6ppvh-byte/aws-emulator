Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter
Issue-Key: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter|run#33|Timeout|time.sleep(3.0)
Issue-Commit: 98207fefd2e845745863a495f6d0ac9b0d30896b

# iam__kinesis__logs: the INFREQUENT_ACCESS subscription-filter contract reaches no verdict — the whole per-check budget is spent on the STANDARD control's Kinesis delivery

> _Note: this issue was identified against the code base at commit `98207fefd2e845745863a495f6d0ac9b0d30896b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutSubscriptionFilter

## Description
Cause 1 of 1: CloudWatch Logs' Standard-log-class gate on PutSubscriptionFilter is never exercised, because the emulator does not complete the STANDARD control arm (filter accepted, then the event delivered to the Kinesis destination) inside a client-sized budget. Failing check: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter.

AWS: Subscription filters are a Standard-log-class-only feature. PutSubscriptionFilter naming a log group created with logGroupClass=INFREQUENT_ACCESS is refused with HTTP 400, error code ValidationException and the message "This operation is only supported on the Standard log class." — that sentence is entirely fixed text, with no part taken from the request — and the refused call must leave no filter behind, so nothing from that group is ever delivered to the destination. The identical filter on a STANDARD log group is accepted, and events put into that group arrive at the Kinesis stream as gzip-compressed records whose payload has messageType=DATA_MESSAGE, logGroup = the group name and one logEvents entry per event with the message as written. Smithy (logs-20140328, PutSubscriptionFilter): input logGroupName (required, length 1-512, pattern ^[\.\-_/#A-Za-z0-9]+$), filterName (required, pattern ^[^:*]*$), filterPattern (required), destinationArn (required), roleArn; modeled errors InvalidOperationException, InvalidParameterException, LimitExceededException, OperationAbortedException, ResourceNotFoundException, ServiceUnavailableException. The model carries no log-class error for this operation, so the log-class refusal above is recorded behavior only.

Emulator: the replay reaches no verdict at all — the check ends with "Check timed out after 60.0s" and no assertion result. After creating the Kinesis stream, the delivery role and the two log groups, the first blocking observation is the positive control: PutSubscriptionFilter accepted on the STANDARD group (retried for up to 90s through IAM propagation), then a poll of GetRecords for up to 120s for the DATA_MESSAGE carrying the written marker. The emulator does not get the check past that control inside the whole budget, so neither the INFREQUENT_ACCESS refusal (code, message) nor the "refused filter delivers nothing" absence is ever observed. Hypothesis: the logs→Kinesis subscription delivery path does not place a DATA_MESSAGE on the stream (or places it only after a window no client-sized budget absorbs), which is what the control measures.

Why: a client that stores operational logs in the INFREQUENT_ACCESS class relies on PutSubscriptionFilter being refused with ValidationException and that exact sentence to decide it must move the group to the Standard class; and it relies on a filter on a Standard group actually streaming events to Kinesis. Against this emulator the first is unverifiable and the second does not land in time, so log-streaming pipelines built on the emulator neither fail fast nor deliver.

Fix: the logs PutSubscriptionFilter handler's validation (the log-class gate that must refuse an INFREQUENT_ACCESS group before any filter is stored) and the subscription-delivery pump that pushes ingested events to a Kinesis destination, plus whatever makes the accept path slow to settle. Related open issues do NOT cover this: 20261127T155721Z-kinesis-logs-logs-3-net-new-causes-putsubscriptionfilter-and-putdestination.md and 20261129T174326Z-iam-kinesis-lambda-logs-logs-the-putsubscriptionfilter-refusal-for-a-delivery-role.md are about the role-authorization refusal wording and extracted fields, not about the log-class gate or this check reaching no verdict.

Traces: iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter (mismatch, timed out after 60.0s).

## Evidence
Expected: PutSubscriptionFilter on a STANDARD log group is accepted and the event reaches the Kinesis stream as a gzip DATA_MESSAGE with logGroup = that group; PutSubscriptionFilter on a group created with logGroupClass=INFREQUENT_ACCESS is refused HTTP 400 ValidationException "This operation is only supported on the Standard log class." and that group then delivers nothing to the stream.
Actual: the check produces no verdict — suite reports "[mismatch] iam__kinesis__logs.infrequent-access-log-group-refuses-a-subscription-filter / Error: Check timed out after 60.0s". The budget is consumed before the STANDARD control's delivery poll (up to 120s on GetRecords) can succeed, so the INFREQUENT_ACCESS refusal is never issued or inspected.

## Steps to Reproduce
1. kinesis CreateStream (1 shard), wait ACTIVE; iam CreateRole trusting logs.amazonaws.com with kinesis:PutRecord on the stream.
2. logs CreateLogGroup (default STANDARD class); PutSubscriptionFilter(logGroupName=<std>, filterName="f", filterPattern="", destinationArn=<streamArn>, roleArn=<role>).
3. PutLogEvents one event into the standard group, then poll kinesis GetRecords from TRIM_HORIZON for a gzip DATA_MESSAGE whose logGroup is <std> and whose logEvents[].message is the written marker — observe it never arrives inside the per-check budget.
4. logs CreateLogGroup(logGroupClass="INFREQUENT_ACCESS") and PutSubscriptionFilter with the same arguments: expect HTTP 400 ValidationException "This operation is only supported on the Standard log class."; then PutLogEvents into that group and confirm nothing is delivered to the stream.
