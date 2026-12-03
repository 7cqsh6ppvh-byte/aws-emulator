Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-create-route-more-specific-than-local-target-restriction
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-create-route-more-specific-than-local-target-restriction ec2-snapshot-filter-and-pagination-sweep
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|CreateRoute|2xx->4xx|$.CreateRouteResponse
Issue-Key: ec2|CreateRoute|2xx->4xx|status
Issue-Key: ec2|DescribeLockedSnapshots|4xx->2xx|$.Response
Issue-Key: ec2|DescribeLockedSnapshots|4xx->2xx|status
Issue-Commit: 7c29c764de29df06d2f08f51df1506e6892d6c23

# ec2 accepts and refuses the wrong way on route creation and locked-snapshot reads

> _Note: this issue was identified against the code base at commit `7c29c764de29df06d2f08f51df1506e6892d6c23`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRoute

## Description
Two net-new ec2 causes where the emulator's accept/refuse decision itself is inverted: one request AWS accepts is refused, and one AWS refuses is answered 200. Both clusters report owned_by = [] and an empty stub_path.

Cause 1 of 2 — CreateRoute: a route more specific than the VPC local route is refused (fixture ec2-create-route-more-specific-than-local-target-restriction, step task#8).
AWS: Smithy: CreateRoute takes RouteTableId (required) plus one target member (GatewayId, NatGatewayId, NetworkInterfaceId, TransitGatewayId, VpcPeeringConnectionId, ...) and DestinationCidrBlock; output CreateRouteResult.Return (xmlName 'return'); errors: [] — the acceptance rule is recorded behavior only. The recording shows HTTP 200 with CreateRouteResponse carrying requestId and return = 'true': AWS accepts a destination CIDR that is MORE SPECIFIC than the VPC's local route (only a route whose destination exactly matches the local route's CIDR is rejected).
Emulator: HTTP 400 and no CreateRouteResponse body at all.
Why: every client topology that steers a subset of the VPC range at an appliance (NAT/firewall/ENI target) fails to build; the caller sees a refusal for a configuration AWS supports, and the route table is left without the route the rest of the trajectory depends on.
Fix: the CreateRoute handler's destination-CIDR validation against the route table's local route — refuse only an exact match with the local route's CIDR and accept more-specific destinations, returning return = 'true'.
Traces: ec2-create-route-more-specific-than-local-target-restriction#task#8.

Cause 2 of 2 — DescribeLockedSnapshots: an unlocked snapshot is answered 200 instead of refused (fixture ec2-snapshot-filter-and-pagination-sweep, step task#33).
AWS: Smithy: DescribeLockedSnapshots takes SnapshotIds/Filters/MaxResults (range 5..1000)/NextToken and returns LockedSnapshotsInfoList; errors: [] so the refusal is recorded behavior only. The recording shows HTTP 400 with Response.Errors.Error.Code 'SnapshotLockNotFound' and Message "The specified snapshot '<snapshotId>' is not locked." Fixed text: "The specified snapshot '" ... "' is not locked."; the variable part is the snapshot id from the request.
Emulator: HTTP 200 with no Response error element — it reports success for a snapshot that carries no lock.
Why: a client probing lock state gets a success answer and concludes the snapshot is governed/compliance-locked when it is not, so lock-dependent branches (and any error handling keyed on SnapshotLockNotFound) never run.
Fix: the DescribeLockedSnapshots handler/state read — when a requested snapshot id exists but has no lock record, refuse with 400 SnapshotLockNotFound and AWS's sentence.
Traces: ec2-snapshot-filter-and-pagination-sweep#task#33.

## Evidence
Cause 1 — CreateRoute, ec2-create-route-more-specific-than-local-target-restriction#task#8: expected status 200 with $.CreateRouteResponse = {requestId: <shaped-not-asserted>, return: 'true'}; actual status 400 and $.CreateRouteResponse missing. divergence_key service=ec2|CreateRoute|status=200->400.
Cause 2 — DescribeLockedSnapshots, ec2-snapshot-filter-and-pagination-sweep#task#33: expected status 400 with $.Response.Errors.Error = {Code: 'SnapshotLockNotFound', Message: "The specified snapshot 'snap-000000000000000e0' is not locked."}; actual status 200 with $.Response missing. divergence_key service=ec2|DescribeLockedSnapshots|status=400->200.
Both clusters: verdict mismatch, service ec2, owned_by [], stub_path "". The snapshot id above is one run's value filling the message template.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1 (replay_wire_corpus).
2. Cause 1: fixture ec2-create-route-more-specific-than-local-target-restriction, step task#8 — CreateRoute into the VPC's main route table with a DestinationCidrBlock strictly inside (more specific than) the VPC CIDR and a non-local target; expect 200 return=true.
3. Cause 2: fixture ec2-snapshot-filter-and-pagination-sweep, step task#33 — DescribeLockedSnapshots naming an existing but unlocked snapshot; expect 400 SnapshotLockNotFound.
