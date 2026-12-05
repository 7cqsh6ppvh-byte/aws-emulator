Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dsql.create-cluster-inline-policy-attached
Issue-Shape-Id: com.amazonaws.dsql#DSQL
Issue-Key: dsql.create-cluster-inline-policy-attached|run#10|AssertionError|assert version.isdigit(), f"policyVersion {version!r} is not a version number"
Issue-Commit: 9360eea3d59f81bb4189b8eb4fd8826b32f6067b

# dsql: cluster policy versions are minted as random UUIDs instead of incrementing version numbers

> _Note: this issue was identified against the code base at commit `9360eea3d59f81bb4189b8eb4fd8826b32f6067b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetClusterPolicy

## Description
One net-new root cause in the dsql service.

Cause 1 of 1: `policyVersion` is not a version number.
Failing check: dsql.create-cluster-inline-policy-attached

AWS: the Smithy model for this service declares `PolicyVersion` as the type of the required `policyVersion` member of `GetClusterPolicyOutput`, `PutClusterPolicyOutput` and `DeleteClusterPolicyOutput`, and documents it as a version NUMBER, not an opaque token: GetClusterPolicyOutput$policyVersion — "The version of the policy document. This version number is incremented each time the policy is updated." (PutClusterPolicyOutput$policyVersion — "The version of the policy after it has been updated or created."). The requirement that follows is a decimal version counter per cluster policy: the first attached policy reads back under the first version, and each subsequent PutClusterPolicy answers the previous number incremented by one; `expectedPolicyVersion` / the `expected-policy-version` query parameter carry that same decimal value. The value a single run shows ("1", "2", …) fills that template; the requirement is that the value is a decimal number that increments per update, not any one recorded number.

Emulator: GetClusterPolicy answers `policyVersion` = '808999b8-b636-4871-b527-b0e13efdeed4' for a policy supplied inline to CreateCluster — a random UUID, so it is neither decimal nor incremented. The source confirms this is the design of the mint, not a stray value: services/service-com-amazonaws-dsql-dsql/src/state.rs:2309 `new_policy_version()` returns `uuid_from_random_bytes(Uuid::new_v4())`, `mint_policy_version()` (state.rs:1044) re-draws that UUID, and `attach_cluster_policy()` (state.rs:1077) stores it as `ClusterPolicy.version`; the same mint is used for a policy passed inline to CreateCluster. The check fails at `assert version.isdigit()` with `AssertionError: policyVersion '808999b8-b636-4871-b527-b0e13efdeed4' is not a version number`.

Why: a client that relies on AWS's behaviour treats `policyVersion` as a number — it parses it, compares two versions to tell which policy document is newer, or computes the next/previous version to drive a conditional PutClusterPolicy / DeleteClusterPolicy. Against the emulator every such parse or comparison fails (int() on a UUID raises, ordering is meaningless), and version-aware tooling cannot tell an unchanged policy from an updated one. Because the UUID is not derived from a counter, a stale-version probe (current version + 1) is not even expressible, so the ConflictException path for `expectedPolicyVersion` that AWS reaches with a numeric predecessor/successor is unreachable here. Note: this is distinct from the already-open issue 20261029T185208Z-dsql-putclusterpolicy-s-lockout-safety-refusal-carries-the.md, which concerns the ValidationException wording of the lockout-safety refusal, not the version representation.

Fix: the cluster-policy state in the dsql service crate — the policy version mint and the ClusterPolicy record it is stored on (state.rs), used by the CreateCluster inline-policy attach and by PutClusterPolicy/DeleteClusterPolicy. The version must be a per-policy decimal counter carried on the cluster's policy record and incremented on each attach, with the counter's current value echoed by GetClusterPolicy and compared against `expectedPolicyVersion`, rather than a fresh random UUID per write.

Traces: dsql.create-cluster-inline-policy-attached (mismatch). Code references: services/service-com-amazonaws-dsql-dsql/src/state.rs:1044 (mint_policy_version), :1077 (attach_cluster_policy), :2309 (new_policy_version); services/service-com-amazonaws-dsql-dsql/src/ops/put_cluster_policy.rs:334 (attach).

## Evidence
Check: dsql.create-cluster-inline-policy-attached
Call sequence: CreateCluster(policy=<inline document>, deletionProtectionEnabled=false) -> wait ACTIVE -> GetClusterPolicy(identifier=<cluster id>).

Expected (AWS, per Smithy doc on GetClusterPolicyOutput$policyVersion "This version number is incremented each time the policy is updated"): `policyVersion` is a decimal version number, e.g. the first version of a freshly attached policy; `str.isdigit()` holds and `int(version)+1` names the next version.

Actual (emulator): policyVersion = '808999b8-b636-4871-b527-b0e13efdeed4'
  AssertionError: policyVersion '808999b8-b636-4871-b527-b0e13efdeed4' is not a version number
  (check_dsql_create_cluster_inline_policy_attached.py line 46: `assert version.isdigit()`)

The policy document itself read back correctly — the preceding assertion `json.loads(attached['policy']) == policy` passed — so the divergence is confined to the version representation. The UUID shown is one run's draw; the defect is that the value is a random UUID at all (state.rs:2309 returns uuid v4 text), not that it is this particular UUID.

## Steps to Reproduce
1. Boot the emulator and point a dsql client at it.
2. CreateCluster with deletionProtectionEnabled=false and an inline `policy` JSON document; poll GetCluster until status == ACTIVE.
3. Call GetClusterPolicy(identifier=<identifier from step 2>) and read `policyVersion`.
4. Observe it is a random UUID (e.g. '808999b8-b636-4871-b527-b0e13efdeed4'); AWS returns a decimal version number here. `int(policyVersion)` raises.
5. Equivalently, call PutClusterPolicy(identifier, policy=<document>) twice and compare the two returned `policyVersion` values: AWS returns N then N+1, the emulator returns two unrelated UUIDs.
