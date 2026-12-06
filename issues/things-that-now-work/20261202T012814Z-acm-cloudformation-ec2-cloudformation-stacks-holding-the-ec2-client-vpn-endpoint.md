Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm__cloudformation__ec2.deploy-ec2-client-vpn-endpoint-family-round-trip-and-delete
Issue-Key: acm__cloudformation__ec2.deploy-ec2-client-vpn-endpoint-family-round-trip-and-delete|until_raises#32|Timeout|time.sleep(2)
Issue-Commit: 8317bdaec7a0b6f0816fc20f70ba62825d1c2f4d

# CloudFormation stacks holding the EC2 Client VPN endpoint family never settle: the deploy check is killed at its wall-clock budget with no terminal stack status

> _Note: this issue was identified against the code base at commit `8317bdaec7a0b6f0816fc20f70ba62825d1c2f4d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One root cause.

Cause 1 of 1: a CloudFormation stack whose resources are the EC2 Client VPN endpoint family (AWS::EC2::VPC + AWS::EC2::ClientVpnEndpoint + AWS::EC2::ClientVpnAuthorizationRule) never reaches a terminal stack status, so the whole create / read-back / update / delete round trip hangs.

AWS: cloudformation:CreateStack on that template reaches the terminal status CREATE_COMPLETE and DescribeStacks reports it, with Outputs carrying Ref of the VPC and of the endpoint; the Ref of an AWS::EC2::ClientVpnAuthorizationRule is base64 of "<client-vpn-endpoint-id>|<target-network-cidr>|<group-id>" (the group part empty when AuthorizeAllGroups is set). Behind it, ec2:CreateClientVpnEndpoint returns ClientVpnEndpointId plus Status (Smithy com-amazonaws-ec2-amazonec2: CreateClientVpnEndpointResult.ClientVpnEndpointId/Status:ClientVpnEndpointStatus/DnsName; required input members ServerCertificateArn, AuthenticationOptions, ConnectionLogOptions), and an endpoint with no target network association reads Status.Code "pending-associate" through DescribeClientVpnEndpoints (paginated: NextToken/ClientVpnEndpoints, MaxResults range 5..1000, tag filters supported). UpdateStack with the rule dropped reaches UPDATE_COMPLETE and the rule disappears from DescribeClientVpnAuthorizationRules on the same live endpoint. DeleteStack reaches DELETE_COMPLETE, after which ec2:DescribeClientVpnEndpoints refuses with error code InvalidClientVpnEndpointId.NotFound and message "Endpoint <client-vpn-endpoint-id> does not exist" and ec2:DescribeVpcs refuses with InvalidVpcID.NotFound and "The vpc ID '<vpc-id>' does not exist" — in both messages everything outside the identifier is fixed text and the identifier is the one the request named. Recorded behavior only for the per-phase timing: the recording shows every phase settling well inside the check's budget.

Emulator: the check never completes. The replay verdict is a bare wall-clock kill — "Error: Check timed out after 60.0s" — with no graded assertion and therefore no terminal stack status ever observed, no Outputs read and no delete-time refusal exercised. Sibling CloudFormation deploy checks of the same service family run the same create/wait/update/delete shape inside the same per-check budget and pass (acm__cloudformation__ec2__elbv2 2/2, apigateway__cloudformation__ec2__elbv2 2/2), so the stall is specific to this stack's resource set rather than a budget that is too small for CloudFormation flows generally.

Why: a client that provisions a Client VPN endpoint through CloudFormation waits forever. CREATE_COMPLETE never arrives, so the stack's Outputs (the endpoint id and VPC id a template consumer depends on) are never readable, the rule-removing update can never be applied, and the stack cannot be torn down — the resources leak and every downstream Client VPN assertion is unobservable.

Fix: CloudFormation's provisioning path for AWS::EC2::ClientVpnEndpoint and AWS::EC2::ClientVpnAuthorizationRule — the stack resource handlers and the state transition that drives DescribeStacks to a terminal status — together with the EC2 handlers they call (CreateClientVpnEndpoint, AuthorizeClientVpnIngress/RevokeClientVpnIngress) and the stack-delete path that must release the endpoint before its VPC.

Related but not covering this: open issue 20261022T235108Z-ec2-the-whole-ec2-client-vpn-and-enclave-certificate.md records acm:ImportCertificate answering 501 and two EC2 Client VPN describe stubs; it carries only ec2.* check ids and no CloudFormation path, and it does not carry this check's replay key.

Traces: acm__cloudformation__ec2.deploy-ec2-client-vpn-endpoint-family-round-trip-and-delete.

## Evidence
Replayed verdict: [mismatch] acm__cloudformation__ec2.deploy-ec2-client-vpn-endpoint-family-round-trip-and-delete — "Error: Check timed out after 60.0s" (no traceback, no assertion reached; the check was killed from outside).

Expected (AWS): DescribeStacks on the created stack reports StackStatus "CREATE_COMPLETE"; Outputs carry VpcId and EndpointId; DescribeClientVpnEndpoints filtered on the run's tag returns exactly that endpoint with VpcId = the stack's VPC, ClientCidrBlock = the templated client CIDR, ServerCertificateArn = the imported certificate ARN, AuthenticationOptions = [{Type: certificate-authentication, MutualAuthentication: {ClientRootCertificateChain: <cert arn>}}], ConnectionLogOptions = {Enabled: false, IncludeAuthorizationPolicyContext: false} and Status.Code "pending-associate"; the authorization rule's Ref equals base64("<endpoint-id>|<target-cidr>|"); the rule-dropping UpdateStack ends "UPDATE_COMPLETE" and leaves DescribeClientVpnAuthorizationRules empty on the live endpoint; DeleteStack ends "DELETE_COMPLETE", after which DescribeClientVpnEndpoints answers 400 InvalidClientVpnEndpointId.NotFound "Endpoint <endpoint-id> does not exist" and DescribeVpcs answers 400 InvalidVpcID.NotFound "The vpc ID '<vpc-id>' does not exist".

Actual (emulator): none of the above was ever observed — the flow does not reach a terminal stack status within the check's wall clock.

## Steps to Reproduce
1. Replay acm__cloudformation__ec2.deploy-ec2-client-vpn-endpoint-family-round-trip-and-delete against the emulator.
2. Minimal repro: acm:ImportCertificate a self-signed RSA-2048 PEM certificate+key and keep the returned CertificateArn. 3. cfn:CreateStack with a template whose Resources are {Vpc: AWS::EC2::VPC with CidrBlock 10.96.0.0/16}, {Endpoint: AWS::EC2::ClientVpnEndpoint with ClientCidrBlock 10.199.0.0/22, ServerCertificateArn = that ARN, AuthenticationOptions [{Type: certificate-authentication, MutualAuthentication {ClientRootCertificateChainArn: that ARN}}], ConnectionLogOptions {Enabled: false}, VpcId {Ref: Vpc}} and {AuthRule: AWS::EC2::ClientVpnAuthorizationRule with ClientVpnEndpointId {Ref: Endpoint}, TargetNetworkCidr 10.96.1.0/24, AuthorizeAllGroups true}, and Outputs for Ref of each.
4. Poll cfn:DescribeStacks by StackId every 2 s: observe the stack never reaching CREATE_COMPLETE (or any other terminal status), instead of settling as AWS does.
5. Then UpdateStack with AuthRule removed and DeleteStack: neither reaches UPDATE_COMPLETE / DELETE_COMPLETE.
