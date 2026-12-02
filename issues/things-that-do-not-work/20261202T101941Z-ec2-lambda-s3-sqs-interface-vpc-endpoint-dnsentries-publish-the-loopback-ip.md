Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__lambda__s3__sqs.interface-endpoint-second-subnet-in-an-occupied-zone-rejected
Issue-Key: ec2__lambda__s3__sqs.interface-endpoint-second-subnet-in-an-occupied-zone-rejected|run#21|AssertionError|assert len(zonal) == 1, (
Issue-Commit: ae5d56f4211deded45c85a08ad01446ca43e0e6b

# Interface VPC endpoint DnsEntries publish the loopback IP literal instead of the regional/zonal vpce DNS names, so no zonal name exists per occupied AZ

> _Note: this issue was identified against the code base at commit `ae5d56f4211deded45c85a08ad01446ca43e0e6b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeVpcEndpoints

## Description
One net-new root cause in EC2's interface-VPC-endpoint DNS projection.

Cause 1 of 1: after an interface endpoint is widened into a second Availability Zone, every DnsEntry it publishes carries an IPv4 loopback literal as its DnsName, so the entry set contains no regional name and no per-zone zonal name.

AWS: Smithy com.amazonaws.ec2#VpcEndpoint.DnsEntries (wire name `dnsEntrySet`) is a list of com.amazonaws.ec2#DnsEntry{DnsName (`dnsName`), HostedZoneId (`hostedZoneId`)}, documented '(Interface endpoint) The DNS entries for the endpoint' and 'The DNS name'. For an interface endpoint AWS publishes DNS *host names*, not addresses: one endpoint-wide regional name of the form `vpce-<endpoint-id>-<hash>.<service>.<region>.vpce.amazonaws.com`, plus one zonal name per Availability Zone the endpoint occupies, of the form `vpce-<endpoint-id>-<hash>-<az>.<service>.<region>.vpce.amazonaws.com` (the AZ name appears as a trailing label component of the first label), plus the service's public/private names when PrivateDnsEnabled is true. The structural requirement is that the occupied-zone set is recoverable from the entry set: an endpoint in two zones yields exactly one zonal entry per zone, each distinguishable by its `-<az>.<service>.<region>.` component. The `<endpoint-id>`, `<hash>` and DNS suffix are environment-specific values that fill that template; the per-zone label structure is the requirement. (Reference: https://docs.aws.amazon.com/vpc/latest/privatelink/create-interface-endpoint.html)

Emulator: ModifyVpcEndpoint with AddSubnetIds naming a subnet in a second zone is accepted (Return=true) and the endpoint converges to State=available with both SubnetIds and two NetworkInterfaceIds, one ENI per subnet — all of that matches AWS. But DescribeVpcEndpoints then returns a three-element DnsEntries list in which every DnsName is the bare address `127.0.0.1`. The replay output records the published set as ['127.0.0.1', '127.0.0.1', '127.0.0.1']. No entry is a DNS name at all, all three are identical, and none carries the Availability Zone of either occupied subnet, so a filter for the zonal name of the newly added zone matches zero entries where AWS yields exactly one.

Why: a client relying on AWS's behavior cannot pin traffic to a zone or wire DNS at all. Selecting the zonal endpoint for an AZ (the documented way to keep in-zone traffic in-zone), resolving the regional vpce name, creating a CNAME to it, or consuming CloudFormation's Fn::GetAtt DnsEntries on AWS::EC2::VPCEndpoint all read an address literal where a resolvable host name is modeled, and the zone-to-name mapping is unrecoverable because the three entries are indistinguishable. Code that counts entries per zone sees 0 instead of 1 and code that hands the value to a resolver or a hosted-zone record gets an IP where a name belongs.

Related but not covering: the open issue 20261202T035921Z-ec2-interface-vpc-endpoint-dnsentryset-adds-unrequested-fips-names.md describes the same field on the create/read path, but its finding is that the vpce names are minted under a `.vpce.localhost` suffix and that extra `-fips` rows are added — i.e. it observes well-formed host names in the wrong domain. This check observes a different output on the same field: no host name at all, an IPv4 literal repeated for every entry, with the per-zone label structure absent. The suite did not mark this check as owned by that issue.

Fix: the VPC-endpoint DnsEntries construction and the state it is written into — the DnsEntry formatter used by CreateVpcEndpoint and by ModifyVpcEndpoint's subnet-widening path (it must emit the regional name once and one zonal name per occupied subnet's Availability Zone, as DNS host names), plus the DescribeVpcEndpoints serializer that projects the stored entry set. The surrounding ModifyVpcEndpoint behavior (the DuplicateSubnetsInSameZone refusal, its message, the unchanged SubnetIds/ENIs on refusal, and the ENI allocation on the accepted widening) is already correct and should not be touched.

## Evidence
Check ec2__lambda__s3__sqs.interface-endpoint-second-subnet-in-an-occupied-zone-rejected, verdict mismatch.

Flow that already matches AWS: CreateVpcEndpoint(VpcEndpointType=Interface, ServiceName=com.amazonaws.<region>.sqs, SubnetIds=[a1], PrivateDnsEnabled=false) -> State=available, SubnetIds=[a1], 1 ENI. ModifyVpcEndpoint(AddSubnetIds=[a2]) where a2 is a second subnet in the zone already occupied -> refused with Error.Code 'DuplicateSubnetsInSameZone' and Error.Message 'Found another VPC endpoint subnet in the availability zone of <subnet-id>. VPC endpoint subnets should be in different availability zones supported by the VPC endpoint service.' (fixed text as quoted; the only variable part is <subnet-id>, taken from the request's AddSubnetIds), leaving SubnetIds=[a1], one ENI, and no ENI in the refused subnet. ModifyVpcEndpoint(AddSubnetIds=[b]) with b in a different zone -> Return=true, endpoint converges to SubnetIds=[a1,b] with two ENIs, one in each subnet.

Diverging assertion:
  AssertionError: the widened endpoint must publish one zonal name for us-west-2b, published ['127.0.0.1', '127.0.0.1', '127.0.0.1']

Expected (AWS): DescribeVpcEndpoints -> VpcEndpoints[0].DnsEntries contains exactly one entry whose DnsName bears the second zone as a label component, i.e. matching `-<az_b>.sqs.<region>.` within a name of the form vpce-<endpoint-id>-<hash>-<az_b>.sqs.<region>.vpce.amazonaws.com, alongside one entry for the first zone and one endpoint-wide regional name.
Actual (emulator): DnsEntries = three entries, each with DnsName '127.0.0.1' — zero entries matching the zonal form for either occupied zone.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite (simparity-behavioral-aws-v1), check ec2__lambda__s3__sqs.interface-endpoint-second-subnet-in-an-occupied-zone-rejected.
2. Or by hand: create a VPC, then three subnets — two (a1, a2) in one Availability Zone offered by the com.amazonaws.<region>.sqs endpoint service and one (b) in a second offered zone — plus a security group allowing TCP 443 from the VPC CIDR.
3. CreateVpcEndpoint(VpcEndpointType='Interface', VpcId=<vpc>, ServiceName='com.amazonaws.<region>.sqs', SubnetIds=[a1], SecurityGroupIds=[<sg>], PrivateDnsEnabled=False) and poll DescribeVpcEndpoints until State != 'pending'.
4. ModifyVpcEndpoint(VpcEndpointId=<id>, AddSubnetIds=[b]) and poll DescribeVpcEndpoints until State='available' with SubnetIds=={a1,b} and two NetworkInterfaceIds.
5. Read VpcEndpoints[0].DnsEntries: every DnsName is '127.0.0.1' and no entry carries the Availability Zone of a1 or of b. AWS returns the endpoint's regional vpce name plus one zonal name per occupied zone, each a DNS host name containing that zone as a label component.
