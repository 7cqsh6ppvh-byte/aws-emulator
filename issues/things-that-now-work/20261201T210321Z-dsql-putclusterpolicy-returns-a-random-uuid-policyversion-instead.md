Issue-Source: trace-sweep-divergence
Issue-Trace: dsql-cluster-policy-version-guards
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dsql-cluster-policy-version-guards dsql-cluster-policy-workflow
Issue-Shape-Id: com.amazonaws.dsql#DSQL
Issue-Key: dsql|PutClusterPolicy|2xx->2xx|$.policyVersion
Issue-Commit: b68a7c5f18058292cbc0d45e6f2cf63d32e3605f

# dsql PutClusterPolicy returns a random UUID policyVersion instead of an incrementing decimal version number

> _Note: this issue was identified against the code base at commit `b68a7c5f18058292cbc0d45e6f2cf63d32e3605f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutClusterPolicy

## Description
One net-new root cause in the dsql service, found by replaying the wire fixture corpus (trace set simparity-wire-aws-v1).

Cause 1 of 1: PutClusterPolicy's `policyVersion` is minted as a random UUID, so the value is neither a decimal number nor derived from a per-policy counter, and the response field fails its shape assertion on every policy write.

AWS: Smithy (services/service-com-amazonaws-dsql-dsql/smithy-model/com-amazonaws-dsql-dsql.json) binds PutClusterPolicy POST /cluster/{identifier}/policy -> 200 with required output member `policyVersion` (target com.amazonaws.dsql#PolicyVersion, a plain string with no pattern), and documents what that string must be: GetClusterPolicyOutput$policyVersion — "The version of the policy document. This version number is incremented each time the policy is updated." — and PutClusterPolicyOutput$policyVersion — "The version of the policy after it has been updated or created." PutClusterPolicyInput$expectedPolicyVersion (same PolicyVersion target) is documented as "The expected version of the current policy. This parameter ensures that you're updating the correct version of the policy and helps prevent concurrent modification conflicts", and a stale claim is refused with the modeled ConflictException (409). The requirement that follows is a per-cluster decimal version counter: the first attached policy reads back under the first version, and each later PutClusterPolicy answers the previous number incremented by one, with that same decimal value accepted back in `expectedPolicyVersion`. The version numbers a single recording shows ("1", "2", ...) only fill that template; the requirement is the decimal, monotonically incrementing form, not any one recorded number.

Emulator: PutClusterPolicy answers 200 (status matches) but `$.policyVersion` is a fresh UUID v4 text — the replay reports `$.policyVersion: value_mismatch (expected '<shaped-not-asserted>', got '80954fcf-3d13-43f3-910d-aed9dce5d315')`. The UUID shown is one run's draw; the defect is the form of the mint, not that particular value. The source confirms it is by design: state.rs `new_policy_version()` returns `uuid_from_random_bytes(Uuid::new_v4())`, `mint_policy_version()` re-draws that UUID while avoiding collisions, and `attach_cluster_policy()` stores it as `ClusterPolicy.version` and returns it to the handler — the same mint also versions a policy supplied inline to CreateCluster. Consequently two successive writes in the workflow fixture return two unrelated tokens with no order between them, and the version-guard fixture's conditional writes cannot be built from an arithmetic predecessor/successor.

Why: a client that relies on AWS's behaviour treats `policyVersion` as a number — it parses it with int(), compares two versions to tell which policy document is newer, or computes the next/previous version to drive a conditional PutClusterPolicy (`expectedPolicyVersion`) or DeleteClusterPolicy. Against the emulator every such parse fails and every comparison is meaningless, so version-aware tooling cannot tell an unchanged policy from an updated one, and the ConflictException (409) path AWS reaches when a caller passes a stale numeric version is not even expressible because no version can be named without first reading it.

Fix: the cluster-policy state of the dsql service crate — the policy version mint and the ClusterPolicy record it is stored on (state.rs: new_policy_version / mint_policy_version / attach_cluster_policy), consumed by the PutClusterPolicy handler, by DeleteClusterPolicy and by the CreateCluster inline-policy attach. The version must be a per-cluster decimal counter carried on the policy record and incremented on each successful attach, echoed unchanged by GetClusterPolicy and compared against `expectedPolicyVersion`, instead of a fresh random UUID per write.

Note: an open BEHAVIORAL issue, 20261201T153554Z-dsql-cluster-policy-versions-are-minted-as-random.md, describes the same mint seen through GetClusterPolicy after a CreateCluster inline policy; it carries no wire replay key (its Issue-Key is a behavioral check), so it does not cover these fixture steps. The lockout-safety wording issue 20261029T185208Z-dsql-putclusterpolicy-s-lockout-safety-refusal-carries-the.md is a different defect (ValidationException message text), not the version representation.

Traces: dsql-cluster-policy-version-guards#task#5 (representative), plus the same cause at dsql-cluster-policy-version-guards#task#5, dsql-cluster-policy-workflow#task#4 and dsql-cluster-policy-workflow#task#6.

## Evidence
Replay cluster (verdict: mismatch), divergence_key `service=dsql|PutClusterPolicy|status=200->200|keys=$.policyVersion`:
  fixture dsql-cluster-policy-version-guards, step task#5
  affected (same cause): dsql-cluster-policy-version-guards#task#5, dsql-cluster-policy-workflow#task#4, dsql-cluster-policy-workflow#task#6 (affected_count 3)

Expected (AWS): HTTP 200 with body member `policyVersion` holding a decimal version number for the cluster's policy — the first version for a newly attached policy, and the predecessor incremented by one for each subsequent PutClusterPolicy on the same cluster. The corpus asserts the SHAPE of this value, not one literal ('<shaped-not-asserted>'), precisely because the number itself depends on how many writes preceded it.

Actual (emulator): HTTP 200, `$.policyVersion` = '80954fcf-3d13-43f3-910d-aed9dce5d315' — value_mismatch on $.policyVersion. A random UUID v4: not decimal, not ordered against the previous write's value, and not reconstructible from the request or the cluster's state. Successive writes in dsql-cluster-policy-workflow (task#4, task#6) return two unrelated UUIDs where AWS returns N and N+1.

Source of the mint: services/service-com-amazonaws-dsql-dsql/src/state.rs:2309 `new_policy_version()` -> `uuid_from_random_bytes(Uuid::new_v4())`; :1044 `mint_policy_version()` (re-draws until unused); :1077 `attach_cluster_policy()` stores the drawn token as `ClusterPolicy.version` and returns it.

No status or error-code divergence is involved: the status is 200 on both sides, so the whole divergence is the representation of the returned version string.

## Steps to Reproduce
1. Boot the emulator and point a dsql client at it.
2. CreateCluster(deletionProtectionEnabled=false); poll GetCluster until status == ACTIVE.
3. PutClusterPolicy(identifier=<cluster id>, policy=<a JSON policy document>) and read `policyVersion` from the 200 response. Observe a random UUID (e.g. '80954fcf-3d13-43f3-910d-aed9dce5d315'); AWS returns a decimal version number. int(policyVersion) raises.
4. PutClusterPolicy again with a new document and compare the two returned versions: AWS returns N then N+1; the emulator returns two unrelated UUIDs with no order between them.
5. Try the conditional write AWS supports: PutClusterPolicy(identifier, policy=..., expectedPolicyVersion=<previous version + 1>) to probe the stale-version ConflictException (409). The arithmetic is not expressible against a UUID, so the guard cannot be exercised.
6. Equivalently, replay fixture dsql-cluster-policy-version-guards step task#5 (and dsql-cluster-policy-workflow task#4 / task#6) from trace set simparity-wire-aws-v1.
