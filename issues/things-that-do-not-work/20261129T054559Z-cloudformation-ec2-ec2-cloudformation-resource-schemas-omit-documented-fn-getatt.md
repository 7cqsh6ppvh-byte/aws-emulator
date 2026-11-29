Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2.cfn-cidr-computed-blocks-accepted-by-ec2-and-bad-count-rejected cloudformation__ec2.deploy-ec2-interface-vpc-endpoint-dns-entries-match-getatt-and-delete cloudformation__ec2.deploy-vpc-subnet-getatt-values-match-ec2-describe cloudformation__ec2.deploy-subnet-ipv6-getatt-on-ipv4-subnet-rejected-and-rolled-back
Issue-Key: cloudformation__ec2.cfn-cidr-computed-blocks-accepted-by-ec2-and-bad-count-rejected|run#9|AssertionError|assert stack["StackStatus"] == "CREATE_COMPLETE", (
Issue-Key: cloudformation__ec2.deploy-ec2-interface-vpc-endpoint-dns-entries-match-getatt-and-delete|run#9|AssertionError|assert stack["StackStatus"] == "CREATE_COMPLETE", (
Issue-Key: cloudformation__ec2.deploy-vpc-subnet-getatt-values-match-ec2-describe|run#7|AssertionError|assert stack["StackStatus"] == "CREATE_COMPLETE", f"create ended {stack['StackStatus']!r}"
Issue-Key: cloudformation__ec2.deploy-subnet-ipv6-getatt-on-ipv4-subnet-rejected-and-rolled-back|run#6|AssertionError|assert control["StackStatus"] == "CREATE_COMPLETE", f"control stack ended {control['StackStatus']!r}"
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# EC2 CloudFormation resource schemas omit documented Fn::GetAtt attributes, so valid templates roll back with "Requested attribute ... does not exist in schema"

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: the emulator's resource schemas for AWS::EC2::VPC, AWS::EC2::Subnet, AWS::EC2::NetworkInterface and AWS::EC2::VPCEndpoint do not declare attributes those types publish, so any template whose Outputs/properties read them fails provisioning and the stack rolls back.

AWS: these attributes are readable with Fn::GetAtt and resolve against EC2's own view of the resource — AWS::EC2::VPC: CidrBlock, CidrBlockAssociations, Ipv6CidrBlocks (an empty list on an IPv4-only VPC), DefaultNetworkAcl, DefaultSecurityGroup, VpcId; AWS::EC2::Subnet: SubnetId, CidrBlock, AvailabilityZone, AvailabilityZoneId, NetworkAclAssociationId, VpcId; AWS::EC2::NetworkInterface: PrimaryPrivateIpAddress; AWS::EC2::VPCEndpoint: DnsEntries. Recorded behavior only for the resource-schema surface (the attribute set is CloudFormation registry metadata, not the EC2 Smithy model): in the recordings these stacks reach CREATE_COMPLETE and the outputs equal what DescribeVpcs/DescribeSubnets/DescribeNetworkInterfaces/DescribeVpcEndpoints report; Fn::GetAtt of Ipv6CidrBlocks on an IPv4-only VPC resolves to the empty list.

Emulator: the create fails before the resource is usable and the stack ends ROLLBACK_COMPLETE with the reason "Requested attribute <Attribute> does not exist in schema for <AWS::Service::Type>" — fixed text "Requested attribute" / "does not exist in schema for" with the attribute name and resource type taken from the template. Confirmed verbatim for PrimaryPrivateIpAddress on AWS::EC2::NetworkInterface and DnsEntries on AWS::EC2::VPCEndpoint; the two VPC/Subnet stacks roll back on the same templates (Hypothesis: the same missing-attribute refusal, for the VPC/Subnet attributes listed above).

Why: a client cannot deploy ordinary networking templates at all — every CDK/CFN stack that exports a subnet's AvailabilityZoneId, a VPC's default security group, an interface endpoint's DnsEntries or an ENI's primary private IP is refused and rolled back, instead of returning the value EC2 reports.

Fix: the CloudFormation resource-schema/attribute registry for the AWS::EC2::* types (the GetAtt resolution table used while provisioning), plus the wiring that reads each value back from EC2 state.

Traces: cloudformation__ec2.cfn-cidr-computed-blocks-accepted-by-ec2-and-bad-count-rejected; cloudformation__ec2.deploy-ec2-interface-vpc-endpoint-dns-entries-match-getatt-and-delete; cloudformation__ec2.deploy-vpc-subnet-getatt-values-match-ec2-describe; cloudformation__ec2.deploy-subnet-ipv6-getatt-on-ipv4-subnet-rejected-and-rolled-back (its IPv4-only VPC control stack, which must reach CREATE_COMPLETE with Ipv6 output "").

## Evidence
cfn-cidr-computed-blocks-accepted-by-ec2-and-bad-count-rejected — AssertionError: the Fn::Cidr stack ended 'ROLLBACK_COMPLETE': 'Requested attribute PrimaryPrivateIpAddress does not exist in schema for AWS::EC2::NetworkInterface'.

deploy-ec2-interface-vpc-endpoint-dns-entries-match-getatt-and-delete — AssertionError: stack ended 'ROLLBACK_COMPLETE' ('Requested attribute DnsEntries does not exist in schema for AWS::EC2::VPCEndpoint'), expected 'CREATE_COMPLETE'.

deploy-vpc-subnet-getatt-values-match-ec2-describe — AssertionError: create ended 'ROLLBACK_COMPLETE' for a stack whose Outputs GetAtt Vpc.VpcId/CidrBlock/CidrBlockAssociations/Ipv6CidrBlocks/DefaultNetworkAcl/DefaultSecurityGroup and Subnet.SubnetId/CidrBlock/AvailabilityZone/AvailabilityZoneId/NetworkAclAssociationId/VpcId.

deploy-subnet-ipv6-getatt-on-ipv4-subnet-rejected-and-rolled-back — AssertionError: control stack ended 'ROLLBACK_COMPLETE'; the control stack outputs Fn::GetAtt [Vpc, Ipv6CidrBlocks] on an IPv4-only VPC and must reach CREATE_COMPLETE with that output empty.

## Steps to Reproduce
1. CreateStack with an AWS::EC2::VPC and an AWS::EC2::Subnet and Outputs that Fn::GetAtt Vpc.Ipv6CidrBlocks, Vpc.DefaultSecurityGroup, Subnet.AvailabilityZoneId and Subnet.NetworkAclAssociationId.
2. Wait for a terminal status: the emulator reports ROLLBACK_COMPLETE instead of CREATE_COMPLETE.
3. Repeat with an AWS::EC2::NetworkInterface output GetAtt PrimaryPrivateIpAddress and with an interface AWS::EC2::VPCEndpoint output GetAtt DnsEntries; DescribeStackEvents shows "Requested attribute <Attr> does not exist in schema for <Type>".
