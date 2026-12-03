Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.op-contract-describe-ipam-resource-discoveries
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.op-contract-describe-ipam-resource-discoveries|run#11|AssertionError|assert message == (
Issue-Commit: de695604456ea39f6c25ba2d99943fb92a84ad7b

# ec2 DescribeIpamResourceDiscoveries: the InvalidIpamResourceDiscoveryId.NotFound message is emulator-authored prose, not AWS's wording for this operation

> _Note: this issue was identified against the code base at commit `de695604456ea39f6c25ba2d99943fb92a84ad7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeIpamResourceDiscoveries

## Description
One net-new root cause in ec2, grounded in the single failing ec2 check of this run that the replay report marks neither ALREADY FILED nor OWNED.

Cause 1 of 1: DescribeIpamResourceDiscoveries refuses a well-formed but nonexistent IPAM resource-discovery id with the right error code but the wrong message text.

AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json) models DescribeIpamResourceDiscoveries(DryRun: boolean, IpamResourceDiscoveryIds: ValueStringList, NextToken, MaxResults @range 1..1000, Filters) -> {IpamResourceDiscoveries, NextToken} with errors: [], so EC2 being ec2Query the refusal's code, status and wording are recorded behavior only. The recording shows a well-formed-but-nonexistent id in IpamResourceDiscoveryIds refused (not narrowed to an empty result set, unlike VPC-style filters) with error code InvalidIpamResourceDiscoveryId.NotFound and the message `The IPAM resource discovery (<id>) does not exist.` — its FIXED text is "The IPAM resource discovery (" + ") does not exist." (the resource named in prose, the id in parentheses, a trailing period); its ONLY variable part is the IpamResourceDiscoveryId copied verbatim from the request. The DryRun boundary on the same operation answers DryRunOperation with "Request would have succeeded, but DryRun flag is set." and that part passes.

Emulator: the error code is right but the message is a different sentence — `The ipam-resource-discovery ID '<id>' does not exist` (the id-type token instead of the prose resource name, single quotes instead of parentheses, no trailing period). Replayed assertion: `AssertionError: unexpected InvalidIpamResourceDiscoveryId.NotFound message: "The ipam-resource-discovery ID 'ipam-res-disco-0000000000000000' does not exist"`. The id in that line is the check's fixed probe value and fills the template; it is not part of the requirement.

Why: the message is part of the refusal contract. A client, a runbook or a log assertion that matches AWS's text to tell "this resource discovery does not exist" apart from a malformed-id or a permission failure does not match, so the refusal is unusable for diagnosis even though the code is correct. Note that this is the OPPOSITE wording to the one the open issue 20261203T013225Z-ec2-2-net-new-causes-the-ipam-resource.md requires for AssociateIpamResourceDiscovery / ModifyIpamResourceDiscovery / DeleteIpamResourceDiscovery / GetIpamDiscoveredRoutes (there AWS says `The ipam-resource-discovery ID '<id>' does not exist`): the two wordings are per-operation and must not be collapsed into one shared sentence. That open issue does not carry this check's replay key and does not cover this operation, so a fix that routes every IpamResourceDiscoveryId lookup through a single message will keep one of the two sets failing.

Fix: the not-found refusal raised by the IpamResourceDiscoveryIds lookup in the DescribeIpamResourceDiscoveries handler (its own message, kept distinct from the shared Associate/Modify/Delete/GetIpamDiscoveredRoutes refusal wording).

Traces: ec2.op-contract-describe-ipam-resource-discoveries.

## Evidence
Behavioral suite replay against the booted emulator (simparity-behavioral-aws-v1): total 1728/2267 passed (76.2%); service ec2 1101/1399 (79%), 298 failed, of which this is the only one the report marks neither ALREADY FILED nor OWNED.

Failing check, verbatim from the report:

  #### [mismatch] ec2.op-contract-describe-ipam-resource-discoveries
  Error: File "run.py", line 461, in <lambda>
  body = calls.in_phase(calls.BODY, lambda: fn(ctx))
  File "check_ec2_op_contract_describe_ipam_resource_discoveries.py", line 68, in run
  assert message == (
  AssertionError: unexpected InvalidIpamResourceDiscoveryId.NotFound message: "The ipam-resource-discovery ID 'ipam-res-disco-0000000000000000' does not exist"

The check reached that assertion, so everything before it matched: CreateIpamResourceDiscovery succeeded, DescribeIpamResourceDiscoveries(IpamResourceDiscoveryIds=[<new id>]) reported it at State 'create-complete' with ctx.region among OperatingRegions, and the error CODE for the nonexistent id was the expected InvalidIpamResourceDiscoveryId.NotFound.

Expected (AWS), from the replayed check source:
  code    = "InvalidIpamResourceDiscoveryId.NotFound"
  message = "The IPAM resource discovery (ipam-res-disco-0000000000000000) does not exist."
Actual (emulator):
  code    = "InvalidIpamResourceDiscoveryId.NotFound"  (matches)
  message = "The ipam-resource-discovery ID 'ipam-res-disco-0000000000000000' does not exist"  (diverges)

Fixed text of the required message: "The IPAM resource discovery (" ... ") does not exist.". Variable part: the single IpamResourceDiscoveryId taken from the request ('ipam-res-disco-0000000000000000' is only this check's probe value).

The DryRun leg that follows was never reached by this run; it asserts DryRunOperation with "Request would have succeeded, but DryRun flag is set.".

## Steps to Reproduce
Boot the emulator and point a botocore ec2 client at it.

1. ec2:CreateIpamResourceDiscovery(OperatingRegions=[{RegionName: <region>}], Description=<name>, TagSpecifications=[{ResourceType: 'ipam-resource-discovery', Tags: [{Key: 'Name', Value: <name>}]}]) and keep the returned IpamResourceDiscoveryId.
2. Poll ec2:DescribeIpamResourceDiscoveries(IpamResourceDiscoveryIds=[<that id>]) until State == 'create-complete' and confirm OperatingRegions contains the client's region. (This part already matches.)
3. ec2:DescribeIpamResourceDiscoveries(IpamResourceDiscoveryIds=['ipam-res-disco-0000000000000000']) — a well-formed, nonexistent id.
   Expected (AWS): error code InvalidIpamResourceDiscoveryId.NotFound with message "The IPAM resource discovery (ipam-res-disco-0000000000000000) does not exist."
   Observed (emulator): error code InvalidIpamResourceDiscoveryId.NotFound with message "The ipam-resource-discovery ID 'ipam-res-disco-0000000000000000' does not exist"
4. ec2:DescribeIpamResourceDiscoveries(DryRun=True) must answer DryRunOperation with "Request would have succeeded, but DryRun flag is set." (not reached by the failing run; confirm it after the fix).
5. Re-replay ec2.op-contract-describe-ipam-resource-discoveries to confirm. Keep the Associate/Modify/Delete/GetIpamDiscoveredRoutes wording required by 20261203T013225Z-ec2-2-net-new-causes-the-ipam-resource.md intact — the two sentences are per-operation.
