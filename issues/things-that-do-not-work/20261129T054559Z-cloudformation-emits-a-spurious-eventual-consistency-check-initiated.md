Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation.stack-events-ordering cloudformation.op-contract-describeEvents cloudformation.change-set-execute-client-request-token-marks-only-its-events cloudformation.stack-rollback-events-golden-failed-and-cancelled cloudformation.stack-rollback-stack-client-request-token-marks-rollback-events
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation.stack-events-ordering|run#7|AssertionError|assert sequence == expected, f"stack events newest first: expected {expected!r}, got {sequence!r}"
Issue-Key: cloudformation.op-contract-describeEvents|run#12|AssertionError|assert bucket_statuses == ["CREATE_COMPLETE", "CREATE_IN_PROGRESS", "CREATE_IN_PROGRESS"], (
Issue-Key: cloudformation.change-set-execute-client-request-token-marks-only-its-events|run#20|AssertionError|assert [(lid, st) for lid, st, _ in new] == [
Issue-Key: cloudformation.stack-rollback-events-golden-failed-and-cancelled|run#7|AssertionError|assert _of(rows, "Fast") == [
Issue-Key: cloudformation.stack-rollback-stack-client-request-token-marks-rollback-events|run#14|AssertionError|assert failed == [
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# CloudFormation emits a spurious "Eventual consistency check initiated" resource event in every resource's progress sequence

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStackEvents

## Description
Cause 1 of 1: an extra per-resource CREATE_IN_PROGRESS/UPDATE_IN_PROGRESS event with ResourceStatusReason "Eventual consistency check initiated" is appended to every resource's provisioning sequence.

AWS: a resource create in a stack produces exactly two in-progress events for that logical id — one with no ResourceStatusReason and one with ResourceStatusReason "Resource creation Initiated" — followed by the terminal event (CREATE_COMPLETE/CREATE_FAILED), with the stack-level CREATE_IN_PROGRESS "User Initiated" first. Smithy: CloudFormation DescribeStackEvents returns StackEvents of StackEvent{LogicalResourceId, ResourceStatus, ResourceStatusReason, ClientRequestToken}; ResourceStatusReason is a free-form String, so the model does not fix its text — recorded behavior only: the recordings for the checks below all show the three-event per-resource sequence [IN_PROGRESS(reason=None), IN_PROGRESS("Resource creation Initiated"), terminal] and no "Eventual consistency check initiated" event anywhere.

Emulator: inserts a third in-progress event for the same logical id, carrying the fixed text "Eventual consistency check initiated", between "Resource creation Initiated" and the terminal event. The fixed text is "Eventual consistency check initiated"; the variable parts of these events (LogicalResourceId, PhysicalResourceId, ClientRequestToken) come from the request and the stack's state. Observed in the create path (stack-events-ordering, op-contract-describeEvents), in the change-set execution path (change-set-execute-client-request-token-marks-only-its-events) and in the failed-update/rollback path (both stack-rollback checks).

Why: any client that reads the event stream positionally or asserts on a golden sequence — the AWS CLI/console event tail, CDK/SAM progress printers, deployment gates that look for the event following "Resource creation Initiated" — sees one more event per resource than AWS produces and mis-attributes progress; a consumer counting IN_PROGRESS events to detect retries sees a phantom retry.

Fix: the stack-event recorder in the CloudFormation service — the provisioning state machine that appends StackEvents as each resource is created/updated — must not emit this event.

Traces: cloudformation.stack-events-ordering (expected 5 events, got 6, the extra one being ('Handle','CREATE_IN_PROGRESS','Eventual consistency check initiated')); cloudformation.op-contract-describeEvents (the Bucket's create events are ['CREATE_COMPLETE','CREATE_IN_PROGRESS','CREATE_IN_PROGRESS','CREATE_IN_PROGRESS'], one CREATE_IN_PROGRESS too many); cloudformation.change-set-execute-client-request-token-marks-only-its-events (three ('Two','CREATE_IN_PROGRESS') rows under one token); cloudformation.stack-rollback-events-golden-failed-and-cancelled and cloudformation.stack-rollback-stack-client-request-token-marks-rollback-events (the timed-out wait condition 'Fast' shows the extra row before CREATE_FAILED).

## Evidence
stack-events-ordering — expected [(stack,'CREATE_COMPLETE',None), ('Handle','CREATE_COMPLETE',None), ('Handle','CREATE_IN_PROGRESS','Resource creation Initiated'), ('Handle','CREATE_IN_PROGRESS',None), (stack,'CREATE_IN_PROGRESS','User Initiated')]; got the same list with an extra ('Handle','CREATE_IN_PROGRESS','Eventual consistency check initiated') inserted after 'Handle','CREATE_COMPLETE'.

op-contract-describeEvents — AssertionError: the Bucket's create events carry statuses ['CREATE_COMPLETE', 'CREATE_IN_PROGRESS', 'CREATE_IN_PROGRESS', 'CREATE_IN_PROGRESS']; expected ['CREATE_COMPLETE', 'CREATE_IN_PROGRESS', 'CREATE_IN_PROGRESS'].

stack-rollback-stack-client-request-token-marks-rollback-events — got [... ('Fast','CREATE_IN_PROGRESS','Resource creation Initiated',tok), ('Fast','CREATE_IN_PROGRESS','Eventual consistency check initiated',tok), ('Fast','CREATE_FAILED','WaitCondition timed out. Received 0 conditions when expecting 1',tok) ...].

stack-rollback-events-golden-failed-and-cancelled — events of the timed-out wait condition: [('CREATE_IN_PROGRESS',None), ('CREATE_IN_PROGRESS','Resource creation Initiated'), ('CREATE_IN_PROGRESS','Eventual consistency check initiated'), ('CREATE_FAILED','WaitCondition timed out. Received 0 conditions when expecting 1'), ('DELETE_IN_PROGRESS',None), ('DELETE_COMPLETE',None)].

## Steps to Reproduce
1. CreateStack with a single resource (e.g. {"Resources":{"Bucket":{"Type":"AWS::S3::Bucket"}}}).
2. Wait for CREATE_COMPLETE, then DescribeStackEvents for that stack.
3. Filter the events for the resource's logical id: the emulator returns three in-progress events, the third carrying ResourceStatusReason "Eventual consistency check initiated"; AWS returns two.
4. Repeat with a change-set execution and with a failing update (a WaitCondition that times out) — the extra event appears there too.
