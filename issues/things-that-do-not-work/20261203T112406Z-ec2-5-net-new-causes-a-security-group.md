Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.dipv6-guest-ipv6-egress-flows-through-the-egress-only-gateway-and-stops-when-its-route-is-removed ec2.dipv6-revoking-the-ipv6-security-group-rule-leaves-ipv6-blocked-while-ipv4-still-flows ec2.dipv6-inbound-ipv6-from-another-vpc-is-blocked-by-the-egress-only-gateway-while-outbound-succeeds ec2.create-subnet-ipv6-cidr-overlap-and-non-64-prefix-rejected ec2.describe-locked-snapshots-contract ec2.op-contract-assignIpv6Addresses
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.dipv6-guest-ipv6-egress-flows-through-the-egress-only-gateway-and-stops-when-its-route-is-removed|run#46|AssertionError|assert default_egress == {("-1", "0.0.0.0/0"), ("-1", "::/0")}, (
Issue-Key: ec2.dipv6-revoking-the-ipv6-security-group-rule-leaves-ipv6-blocked-while-ipv4-still-flows|run#35|AssertionError|assert egress == {("-1", "0.0.0.0/0"), ("-1", "::/0")}, (
Issue-Key: ec2.dipv6-inbound-ipv6-from-another-vpc-is-blocked-by-the-egress-only-gateway-while-outbound-succeeds|_error_code#10|AssertionError|raise AssertionError(f"expected this call to be rejected, but it SUCCEEDED: {result!r}")
Issue-Key: ec2|CreateSubnet|InvalidSubnet.Conflict
Issue-Key: ec2.describe-locked-snapshots-contract|run#10|AssertionError|assert code == "InvalidRequest", f"expected InvalidRequest, got {code!r} ({message!r})"
Issue-Key: ec2.op-contract-assignIpv6Addresses|run#22|AssertionError|assert message == "The interface ID 'eni-00000000000000000' does not exist", message
Issue-Commit: 10abd7223884c31e44635449bf9129fecbf2fd44

# ec2: 5 net-new causes — a security group created in a dual-stack VPC gets no default ::/0 egress rule, CreateRoute accepts an IPv6 route via an internet gateway in an egress-only table, and three refusals (CreateSubnet IPv6 overlap, DescribeLockedSnapshots malformed SnapshotIds, AssignIpv6Addresses not-found) diverge

> _Note: this issue was identified against the code base at commit `10abd7223884c31e44635449bf9129fecbf2fd44`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSecurityGroup, CreateRoute, CreateSubnet, DescribeLockedSnapshots, AssignIpv6Addresses

## Description
Five independent, net-new root causes found by replaying the behavioral suite against the emulator. All five are in the ec2 service. Each must be closed before this issue is submitted. (Related but NOT covering issues already open: 20261127T205235Z-ec2-accepts-invalid-volume-snapshot-cidr-attribute-and and 20261116T044838Z-ec2-5-net-new-causes-createdefaultsubnet-and-deleteipampool name other operations; 20261119T170900Z-ec2-modifysuppresssnapshottier-refuses-a-well-formed-nonexistent-snapshot is a different operation. The fixed issue 20261023T102725Z-ec2-assignipv6addresses-stub implemented the operation; cause 5 below is not a refusal of a call that should succeed, so it is not a reopening of it.)

=== Cause 1 of 5: CreateSecurityGroup omits the default all-protocol IPv6 egress rule in a dual-stack VPC ===
AWS: recorded behavior only — Smithy models no defaults or errors here (CreateSecurityGroup input: Description, GroupName, VpcId, TagSpecifications, DryRun; output: GroupId, Tags, SecurityGroupArn). The recording shows the default egress rules a new group is seeded with follow the VPC's ADDRESS FAMILIES, not a fixed IPv4 default: a group created in a VPC that has BOTH an IPv4 CIDR and an associated IPv6 CIDR is returned by DescribeSecurityGroupRules with exactly two egress rules — (IpProtocol "-1", CidrIpv4 "0.0.0.0/0") and (IpProtocol "-1", CidrIpv6 "::/0") — and with no ingress rules at all. Consequently an explicit AuthorizeSecurityGroupEgress of ::/0 on such a group is refused InvalidPermission.Duplicate.
Emulator: seeds only the IPv4 rule. DescribeSecurityGroupRules reports the single egress rule ('-1', '0.0.0.0/0') for a group created in a dual-stack VPC; the ::/0 egress rule is absent.
Why: a client that creates a security group in a dual-stack VPC and relies on AWS's default — all outbound traffic permitted for every family the VPC carries — gets IPv6 egress silently denied by its own security group. Every IPv6 data-plane behaviour measured downstream (egress-only internet gateway reachability, per-family rule independence) is then attributable to the missing default rule rather than to the thing under test, and a client that explicitly authorizes ::/0 to compensate gets a success where AWS refuses InvalidPermission.Duplicate.
Fix: the CreateSecurityGroup handler and the security-group state that seeds a new group's default rules — the seeding must read the VPC's associated CIDR families and add one all-protocol egress rule per family.
Traces (failing check ids): ec2.dipv6-guest-ipv6-egress-flows-through-the-egress-only-gateway-and-stops-when-its-route-is-removed (asserted: "a group created in a dual-stack VPC must come with all-protocol egress for BOTH families, got [('-1', '0.0.0.0/0')]"), ec2.dipv6-revoking-the-ipv6-security-group-rule-leaves-ipv6-blocked-while-ipv4-still-flows ("the server group must come with all-protocol egress for BOTH families, got [('-1', '0.0.0.0/0')]").

=== Cause 2 of 5: CreateRoute accepts an IPv6 route via an internet gateway in a route table whose IPv6 next hop is an egress-only internet gateway ===
AWS: recorded behavior only — CreateRoute models no operation errors (Smithy: CreateRoute input carries GatewayId (RouteGatewayId), DestinationIpv6CidrBlock and EgressOnlyInternetGatewayId as alternative next hops; output is just Return). The recording shows the one-way property of an egress-only internet gateway is enforced at the ROUTE TABLE, not per route: once any IPv6 route in a table has an egress-only internet gateway as its next hop, adding a further IPv6 route in that same table whose next hop is an internet gateway is refused with HTTP 400 and error code OperationNotPermitted, even for an unrelated IPv6 destination. The IPv4 default route via that same internet gateway is unaffected.
Emulator: answers HTTP 200 with {"Return": true} for CreateRoute(RouteTableId=<table already holding ::/0 -> eigw>, DestinationIpv6CidrBlock=<any IPv6 prefix>, GatewayId=<igw>). No refusal is produced.
Why: the table becomes two-way for IPv6 behind a gateway whose whole contract is that it is one-way, so a client that builds egress-only IPv6 topology gets a reachability posture AWS would never have let it create, and code that handles OperationNotPermitted as the signal that the mixing rule applies never runs.
Fix: CreateRoute validation — the next-hop check must examine the IPv6 routes already present in the target route table and refuse an internet-gateway IPv6 next hop with OperationNotPermitted when an egress-only internet gateway is already the IPv6 next hop there.
Traces (failing check ids): ec2.dipv6-inbound-ipv6-from-another-vpc-is-blocked-by-the-egress-only-gateway-while-outbound-succeeds ("expected this call to be rejected, but it SUCCEEDED: {'Return': True, ... 'HTTPStatusCode': 200 ...}").

=== Cause 3 of 5: the CreateSubnet IPv6-overlap refusal message drops the IPv6 qualifier ===
AWS: recorded behavior only (CreateSubnet models no operation errors). The refusal for an Ipv6CidrBlock that overlaps an existing subnet's IPv6 range is worded "The IPv6 CIDR '<ipv6-cidr>' conflicts with another subnet" — the fixed text is "The IPv6 CIDR '" ... "' conflicts with another subnet" and the only variable part is the Ipv6CidrBlock value taken from the request. The IPv4 form of the same refusal is the one that says "The CIDR ...", so the qualifier is what distinguishes the two families.
Emulator: returns the IPv4 wording for the IPv6 case — "The CIDR '2600:1f00:0:e900::/64' conflicts with another subnet" (error code matched; only the message diverges).
Why: a client that branches on the refusal text, or that logs which address family conflicted, cannot tell an IPv6 overlap from an IPv4 overlap, and message assertions written against AWS fail.
Fix: the CreateSubnet validation that detects an overlapping subnet CIDR — it must select the per-family wording and emit the IPv6 qualifier when the conflicting block is the requested Ipv6CidrBlock.
Traces (failing check ids): ec2.create-subnet-ipv6-cidr-overlap-and-non-64-prefix-rejected.

=== Cause 4 of 5: DescribeLockedSnapshots refuses a malformed SnapshotIds entry with the wrong error class and message ===
AWS: Smithy — DescribeLockedSnapshots.SnapshotIds targets SnapshotIdStringList and carries NO length or pattern constraint in the model (unlike MaxResults, range 5..1000, which the SDK validates before the request leaves the client), so a malformed member is rejected by the service itself. The recording shows HTTP 400 with error code InvalidRequest and the constraint-walk message "1 validation error detected: Value '[<members>]' at 'snapshotIds' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 64, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: ^snap-[0-9a-f]+$]" — all of that is fixed text except the bracketed member list, which is echoed from the request, and the member name 'snapshotIds'.
Emulator: answers error code InvalidSnapshotID.Malformed with its own sentence "Value (not-a-real-snapshot-id) for snapshot ID is invalid."
Why: the refusal is in the wrong class — a client retry/branch keyed on InvalidRequest (a request-shape validation failure) never fires, and callers that surface AWS's validation sentence to users show different text. The documented success contract of the operation (200, a single body list field, DryRunOperation on DryRun) is reached, so only the refusal class diverges.
Fix: the DescribeLockedSnapshots handler's input validation — it must apply the snapshot-id member constraint walk and emit InvalidRequest with the validation-error message, not the snapshot-id malformed classification.
Traces (failing check ids): ec2.describe-locked-snapshots-contract ("expected InvalidRequest, got 'InvalidSnapshotID.Malformed' ('Value (not-a-real-snapshot-id) for snapshot ID is invalid.')").

=== Cause 5 of 5: the AssignIpv6Addresses not-found message names the wire member instead of the resource ===
AWS: recorded behavior only (AssignIpv6Addresses models no operation errors; Smithy: NetworkInterfaceId is the required input member, wire name networkInterfaceId). A well-formed but nonexistent network-interface id is refused with the message "The interface ID '<eni-id>' does not exist" — fixed text "The interface ID '" ... "' does not exist", with the eni id taken from the request.
Emulator: answers "The networkInterface ID '<eni-id>' does not exist" — it renders the wire member name networkInterfaceId where AWS says "interface".
Why: message assertions and user-facing error text diverge from AWS for the not-found boundary of this operation; the error code and status are reached, only the wording is emulator-authored.
Fix: the AssignIpv6Addresses handler's not-found refusal wording (the shared network-interface resolution error text it emits).
Traces (failing check ids): ec2.op-contract-assignIpv6Addresses ("AssertionError: The networkInterface ID 'eni-00000000000000000' does not exist" against the expected "The interface ID 'eni-00000000000000000' does not exist").

## Evidence
All five causes are grounded in failing checks of the replayed behavioral suite (service heading `### ec2`). Expected vs actual, per cause:

Cause 1 — CreateSecurityGroup default egress in a dual-stack VPC.
  Expected (AWS, recorded): DescribeSecurityGroupRules for a brand-new group in a VPC with an IPv4 CIDR and an associated IPv6 CIDR returns egress rules {('-1','0.0.0.0/0'), ('-1','::/0')} and no ingress rules.
  Actual (emulator): egress rules [('-1','0.0.0.0/0')] only.
  Check output: "AssertionError: a group created in a dual-stack VPC must come with all-protocol egress for BOTH families, got [('-1', '0.0.0.0/0')] in sg-00000000000000102" and "AssertionError: the server group must come with all-protocol egress for BOTH families, got [('-1', '0.0.0.0/0')] in sg-00000000000000101". (The sg ids are per-run values, not a requirement.)

Cause 2 — CreateRoute in an egress-only table.
  Expected (AWS, recorded): HTTP 400, error code OperationNotPermitted for CreateRoute(RouteTableId=<table whose ::/0 IPv6 next hop is an egress-only internet gateway>, DestinationIpv6CidrBlock=2001:db8::/32, GatewayId=<internet gateway>).
  Actual (emulator): HTTP 200, body {"Return": true}.
  Check output: "AssertionError: expected this call to be rejected, but it SUCCEEDED: {'Return': True, 'ResponseMetadata': {... 'HTTPStatusCode': 200 ...}}". (RequestId/date are per-run values.)

Cause 3 — CreateSubnet IPv6 overlap message.
  Expected (AWS): message "The IPv6 CIDR '<requested Ipv6CidrBlock>' conflicts with another subnet".
  Actual (emulator): "The CIDR '<requested Ipv6CidrBlock>' conflicts with another subnet".
  Check output: "AssertionError: expected message \"The IPv6 CIDR '2600:1f00:0:e900::/64' conflicts with another subnet\", got \"The CIDR '2600:1f00:0:e900::/64' conflicts with another subnet\"". (The CIDR is the request's value filling the template.)

Cause 4 — DescribeLockedSnapshots malformed SnapshotIds.
  Expected (AWS): code InvalidRequest, message "1 validation error detected: Value '[<members>]' at 'snapshotIds' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 64, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: ^snap-[0-9a-f]+$]".
  Actual (emulator): code InvalidSnapshotID.Malformed, message "Value (not-a-real-snapshot-id) for snapshot ID is invalid."
  Check output: "AssertionError: expected InvalidRequest, got 'InvalidSnapshotID.Malformed' ('Value (not-a-real-snapshot-id) for snapshot ID is invalid.')".

Cause 5 — AssignIpv6Addresses not-found message.
  Expected (AWS): "The interface ID '<eni-id>' does not exist".
  Actual (emulator): "The networkInterface ID '<eni-id>' does not exist".
  Check output: "AssertionError: The networkInterface ID 'eni-00000000000000000' does not exist" (raised against the expected "The interface ID 'eni-00000000000000000' does not exist").

Model grounding used: Smithy ec2 (com-amazonaws-ec2-amazonec2) — CreateSecurityGroup, CreateRoute, AssignIpv6Addresses and DescribeLockedSnapshots declare no operation-specific errors (EC2 query common errors only); DescribeLockedSnapshots.MaxResults has range 5..1000 while SnapshotIds (SnapshotIdStringList) has no member constraint; AssignIpv6Addresses.NetworkInterfaceId is required with wire name networkInterfaceId; CreateRoute offers GatewayId and EgressOnlyInternetGatewayId as alternative next hops alongside DestinationIpv6CidrBlock.

## Steps to Reproduce
Replay these behavioral checks against the emulator (all under the suite's `### ec2` heading):

Cause 1 — ec2.dipv6-guest-ipv6-egress-flows-through-the-egress-only-gateway-and-stops-when-its-route-is-removed, ec2.dipv6-revoking-the-ipv6-security-group-rule-leaves-ipv6-blocked-while-ipv4-still-flows:
  1. CreateVpc with an IPv4 CIDR and AmazonProvidedIpv6CidrBlock=true; wait for the IPv6 association.
  2. CreateSecurityGroup in that VPC (no rules supplied).
  3. DescribeSecurityGroupRules filtered by group-id. Expect two egress rules, ('-1','0.0.0.0/0') and ('-1','::/0'), and no ingress rules. The emulator returns only the IPv4 egress rule.

Cause 2 — ec2.dipv6-inbound-ipv6-from-another-vpc-is-blocked-by-the-egress-only-gateway-while-outbound-succeeds:
  1. Create a dual-stack VPC, an internet gateway (attached) and an egress-only internet gateway.
  2. CreateRouteTable in the VPC; CreateRoute 0.0.0.0/0 -> internet gateway; CreateRoute ::/0 -> egress-only internet gateway.
  3. CreateRoute(RouteTableId=<that table>, DestinationIpv6CidrBlock="2001:db8::/32", GatewayId=<the internet gateway>). Expect HTTP 400 OperationNotPermitted; the emulator answers 200 {"Return": true}.
  4. DescribeRouteTables: the IPv4 default via the internet gateway must still be present and unchanged.

Cause 3 — ec2.create-subnet-ipv6-cidr-overlap-and-non-64-prefix-rejected:
  1. Create a dual-stack VPC; CreateSubnet with an IPv4 CIDR and an IPv6 /64 out of the VPC's block.
  2. CreateSubnet again with a fresh IPv4 CIDR but the SAME Ipv6CidrBlock. Expect the message "The IPv6 CIDR '<that block>' conflicts with another subnet"; the emulator omits "IPv6".

Cause 4 — ec2.describe-locked-snapshots-contract:
  1. DescribeLockedSnapshots(MaxResults=5) — 200, one body list field, NextToken empty on a short page (this part passes).
  2. DescribeLockedSnapshots(SnapshotIds=["not-a-real-snapshot-id"]). Expect code InvalidRequest with the "1 validation error detected: ... at 'snapshotIds' ..." message; the emulator answers InvalidSnapshotID.Malformed with its own sentence.

Cause 5 — ec2.op-contract-assignIpv6Addresses:
  1. Create a dual-stack VPC and an IPv6-enabled subnet, create an ENI, AssignIpv6Addresses on it (this part passes).
  2. AssignIpv6Addresses(NetworkInterfaceId="eni-00000000000000000", Ipv6AddressCount=1) for a well-formed, nonexistent ENI. Expect the message "The interface ID 'eni-00000000000000000' does not exist"; the emulator says "The networkInterface ID '...' does not exist".
