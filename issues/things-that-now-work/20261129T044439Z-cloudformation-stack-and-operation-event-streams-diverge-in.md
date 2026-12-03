Issue-Source: trace-sweep-divergence
Issue-Trace: cloudformation-change-set-create-and-execute
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudformation-change-set-create-and-execute cloudformation-describestackevents-pagination cloudformation-stack-events-and-errors
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation|DescribeEvents|2xx->2xx|$.DescribeEventsResponse.DescribeEventsResult.OperationEvents.member[*].OperationStatus
Issue-Key: cloudformation|DescribeEvents|2xx->2xx|$.DescribeEventsResponse.DescribeEventsResult.OperationEvents.member[*].OperationType
Issue-Key: cloudformation|DescribeStackEvents|2xx->2xx|$.DescribeStackEventsResponse.DescribeStackEventsResult.NextToken
Issue-Key: cloudformation|DescribeStackEvents|2xx->2xx|$.DescribeStackEventsResponse.DescribeStackEventsResult.StackEvents.member[*].LogicalResourceId
Issue-Key: cloudformation|DescribeStackEvents|2xx->2xx|$.DescribeStackEventsResponse.DescribeStackEventsResult.StackEvents.member[*].PhysicalResourceId
Issue-Key: cloudformation|DescribeStackEvents|2xx->2xx|$.DescribeStackEventsResponse.DescribeStackEventsResult.StackEvents.member[*].ResourceStatusReason
Issue-Key: cloudformation|DescribeStackEvents|2xx->2xx|$.DescribeStackEventsResponse.DescribeStackEventsResult.StackEvents.member[*].ResourceType
Issue-Related: 20261029T171940Z-cloudformation-change-set-previews-operation-events-and-the.md
Issue-Related: 20261116T042921Z-cloudformation-4-net-new-causes-change-set-operation.md
Issue-Commit: f1969809b0520926d38855ca9f1c17ee501a79fd

# cloudformation stack and operation event streams diverge in ordering, empty ResourceProperties, EventType and status reasons (3 causes)

> _Note: this issue was identified against the code base at commit `f1969809b0520926d38855ca9f1c17ee501a79fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEvents

## Description
Three net-new root causes, one service (cloudformation), all in the two surfaces a client uses to follow a stack operation: DescribeEvents (OperationEvents) and DescribeStackEvents (StackEvents). All three replayed 200 -> 200, so the emulator answers authoritatively with an event stream whose ordering, membership, enum vocabulary and status reasons differ from the recording.

The replay reported owned_by=[] and stub_path="" for all three clusters. The nearest open issues are "20261029T171940Z-cloudformation-change-set-previews-operation-events-and-the.md" (its causes 5/6 describe the same emitter but bind only fixture *names* in Issue-Trace-Ids, and its step bindings are cloudformation-stack-lifecycle-basic-crud#task#13 and cloudformation-stack-events-and-errors#task#5 — not the steps below), "20261116T042921Z-cloudformation-4-net-new-causes-change-set-operation.md" and "20261128T011751Z-cloudformation-lambda-cloudformation-a-tag-only-stack-update-emits-resource.md". None of them carries the replay keys for the three steps bundled here, so a fixer re-replaying those issues never exercises these steps.

Cause 1 of 3: DescribeEvents after executing a change set emits the wrong EventType value, orders stack-level and resource-level events the wrong way round, and omits ResourceProperties when a resource declares no properties.
AWS: Smithy (cloudformation): DescribeEvents output member OperationEvents (list of OperationEvent); OperationEvent carries EventType, LogicalResourceId, PhysicalResourceId, ResourceType, ResourceStatus, ResourceProperties ("The properties used to create the resource"), OperationType and OperationStatus. For the EventType value this is recorded behavior only: every event of the recorded operation carries EventType 'PROGRESS', a value the model's EventType enum does not list (the enum declares STACK_EVENT, PROGRESS_EVENT, VALIDATION_ERROR, PROVISIONING_ERROR, HOOK_INVOCATION_ERROR). The recorded stream also leads with the stack-level event — LogicalResourceId = the stack name, ResourceType 'AWS::CloudFormation::Stack', PhysicalResourceId = the stack ARN — before the per-resource events, and carries ResourceProperties on every resource event, serialized as '{}' for a resource whose template block declares no properties.
Emulator: EventType is 'PROGRESS_EVENT' on the resource events and 'STACK_EVENT' on the stack event; the stream is ordered with the resource event where the recording has the stack-level event (at the same index the emulator serves the AWS::S3::Bucket resource event with its generated bucket name instead of the stack event with the stack ARN); ResourceProperties is absent instead of '{}'; one resource event reports ResourceStatus 'CREATE_IN_PROGRESS' where the recording has 'CREATE_COMPLETE'; and the trailing event's OperationType/OperationStatus differ.
Why: a client that follows a change-set execution through DescribeEvents reads an EventType vocabulary AWS does not use, cannot find the stack-level boundary events at the position AWS puts them, and sees no resource properties at all — so progress tracking and failure attribution key off values that never appear.
Fix: the operation-event emitter for change-set execution (event-type value, stack-vs-resource emission order, ResourceProperties population) and the DescribeEvents response serializer.
Traces: cloudformation-change-set-create-and-execute#task#8.

Cause 2 of 3: DescribeStackEvents paging serves a different page membership/ordering than AWS and again omits the empty ResourceProperties.
AWS: Smithy: DescribeStackEvents is @paginated (inputToken/outputToken NextToken, items StackEvents); StackEvent member ResourceProperties is "BLOB of the properties used to create the resource" and the recording carries it as '{}' on every event for a resource that declares no properties (e.g. AWS::CloudFormation::WaitConditionHandle). The recorded first page's event at a given index belongs to the first-created handle (the recording's index 1 is the CREATE_COMPLETE event of the lowest-numbered handle), i.e. the page is a deterministic slice of the stream in AWS's own event order, and the cursor returned in NextToken resumes exactly after the last event served.
Emulator: the event at that index belongs to a different resource entirely (a much later-numbered handle), so the whole first page is populated from a different ordering of the stream — the cluster reports every member index from 1 through 199 as diverging — and ResourceProperties is absent on each of them instead of '{}'. The cluster also lists NextToken as diverging; NextToken is an opaque per-run cursor and its literal value is not a requirement, but the page membership and ordering it delimits are.
Why: a client paging a stack's event history gets a page whose contents are in an order AWS does not produce, so events are read out of sequence and a resumed page can skip or repeat events; and ResourceProperties never appears.
Fix: the DescribeStackEvents handler's event ordering and pagination slicing over the stored event stream, plus ResourceProperties population in the stack-event state/serializer.
Traces: cloudformation-describestackevents-pagination#task#4.

Cause 3 of 3: DescribeStackEvents reports an emulator-authored ResourceStatusReason, drops AWS's 'User Initiated' stack event reason, puts a physical id on the first CREATE_IN_PROGRESS event, and returns one event more than AWS.
AWS: Smithy: StackEvent.ResourceStatusReason is the "Success/failure message associated with the resource" and StackEvent.PhysicalResourceId the "name or unique identifier associated with the physical instance of the resource". The recording's fixed texts are: 'Resource creation Initiated' on the per-resource initiation event, and 'User Initiated' on the stack-level CREATE_IN_PROGRESS event (LogicalResourceId = the stack name, ResourceType 'AWS::CloudFormation::Stack', PhysicalResourceId = the stack ARN) — both are fixed strings with no variable part. The first per-resource CREATE_IN_PROGRESS event carries an EMPTY PhysicalResourceId (the physical id only appears once the resource has been created); and the recorded stream for the operation has no event beyond the stack-level one at its end.
Emulator: the initiation event's ResourceStatusReason is the emulator-authored string 'Eventual consistency check initiated' instead of 'Resource creation Initiated'; the first CREATE_IN_PROGRESS event carries the generated physical resource name instead of ''; the stack-level CREATE_IN_PROGRESS event is absent at the index the recording has it (a resource event appears there instead) and its ResourceStatusReason 'User Initiated' is missing entirely; and one extra event is returned past the end of the recorded stream.
Why: 'Resource creation Initiated' and 'User Initiated' are the strings consoles and CI tooling match on to separate "user started this" from "CloudFormation started this resource"; an invented reason string, a prematurely populated PhysicalResourceId and an extra trailing event all make the event history unmatchable and mis-sequenced.
Fix: the stack-event emitter (the reason strings it writes, when it populates PhysicalResourceId, and the emission of the stack-level CREATE_IN_PROGRESS/terminal events) and the DescribeStackEvents ordering.
Traces: cloudformation-stack-events-and-errors#task#6.

## Evidence
Replay of simparity-wire-aws-v1 (emulator up; 3313 steps, 2162 mismatched, 70 divergence clusters). The three clusters below are the only ones with owned_by=[] and stub_path=""; all are verdict=mismatch, 200 -> 200.

Cause 1 — cloudformation-change-set-create-and-execute#task#8, DescribeEvents (affected_count 1):
- $...OperationEvents.member[1].EventType: expected 'PROGRESS', got 'PROGRESS_EVENT'
- $...OperationEvents.member[1].LogicalResourceId: expected the stack name ('sim2real-probe-cloudformation-cfn-cs-stack-<id>'), got 'Bucket'
- $...OperationEvents.member[1].PhysicalResourceId: expected the stack ARN, got the generated bucket name
- $...OperationEvents.member[1].ResourceType: expected 'AWS::CloudFormation::Stack', got 'AWS::S3::Bucket'
- $...OperationEvents.member[2].ResourceProperties: missing (expected '{}')
- $...OperationEvents.member[2].ResourceStatus: expected 'CREATE_COMPLETE', got 'CREATE_IN_PROGRESS'
- $...OperationEvents.member[2|3|4].EventType: expected 'PROGRESS', got 'PROGRESS_EVENT'
- $...OperationEvents.member[3].ResourceProperties, member[4].ResourceProperties: missing (expected '{}')
- $...OperationEvents.member[5].EventType: expected 'PROGRESS', got 'STACK_EVENT'
- $...OperationEvents.member[6].OperationStatus, member[6].OperationType: diverging

Cause 2 — cloudformation-describestackevents-pagination#task#4, DescribeStackEvents (affected_count 1):
- $...StackEvents.member[1]: missing — expected an event with LogicalResourceId 'Handle000', ResourceType 'AWS::CloudFormation::WaitConditionHandle', ResourceStatus 'CREATE_COMPLETE', ResourceProperties '{}'; got an event with LogicalResourceId 'Handle059' and NO ResourceProperties member
- $...StackEvents.member[2] .. member[199]: same shape of divergence (the cluster's key list names every index 1-199)
- $...StackEvents.NextToken: diverging (opaque cursor; the page membership/ordering it delimits is the requirement, not its literal value)

Cause 3 — cloudformation-stack-events-and-errors#task#6, DescribeStackEvents (affected_count 1):
- $...StackEvents.member[2].ResourceStatusReason: expected 'Resource creation Initiated', got 'Eventual consistency check initiated'
- $...StackEvents.member[3].PhysicalResourceId: expected '', got the generated physical name ('<stack>-ProbeParam-<suffix>')
- $...StackEvents.member[4].LogicalResourceId: expected the stack name, got 'ProbeParam'
- $...StackEvents.member[4].ResourceType: expected 'AWS::CloudFormation::Stack', got 'AWS::SSM::Parameter'
- $...StackEvents.member[4].PhysicalResourceId: expected the stack ARN, got ''
- $...StackEvents.member[4].ResourceStatusReason: missing (expected 'User Initiated')
- $...StackEvents.member[5]: extra (expected None, got an additional stack-level CREATE_IN_PROGRESS 'User Initiated' event past the end of the recorded stream)

## Steps to Reproduce
1. Clone the repo and replay the wire corpus: replay_wire_corpus() against the emulator built from this checkout (trace set simparity-wire-aws-v1).
2. Cause 1 — replay fixture cloudformation-change-set-create-and-execute, step task#8: create a stack via a change set, execute it, then call DescribeEvents for the resulting OperationId. Observe EventType 'PROGRESS_EVENT'/'STACK_EVENT' instead of 'PROGRESS', the resource event served where the recording has the stack-level event, and no ResourceProperties member on resource events that declare no properties.
3. Cause 2 — replay fixture cloudformation-describestackevents-pagination, step task#4: create a stack with many AWS::CloudFormation::WaitConditionHandle resources, then call DescribeStackEvents and page it. Observe that the first page's events belong to different resources than the recording at each index and that ResourceProperties is absent instead of '{}'.
4. Cause 3 — replay fixture cloudformation-stack-events-and-errors, step task#6: create a stack with one AWS::SSM::Parameter and call DescribeStackEvents. Observe ResourceStatusReason 'Eventual consistency check initiated' instead of 'Resource creation Initiated', a populated PhysicalResourceId on the first CREATE_IN_PROGRESS event where AWS sends '', no 'User Initiated' stack-level event at the recorded index, and one extra trailing event.
