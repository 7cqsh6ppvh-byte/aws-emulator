Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__network-firewall.e2e-nfwr-verify-ec-traffic-routes-through-network-firewall-lifecycle
Issue-Key: network-firewall|DescribeFirewall|InvalidRequestException
Issue-Commit: 06720cc9176dcfab55d7e94e285371c1b715f480

# ec2__network-firewall: DescribeFirewall refuses the FirewallArn of a firewall the emulator itself created — InvalidRequestException "Resource Type and Arn(Type in Arn) do not match"

> _Note: this issue was identified against the code base at commit `06720cc9176dcfab55d7e94e285371c1b715f480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeFirewall

## Description
One net-new root cause.

Cause 1 of 1: DescribeFirewall(FirewallArn=...) rejects a firewall ARN the emulator minted itself, so a firewall provisioned through CloudFormation can never be read back.

AWS: DescribeFirewall identifies the firewall by either FirewallName or FirewallArn (Smithy: DescribeFirewallRequest.FirewallArn -> ResourceArn, @length 1..256, @pattern ^arn:aws) and answers 200 with Firewall, FirewallStatus and UpdateToken; for a firewall that has finished provisioning, FirewallStatus.Status is READY and FirewallStatus.SyncStates carries one entry per configured subnet with Attachment.EndpointId. Its only modeled refusals are InvalidRequestException (400), ResourceNotFoundException (400), ThrottlingException (400) and InternalServerError (500) — and the ARN that AWS::NetworkFirewall::Firewall's FirewallArn attribute returns is exactly the ARN DescribeFirewall accepts, so reading back a just-created firewall is a 200.

Emulator: given that very ARN — the value Fn::GetAtt [<Firewall>, "FirewallArn"] produced for a firewall the stack just created, taken from a stack that reached CREATE_COMPLETE — DescribeFirewall answers InvalidRequestException with the message "Resource Type and Arn(Type in Arn) do not match". The whole message text is fixed; it names no id. So the create path and the read path disagree about the firewall ARN's resource-type segment: either the ARN minted for the Firewall resource (and handed out by CloudFormation's FirewallArn attribute) does not carry the firewall resource type, or DescribeFirewall's ARN parsing rejects a well-formed firewall ARN.

Why: DescribeFirewall is the only way to learn a firewall's Status and its SyncStates endpoint ids, which is what every consumer needs — to wait for READY, and to route a subnet's traffic to the firewall endpoint. With the read refused, a client that provisions Network Firewall (the documented CloudFormation path included) cannot confirm its firewall came up and cannot discover the endpoint ids to route to; the refusal is also misclassified as a malformed-request error for a request that is well formed, so a client retries nothing and reports a bug against its own template.

Fix: the DescribeFirewall handler's FirewallArn parsing and resource-type check, and/or the ARN minted for a Network Firewall firewall (including the value CloudFormation returns for the AWS::NetworkFirewall::Firewall FirewallArn attribute), so the two agree on the ARN's resource type.

Traces: ec2__network-firewall.e2e-nfwr-verify-ec-traffic-routes-through-network-firewall-lifecycle (phase 1/4 deploy).

## Evidence
Check ec2__network-firewall.e2e-nfwr-verify-ec-traffic-routes-through-network-firewall-lifecycle, phase 1/4 "deploy", immediately after the stack reached CREATE_COMPLETE and its outputs were read:

  nfw.describe_firewall(FirewallArn=out["OutboundFirewallArn"])["FirewallStatus"]["Status"]

Expected (AWS): HTTP 200, FirewallStatus.Status == "READY" (and FirewallStatus.SyncStates with one Attachment.EndpointId per configured subnet, which the later phase reads).

Actual (emulator): _PhaseError: [phase 1/4 deploy] InvalidRequestException: An error occurred (InvalidRequestException) when calling the DescribeFirewall operation: Resource Type and Arn(Type in Arn) do not match

The ARN is the stack output OutboundFirewallArn = Fn::GetAtt [OutboundFirewall, FirewallArn] of an AWS::NetworkFirewall::Firewall in the stack's DMZ VPC — a per-run value; the quoted error code and message text are fixed.

## Steps to Reproduce
1. CreateStack with an AWS::NetworkFirewall::FirewallPolicy (StatelessDefaultActions/StatelessFragmentDefaultActions = [aws:forward_to_sfe]) and an AWS::NetworkFirewall::Firewall in a VPC with two subnet mappings, and an Output whose Value is Fn::GetAtt [<Firewall>, "FirewallArn"].
2. Wait for CREATE_COMPLETE and read that output.
3. Call network-firewall DescribeFirewall(FirewallArn=<that output>).
   AWS: 200 with FirewallStatus.Status "READY" and SyncStates carrying Attachment.EndpointId per subnet.
   Emulator: InvalidRequestException "Resource Type and Arn(Type in Arn) do not match".
4. Cross-check: ListFirewalls(VpcIds=[<the VPC>]) returns Firewalls entries with FirewallArn values — feed one of those back into DescribeFirewall to see whether the create-side ARN and the read-side parser disagree.
