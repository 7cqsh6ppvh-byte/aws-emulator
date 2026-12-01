Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides|_poll#5|Timeout|last = probe()
Issue-Commit: a7c683f6f4ba74d1774c379f522983621a577107

# ec2: the two-sided VPC-peering data-plane flow never settles — the check exhausts its whole budget with no verdict

> _Note: this issue was identified against the code base at commit `a7c683f6f4ba74d1774c379f522983621a577107`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AcceptVpcPeeringConnection

## Description
One net-new root cause surviving the replay report's ALREADY FILED / OWNED markers. The report does NOT mark this check as owned by, or already filed for, any issue.

Cause 1 of 1: a VPC-peering data-plane flow that creates, accepts and routes a peering between two VPCs and then probes it from a guest on each side never reaches a verdict — the emulator never advances one of the states the flow polls to the value AWS reaches, so the replay is cut off by its time budget instead of producing an assertion.

  AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json): CreateVpcPeeringConnection returns VpcPeeringConnection whose Status.Code is `pending-acceptance`; AcceptVpcPeeringConnection (input VpcPeeringConnectionId, required; output VpcPeeringConnection) drives that same connection's Status.Code to `active`, and DescribeVpcPeeringConnections reports the transition under vpcPeeringConnectionSet. CreateRoute carries member `VpcPeeringConnectionId` alongside `DestinationCidrBlock`/`RouteTableId` and DeleteRoute removes it. AWS's documented rule (https://docs.aws.amazon.com/vpc/latest/peering/vpc-peering-routing.html) is that TCP crosses an active peering only while BOTH route tables hold the peer route; a route present on one side only carries nothing in either direction. The timing of the progressions themselves is recorded behavior only: in the recording each polled state (peering `pending-acceptance`, then `active`, instance `running`, then SSM `DescribeInstanceInformation` PingStatus `Online`) reaches its terminal value well inside the flow's budget, so the probes run.

  Emulator: the replay produces no assertion at all — only `Error: Check timed out after 60.0s`. The flow's own internal polls allow far longer per state (peering `active` 300 s, agent `Online` 600 s, own-listener barrier 420 s), so the stall is that some polled EC2 state never converges, not that the check asked for more than its share. Other checks against this same emulator return inside the same budget. No status code, error code or error message is produced for the diverging step: the emulator simply never answers with the next state.

  Why: a client that creates a peering, accepts it, installs the peer routes on both sides and then waits for the peering (or for the instances it will probe across it) to be usable waits forever. Peering is unusable as a data path, and the route-symmetry rule AWS guarantees — traffic only while both tables hold the route, nothing in either direction when only one does — cannot be relied on or even observed, because the flow never gets past its build phase.

  Fix: whichever EC2 state transition the flow polls never reaches its terminal value — the VPC-peering status progression in the peering operation handlers and their state (CreateVpcPeeringConnection → `pending-acceptance`, AcceptVpcPeeringConnection → `active`, read back by DescribeVpcPeeringConnections), and the instance + SSM-agent readiness progression in the instance state machine that the per-side guests wait on.

  Traces: ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides.

Related open issues that do NOT own this check per the replay report: 20261123T215116Z-ec2-2-net-new-causes-an-appliance-guest.md names this same check in its own description but the report lists this failure as neither ALREADY FILED nor OWNED, so it is filed here; 20261115T122414Z-ec2-in-guest-commands-return-no-output-so-vpc-routing-is-unobservable.md and 20261115T003554Z-ec2-guests-observe-nothing-in-guest-commands-exit.md describe neighbouring in-guest observability defects, and 20261101T141251Z-ec2-peering-id-format-prefix-list-and-capacity.md describes neighbouring peering read-path defects.

## Evidence
Cause 1 — ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides [mismatch], service heading `### ec2`.

Expected (AWS): CreateVpcPeeringConnection reports Status.Code `pending-acceptance`; AcceptVpcPeeringConnection drives the same connection to Status.Code `active` and DescribeVpcPeeringConnections reads it back as `active`; CreateRoute with VpcPeeringConnectionId installs an `active` peer route in each side's route table; each side's instance reaches `running` and its SSM agent reaches PingStatus `Online`; each guest then answers its own listener, and the probe legs run: with the peer route in BOTH route tables each side reaches the other (HTTP 200 carrying the peer's own payload, and each peer's access log records the request); with the route present on only one side both directions are DROPPED (client times out — curl exit 28, not a refusal, curl exit 7) and neither peer's access log advances; restoring the missing route restores traffic in both directions.

Actual (emulator): no assertion is reached and no status/error code is returned for any step. The replay reports exactly:

    #### [mismatch] ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides
    Error: Check timed out after 60.0s

The flow therefore never leaves its build phase: one of the polled progressions (peering `pending-acceptance` → `active`, instance → `running`, SSM PingStatus → `Online`) never reaches its terminal value, and none of the five route-symmetry legs is measured. The 60 s figure is this run's harness budget and is not itself a requirement; the requirement is that each polled state reaches the value AWS reaches, which it never does.

## Steps to Reproduce
1. Create two VPCs with non-overlapping CIDRs (e.g. 10.61.0.0/16 and 10.62.0.0/16), each with a subnet in one availability zone, an internet gateway attached, and a route table associated with the subnet.
2. CreateVpcPeeringConnection from VPC A to VPC B. Poll DescribeVpcPeeringConnections for Status.Code `pending-acceptance`.
3. AcceptVpcPeeringConnection on that connection id. Poll DescribeVpcPeeringConnections for Status.Code `active`.
4. CreateRoute on A's route table for B's CIDR with VpcPeeringConnectionId, and on B's route table for A's CIDR with VpcPeeringConnectionId. Read both back and confirm each route's state is `active`.
5. RunInstances one AL2023 t3.micro per side with an SSM instance profile (AmazonSSMManagedInstanceCore) and a fixed private address in each subnet. Poll SSM DescribeInstanceInformation for PingStatus `Online` on both.
6. Through SSM AWS-RunShellScript, start an HTTP listener on each guest serving that side's own nonce, and confirm each guest answers its own listener on 127.0.0.1.
7. Probe A→B and B→A; then DeleteRoute on B's table for A's CIDR and probe both ways again; restore it; delete A's route for B's CIDR and probe both ways; restore it and probe again.

Observed: the sequence never completes. The replay is cut off on the time budget at step 2–6 with `Error: Check timed out after 60.0s` and produces no assertion, so none of the route-symmetry legs in step 7 is ever exercised.
