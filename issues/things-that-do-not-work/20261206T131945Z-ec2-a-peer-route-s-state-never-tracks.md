Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.dpeer-route-is-blackhole-until-the-peering-is-accepted
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.dpeer-route-is-blackhole-until-the-peering-is-accepted|_wait_terminated#6|Timeout|time.sleep(2)
Issue-Commit: 7d7e161ff8ea3f48c60ef2b31f49c5fa074fa39f

# ec2: a peer route's State never tracks its VPC peering connection's status (blackhole while pending-acceptance / after delete, active once accepted) — the flow never settles and the check exhausts its budget with no verdict

> _Note: this issue was identified against the code base at commit `7d7e161ff8ea3f48c60ef2b31f49c5fa074fa39f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRoute

## Description
One net-new root cause surviving the replay report's ALREADY FILED / OWNED markers. The report marks this check neither ALREADY FILED nor OWNED by any open issue.

Cause 1 of 1: the lifecycle in which a route whose target is a VPC peering connection changes State as that connection's Status.Code changes — created as `blackhole` while the connection is still `pending-acceptance`, turning `active` on AcceptVpcPeeringConnection without any route being rewritten, and reverting to `blackhole` on DeleteVpcPeeringConnection, again with no route rewritten — is never reached. The replay never produces an assertion for any leg; the flow is cut off on its time budget while still in its build/poll phase. Failing check: ec2.dpeer-route-is-blackhole-until-the-peering-is-accepted.

  AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json): CreateRoute takes `RouteTableId` (required) plus `DestinationCidrBlock` and `VpcPeeringConnectionId`, returns only `Return`, and models NO error for a peering that is not yet accepted — so CreateRoute against a `pending-acceptance` connection must be ACCEPTED, not refused. The resulting route is read back through DescribeRouteTables as a `Route`, whose `State` member targets enum RouteState with values `active` | `blackhole` | `filtered`; the model documents `blackhole` as "the route's target isn't available". CreateVpcPeeringConnection returns a VpcPeeringConnection whose Status.Code is `pending-acceptance` (enum VpcPeeringConnectionStateReasonCode: initiating-request | pending-acceptance | active | deleted | rejected | failed | expired | provisioning | deleting); AcceptVpcPeeringConnection (input VpcPeeringConnectionId, required) drives that same connection to `active`; DeleteVpcPeeringConnection drives it to `deleted`. AWS's documented rule (https://docs.aws.amazon.com/vpc/latest/peering/vpc-peering-routing.html, and the RouteState doc above) is that the route's State is derived from its target's availability: an unaccepted or deleted peering is an unavailable target, so the route reads `blackhole` and the packet is DROPPED; an `active` peering makes the identical route read `active` and carry traffic both ways. The per-state timings are recorded behavior only: in the recording each polled state (peering `pending-acceptance`, then `active`, then `deleted`; instance `running`; SSM DescribeInstanceInformation PingStatus `Online`) reaches its terminal value well inside the flow's budget, so the three legs run.

  Emulator: the replay produces no status code, no error code and no assertion — only `Error: Check timed out after 60.0s`. The flow's own internal polls allow far more time per state than it was given (peering `pending-acceptance` 180 s, `active` 300 s, `deleted` 300 s, route State convergence 300 s, SSM agent `Online` 600 s, own-listener barrier 420 s), so the stall is that one of the polled EC2 states never converges to the value AWS reaches — not that the check asked for more than its share. Other checks against this same emulator return inside the same budget. Because the build phase never completes, none of the three legs (blackhole-while-pending, active-after-accept, blackhole-after-delete) is ever measured.

  Why: a client that installs a peer route before the peering is accepted gets no usable signal. It cannot tell from the route's State whether the path is live, so it cannot distinguish "peering not accepted yet" from "peering active": it either sends into a path it believes is up, or waits forever for a State transition that never arrives. The AWS guarantee this lifecycle rests on — that accepting or deleting the connection alone flips the State of the already-installed routes, with no route rewritten — cannot be relied on or even observed.

  Fix: the derivation of a route's `State` from its target's availability in the route-table state and the DescribeRouteTables serializer (a route whose `VpcPeeringConnectionId` names a connection that is not `active` must serialize State `blackhole`, and `active` only while the connection is `active`), together with the VPC-peering status progression in the peering operation handlers and their state (CreateVpcPeeringConnection -> `pending-acceptance`, AcceptVpcPeeringConnection -> `active`, DeleteVpcPeeringConnection -> `deleted`, read back by DescribeVpcPeeringConnections), and the instance + SSM-agent readiness progression in the instance state machine the per-side guests wait on.

  Traces: ec2.dpeer-route-is-blackhole-until-the-peering-is-accepted (service heading `### ec2`, verdict mismatch).

Related open issues that do NOT own this check per the replay report: 20261201T195839Z-ec2-the-two-sided-vpc-peering-data-plane.md records the same never-settling symptom for the sibling check ec2.dpeer-bidirectional-traffic-needs-the-peer-route-on-both-sides (route symmetry across an already-active peering) and does not carry this check's replay key; 20261206T095645Z-ec2-a-vpc-peering-connection-that-fails-on.md covers the overlapping-CIDR failure message; 20261123T215116Z-ec2-2-net-new-causes-an-appliance-guest.md, 20261115T122414Z-ec2-in-guest-commands-return-no-output-so-vpc-routing-is-unobservable.md and 20261115T003554Z-ec2-guests-observe-nothing-in-guest-commands-exit.md describe neighbouring in-guest observability defects; 20261101T141251Z-ec2-peering-id-format-prefix-list-and-capacity.md describes neighbouring peering read-path defects. None of them is marked by the report as owning this check.

## Evidence
Cause 1 — ec2.dpeer-route-is-blackhole-until-the-peering-is-accepted [mismatch], service heading `### ec2`.

Expected (AWS):
- CreateVpcPeeringConnection between two non-overlapping VPCs reports Status.Code `pending-acceptance`.
- CreateRoute on each side's route table for the peer VPC's CIDR with `VpcPeeringConnectionId` is ACCEPTED while the connection is still `pending-acceptance` (no modeled error for this; CreateRoute returns Return=true), and DescribeRouteTables reads each route back with `VpcPeeringConnectionId` set and `State` = `blackhole`.
- With both routes `blackhole`, TCP in both directions is DROPPED: the client times out (curl exit 28) rather than being refused (curl exit 7), no body is returned, and neither peer's access log records a completed request — while each peer still answers its own loopback listener.
- AcceptVpcPeeringConnection alone, touching no route, drives the connection to Status.Code `active` and flips the SAME two routes to `State` = `active`; traffic then crosses both ways (HTTP 200 carrying the peer's own payload) and each peer's access log advances.
- DeleteVpcPeeringConnection alone, touching no route, drives the connection to Status.Code `deleted` and reverts the SAME two routes to `State` = `blackhole`; both directions are DROPPED again (curl exit 28, empty body, access logs unchanged).

Actual (emulator): no step produces a status code, an error code or an assertion. The replay reports exactly:

    #### [mismatch] ec2.dpeer-route-is-blackhole-until-the-peering-is-accepted
    Error: Check timed out after 60.0s

So one of the polled progressions (peering `pending-acceptance` -> `active` -> `deleted`, route `State` blackhole/active, instance -> `running`, SSM PingStatus -> `Online`) never reaches its terminal value, and none of the three route-State legs is exercised. The 60 s figure is this run's harness budget and is not itself a requirement; the requirement is that each polled state reaches the value AWS reaches, and that a peer route's `State` is `blackhole` exactly while its connection is not `active`.

## Steps to Reproduce
1. Create two VPCs with non-overlapping CIDRs (e.g. 10.63.0.0/16 and 10.64.0.0/16), each with one subnet in a single availability zone, an internet gateway attached, a route table associated with the subnet, and a security group permitting the peer CIDR on TCP 8080.
2. RunInstances one AL2023 t3.micro per side with an SSM instance profile (AmazonSSMManagedInstanceCore) at a fixed private address in each subnet. Poll SSM DescribeInstanceInformation until PingStatus is `Online` for both, then (through AWS-RunShellScript) start an HTTP listener on each guest serving that side's own nonce and confirm each answers on 127.0.0.1:8080.
3. CreateVpcPeeringConnection from VPC A to VPC B. Poll DescribeVpcPeeringConnections until Status.Code is `pending-acceptance`.
4. Leg 1 — while the connection is STILL `pending-acceptance`, CreateRoute on A's route table for B's CIDR with VpcPeeringConnectionId, and on B's route table for A's CIDR with VpcPeeringConnectionId. Both calls must succeed. Read both routes back via DescribeRouteTables: each must report VpcPeeringConnectionId set and State `blackhole`. Probe A->B and B->A: both must time the client out (curl exit 28), return an empty body, and leave each peer's access-log hit count unchanged, while each peer still answers its own loopback listener.
5. Leg 2 — AcceptVpcPeeringConnection on that connection id and change nothing else. Poll for Status.Code `active`, then read both routes back: both must now report State `active` with the same VpcPeeringConnectionId. Probe A->B and B->A: both must return HTTP 200 carrying the peer's own nonce, and each peer's access-log hit count must advance.
6. Leg 3 — DeleteVpcPeeringConnection on that connection id and change no route. Poll for Status.Code `deleted`, then read both routes back: both must report State `blackhole` again. Probe both ways: both must time out (curl exit 28) with an empty body and leave the access-log hit counts unchanged.

Observed: the sequence never completes. The replay is cut off on its time budget during steps 2–4 with `Error: Check timed out after 60.0s` and produces no assertion, so none of the three route-State legs is ever exercised.
