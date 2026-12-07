Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.apply-pending-maintenance-action rds.rds-private-instance-endpoint-resolves-to-an-address-in-its-own-subnets
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.apply-pending-maintenance-action|run#14|AssertionError|assert bogus_code == ERR_RESOURCE_NOT_FOUND, f"unexpected error code: {bogus_code!r}"
Issue-Key: rds.rds-private-instance-endpoint-resolves-to-an-address-in-its-own-subnets|run#12|AssertionError|assert not outside, (
Issue-Commit: 776fcd888c4708c9f16f8c2227c57e3d2c037512

# rds: 2 net-new causes — ApplyPendingMaintenanceAction refuses an unknown resource ARN as InvalidParameterValue instead of ResourceNotFoundFault, and a non-public DB instance's published endpoint name resolves to 127.0.0.1, outside its DB subnet group's subnets

> _Note: this issue was identified against the code base at commit `776fcd888c4708c9f16f8c2227c57e3d2c037512`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApplyPendingMaintenanceAction, DescribeDBInstances

## Description
Two independent net-new root causes in the rds service, both grounded in failing behavioral checks that are not covered by any open issue's replay key.

Cause 1 of 2: ApplyPendingMaintenanceAction on a well-formed RDS ARN that names no existing resource is refused as a bad parameter value rather than as a missing resource.
Failing check: rds.apply-pending-maintenance-action
  AWS:      Smithy (services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json): ApplyPendingMaintenanceAction models ResourceNotFoundFault with httpError 404 and awsQueryError code `ResourceNotFoundFault`, documented "The specified resource ID was not found." The operation models NO InvalidParameterValue at all; its only other modeled errors are the two state faults and InvalidDBClusterGroupStateFault. For a ResourceIdentifier that is a syntactically valid RDS ARN addressing a DB instance that does not exist, AWS answers HTTP 404, Error.Code `ResourceNotFoundFault`, Error.Message `Resource not found: <db-instance-identifier>` — fixed text `Resource not found: ` followed by one variable part, the resource identifier taken from the ARN's resource portion of the request's ResourceIdentifier (NOT the whole ARN). The recorded behavior the check encodes asserts exactly that code and that message template.
  Emulator: the handler resolves ResourceIdentifier against its own store and, on no match, returns the Query API's `InvalidParameterValue` (HTTP 400) with the message `Unknown resource: <whole ARN as sent>`. The replay reports `AssertionError: unexpected error code: 'InvalidParameterValue'`. The handler's own doc comment asserts that the modelled ResourceNotFoundFault "has no path here" and that every unresolvable value earns InvalidParameterValue; that premise is the defect — it is contradicted by the model and by the recording.
  Why:      a client that distinguishes a missing resource from a malformed request breaks. botocore/SDK retry and error-handling code keys on the modeled shape name: `except rds.exceptions.ResourceNotFoundFault` never fires, callers that treat 404/not-found as "already gone" (idempotent cleanup, reconcilers, CFN-style drift checks) instead see a 400 client-usage error and abort, and the message names the ARN instead of the identifier so error text matching also diverges.
  Fix:      the ApplyPendingMaintenanceAction handler's resource-resolution branch: when ResourceIdentifier is a well-formed RDS ARN for a resource type that carries maintenance actions (db instance, cluster) and nothing is stored under it, return the modeled ResourceNotFoundFault (404, code `ResourceNotFoundFault`) with message `Resource not found: <identifier parsed from the ARN>`. Genuinely malformed values (not an ARN at all, another vendor's ARN) may keep a parameter-value refusal, but a resolvable-shape ARN that names nothing must be not-found. The helpers that encode the current premise are in the same file.
  Traces:   check rds.apply-pending-maintenance-action; handler services/service-com-amazonaws-rds-amazonrdsv19/src/ops/apply_pending_maintenance_action.rs lines 78-89 (the premise), 158-181 (`unknown_resource_message` / `unresolved_resource`), 250-257 (the refusal site).

Cause 2 of 2: the endpoint name a non-publicly-accessible DB instance publishes resolves to the loopback address, which lies outside every subnet of the instance's DB subnet group.
Failing check: rds.rds-private-instance-endpoint-resolves-to-an-address-in-its-own-subnets
  AWS:      Smithy: Endpoint$Address is "Specifies the DNS address of the DB instance" and Endpoint$HostedZoneId is the Route 53 hosted zone for it; AWS documents (USER_VPC.WorkingWithRDSInstanceinaVPC) that a DB instance with PubliclyAccessible=false is reachable only inside the VPC and that its endpoint DNS name resolves to a PRIVATE address drawn from the subnets of the instance's DB subnet group. So an A query for DBInstance.Endpoint.Address must be answered rcode 0 with one or more A records, each a private address contained in one of the CIDRs of the subnets of the DBSubnetGroup the instance was created with (and no record types other than A/CNAME).
  Emulator: the A query for the published endpoint name is answered with a single address 127.0.0.1, which is in none of the subnet group's CIDRs. Replay detail: `AssertionError: the answer holds 1 address(es) outside the subnet group's subnets ['172.31.0.0/20', '172.31.16.0/20', '172.31.32.0/20', '172.31.48.0/20']: ['127.0.0.1']` (the CIDR list and the count are this run's values; the requirement is containment in whatever subnets the request's DB subnet group names).
  Why:      every VPC-scoped assumption a client makes about a private RDS instance is false. Nothing can derive which subnet/AZ the instance lives in from DNS, security-group and NACL reasoning scoped to the subnet CIDRs cannot be exercised, an in-VPC workload (Lambda-in-VPC, EC2, ECS task) resolves an address on its own loopback rather than the database host, and the loopback answer additionally makes the endpoint indistinguishable between instances. Note the related open issue 20261123T132332Z-rds-a-served-engine-s-dbinstance-endpoint-address.md (published Endpoint.Address is the core listener's bind host) — it does NOT cover this check, which is about the ADDRESS THE PUBLISHED NAME RESOLVES TO in the emulator's DNS, i.e. the per-resource address allocation and the zone that answers for it.
  Fix:      the DB-instance endpoint minting / DNS publication path in the rds service state: a non-public instance must be allocated an address from the subnets of its DBSubnetGroup and the emulator's DNS must answer the published endpoint name with that address, instead of answering every RDS endpoint name with the core listener's loopback bind host.
  Traces:   check rds.rds-private-instance-endpoint-resolves-to-an-address-in-its-own-subnets (assertion at its line 387, `outside` non-empty).

## Evidence
Cause 1 — rds.apply-pending-maintenance-action:
  expected: HTTP 404, Error.Code = 'ResourceNotFoundFault', Error.Message = 'Resource not found: <db-instance-identifier>' for ApplyPendingMaintenanceAction(ResourceIdentifier=arn:aws:rds:<region>:<account>:db:<id-that-does-not-exist>, ApplyAction='system-update', OptInType='immediate').
  actual:   HTTP 400, Error.Code = 'InvalidParameterValue', Error.Message = 'Unknown resource: <whole ARN>'.
  replay:   File "check_rds_apply_pending_maintenance_action.py", line 62, in run / assert bogus_code == ERR_RESOURCE_NOT_FOUND / AssertionError: unexpected error code: 'InvalidParameterValue'.
  The positive control (same call against the just-created, available instance) did NOT come back not-found, so the divergence is specific to the unresolvable-ARN path.

Cause 2 — rds.rds-private-instance-endpoint-resolves-to-an-address-in-its-own-subnets:
  expected: an A query for DescribeDBInstances → DBInstances[0].Endpoint.Address of an instance created with PubliclyAccessible=false is answered rcode 0 with A records that are all private AND all inside the CIDRs of the subnets of the instance's DBSubnetGroup.
  actual:   the answer carries exactly one A record, 127.0.0.1, which is inside none of the subnet group's subnets.
  replay:   AssertionError: the answer holds 1 address(es) outside the subnet group's subnets ['172.31.0.0/20', '172.31.16.0/20', '172.31.32.0/20', '172.31.48.0/20']: ['127.0.0.1']

## Steps to Reproduce
Cause 1:
1. CreateDBSubnetGroup over the run's subnets; CreateDBInstance(Engine='mysql', DBInstanceClass='db.t3.micro', AllocatedStorage=20, PubliclyAccessible=false, DBSubnetGroupName=<group>) and wait until DBInstanceStatus == 'available'.
2. Call ApplyPendingMaintenanceAction(ResourceIdentifier=<that instance's DBInstanceArn>, ApplyAction='system-update', OptInType='immediate') — it must not answer not-found (it does not today).
3. Call ApplyPendingMaintenanceAction(ResourceIdentifier='arn:aws:rds:<region>:<account>:db:<identifier-never-created>', ApplyAction='system-update', OptInType='immediate').
4. Observe HTTP 400 / 'InvalidParameterValue' / 'Unknown resource: <arn>' instead of HTTP 404 / 'ResourceNotFoundFault' / 'Resource not found: <identifier>'.

Cause 2:
1. CreateDBSubnetGroup over subnets with known CIDRs; CreateDBInstance(..., PubliclyAccessible=false, DBSubnetGroupName=<group>) and wait for 'available'.
2. Read DBInstances[0].Endpoint.Address from DescribeDBInstances and send a DNS A query for that name from a vantage point that uses the environment's resolver.
3. Observe the answer section holds 127.0.0.1, which is in none of the subnet group's subnet CIDRs; it must instead hold a private address drawn from one of those subnets.

Replay both with: run_behavioral_suite and inspect rds.apply-pending-maintenance-action and rds.rds-private-instance-endpoint-resolves-to-an-address-in-its-own-subnets.
