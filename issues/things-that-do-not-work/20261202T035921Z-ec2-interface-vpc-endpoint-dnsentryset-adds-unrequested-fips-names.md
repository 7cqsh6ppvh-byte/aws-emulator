Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-ssm-interface-endpoint-private-dns-converges-to-available-and-deletes-to-not-found
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-ssm-interface-endpoint-private-dns-converges-to-available-and-deletes-to-not-found ec2-catalog-describe-vpc-endpoint-services
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|CreateVpcEndpoint|2xx->2xx|$.CreateVpcEndpointResponse.vpcEndpoint.dnsEntrySet.item[*]
Issue-Key: ec2|DescribeVpcEndpoints|2xx->2xx|$.DescribeVpcEndpointsResponse.vpcEndpointSet.item.dnsEntrySet.item[*]
Issue-Key: ec2|DescribeVpcEndpointServices|2xx->2xx|$.DescribeVpcEndpointServicesResponse.serviceDetailSet.item.privateDnsNameSet.item
Issue-Related: 20261117T072456Z-ec2-vpc-endpoint-dnsentryset-announces-hostnames-the-emulator.md
Issue-Related: 20261127T205235Z-ec2-describevpcendpointservices-rows-carry-minted-serviceids-and-omitted.md
Issue-Related: 20261128T004145Z-ec2-describevpcendpointservices-serves-a-divergent-aws-managed-endpoint.md
Issue-Commit: 97617084dc08820c199a20ca08f1c2c17ed2605b

# Interface VPC endpoint dnsEntrySet adds unrequested FIPS names and the endpoint-service catalog row diverges

> _Note: this issue was identified against the code base at commit `97617084dc08820c199a20ca08f1c2c17ed2605b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateVpcEndpoint

## Description
The VPC-endpoint DNS projection and the AWS-managed endpoint-service catalog both diverge. These replay keys are net-new: the open issues 20261127T205235Z-ec2-describevpcendpointservices-rows-carry-minted-serviceids-and-omitted.md, 20261128T004145Z-ec2-describevpcendpointservices-serves-a-divergent-aws-managed-endpoint.md and 20261129T051558Z-ec2-static-reference-catalogs-serve-synthesized-rows-instead.md describe neighbouring faults but carry none of these three steps. 3 causes.

Cause 1 of 3: CreateVpcEndpoint returns extra FIPS dnsEntry rows (fixture ec2-ssm-interface-endpoint-private-dns-converges-to-available-and-deletes-to-not-found, step task#5).
AWS: Smithy VpcEndpoint.dnsEntrySet is a list of DnsEntry{dnsName, hostedZoneId}. For an interface endpoint with private DNS enabled AWS returns exactly the endpoint's own regional and zonal vpce names plus the service's public names the service catalog lists for it — for the ssm service in the recording that is four entries (vpce-<id>-<hash>.ssm.<region>.vpce.amazonaws.com, the zonal variant, ssm.<region>.amazonaws.com, ssm.<region>.api.aws). No -fips entry is returned for that service.
Emulator: emits six entries, adding ssm-fips.<region>.amazonaws.com and ssm-fips.<region>.api.aws (hostedZoneId 'ZONEIDPENDING'), and builds the endpoint-specific names under the suffix .vpce.localhost instead of the AWS form <service>.<region>.vpce.amazonaws.com — a host the emulator announces that is not the one AWS publishes for the endpoint.
Why: a client that wires private DNS (or asserts on the entry count/order, e.g. CloudFormation Fn::GetAtt DnsEntries) gets two names AWS never returns and a vpce name in a domain no resolver will serve, so the endpoint's DNS wiring cannot be reproduced.
Fix: the CreateVpcEndpoint handler's dnsEntrySet construction (the per-service DNS-name table it reads, which must not synthesize -fips variants) and the vpce DNS-name formatter.

Cause 2 of 3: the same extra FIPS rows persist on the read path (same fixture, step task#6, DescribeVpcEndpoints).
AWS: DescribeVpcEndpoints returns the dnsEntrySet the endpoint was created with — the same four entries, with real hosted-zone ids.
Emulator: the stored endpoint carries the two extra ssm-fips entries (hostedZoneId Z00000000000EF / Z00000000000F0) and the .vpce.localhost suffix, so the divergence is in state, not only in the create response.
Why: a reader polling the endpoint to 'available' before configuring DNS consumes the wrong entry set for the life of the endpoint.
Fix: the VPC-endpoint state record written by CreateVpcEndpoint plus the DescribeVpcEndpoints serializer.

Cause 3 of 3: DescribeVpcEndpointServices serves a divergent catalog row (fixture ec2-catalog-describe-vpc-endpoint-services, step task#2).
AWS: Smithy ServiceDetail members — privateDnsNameSet (PrivateDnsDetailsSet), serviceId, vpcEndpointPolicySupported (boolean), baseEndpointDnsNameSet (ValueStringList). For the recorded AWS-managed service the row has exactly one privateDnsName entry (codecatalyst.global.api.aws), vpcEndpointPolicySupported false, the published serviceId, and baseEndpointDnsNames in the <service>.<region>.vpce.amazonaws.com form.
Emulator: privateDnsNameSet carries two entries (adding the -fips name), vpcEndpointPolicySupported 'true', a locally minted serviceId, and baseEndpointDnsNameSet entries under .vpce.localhost.
Why: a client that selects an endpoint service by policy support, or that resolves the service's private DNS name, is told a service supports endpoint policies when it does not and is handed a FIPS name AWS does not list for it.
Fix: the AWS-managed endpoint-service reference catalog behind DescribeVpcEndpointServices and its serializer.

Traces: cause 1 in Issue-Trace/Issue-Step, causes 2-3 in trace_ids.

## Evidence
Cause 1 (ec2-ssm-interface-endpoint-private-dns-converges-to-available-and-deletes-to-not-found#task#5, 200 vs 200): $.CreateVpcEndpointResponse.vpcEndpoint.dnsEntrySet.item[4] extra (expected None, got {'dnsName': 'ssm-fips.us-west-2.amazonaws.com', 'hostedZoneId': 'ZONEIDPENDING'}); item[5] extra (ssm-fips.us-west-2.api.aws); item[0].dnsName host_not_own (expected vpce-<id>-<hash>.ssm.us-west-2.vpce.amazonaws.com, got vpce-...-....ssm.us-west-2.vpce.localhost); item[1].dnsName likewise.
Cause 2 (same fixture #task#6, DescribeVpcEndpoints, 200 vs 200): $.DescribeVpcEndpointsResponse.vpcEndpointSet.item.dnsEntrySet.item[4]/[5] extra (ssm-fips.us-west-2.amazonaws.com / ssm-fips.us-west-2.api.aws); item[0]/[1].dnsName host_not_own (expected ...ssm.us-west-2.vpce.amazonaws.com, got ...ssm.us-west-2.vpce.localhost).
Cause 3 (ec2-catalog-describe-vpc-endpoint-services#task#2, 200 vs 200): serviceDetailSet.item.privateDnsNameSet.item type_mismatch (expected a single {'privateDnsName': 'codecatalyst.global.api.aws'}, got a 2-element list adding 'codecatalyst-fips.global.api.aws'); serviceDetailSet.item.vpcEndpointPolicySupported expected 'false', got 'true'; serviceDetailSet.item.serviceId expected the published id, got a minted one; baseEndpointDnsNameSet.item host_not_own (expected codecatalyst.us-west-2.vpce.amazonaws.com, got codecatalyst.us-west-2.vpce.localhost).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture ec2-ssm-interface-endpoint-private-dns-converges-to-available-and-deletes-to-not-found step task#5: CreateVpcEndpoint for the ssm interface service with private DNS — compare dnsEntrySet against the recorded four entries.
3. Replay step task#6 of the same fixture (DescribeVpcEndpoints) and see the same two extra ssm-fips entries in stored state.
4. Replay fixture ec2-catalog-describe-vpc-endpoint-services step task#2 and compare the serviceDetailSet row's privateDnsNameSet, vpcEndpointPolicySupported, serviceId and baseEndpointDnsNameSet.
