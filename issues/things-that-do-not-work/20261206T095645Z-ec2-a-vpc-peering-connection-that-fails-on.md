Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.dpeer-overlapping-cidr-peering-fails-and-never-carries-traffic
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.dpeer-overlapping-cidr-peering-fails-and-never-carries-traffic|_leg1_overlapping_peering_fails#5|AssertionError|assert status.get("Message") == _PCX_FAILED_MESSAGE, (
Issue-Commit: e9bdb54e29edc7be24872edbe14353da7d005b9c

# ec2: a VPC peering connection that fails on overlapping CIDRs reports AWS's old, shorter status message (omits the VPC Encryption Control clause)

> _Note: this issue was identified against the code base at commit `e9bdb54e29edc7be24872edbe14353da7d005b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeVpcPeeringConnections

## Description
One net-new root cause.

Cause 1 of 1: the `failed` VpcPeeringConnectionStateReason.Message served for a peering request between two VPCs with overlapping CIDR blocks is not the text AWS serves.

AWS: Smithy (ec2) `VpcPeeringConnectionStateReason` = structure{Code -> VpcPeeringConnectionStateReasonCode (xmlName 'code'), Message -> String (xmlName 'message', doc "A message that provides more information about the status, if applicable")}. The model does not pin the message text, so for the text itself this is recorded behavior only: when CreateVpcPeeringConnection is accepted and then transitions to Code `failed` because the requester and accepter VPC CIDRs collide, AWS reports the single fixed string `Failed due to incorrect VPC-ID, Account ID, overlapping CIDR range, or VPC Encryption Control posture` on DescribeVpcPeeringConnections (and on the Status of the connection projection). The whole message is fixed text for this failure class — it carries no request- or state-derived values at all, which is exactly why it is comparable verbatim. HTTP status is 200 on both sides; only the message text diverges.

Emulator: the same transition reports Code `failed` (correct) with Message `Failed due to incorrect VPC-ID, Account ID, or overlapping CIDR range` — AWS's earlier wording, missing the `, or VPC Encryption Control posture` clause and placing `or` before `overlapping CIDR range` instead of before the last alternative.

Why: the message is the only thing that tells a caller WHY a peering request failed — `failed` is a single terminal code shared by wrong VPC id, wrong account id, CIDR overlap and encryption-control posture. Clients and runbooks that match on AWS's current string to classify the failure (or that surface it to an operator) read a string AWS no longer emits, so the classification silently falls through to "unknown failure" and the operator is told the peering failed for reasons that no longer include encryption-control posture.

Fix: the VPC-peering state machine's failure path — the handler/state transition that sets VpcPeeringConnectionStateReason when a create is rejected post-acceptance (and the shared peering-connection projection that DescribeVpcPeeringConnections and CreateVpcPeeringConnection both serve), which holds a stale literal for this failure class.

Note: open issue 20261101T141251Z-ec2-peering-id-format-prefix-list-and-capacity.md also concerns peering status/message fidelity, but it carries the `deleted` / "Deleted by <accountId>" transition, not this `failed` message, and does not carry this check's replay key. Open issue 20261201T195839Z-ec2-the-two-sided-vpc-peering-data-plane.md covers the data-plane legs of peering checks, not this control-plane message.

Traces: ec2.dpeer-overlapping-cidr-peering-fails-and-never-carries-traffic (leg 1, `_leg1_overlapping_peering_fails`).

## Evidence
Behavioral check `ec2.dpeer-overlapping-cidr-peering-fails-and-never-carries-traffic` [mismatch]:

  File "check_ec2_dpeer_overlapping_cidr_peering_fails_and_never_carries_traffic.py", line 150, in _leg1_overlapping_peering_fails
    assert status.get("Message") == _PCX_FAILED_MESSAGE, (
  AssertionError: the failure must name the overlapping CIDR range as a reason:
    {'Code': 'failed', 'Message': 'Failed due to incorrect VPC-ID, Account ID, or overlapping CIDR range'}

Expected (AWS, fixed text, no variable parts):
  Code    = 'failed'
  Message = 'Failed due to incorrect VPC-ID, Account ID, overlapping CIDR range, or VPC Encryption Control posture'

Actual (emulator):
  Code    = 'failed'           (matches)
  Message = 'Failed due to incorrect VPC-ID, Account ID, or overlapping CIDR range'   (diverges)

HTTP status 200 in both cases; the divergence is confined to the message string. The CIDRs used by the check (10.65.0.0/16 for both A and B, 10.66.0.0/16 for the disjoint control) are the fixture's values that set up the overlap premise, not part of the message template.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Create two VPCs whose CIDR blocks collide, e.g. VPC A 10.65.0.0/16 and VPC B 10.65.0.0/16 (B needs no subnet).
3. CreateVpcPeeringConnection(VpcId=A, PeerVpcId=B). The request is accepted (200).
4. Poll DescribeVpcPeeringConnections for that connection until Status.Code is terminal.
5. Observe Status.Code == 'failed' and read Status.Message: the emulator serves 'Failed due to incorrect VPC-ID, Account ID, or overlapping CIDR range'; AWS serves 'Failed due to incorrect VPC-ID, Account ID, overlapping CIDR range, or VPC Encryption Control posture'.
6. Re-replay behavioral check ec2.dpeer-overlapping-cidr-peering-fails-and-never-carries-traffic to confirm the fix.
