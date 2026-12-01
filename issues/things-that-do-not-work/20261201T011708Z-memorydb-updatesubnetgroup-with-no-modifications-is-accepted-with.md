Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: memorydb.subnet-group-update-replaces-subnet-set
Issue-Shape-Id: com.amazonaws.memorydb#AmazonMemoryDB
Issue-Key: memorydb.subnet-group-update-replaces-subnet-set|_error#23|AssertionError|raise AssertionError(f"expected the call to be rejected, but it succeeded: {result!r}")
Issue-Commit: 8794710d02677d098f974615036649f6ee278a7d

# memorydb UpdateSubnetGroup with no modifications is accepted with HTTP 200 instead of refused with InvalidParameterValueException "No modifications were requested."

> _Note: this issue was identified against the code base at commit `8794710d02677d098f974615036649f6ee278a7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateSubnetGroup

## Description
Cause 1 of 1: `UpdateSubnetGroup` carrying only `SubnetGroupName` — neither `SubnetIds` nor `Description` — is executed as a no-op success instead of being refused.
  AWS: Smithy `com.amazonaws.memorydb#UpdateSubnetGroup` input is `{SubnetGroupName: String (required), Description: String, SubnetIds: SubnetIdentifierList}`, i.e. both mutable members are optional in the model, so the "something must change" rule is enforced at runtime, not by the shape. Recorded behavior: a request naming only the group is rejected with HTTP 400, `Error.Code = "InvalidParameterValueException"` and `Error.Message = "No modifications were requested."` — the message is entirely fixed text with no variable part — and the group's subnet set is left untouched. (The same recording shows the neighbouring refusal the emulator already gets right: an unknown subnet id gives `InvalidParameterValueException` / `The provided input subnet ids are invalid : [<subnet-id>].`, fixed text with the rejected ids from the request.)
  Emulator: the call returns HTTP 200 with a full `SubnetGroup` body (Name, VpcId, the unchanged single-subnet `Subnets` list, ARN, SupportedNetworkTypes) and no error at all, so the modification-presence precondition is simply absent from the handler.
  Why: a client that assembles an update from optional fields and accidentally sends none is told the update succeeded. Code that treats a 200 from UpdateSubnetGroup as "the group now has the subnets I intended" proceeds on a group that was never changed, and error-handling paths keyed on InvalidParameterValueException/"No modifications were requested." are unreachable — so a real-AWS no-op guard is lost and the bug surfaces later as a cluster launched into the wrong subnets. It also makes the emulator's refusal surface inconsistent: the sibling invalid-subnet refusal on the same operation is correct, this one is missing.
  Fix: the request validation of the UpdateSubnetGroup handler in the memorydb service crate — before touching stored state, reject a request in which neither `SubnetIds` nor `Description` is present with HTTP 400 / `InvalidParameterValueException` and the message above, leaving the stored subnet group unchanged. Note the fixed issue `20261114T234007Z-memorydb-subnet-group-operations-diverge-from-aws-on.md` covered subnet-group network types, subnet validation and error shape; this precondition was not part of it, and this is an acceptance where AWS refuses (not a refusal regression), so it is a net-new cause rather than a reopen.
  Traces: memorydb.subnet-group-update-replaces-subnet-set.

## Evidence
Behavioral suite run against the emulator built from this checkout: 19/25 passed (76.0%), 5 mismatched, 1 errored, 0 skipped, bootstrap_signal false. memorydb 18/22 (4 failed).

memorydb.subnet-group-update-replaces-subnet-set, check line 68 via the `_error` helper at line 20:
  `code, msg = _error(lambda: m.update_subnet_group(SubnetGroupName=name))`
  -> `AssertionError: expected the call to be rejected, but it succeeded: {'SubnetGroup': {'Name': '<group>', 'VpcId': 'vpc-...', 'Subnets': [{'Identifier': 'subnet-...', 'AvailabilityZone': {'Name': 'us-west-2b'}, 'SupportedNetworkTypes': ['ipv4']}], 'ARN': 'arn:aws:memorydb:<region>:<account>:subnetgroup/<group>', 'SupportedNetworkTypes': ['ipv4']}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}`
  The check asserts `(code, msg) == ("InvalidParameterValueException", "No modifications were requested.")`.

Everything before this point in the check passed, which scopes the defect to the no-modification precondition alone: CreateSubnetGroup with a duplicated subnet id collapsed to one subnet, VpcId matched the subnets' VPC, an omitted Description was absent from the response, SupportedNetworkTypes was ["ipv4"], widening via UpdateSubnetGroup(SubnetIds=[all]) and narrowing to one subnet both read back exactly through DescribeSubnetGroups, and UpdateSubnetGroup(SubnetIds=["subnet-0123456789abcdef0"]) was correctly refused with InvalidParameterValueException / "The provided input subnet ids are invalid : [subnet-0123456789abcdef0].". The group name, vpc/subnet ids, account and region shown above are per-run values; the status, code and message are the requirement.

Model: `UpdateSubnetGroup` input `{SubnetGroupName (required), Description, SubnetIds}`, output `{SubnetGroup}`; modelled errors are InvalidSubnet, ServiceLinkedRoleNotFoundFault, SubnetGroupNotFoundFault, SubnetInUse, SubnetNotAllowedFault, SubnetQuotaExceededFault — InvalidParameterValueException is a service-level error the recordings show on this path, so its code/message are cited as recorded behavior.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout (memorydb is bootstrapped; bootstrap_signal is false).
2. `CreateSubnetGroup(SubnetGroupName=<name>, SubnetIds=[<a valid subnet id>])`.
3. Call `UpdateSubnetGroup(SubnetGroupName=<name>)` with no `SubnetIds` and no `Description`.
4. Observe HTTP 200 and a `SubnetGroup` body. AWS answers HTTP 400 with `Error.Code="InvalidParameterValueException"` and `Error.Message="No modifications were requested."` and leaves the group unchanged.
5. Confirm the neighbouring paths still behave: `UpdateSubnetGroup(SubnetGroupName=<name>, SubnetIds=["subnet-0123456789abcdef0"])` -> InvalidParameterValueException / `The provided input subnet ids are invalid : [subnet-0123456789abcdef0].`, and `UpdateSubnetGroup(SubnetGroupName=<name>, Description=<text>)` -> 200 with the description set and the subnet set unchanged.
6. Re-replay memorydb.subnet-group-update-replaces-subnet-set; it must pass.
