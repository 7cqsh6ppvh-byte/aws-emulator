Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.op-contract-associate-ipam-resource-discovery ec2.op-contract-delete-ipam-resource-discovery ec2.op-contract-modify-ipam-resource-discovery ec2.op-contract-get-ipam-discovered-routes ec2.hibernate-restores-the-running-process-and-a-plain-stop-does-not
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.op-contract-associate-ipam-resource-discovery|run#18|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Key: ec2.op-contract-delete-ipam-resource-discovery|run#19|AssertionError|assert dead_message == f"The ipam-resource-discovery ID '{rd_id}' does not exist", f"unexpected message {dead_message!r}"
Issue-Key: ec2.op-contract-modify-ipam-resource-discovery|run#15|AssertionError|assert message == "The ipam-resource-discovery ID 'ipam-res-disco-00000000000000000' does not exist", message
Issue-Key: ec2.op-contract-get-ipam-discovered-routes|run#10|AssertionError|assert bad_message == expected_bad_message, f"expected message {expected_bad_message!r}, got {bad_message!r}"
Issue-Key: ec2.hibernate-restores-the-running-process-and-a-plain-stop-does-not|_agent#3|PublishedUrlRejected|sock = socket.create_connection(ctx.endpoint_host(ip, _AGENT_PORT), timeout=_CONNECT_TIMEOUT_S)
Issue-Commit: 06720cc9176dcfab55d7e94e285371c1b715f480

# ec2: 2 net-new causes — the IPAM resource-discovery not-found message is emulator-authored across four operations, and a running instance's announced PublicIpAddress is an address the emulator does not serve

> _Note: this issue was identified against the code base at commit `06720cc9176dcfab55d7e94e285371c1b715f480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateIpamResourceDiscovery

## Description
Two net-new root causes in ec2. They have distinct failure signatures and distinct fix sites; closing one does not close the other.

Cause 1 of 2: the refusal message for an unknown IPAM resource-discovery id is emulator-authored prose, not AWS's wording, on all four operations that take an IpamResourceDiscoveryId.
AWS: a well-formed but nonexistent ipam-res-disco id is refused with error code InvalidIpamResourceDiscoveryId.NotFound and the message `The ipam-resource-discovery ID '<id>' does not exist`. Its fixed text is "The ipam-resource-discovery ID '" + "' does not exist" (no trailing period); its only variable part is the id copied from the request. EC2 is ec2Query and models no errors (Smithy: AssociateIpamResourceDiscovery errors: [], GetTransitGatewayRouteTableAssociations errors: [] etc.), so the code and wording are recorded behavior only; the status is the ec2Query client-error status the recording shows.
Emulator: answers a different message for the same refusal — `The IPAM resource discovery (<id>) does not exist.` — i.e. the resource named in prose instead of by its id-type token, the id in parentheses instead of single quotes, and a trailing period. The same wrong wording appears on AssociateIpamResourceDiscovery, DeleteIpamResourceDiscovery (here for an id that WAS deleted during the check), ModifyIpamResourceDiscovery and GetIpamDiscoveredRoutes, so it is one shared refusal path rather than four.
Why: the message is part of the refusal contract. A client (or an operator's runbook/log assertion) that matches AWS's text to distinguish "this discovery id does not exist" from other failures does not match, and a re-worded message in four unrelated operations makes the refusal unusable for diagnosis. Open issues 20261030T160355Z-ec2-ipam-prefix-list-resolver-delete-ops-answer.md and 20261114T091241Z-ec2-ipam-9-net-new-causes-internet-registry.md describe emulator-authored messages for OTHER IPAM resources (prefix-list resolvers, internet registry) and do not carry these checks' keys.
Fix: the shared not-found refusal that the IpamResourceDiscoveryId lookup raises, used by the Associate/Delete/Modify IpamResourceDiscovery and GetIpamDiscoveredRoutes handlers.
Traces: ec2.op-contract-associate-ipam-resource-discovery; ec2.op-contract-delete-ipam-resource-discovery; ec2.op-contract-modify-ipam-resource-discovery; ec2.op-contract-get-ipam-discovered-routes.

Cause 2 of 2: DescribeInstances announces a PublicIpAddress in a range the emulator is not reached on, so nothing can connect to a running guest at its public address.
AWS: Smithy Instance$PublicIpAddress is documented as "The public IPv4 address, or the Carrier IP address assigned to the instance" — an address a client outside the VPC actually reaches the instance on. On a subnet with MapPublicIpOnLaunch, an attached internet gateway, a default route to it and a security group authorising the client's ingress CIDR on the agent port, a TCP connection to PublicIpAddress:port reaches the guest; after a stop/start the instance is re-assigned a public address and the same connection works again (recorded behavior only for the address range).
Emulator: the announced address belongs to neither the emulator's own serving host nor a loopback address — the harness refuses it before any connection: `endpoint_host was given 3.0.0.2:8080 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address` (simparity.published.PublishedUrlRejected). 3.0.0.2 is this run's minted value; the defect is that the address announced for an instance is not the address the emulator serves that instance on.
Why: the public address is the one piece of an instance a client takes out of the API and uses as an address. Announcing an address nobody answers on means no out-of-process client can reach a guest it just launched — every public-ingress scenario (an agent, an SSH probe, a health endpoint, a stop/start that must be reachable again) is unreachable although the control plane reports the instance running with a public IPv4 address.
Fix: the instance public-address assignment in the RunInstances/DescribeInstances path and the data-plane publication that must bind an instance's announced public address to the host:port the emulator actually listens on.
Traces: ec2.hibernate-restores-the-running-process-and-a-plain-stop-does-not.

## Evidence
Cause 1 — Expected (AWS): error InvalidIpamResourceDiscoveryId.NotFound with message "The ipam-resource-discovery ID 'ipam-res-disco-00000000000000000' does not exist". Actual (emulator), identical on all four operations:
  ec2.op-contract-associate-ipam-resource-discovery: AssertionError: expected message "The ipam-resource-discovery ID 'ipam-res-disco-00000000000000000' does not exist", got 'The IPAM resource discovery (ipam-res-disco-00000000000000000) does not exist.'
  ec2.op-contract-get-ipam-discovered-routes: same expected/actual pair.
  ec2.op-contract-modify-ipam-resource-discovery: AssertionError: The IPAM resource discovery (ipam-res-disco-00000000000000000) does not exist.
  ec2.op-contract-delete-ipam-resource-discovery: AssertionError: unexpected message 'The IPAM resource discovery (ipam-res-disco-000000000000000df) does not exist.' (expected "The ipam-resource-discovery ID 'ipam-res-disco-000000000000000df' does not exist") — here the id is the discovery the check had just deleted, i.e. a per-run value.

Cause 2 — Expected (AWS): DescribeInstances PublicIpAddress is an address a client on the authorised ingress CIDR can open a TCP connection to on the instance's authorised port. Actual (emulator): PublicIpAddress = 3.0.0.2 and the connection is refused at the address check:
  File "context.py", line 772, in endpoint_host -> simparity.published.PublishedUrlRejected: endpoint_host was given 3.0.0.2:8080 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address
(3.0.0.2 and port 8080 are per-run/per-check values.)

## Steps to Reproduce
Cause 1: call ec2 AssociateIpamResourceDiscovery (with a real IpamId), ModifyIpamResourceDiscovery, DeleteIpamResourceDiscovery and GetIpamDiscoveredRoutes with IpamResourceDiscoveryId='ipam-res-disco-00000000000000000' (well-formed, nonexistent) — or, for Delete, with the id of a discovery deleted a moment earlier. AWS: InvalidIpamResourceDiscoveryId.NotFound, message "The ipam-resource-discovery ID '<id>' does not exist". Emulator: "The IPAM resource discovery (<id>) does not exist."

Cause 2: CreateVpc + CreateSubnet, ModifySubnetAttribute MapPublicIpOnLaunch=true, CreateInternetGateway + AttachInternetGateway + a 0.0.0.0/0 route, a security group authorising the client's ingress CIDR on TCP 8080; RunInstances an AL2023 AMI whose user data serves HTTP on 8080; poll DescribeInstances until PublicIpAddress is set, then open a TCP connection to PublicIpAddress:8080. AWS: the guest answers. Emulator: the announced address (e.g. 3.0.0.2) is not one of the emulator's own hosts, so no connection is possible; repeat after StopInstances/StartInstances for the re-assigned address.
