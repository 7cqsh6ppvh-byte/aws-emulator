Issue-Source: trace-sweep-divergence
Issue-Trace: cfnarch-stale-create-complete-after-backing-record-deleted
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cfnarch-stale-create-complete-after-backing-record-deleted
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation|DescribeStackResource|2xx->4xx|$.DescribeStackResourceResponse
Issue-Key: cloudformation|DescribeStackResource|2xx->4xx|status
Issue-Commit: fd753cdb5e71405a9ab6ed9e383cf784bb0671c4

# cloudformation DescribeStackResource answers 400 for a resource recorded in the stack instead of 200 with StackResourceDetail

> _Note: this issue was identified against the code base at commit `fd753cdb5e71405a9ab6ed9e383cf784bb0671c4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStackResource

## Description
One net-new cause in the CloudFormation DescribeStackResource read path.

Cause 1 of 1: DescribeStackResource(StackName, LogicalResourceId) for a logical resource that the stack owns is refused with HTTP 400 instead of answering 200 with that resource's StackResourceDetail, both while the stack is settled and after the resource's backing record has been deleted out of band.

AWS: DescribeStackResource is a pure read of the stack's own resource record. Smithy (cloudformation) DescribeStackResource: input DescribeStackResourceInput with StackName (required) and LogicalResourceId (required); output DescribeStackResourceOutput carrying StackResourceDetail; errors: [] — the operation models NO error at all. StackResourceDetail requires LogicalResourceId, ResourceType, LastUpdatedTimestamp and ResourceStatus, and additionally carries StackName, StackId, PhysicalResourceId, Metadata and DriftInformation.StackResourceDriftStatus. The operation's documentation states it "Returns a description of the specified resource in the specified stack" and that "For deleted stacks, DescribeStackResource returns resource information for up to 90 days after the stack has been deleted" — i.e. the answer is served from CloudFormation's recorded resource state and does not depend on the backing resource still existing in the owning service. So for any logical id the stack declares, AWS answers 200 with the resource's recorded ResourceType, PhysicalResourceId and ResourceStatus (CREATE_COMPLETE for a successfully created resource), DriftInformation.StackResourceDriftStatus from the last drift evaluation, and Metadata ('{}' when the template declared none). AWS only refuses with 400 ValidationError when the stack does not exist or the stack has no such logical id, and the message then names the request's own values ('Resource <LogicalResourceId> does not exist for stack <StackName>' — fixed text with LogicalResourceId and StackName taken from the request); that is not this case, because the recording shows the stack holds the logical id and answers for it.

Emulator: the call is refused with HTTP 400 and serves no DescribeStackResourceResponse at all. The replay diff for the cluster is exactly 'status: expected 200, got 400' plus '$.DescribeStackResourceResponse: missing (expected {DescribeStackResourceResult:{StackResourceDetail:{LogicalResourceId, ResourceType, PhysicalResourceId, ResourceStatus CREATE_COMPLETE, StackId, StackName, Metadata "{}", DriftInformation:{StackResourceDriftStatus IN_SYNC}, LastUpdatedTimestamp}}, ResponseMetadata:{RequestId}}, got None)'. The refusal is reproduced twice in the same fixture: at task#6, reading the stack's resource straight after the stack settled, and again at task#8, reading it after the backing record was deleted out of band — in both places AWS returns the recorded resource. No error code or message for the 400 is recoverable from the replay diff (the comparer only reports the expected body as missing), so the emulator's error code and wording cannot be quoted here; whatever they are, the status itself is already the divergence, since the correct answer is 200.

Hypothesis: the handler resolves the LogicalResourceId against live backing-service state (or against a resource table that is only populated for resources the deploy left behind) rather than against the stack's recorded resource records, so a resource whose backing object is absent — or whose create was rolled back — reads as "no such resource" and is refused. Two neighbouring failures in this same fixture are already owned by other open issues and are plausible upstream contributors, but neither covers this operation's wire behaviour: 20261029T171940Z-cloudformation-change-set-previews-operation-events-and-the.md owns the setup#2 poll where the stack goes ROLLBACK_IN_PROGRESS, and 20261117T174532Z-events-eventbridge-deletearchive-refuses-a-cloudformation-created-archive-as.md owns the EventBridge DeleteArchive refusal; the behavioral issue 20261202T175047Z-cloudformation-events-2-causes-a-stack-declaring-aws.md records the AWS::Events::Archive create rollback. DescribeStackResource must still answer 200 from the stack's own record once the stack holds the resource, so this is filed on its own.

Why: a client that reads one resource of a stack — the normal way to get a resource's PhysicalResourceId, ResourceStatus or drift status without paging DescribeStackResources — gets a 400 client error for a resource the stack really owns. SDKs surface that as a terminal validation failure rather than data, so deployment tooling, drift dashboards and any script that maps a logical id to a physical id breaks, and it breaks exactly in the situation the API exists to cover: the backing resource is gone but CloudFormation's record of it is what the caller needs to see.

Fix: the DescribeStackResource handler in the CloudFormation service crate — look the LogicalResourceId up in the stack's recorded resource state (the same store DescribeStackResources/DescribeStackEvents read) and serialize StackResourceDetail from it, reserving the 400 ValidationError for a genuinely unknown stack or logical id; do not condition the answer on the backing resource still existing in the owning service.

Traces: cfnarch-stale-create-complete-after-backing-record-deleted#task#6 (representative) and cfnarch-stale-create-complete-after-backing-record-deleted#task#8 (same cluster, 2 affected steps).

## Evidence
Fixture cfnarch-stale-create-complete-after-backing-record-deleted, step task#6 (cluster also covers task#8), operation DescribeStackResource, verdict mismatch.

Expected (recorded AWS response): HTTP 200 with
  DescribeStackResourceResponse.DescribeStackResourceResult.StackResourceDetail = {
    LogicalResourceId: <the stack's logical id, 'Archive' in the recording>,
    ResourceType: 'AWS::Events::Archive',
    PhysicalResourceId: <the archive name the stack minted>,
    ResourceStatus: 'CREATE_COMPLETE',
    StackName: <stack name>, StackId: <stack ARN>,
    Metadata: '{}',
    DriftInformation: { StackResourceDriftStatus: 'IN_SYNC' },
    LastUpdatedTimestamp: <timestamp, shape-only> }
  and ResponseMetadata.RequestId (shape-only).

Actual (emulator): HTTP 400, no DescribeStackResourceResponse in the body. Replay diff verbatim:
  'status: expected 200, got 400'
  '$.DescribeStackResourceResponse: missing (expected {...StackResourceDetail...}, got None)'

Fixed vs variable parts of the required answer: the member names, ResourceStatus 'CREATE_COMPLETE', DriftInformation.StackResourceDriftStatus 'IN_SYNC' and Metadata '{}' are the requirement; StackName, StackId, LogicalResourceId, PhysicalResourceId, ResourceType and LastUpdatedTimestamp are values taken from the request and the emulator's recorded stack state (the names/ids/timestamps in the recording are one run's values, not requirements).

Smithy evidence: DescribeStackResource input {StackName required, LogicalResourceId required}; output {StackResourceDetail}; errors: [] (no modeled error). Documentation: "Returns a description of the specified resource in the specified stack"; "For deleted stacks, DescribeStackResource returns resource information for up to 90 days after the stack has been deleted."

## Steps to Reproduce
1. cloudformation:CreateStack with a template declaring one resource whose logical id is, e.g., 'Archive' (the recording uses AWS::Events::Archive with an EventBus beside it) and wait for the stack to settle.
2. cloudformation:DescribeStackResource with StackName=<that stack> and LogicalResourceId=<that logical id>.
   Expected: HTTP 200 with DescribeStackResourceResult.StackResourceDetail carrying LogicalResourceId, ResourceType, PhysicalResourceId, ResourceStatus=CREATE_COMPLETE, StackName, StackId, Metadata='{}' and DriftInformation.StackResourceDriftStatus=IN_SYNC.
   Emulator: HTTP 400 with no DescribeStackResourceResponse body.
3. Delete the backing resource out of band (events:DeleteArchive on the archive the stack created), then repeat step 2.
   Expected: still HTTP 200 with the same recorded StackResourceDetail — CloudFormation answers from its own record, which is what the 90-day deleted-stack guarantee implies.
   Emulator: HTTP 400 again.
4. Replay fixture cfnarch-stale-create-complete-after-backing-record-deleted and confirm steps task#6 and task#8 pass.
