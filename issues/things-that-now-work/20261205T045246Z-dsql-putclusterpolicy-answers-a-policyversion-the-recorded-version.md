Issue-Source: trace-sweep-divergence
Issue-Trace: dsql-cluster-policy-workflow
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dsql-cluster-policy-workflow
Issue-Shape-Id: com.amazonaws.dsql#DSQL
Issue-Key: dsql|PutClusterPolicy|2xx->2xx|$.policyVersion
Issue-Commit: c72428f0d3539f04ed442e7cd7e85f5df242dd5c

# dsql PutClusterPolicy answers a policyVersion the recorded version sequence does not admit

> _Note: this issue was identified against the code base at commit `c72428f0d3539f04ed442e7cd7e85f5df242dd5c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutClusterPolicy

## Description
One net-new root cause in the dsql service, found by replaying the wire fixture corpus (trace set simparity-wire-aws-v1, score 96.9%, 3 mismatched steps).

Cause 1 of 1: every PutClusterPolicy step of the cluster-policy workflow fixture answers HTTP 200 with a $.policyVersion the recorded version sequence for that cluster does not admit — the emulator's version is a bare per-cluster write counter that always answers '1' for the first write it sees, so both policy writes in the fixture report a version other than the one AWS reported at the same point of the same call sequence.

AWS: Smithy (services/service-com-amazonaws-dsql-dsql/smithy-model/com-amazonaws-dsql-dsql.json) binds PutClusterPolicy to POST /cluster/{identifier}/policy -> 200 and declares the output member policyVersion as @required, targeting com.amazonaws.dsql#PolicyVersion — a plain string shape with no @pattern and no @length, so the model constrains the token's characters not at all. What the model DOES state is the member's meaning: PutClusterPolicyOutput$policyVersion — "The version of the policy after it has been updated or created." — and the sibling GetClusterPolicyOutput$policyVersion — "The version of the policy document. This version number is incremented each time the policy is updated." PutClusterPolicyInput$expectedPolicyVersion (same PolicyVersion target) is "The expected version of the current policy. This parameter ensures that you're updating the correct version of the policy and helps prevent concurrent modification conflicts", refused with the modeled ConflictException (409) when stale. The requirement that follows from the model is therefore a per-cluster version that advances by one on each policy update and can be named back in expectedPolicyVersion. The CONCRETE token AWS puts on the wire at a given point of a call sequence is recorded behavior only: the corpus deliberately does not assert the literal (the replay reports the expected side as '<shaped-not-asserted>') because the value depends on how many policy writes preceded it, and it asserts the recorded value's shape instead. For the two PutClusterPolicy steps of fixture dsql-cluster-policy-workflow the recorded token does not admit what the emulator serves. No status or error code is involved here: both sides answer 200, so the whole divergence is the version token in the success body.

Emulator: PutClusterPolicy answers 200 and $.policyVersion = '1' at dsql-cluster-policy-workflow#task#4, reported as "$.policyVersion: value_mismatch (expected '<shaped-not-asserted>', got '1')", and the same cause recurs at the fixture's second policy write, dsql-cluster-policy-workflow#task#6 (affected_count 2, divergence_key service=dsql|PutClusterPolicy|status=200->200|keys=$.policyVersion). The version is drawn by Cluster::attach_policy, which increments the cluster-held counter policy_versions_issued and renders it as a bare decimal, so the first policy write a cluster takes always answers exactly '1' and each later write answers the previous number plus one; the counter counts WRITES rather than the document in place, and CreateCluster's inline policy draws from the same counter. The decimal RENDERING itself is no longer the defect: the sibling fixture step dsql-cluster-policy-version-guards#task#5, which belonged to this same divergence cluster while the mint produced UUIDs, now passes. What still diverges is which policy writes consume a version and what version the workflow fixture's first write must answer.

Hypothesis: the recorded run's token at the workflow fixture's first PutClusterPolicy is not that cluster's first version — AWS counts a policy write (or starts the sequence) where the emulator's counter does not — so the fixture's whole sequence is displaced by the same offset, which is why both of its policy writes diverge while the version-guards fixture, whose writes are all plain Puts on a fresh cluster, matches.

Why: a client that relies on AWS's behavior treats policyVersion as the handle on the policy's generation — it parses and compares two versions to decide which document is newer, and it feeds a version back as expectedPolicyVersion (or the expected-policy-version query parameter) to make a conditional write. Against the emulator the version a cluster reports at a given point of a call sequence is not the one AWS reports, so a client that recorded or computed a version against AWS and replays it hits the ConflictException (409) path where AWS accepts the write, and version-aware tooling that reasons across CreateCluster-inline, PutClusterPolicy and DeleteClusterPolicy draws the wrong conclusion about which generation is attached.

Fix: the cluster-policy version mint in the dsql service crate's state — Cluster::attach_policy and the cluster-held counter policy_versions_issued it draws from — together with its three consumers: the PutClusterPolicy handler's attach, the DeleteClusterPolicy removal and the CreateCluster inline-policy attach. What has to change is the SEQUENCE the mint produces (which policy operations consume a version, and what version the first write of a cluster answers), not the decimal rendering, which already matches.

Not already filed: the resolved issue 20261201T210321Z-dsql-putclusterpolicy-returns-a-random-uuid-policyversion-instead.md carries this same replay key but is closed — it covered the UUID form of the mint, and a resolved issue never covers a live failure; the replay reports this cluster with an empty owned_by and an empty stub_path. The open behavioral issue 20261201T153554Z-dsql-cluster-policy-versions-are-minted-as-random.md describes the same mint through GetClusterPolicy after a CreateCluster inline policy and carries a behavioral check key, not this fixture step.

Traces: dsql-cluster-policy-workflow#task#4 (representative), same cause at dsql-cluster-policy-workflow#task#6. Code references: services/service-com-amazonaws-dsql-dsql/src/state.rs:463 (Cluster::attach_policy), :421 (policy_versions_issued), :1070 (attach_cluster_policy); services/service-com-amazonaws-dsql-dsql/src/ops/put_cluster_policy.rs:334 (attach); services/service-com-amazonaws-dsql-dsql/src/ops/create_cluster.rs:536 (inline-policy attach).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, 12 fixtures replayed, 96 steps, 93 passed, 3 mismatched, score 96.9%, bootstrap_signal false, divergence_count 2.

Divergence cluster (verdict mismatch), divergence_key service=dsql|PutClusterPolicy|status=200->200|keys=$.policyVersion:
- fixture dsql-cluster-policy-workflow, step task#4 (representative)
- affected (same cause): dsql-cluster-policy-workflow#task#4, dsql-cluster-policy-workflow#task#6 (affected_count 2)
- stub_path empty (the operation is implemented), owned_by empty (no open issue carries this replay key)
- detail: "$.policyVersion: value_mismatch (expected '<shaped-not-asserted>', got '1')"

Expected (AWS): HTTP 200 with the @required body member policyVersion holding the version of the cluster's policy AFTER this write — a per-cluster version that advances by one on each policy update (GetClusterPolicyOutput$policyVersion: "This version number is incremented each time the policy is updated") and that can be named back in expectedPolicyVersion. The corpus asserts the SHAPE of that token rather than one literal ('<shaped-not-asserted>'), precisely because the number depends on how many policy writes preceded it in the fixture; the recorded token at these two steps does not admit the emulator's value.

Actual (emulator): HTTP 200, $.policyVersion = '1' at task#4 and the same cause at task#6 — value_mismatch on $.policyVersion only. Fixed text of the value's template: a decimal version of the cluster's policy. Variable part taken from state: how many policy writes that cluster has taken. The literal '1' is one run's position in the sequence and is not itself the requirement; the requirement is that the version a given policy write answers is the one AWS's version sequence puts at that point of the same call sequence.

Status and error channel agree on both sides (200 -> 200, no modeled error), so nothing about ConflictException/ResourceNotFoundException wording is part of this finding.

Scope note: the third mismatched step in this replay (dsql-vpc-endpoint-service-name#task#3, $.clusterVpcEndpoint) is owned by open issue 20261126T061639Z-dsql-getvpcendpointservicename-returns-a-clustervpcendpoint-host-the-emulator.md and is not part of this issue.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay wire fixture dsql-cluster-policy-workflow from trace set simparity-wire-aws-v1.
2. At step task#4 the fixture performs PutClusterPolicy (POST /cluster/{identifier}/policy) on the cluster the fixture created earlier, and at step task#6 it performs the next policy write on the same cluster.
3. Read $.policyVersion from each 200 response: the emulator answers '1' for the first write it sees and the next decimal for the following one, because the version is a bare per-cluster write counter.
4. Compare against the recorded response for the same step: the recorded version sequence does not admit those values (replay verdict value_mismatch on $.policyVersion at both task#4 and task#6), while the sibling fixture dsql-cluster-policy-version-guards#task#5 now agrees.
5. Equivalently, without the corpus: CreateCluster(deletionProtectionEnabled=false) -> poll GetCluster until ACTIVE -> PutClusterPolicy(policy=<document>) -> GetClusterPolicy -> PutClusterPolicy(policy=<another document>), and check that each returned policyVersion is the version AWS's sequence places at that point and that feeding a previously returned version back as expectedPolicyVersion is accepted rather than refused with ConflictException (409).
