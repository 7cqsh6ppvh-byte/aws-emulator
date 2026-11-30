Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-ipam-consolidated-delete-and-deprovision-lifecycle
Issue-Step: task#21
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-ipam-consolidated-delete-and-deprovision-lifecycle
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeIpamPolicies|2xx->2xx|$.DescribeIpamPoliciesResponse.ipamPolicySet.item.ipamPolicyArn
Issue-Key: ec2|DeleteIpamPolicy|2xx->2xx|$.DeleteIpamPolicyResponse.ipamPolicy.ipamPolicyArn
Issue-Key: ec2|DescribeIpamPolicies|4xx->2xx|$
Issue-Key: ec2|DescribeIpamPolicies|4xx->2xx|$.Response
Issue-Key: ec2|DescribeIpamPolicies|4xx->2xx|status
Issue-Commit: 4b97d190e3c5ca5afa526c61a3e9414717223f2d

# ec2 IPAM policy reads diverge: policy ARNs carry a Region and a deleted policy stays describable

> _Note: this issue was identified against the code base at commit `4b97d190e3c5ca5afa526c61a3e9414717223f2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeIpamPolicies

## Description
Three net-new causes on the IPAM-policy surface, all in the same ec2 IPAM state/serializer path.

Cause 1 of 3: DescribeIpamPolicies emits ipamPolicyArn with a Region field populated.
AWS: Smithy: DescribeIpamPolicies -> IpamPolicySet of IpamPolicy; IpamPolicy.IpamPolicyArn (xmlName ipamPolicyArn, target ResourceArn, @length 1..1283), documented only as "The Amazon Resource Name (ARN) of the IPAM policy" - the ARN's exact composition is recorded behavior only. The recording shows the Region position EMPTY: arn:aws:ec2::<account-id>:ipam-policy/<ipam-policy-id>. The policy's Region is carried separately in IpamPolicy.IpamPolicyRegion (ipamPolicyRegion), which the emulator does populate correctly. Hypothesis: IPAM policies, like IPAM itself, are region-agnostic resources, so their ARN omits the Region.
Emulator: serialises the caller's signing region into the ARN - arn:aws:ec2:<region>:<account-id>:ipam-policy/<ipam-policy-id> - while ipamPolicyRegion already states the Region.
Why: the ARN is the resource's identity. A client that stores this ARN, passes it to tagging/RAM/IAM policy conditions, or compares it with an ARN built by the AWS SDK or by CloudFormation gets a string AWS never issues, so ARN equality tests and ARN-scoped authorization fail.
Fix: the ec2 IPAM-policy serializer / the ARN construction helper for ipam-policy resources (it must not interpolate the region segment).
Traces: ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#21.

Cause 2 of 3: DeleteIpamPolicy echoes the same region-bearing ARN in its own response.
AWS: Smithy: DeleteIpamPolicy -> DeleteIpamPolicyResult.IpamPolicy (xmlName ipamPolicy), the same IpamPolicy shape, so the deleted policy is reported with the identical region-less ARN form; recorded behavior confirms arn:aws:ec2::<account-id>:ipam-policy/<ipam-policy-id>.
Emulator: returns arn:aws:ec2:<region>:<account-id>:ipam-policy/<ipam-policy-id>. Same defect reached through the delete path, so fixing only the describe serializer leaves this one diverging.
Why: a client that records the ARN returned by the delete call (audit trails, idempotency keys) stores a non-AWS identity.
Fix: same ARN construction helper, used by the DeleteIpamPolicy handler's response serializer.
Traces: ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#22.

Cause 3 of 3: a deleted IPAM policy is never removed from state - DescribeIpamPolicies keeps answering 200 with the policy in state delete-complete instead of refusing the id.
AWS: after DeleteIpamPolicy, the policy briefly reports state delete-in-progress / delete-complete (Smithy: IpamPolicyState enum includes delete-in-progress, delete-complete) and then ceases to exist, so a subsequent DescribeIpamPolicies naming that IpamPolicyId is refused with HTTP 400 and the EC2 Query error envelope Response.Errors.Error.Code = InvalidIpamPolicyId.NotFound. Message (recorded): "The IPAM policy ID (ipam-policy-000000000000000e9) does not exist." Fixed text: "The IPAM policy ID (" ... ") does not exist."; the only variable part is the IPAM policy id taken verbatim from the request's IpamPolicyIds entry.
Emulator: answers HTTP 200 forever with ipamPolicySet containing the policy, state 'delete-complete', stateMessage 'The IPAM policy has been deleted.'. The fixture's poll ran 37 attempts over its 180 s budget and the terminal state never became a refusal ("poll: error code None not in ['InvalidIpamPolicyId.NotFound']").
Why: deletion is not observable. A client that polls for disappearance (the documented way to confirm an IPAM policy deletion before deprovisioning the pool CIDR or deleting the IPAM) never terminates, and a client that treats a successful describe as "still exists" refuses to proceed; worse, a freed id keeps resolving, so a stale reference silently succeeds.
Fix: the ec2 IPAM-policy state - DeleteIpamPolicy must remove the record once it reaches delete-complete, and DescribeIpamPolicies' id lookup must raise InvalidIpamPolicyId.NotFound (HTTP 400) for an unknown id instead of returning an empty/retained item.
Traces: ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#23.

## Evidence
Cause 1 - fixture ec2-ipam-consolidated-delete-and-deprovision-lifecycle, step task#21, DescribeIpamPolicies, expected 200 / actual 200:
  $.DescribeIpamPoliciesResponse.ipamPolicySet.item.ipamPolicyArn: value_mismatch
    expected 'arn:aws:ec2::000000000000:ipam-policy/ipam-policy-000000000000000e9'
    got      'arn:aws:ec2:us-west-2:000000000000:ipam-policy/ipam-policy-000000000000000e9'
  (the account id and policy id above are this recording's values; the requirement is that the Region segment be empty.)

Cause 2 - same fixture, step task#22, DeleteIpamPolicy, expected 200 / actual 200:
  $.DeleteIpamPolicyResponse.ipamPolicy.ipamPolicyArn: value_mismatch
    expected 'arn:aws:ec2::000000000000:ipam-policy/ipam-policy-000000000000000e9'
    got      'arn:aws:ec2:us-west-2:000000000000:ipam-policy/ipam-policy-000000000000000e9'

Cause 3 - same fixture, step task#23, DescribeIpamPolicies, expected 400 / actual 200:
  expected body: {'Response': {'Errors': {'Error': {'Code': 'InvalidIpamPolicyId.NotFound', 'Message': 'The IPAM policy ID (ipam-policy-000000000000000e9) does not exist.'}}, 'RequestID': <shaped>}}
  actual body:   {'DescribeIpamPoliciesResponse': {'ipamPolicySet': {'item': {'ownerId': ..., 'ipamPolicyId': 'ipam-policy-000000000000000e9', 'ipamPolicyArn': 'arn:aws:ec2:us-west-2:...', 'ipamPolicyRegion': 'us-west-2', 'state': 'delete-complete', 'stateMessage': 'The IPAM policy has been deleted.', 'tagSet': '', 'ipamId': ...}}, 'requestId': <generated>}}
  replay detail: "$: poll capped at 180s" and "$: poll: error code None not in ['InvalidIpamPolicyId.NotFound'] after 37 attempt(s)" - i.e. the refusal never arrives.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture ec2-ipam-consolidated-delete-and-deprovision-lifecycle up to step task#21 (DescribeIpamPolicies for the created policy) and inspect ipamPolicySet.item.ipamPolicyArn: it contains the signing region where AWS leaves the Region segment empty.
3. Continue to step task#22 (DeleteIpamPolicy): the ipamPolicy.ipamPolicyArn in the delete response carries the same spurious region.
4. Continue to step task#23: poll DescribeIpamPolicies with IpamPolicyIds=<the deleted policy id>. AWS answers HTTP 400 with Code InvalidIpamPolicyId.NotFound and Message 'The IPAM policy ID (<id>) does not exist.'; the emulator answers HTTP 200 with the policy retained in state 'delete-complete' for the full 180 s poll budget (37 attempts).
