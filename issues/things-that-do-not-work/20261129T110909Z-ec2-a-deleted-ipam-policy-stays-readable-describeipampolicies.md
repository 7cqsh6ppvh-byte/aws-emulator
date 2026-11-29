Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.op-contract-delete-ipam-policy
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.op-contract-delete-ipam-policy|_poll_until#14|AssertionError|raise AssertionError(f"condition not met within {timeout_s}s (last={last!r})")
Issue-Commit: 2be4f5ca0893d88ecbca6ce7a9100715afe86670

# ec2: a deleted IPAM policy stays readable — DescribeIpamPolicies keeps answering 200 for a DeleteIpamPolicy'd IpamPolicyId instead of refusing InvalidIpamPolicyId.NotFound

> _Note: this issue was identified against the code base at commit `2be4f5ca0893d88ecbca6ce7a9100715afe86670`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteIpamPolicy

## Description
Cause 1 of 1: DeleteIpamPolicy reports the policy as deleted, but the destination state is never changed, so an independent DescribeIpamPolicies on the same id keeps succeeding instead of refusing it.

AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2) models DeleteIpamPolicy with a required input member IpamPolicyId and output DeleteIpamPolicyResult.IpamPolicy -> IpamPolicy, whose State targets the IpamPolicyState enum (values include delete-in-progress and delete-complete). DescribeIpamPolicies takes IpamPolicyIds (ValueStringList) and returns IpamPolicies (IpamPolicySet). Neither operation declares a modelled error — EC2 is an ec2Query service and reports refusals through the generic error envelope — so the code and message are recorded behavior only. The recording shows: after the delete, an independent DescribeIpamPolicies(IpamPolicyIds=[<ipam-policy-id>]) is REFUSED, not answered with an empty IpamPolicies list, with error code `InvalidIpamPolicyId.NotFound` and message `The IPAM policy ID (<ipam-policy-id>) does not exist.` — the fixed text is `The IPAM policy ID (` ... `) does not exist.` and the only variable part is the IpamPolicyId taken from the request. The recording further shows two refusals on the dead id, both `InvalidIpamPolicyId.NotFound`: a second DeleteIpamPolicy on the id the check itself deleted, and a DeleteIpamPolicy on an entirely unknown (zero-suffixed) id, each with message `The ipam-policy ID '<id>' does not exist` — fixed text `The ipam-policy ID '` ... `' does not exist`, variable part the id from the request. Note the two wordings differ by operation and are not interchangeable.

Emulator: after CreateIpam + CreateIpamPolicy + DeleteIpamPolicy, DescribeIpamPolicies(IpamPolicyIds=[<policy id>]) keeps answering successfully for the whole 30 s poll — the check's probe returns None (no ClientError) on every attempt and the replay ends `AssertionError: condition not met within 30.0s (last=None)`. Because the deleted policy stays readable, the two follow-on refusal arms (second delete on the dead id, delete of a never-created id) are never reached and remain ungraded.

Why: a client cannot tell a deleted IPAM policy from a live one. Delete-then-confirm loops never terminate; code that treats a successful DescribeIpamPolicies as proof the policy still exists will keep operating on, or refuse to recreate, a policy that is gone, and any id-validation path that expects InvalidIpamPolicyId.NotFound for an unknown id silently accepts garbage ids instead.

Fix: the DeleteIpamPolicy handler's state transition (it must move the policy to delete-in-progress/delete-complete and then make it unresolvable, rather than leaving the record live in IPAM state) together with DescribeIpamPolicies' id resolution, which must refuse an explicitly requested IpamPolicyId that is unknown or deleted with InvalidIpamPolicyId.NotFound rather than filtering it out of the result set. The same filter-instead-of-refuse shape is already filed for neighbouring IPAM resources (open issues 20261101T225943Z-ec2-ipam-pool-and-verified-access-delete-paths.md for IPAM pools and 20261030T210852Z-ec2-ipam-prefix-list-resolver-reads-omit-version.md for prefix-list resolvers); neither names IPAM policies or DeleteIpamPolicy/DescribeIpamPolicies, and the replay report does not mark this check as owned by either.

Traces: ec2.op-contract-delete-ipam-policy.

## Evidence
ec2.op-contract-delete-ipam-policy [mismatch]
  Expected: DeleteIpamPolicy returns the policy with State in {delete-in-progress, delete-complete}; an independent DescribeIpamPolicies(IpamPolicyIds=[<policy id>]) then fails with code InvalidIpamPolicyId.NotFound and message "The IPAM policy ID (<policy id>) does not exist."; a second DeleteIpamPolicy on the same id and a DeleteIpamPolicy on an unknown zero-suffixed id both fail with InvalidIpamPolicyId.NotFound and message "The ipam-policy ID '<id>' does not exist".
  Actual: DescribeIpamPolicies on the deleted id keeps returning successfully for the full 30 s poll window (the probe observes no ClientError at all), so the replay fails with:
    File "check_ec2_op_contract_delete_ipam_policy.py", line 51, in run
      describe_code, describe_message = _poll_until(probe, lambda e: e is not None, timeout_s=30.0, interval_s=2.0)
    File "check_ec2_op_contract_delete_ipam_policy.py", line 75, in _poll_until
      raise AssertionError(f"condition not met within {timeout_s}s (last={last!r})")
    AssertionError: condition not met within 30.0s (last=None)
  The two refusal arms after the poll (delete-again, delete-unknown-id) were never executed.

## Steps to Reproduce
1. CreateIpam(Description=<unique name>) and keep the returned IpamId.
2. CreateIpamPolicy(IpamId=<ipam id>, TagSpecifications=[{ResourceType: 'ipam-policy', Tags: [{Key: 'Name', Value: <unique name>}]}]) and keep the returned IpamPolicyId.
3. DeleteIpamPolicy(IpamPolicyId=<policy id>) — observe the returned IpamPolicy.State.
4. Poll DescribeIpamPolicies(IpamPolicyIds=[<policy id>]) every 2 s for 30 s. AWS refuses with InvalidIpamPolicyId.NotFound / "The IPAM policy ID (<policy id>) does not exist."; the emulator keeps answering successfully.
5. Call DeleteIpamPolicy(IpamPolicyId=<policy id>) again, and DeleteIpamPolicy on the same id with its suffix replaced by zeros. AWS refuses both with InvalidIpamPolicyId.NotFound / "The ipam-policy ID '<id>' does not exist".
