Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation.describe-events-ordering cloudformation.events-chronological-ordering cloudformation.stack-rollback-events-golden-failed-and-cancelled
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation.describe-events-ordering|run#13|AssertionError|assert timestamps == sorted(timestamps, reverse=True), (
Issue-Key: cloudformation.events-chronological-ordering|run#30|AssertionError|assert op_timestamps == sorted(op_timestamps, reverse=True), "OperationEvents must be newest-first"
Issue-Key: cloudformation.stack-rollback-events-golden-failed-and-cancelled|run#12|AssertionError|assert [at[k] for k in order] == sorted(at[k] for k in order), (
Issue-Commit: ecea302e2dcb4f8c967a4c8a92679b83c292ff50

# cloudformation: 2 causes — DescribeEvents returns OperationEvents that are not newest-first, and a wait-condition rollback records the cancelled sibling's CREATE_FAILED before the failure that cancelled it

> _Note: this issue was identified against the code base at commit `ecea302e2dcb4f8c967a4c8a92679b83c292ff50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEvents

## Description
This issue carries TWO root causes, both in CloudFormation's event surface, grounded in 3 failing checks. A fixer must close both before submitting.

NOTE on prior work: the resolved issue 20261027T205424Z-cloudformation-describeevents-stub.md stood DescribeEvents up. Cause 1 below is NOT a refusal of that operation — DescribeEvents now answers HTTP 200 and returns OperationEvents — so this is not a reopening of that issue; it is a divergence in the ORDER of the page it serves.

---
Cause 1 of 2: DescribeEvents serves OperationEvents in an order that is not newest-first.
Failing checks: cloudformation.describe-events-ordering, cloudformation.events-chronological-ordering.

AWS: Smithy (services/service-com-amazonaws-cloudformation-cloudformation/smithy-model/com-amazonaws-cloudformation-cloudformation.json): DescribeEvents takes StackName / ChangeSetName / OperationId / Filters / NextToken and returns OperationEvents (a list) plus NextToken; it is @paginated with inputToken NextToken, outputToken NextToken, items OperationEvents. Its documentation states it "Returns CloudFormation events based on flexible query criteria. Groups events by operation ID" and lists progress, validation, provisioning and hook-invocation events; the model does not state a sort order, so the ordering requirement is recorded behavior only: the recordings show every DescribeEvents page returning OperationEvents in strictly non-increasing Timestamp order (newest first) — the same newest-first order DescribeStackEvents serves — so the concatenation of all pages read through NextToken is itself non-increasing in Timestamp, and the first element of the first page belongs to the most recent operation on the stack. The response is HTTP 200; no error code is involved.

Emulator: DescribeEvents answers HTTP 200 but the OperationEvents it returns are not sorted by Timestamp descending. On a stack created and then updated, the full paged read came back with timestamps that rise and fall inside the same operation (the recorded run shows a page whose Timestamps step down, then back UP, then down again — e.g. a .366210 event served before a .616210 event, and a .320014 event served after .320016/.320015 ones). Both checks fail their newest-first assertion: "DescribeEvents must return OperationEvents newest-first" and "OperationEvents must be newest-first". The per-operation scoping, the OperationIds and the event sets themselves are not what diverges; only the order is.

Why: a client relying on AWS's behavior reads the newest event first. Console-style and CLI-style consumers (`aws cloudformation describe-events`) read only the first page, or take element 0, to report "what just happened" and to find the validation/provisioning failure that stopped a deployment; with an arbitrary order they report an older event as the latest, and a reader that stops as soon as it sees an event older than some cutoff terminates early and misses newer events. Worse, a NextToken page cut over an unsorted collection is not stable, so a paging reader can repeat or skip events.

Fix: the ordering applied by the DescribeEvents handler in the CloudFormation service before the page is cut — the operation-event collection must be sorted by Timestamp descending (with a deterministic tie-break, since events share a microsecond-granular timestamp) for every scoping (StackName, OperationId, ChangeSetName) and for every page, so that the paged concatenation is non-increasing.

---
Cause 2 of 2: when a wait-condition timeout fails a create, the stack-event stream records the cancelled sibling's CREATE_FAILED BEFORE the CREATE_FAILED of the resource whose failure cancelled it.
Failing check: cloudformation.stack-rollback-events-golden-failed-and-cancelled.

AWS: recorded behavior only (the behavior the check cites is CloudFormation's stack-failure-options documentation; the Smithy model says nothing about event ordering beyond DescribeStackEvents' newest-first paging). For a stack whose template declares one AWS::CloudFormation::WaitConditionHandle and two AWS::CloudFormation::WaitConditions on it — one with a short Timeout, one with a long one — the recordings show the chronological event stream in this causal order: the handle reaches CREATE_COMPLETE; the short-timeout condition reaches CREATE_FAILED with reason "WaitCondition timed out. Received 0 conditions when expecting 1" (fixed text, with the received and expected counts taken from the resource's Count and the signals actually received); THEN the still-in-flight sibling reaches CREATE_FAILED with reason "Resource creation cancelled" (entirely fixed text) because that first failure cancelled it; THEN the stack reports ROLLBACK_IN_PROGRESS with "The following resource(s) failed to create: [<logical ids>]. Rollback requested by user." (fixed text around the bracketed list of the stack's own failed logical ids); then both conditions are deleted before the handle they reference; then the stack ends ROLLBACK_COMPLETE with no StackStatusReason.

Emulator: every per-resource event list, status and reason is correct — the check's per-resource assertions all pass — but the GLOBAL order of the stream inverts the causal pair: the cancelled sibling's ("Resource creation cancelled") CREATE_FAILED is emitted before the timed-out condition's own ("WaitCondition timed out...") CREATE_FAILED. The check's ordering assertion fails: "failure, cancellation, rollback and dependency-ordered deletes are out of order", with the recorded stream placing the cancellation row immediately before the timeout row instead of after it.

Why: the event stream is how a client finds out WHY a deployment failed. A reader that walks the stream and takes the first CREATE_FAILED as the root cause gets "Resource creation cancelled" — a reason that describes a consequence, not a cause — and the real reason ("WaitCondition timed out. Received 0 conditions when expecting 1") appears to be a later, secondary failure. Tools that attribute a rollback to its triggering resource therefore blame the wrong resource.

Fix: the stack-operation event emitter / rollback sequencing in the CloudFormation service — the CREATE_FAILED of the resource that actually failed must be recorded before the "Resource creation cancelled" CREATE_FAILED rows of the in-flight siblings its failure cancels, and both before the stack's ROLLBACK_IN_PROGRESS row.

Traces: the three failing check ids above.

## Evidence
Cause 1 — DescribeEvents ordering.

[mismatch] cloudformation.describe-events-ordering
  AssertionError: DescribeEvents must return OperationEvents newest-first, got timestamps [... 07:34:47.866211, 07:34:47.866210, 07:34:47.366210, 07:34:47.616210, 07:34:47.366211, 07:34:44.820013, 07:34:44.320013, 07:34:44.570013, 07:34:44.320016, 07:34:44.320015, 07:34:44.320014]
  The order is non-monotonic in two places: .366210 is served before .616210, and .320013 before .570013 — i.e. an older event precedes a newer one. Expected: the whole paged concatenation non-increasing in Timestamp (newest first).

[mismatch] cloudformation.events-chronological-ordering
  AssertionError: OperationEvents must be newest-first
  In the same check DescribeStackEvents' StackEvents ARE newest-first (that assertion passes) and the newest StackEvent is the stack's UPDATE_COMPLETE; only DescribeEvents' OperationEvents are mis-ordered, on a stack that was created and then updated (two operations, two distinct OperationIds).

Status/code: both calls answer HTTP 200 — no error code is involved; the divergence is purely the order of the OperationEvents list.

Cause 2 — rollback event ordering.

[mismatch] cloudformation.stack-rollback-events-golden-failed-and-cancelled
  AssertionError: failure, cancellation, rollback and dependency-ordered deletes are out of order.
  Recorded chronological stream (LogicalResourceId, ResourceStatus, ResourceStatusReason), stack name masked as <stack>:
    (<stack>, CREATE_IN_PROGRESS, 'User Initiated')
    (Handle, CREATE_IN_PROGRESS, None) / (Handle, CREATE_IN_PROGRESS, 'Resource creation Initiated') / (Handle, CREATE_COMPLETE, None)
    (Slow, CREATE_IN_PROGRESS, None) / (Fast, CREATE_IN_PROGRESS, None)
    (Slow, CREATE_IN_PROGRESS, 'Resource creation Initiated') / (Fast, CREATE_IN_PROGRESS, 'Resource creation Initiated')
    (Slow, CREATE_FAILED, 'Resource creation cancelled')            <-- served BEFORE the failure that cancelled it
    (Fast, CREATE_FAILED, 'WaitCondition timed out. Received 0 conditions when expecting 1')
    (<stack>, ROLLBACK_IN_PROGRESS, 'The following resource(s) failed to create: [Fast, Slow]. Rollback requested by user.')
    (Fast, DELETE_IN_PROGRESS, None) / (Slow, DELETE_IN_PROGRESS, None) / (Fast, DELETE_COMPLETE, None) / (Slow, DELETE_COMPLETE, None)
    (Handle, DELETE_IN_PROGRESS, None) / (Handle, DELETE_COMPLETE, None)
    (<stack>, ROLLBACK_COMPLETE, None)
  Expected order of the causal pair: (Fast, CREATE_FAILED, 'WaitCondition timed out. Received 0 conditions when expecting 1') THEN (Slow, CREATE_FAILED, 'Resource creation cancelled'), then the stack's ROLLBACK_IN_PROGRESS row. The reasons themselves match AWS's wording: 'Resource creation cancelled' and 'User Initiated' and 'Resource creation Initiated' are fixed text; in 'WaitCondition timed out. Received N conditions when expecting M' the counts come from the resource's Count and the signals received; in 'The following resource(s) failed to create: [<ids>]. Rollback requested by user.' the bracketed list is the stack's own failed logical ids. The handle is correctly deleted after both conditions, and the stack correctly ends ROLLBACK_COMPLETE with no StackStatusReason — only the failure/cancellation pair is inverted. Logical ids Handle/Fast/Slow are this template's names, and the stack name is per-run.

## Steps to Reproduce
Cause 1 (DescribeEvents newest-first):
1. CreateStack with a template whose single resource is an AWS::SQS::Queue with VisibilityTimeout 30; wait for CREATE_COMPLETE.
2. UpdateStack the same stack with VisibilityTimeout 90; wait for UPDATE_COMPLETE.
3. Page DescribeEvents(StackName=<stack id>) through NextToken, concatenating OperationEvents.
   Observed: the concatenated Timestamps are not non-increasing (older events appear before newer ones inside the same operation).
   Expected: strictly newest-first across the whole paged read, and OperationEvents[0] belonging to the most recent (UPDATE_STACK) operation.
4. Repeat with DescribeEvents(OperationId=<the create operation id>) and DescribeEvents(OperationId=<the update operation id>): each scoped read must also be newest-first.
5. Cross-check DescribeStackEvents(StackName=<stack>) — already newest-first — to confirm only DescribeEvents diverges.

Cause 2 (rollback event ordering):
1. CreateStack with a template declaring: Handle = AWS::CloudFormation::WaitConditionHandle; Fast = AWS::CloudFormation::WaitCondition {Handle: Ref Handle, Timeout: "1", Count: 1}; Slow = AWS::CloudFormation::WaitCondition {Handle: Ref Handle, Timeout: "600", Count: 1}. Signal nothing.
2. Wait until the stack settles; it reaches ROLLBACK_COMPLETE.
3. Read every page of DescribeStackEvents(StackName=<stack id>) and reverse into chronological order.
   Observed: (Slow, CREATE_FAILED, 'Resource creation cancelled') appears BEFORE (Fast, CREATE_FAILED, 'WaitCondition timed out. Received 0 conditions when expecting 1').
   Expected: the timed-out resource's CREATE_FAILED first, then the cancelled sibling's, then the stack's ROLLBACK_IN_PROGRESS naming both.
4. Re-replay the three check ids in trace_ids to confirm both causes are closed.
