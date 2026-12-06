Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.op-contract-create-snapshot ec2.placement-cluster-group-members-read-one-shared-zone-and-their-group-in-guest
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.op-contract-create-snapshot|run#15|AssertionError|assert code == "InvalidVolumeID.Malformed", f"expected InvalidVolumeID.Malformed, got {code!r}"
Issue-Key: ec2.placement-cluster-group-members-read-one-shared-zone-and-their-group-in-guest|run#47|AssertionError|assert rec.get("ok") == "1", (
Issue-Commit: 5702356b82483e5debf93e9ae4a5331bbb049f60

# ec2: 2 net-new causes — CreateSnapshot misclassifies a fabricated VolumeId as NotFound instead of Malformed, and cluster-placement-group members cannot reach each other from inside the guest

> _Note: this issue was identified against the code base at commit `5702356b82483e5debf93e9ae4a5331bbb049f60`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSnapshot

## Description
Two net-new root causes in the ec2 service. Both must be closed before this issue is submitted.

Cause 1 of 2 — CreateSnapshot classifies a hand-crafted VolumeId as a genuine not-found id.
AWS: Smithy models CreateSnapshot.VolumeId as required, targeting com.amazonaws.ec2#VolumeId (CreateSnapshot declares no modelled errors — EC2 is an ec2Query service whose refusals are untyped, so this is recorded behaviour of the fixture plus EC2's documented long-format resource-id rule). Long-format EC2 resource ids embed a checksum, so an id that merely has the right *shape* (`vol-` + 17 lowercase hex digits) but was never issued fails that checksum and is refused as MALFORMED, not as absent: HTTP 400, error code `InvalidVolumeID.Malformed`, message `Value ( <VolumeId> ) for parameter VOLUME is invalid. ` — the fixed text is `Value ( ` / ` ) for parameter VOLUME is invalid. ` (note the single trailing space) and the only variable part is the VolumeId copied verbatim from the request. `InvalidVolume.NotFound` is reserved for an id that passes the checksum but names no volume in the account/region.
Emulator: the same call answers error code `InvalidVolume.NotFound`. The classification is wrong, so the message is wrong too.
Why: a caller cannot tell a typo/garbage identifier from a volume that has been deleted or belongs to another account. SDK and Terraform-style retry and "treat not-found as already-gone" logic keys on `*.NotFound`, so a genuinely malformed id is silently swallowed as "the volume is gone" instead of surfacing as a caller error.
Fix: the CreateSnapshot handler's VolumeId validation and its refusal classification (services/service-com-amazonaws-ec2-amazonec2/src/ops/create_snapshot.rs) — validate the resource-id checksum before the state lookup and emit InvalidVolumeID.Malformed with AWS's message template.
Traces: ec2.op-contract-create-snapshot.

Cause 2 of 2 — two instances in the same cluster placement group and availability zone cannot exchange ICMP inside the guest.
AWS: recorded behaviour only (no model statement covers the data plane). Two instances launched into one cluster placement group in a single subnet, with a security group that admits the group's own traffic, reach each other on their private addresses: `ping -c 20` from one member to the other completes and reports a packet-loss figure and an `rtt min/avg/max/mdev` line, for every round. The check derives both targets' private IPs from the API, warms the ARP entry first, and runs three interleaved rounds against the group peer and against an outsider instance in the same zone.
Emulator: every measured round against the group peer reports failure — the guest's `ping` does not complete, so the round is recorded as `ok=0` with no loss or RTT figures. The intra-VPC, intra-AZ private-address path between two placement-group members carries no ICMP at all.
Why: a client that validates placement-group locality, or any application whose members discover and health-check each other over private addresses, observes a network that drops everything between peers that AWS connects. Latency- or locality-sensitive deployments (the entire reason a cluster placement group exists) cannot be modelled or verified.
Fix: the EC2 guest data plane's intra-subnet packet path (ICMP between instances' private addresses within one VPC/subnet) and the placement-group launch path that must put both members on that shared network, in the EC2 service's instance/network runtime.
Traces: ec2.placement-cluster-group-members-read-one-shared-zone-and-their-group-in-guest.

## Evidence
Cause 1 — Expected (AWS): ec2:CreateSnapshot(VolumeId='vol-0123456789abcdef0') is refused with HTTP 400, Code 'InvalidVolumeID.Malformed', Message 'Value ( vol-0123456789abcdef0 ) for parameter VOLUME is invalid. ' (fixed text 'Value ( ' + ' ) for parameter VOLUME is invalid. ', variable part = the VolumeId from the request).
Actual (emulator): AssertionError: expected InvalidVolumeID.Malformed, got 'InvalidVolume.NotFound'
The same check's happy path (CreateSnapshot on a real gp3 volume, VolumeId/VolumeSize echoed, state reaching 'completed') passed, so only the refusal classification diverges.

Cause 2 — Expected (AWS): each of the three measured rounds from one cluster-placement-group member to its peer's private address completes, printing 'SIM2REAL-RTT target=peer ok=1 loss=<pct> min=<ms> avg=<ms>' (six lines across both targets).
Actual (emulator): AssertionError: a ping round to 'peer' did not complete inside the guest: {'target': 'peer', 'ok': '0'}

## Steps to Reproduce
Cause 1:
1. Build and boot the emulator.
2. ec2:CreateVolume (AvailabilityZone = first available AZ, Size 1, VolumeType gp3); wait for state 'available'.
3. ec2:CreateSnapshot on it and confirm it completes (this part passes).
4. Call ec2:CreateSnapshot(VolumeId='vol-0123456789abcdef0') — a well-shaped but never-issued id — and observe error code 'InvalidVolume.NotFound' instead of 'InvalidVolumeID.Malformed'.

Cause 2:
1. Create a VPC, one subnet, and a security group admitting the group's own traffic; create a cluster placement group.
2. Launch two c5.large instances into that placement group in the same AZ/subnet, plus a third 'outsider' instance in the same zone outside the group; attach an SSM-capable instance profile.
3. Read both targets' private IPv4 addresses from ec2:DescribeInstances.
4. Via SSM Run Command on the first member, run `ping -c 20 -i 0.05 -W 1 -q <peer private ip>` (after a warm-up ping) three times, interleaved with the same against the outsider.
5. Observe that every round against the peer fails to complete (no packet-loss / rtt output).
