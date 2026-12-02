Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.asvpce-streaming-vpce-round-trips-interface-shape ec2.ec2-iot-data-interface-endpoint-pins-ipv4-and-zonal-dns-entries ec2.interface-endpoint-regional-dns-name-resolves-to-its-network-interface-addresses appstream__ec2.e2e-appstream-stack-with-streaming-vpce-lifecycle
Issue-Key: ec2.asvpce-streaming-vpce-round-trips-interface-shape|run#24|AssertionError|assert len(dns) == want_count, (
Issue-Key: ec2.ec2-iot-data-interface-endpoint-pins-ipv4-and-zonal-dns-entries|run#22|AssertionError|assert marker in name, (
Issue-Key: ec2.interface-endpoint-regional-dns-name-resolves-to-its-network-interface-addresses|_claim#2|AssertionError|assert len(regional) == 1, f"expected one Regional DNS name, entries were {endpoint['DnsEntries']!r}"
Issue-Key: appstream__ec2.e2e-appstream-stack-with-streaming-vpce-lifecycle|phase#7|AssertionError|raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
Issue-Commit: 5a3ae73e2d2c3345affb720d676a0ed31aeb0d86

# Interface VPC endpoint DnsEntries on the create/read path publish the literal '127.0.0.1' as DnsName instead of the endpoint's regional, zonal and private DNS names

> _Note: this issue was identified against the code base at commit `5a3ae73e2d2c3345affb720d676a0ed31aeb0d86`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeVpcEndpoints

## Description
One net-new root cause in EC2's interface-VPC-endpoint DNS projection, on the CreateVpcEndpoint/DescribeVpcEndpoints path (no ModifyVpcEndpoint widening involved).

Cause 1 of 1: every DnsEntry an interface VPC endpoint publishes carries an IPv4 loopback literal, '127.0.0.1', in its DnsName member. No regional name, no per-Availability-Zone zonal name and no advertised private DNS name is ever published, and the entry count does not follow the endpoint's shape either.
Failing check ids: ec2.asvpce-streaming-vpce-round-trips-interface-shape, ec2.ec2-iot-data-interface-endpoint-pins-ipv4-and-zonal-dns-entries, ec2.interface-endpoint-regional-dns-name-resolves-to-its-network-interface-addresses, appstream__ec2.e2e-appstream-stack-with-streaming-vpce-lifecycle (that last one is listed by the suite under the `appstream__ec2` heading, but it fails on the same EC2 field and the same EC2 handler; it is bundled here rather than filed as a second work item for one cause).

AWS: Smithy com.amazonaws.ec2#VpcEndpoint.DnsEntries (wire member `dnsEntrySet`) is a list of com.amazonaws.ec2#DnsEntry{DnsName (wire `dnsName`), HostedZoneId (wire `hostedZoneId`)}; DnsEntry is documented "Describes a DNS entry" and DnsName "The DNS name". For an INTERFACE endpoint AWS publishes resolvable DNS *host names*, never addresses:
  - exactly one endpoint-wide regional name of the form `<vpce-id>-<hash>.<service-labels>.<region>.vpce.amazonaws.com`;
  - exactly one zonal name per Availability Zone the endpoint occupies, of the form `<vpce-id>-<hash>-<az>.<service-labels>.<region>.vpce.amazonaws.com`, i.e. the AZ appears as a trailing component of the first label and the regional and zonal names share one `.<service-labels>.<region>.vpce.` suffix;
  - when PrivateDnsEnabled is true, additionally one entry per private DNS name the endpoint service advertises in DescribeVpcEndpointServices ServiceDetails[].PrivateDnsNames[].PrivateDnsName (for com.amazonaws.<region>.appstream.streaming that is streaming.appstream.<region>.amazonaws.com, streaming.appstream.<region>.api.aws and their -fips siblings).
So the published entry count is 1 + (one per occupied subnet/AZ) + (one per advertised private name when private DNS is on), and all entries of one endpoint share a single HostedZoneId. The `<vpce-id>`, `<hash>` and DNS suffix are environment-specific values that fill that template; the label structure and the per-zone/per-private-name coverage are the requirement. PrivateDnsEnabled omitted on an AWS-owned service defaults to true. (Reference: https://docs.aws.amazon.com/vpc/latest/privatelink/create-interface-endpoint.html)

Emulator: CreateVpcEndpoint(VpcEndpointType='Interface', ...) is accepted and the endpoint converges to State='available' with the right VpcId, ServiceName, SubnetIds, Groups, RouteTableIds=[], RequesterManaged=false, one ENI per subnet and the create-time tags — all of that matches AWS. But DescribeVpcEndpoints then returns a DnsEntries list in which EVERY DnsName is the bare address '127.0.0.1'. The replay output records:
  - ['127.0.0.1', '127.0.0.1', '127.0.0.1', '127.0.0.1'] for the private-DNS AppStream streaming endpoint in one subnet (AWS: 6 entries — 1 regional + 1 zonal + 4 advertised private names);
  - [{'DnsName': '127.0.0.1', 'HostedZoneId': 'Z0000000000102'} x 3] for the regional-DNS-name check (AWS: a single Regional name among the set);
  - '127.0.0.1' where '.data.iot.<region>.vpce.' service labels are required for the iot.data endpoint.
No entry is a DNS name at all, every entry of an endpoint is identical, none starts with the endpoint id, none carries the Availability Zone of its subnet, and none equals an advertised private name. Because the names are indistinguishable, a filter for "the regional entry", "the zonal entry for <az>" or "the advertised private name" matches zero entries where AWS yields exactly one.

Why: a client relying on AWS's behavior cannot use PrivateLink DNS at all. Resolving the endpoint's regional vpce name, pinning traffic to a zone through the zonal name (the documented way to keep in-zone traffic in-zone), creating a Route 53 CNAME/alias to the published name, asserting that a private-DNS endpoint claims the service's advertised private names (which is what AppStream's STREAMING access endpoint depends on), or consuming CloudFormation's Fn::GetAtt DnsEntries on AWS::EC2::VPCEndpoint all read an address literal where a resolvable host name is modeled. Code that counts entries per zone or per private name sees 0 instead of 1, and code that hands the value to a resolver or a hosted-zone record gets an IP where a name belongs — so the endpoint looks created but is unreachable by name.

Related open issues that do NOT cover this (the suite marked none of these four checks as owned): 20261202T101941Z-ec2-lambda-s3-sqs-interface-vpc-endpoint-dnsentries-publish-the-loopback-ip.md reports the same loopback literal but only on the ModifyVpcEndpoint subnet-widening path and only for the missing zonal name; 20261202T035921Z-ec2-interface-vpc-endpoint-dnsentryset-adds-unrequested-fips-names.md reports a different output on this field (well-formed host names minted under a wrong `.vpce.localhost` suffix plus unrequested -fips rows); 20261127T205541Z-athena-codebuild-dynamodb-ec2-ecs-kinesi-cloudformation-rejects-fn-getatt-dnsentries-on-aws-ec2.md is about the CloudFormation schema rejecting the attribute, not about its value. This finding is the create/read path emitting an IPv4 literal for every entry, with the regional/zonal/private-name structure and the entry count absent.

Fix: the VPC-endpoint DnsEntries construction and the endpoint state it is written into — the DnsEntry formatter used by CreateVpcEndpoint (it must mint the regional host name once, one zonal host name per occupied subnet's Availability Zone, and, when PrivateDnsEnabled resolves to true, one entry per private DNS name the endpoint service advertises, all sharing one HostedZoneId), plus the DescribeVpcEndpoints serializer that projects the stored entry set. The surrounding endpoint behavior (acceptance, State convergence, SubnetIds/Groups/RouteTableIds/RequesterManaged/PrivateDnsEnabled defaulting, ENI allocation and placement, tags) is already correct and should not be touched.

Traces: the four failing checks listed above are examples of this one cause.

## Evidence
Check ec2.asvpce-streaming-vpce-round-trips-interface-shape — verdict mismatch.
  Expected (AWS): for an Interface endpoint on com.amazonaws.<region>.appstream.streaming with PrivateDnsEnabled omitted (so true) in one subnet, DnsEntries has 1 + 1 + len(ServiceDetails[0].PrivateDnsNames) = 6 entries: the regional vpce name, one zonal vpce name whose first label ends in the subnet's AZ, and every advertised private name.
  Actual (emulator): AssertionError: a private-DNS endpoint carries a regional entry, one zonal entry per subnet and one entry per advertised private name (6); it carries ['127.0.0.1', '127.0.0.1', '127.0.0.1', '127.0.0.1'].

Check ec2.ec2-iot-data-interface-endpoint-pins-ipv4-and-zonal-dns-entries — verdict mismatch.
  Expected (AWS): two entries, each starting with the endpoint id and containing the service/region labels '.data.iot.<region>.vpce.', one of them qualified with '-<az>' before that suffix, both under one HostedZoneId.
  Actual (emulator): AssertionError: the published DNS name '127.0.0.1' does not carry the service labels '.data.iot.us-west-2.vpce.'.

Check ec2.interface-endpoint-regional-dns-name-resolves-to-its-network-interface-addresses — verdict mismatch.
  Expected (AWS): exactly one Regional DNS name in DnsEntries, resolvable to the endpoint ENI addresses.
  Actual (emulator): AssertionError: expected one Regional DNS name, entries were [{'DnsName': '127.0.0.1', 'HostedZoneId': 'Z0000000000102'}, {'DnsName': '127.0.0.1', 'HostedZoneId': 'Z0000000000102'}, {'DnsName': '127.0.0.1', 'HostedZoneId': 'Z0000000000102'}].

Check appstream__ec2.e2e-appstream-stack-with-streaming-vpce-lifecycle — verdict mismatch (listed by the suite under the appstream__ec2 heading; the failing field is EC2's).
  Expected (AWS): the private-DNS streaming endpoint claims every name DescribeVpcEndpointServices advertises for com.amazonaws.<region>.appstream.streaming — ['streaming.appstream-fips.<region>.amazonaws.com', 'streaming.appstream-fips.<region>.api.aws', 'streaming.appstream.<region>.amazonaws.com', 'streaming.appstream.<region>.api.aws'] — among its DnsEntries.
  Actual (emulator): AssertionError: [phase 2/4 solve] the endpoint must claim every advertised private name ['streaming.appstream-fips.us-west-2.amazonaws.com', 'streaming.appstream-fips.us-west-2.api.aws', 'streaming.appstream.us-west-2.amazonaws.com', 'streaming.appstream.us-west-2.api.aws']; its DnsEntries are ['127.0.0.1', '127.0.0.1', '127.0.0.1', '127.0.0.1'].

In all four the host names shown ('streaming.appstream...', '.data.iot.<region>.vpce.') are the AWS-defined label structure for the service and region taken from the request; the vpce id, hash, DNS suffix and the HostedZoneId value are environment-specific and are not themselves the requirement. The requirement violated is that DnsName is a DNS host name covering the regional, per-zone and advertised-private-name set — not an address.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite (simparity-behavioral-aws-v1); checks ec2.asvpce-streaming-vpce-round-trips-interface-shape, ec2.ec2-iot-data-interface-endpoint-pins-ipv4-and-zonal-dns-entries, ec2.interface-endpoint-regional-dns-name-resolves-to-its-network-interface-addresses and appstream__ec2.e2e-appstream-stack-with-streaming-vpce-lifecycle all fail on the same field.
2. Or by hand: CreateVpc(CidrBlock='10.91.0.0/26'), ModifyVpcAttribute(EnableDnsHostnames={'Value': True}), CreateSubnet in an Availability Zone that DescribeVpcEndpointServices(ServiceNames=['com.amazonaws.<region>.appstream.streaming']) lists under AvailabilityZones, and a security group in that VPC.
3. CreateVpcEndpoint(VpcId=<vpc>, ServiceName='com.amazonaws.<region>.appstream.streaming', VpcEndpointType='Interface', SubnetIds=[<subnet>], SecurityGroupIds=[<sg>]) with PrivateDnsEnabled omitted.
4. Poll DescribeVpcEndpoints(VpcEndpointIds=[<vpce-id>]) until State='available'. PrivateDnsEnabled reads back true and one ENI is allocated in the subnet — correct.
5. Read VpcEndpoints[0].DnsEntries: every DnsName is '127.0.0.1'. AWS returns 6 entries here: one regional vpce host name, one zonal vpce host name whose first label ends in '-<az>', and the four private DNS names DescribeVpcEndpointServices advertises for that service.
6. Repeat with ServiceName='com.amazonaws.<region>.iot.data', PrivateDnsEnabled=False, IpAddressType='ipv4' and one subnet: AWS returns two entries, both starting with the endpoint id and containing '.data.iot.<region>.vpce.', one of them carrying '-<az>' before that suffix; the emulator returns '127.0.0.1' for both.
