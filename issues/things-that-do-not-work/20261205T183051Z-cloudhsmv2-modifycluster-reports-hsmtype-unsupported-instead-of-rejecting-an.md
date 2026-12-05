Issue-Source: trace-sweep-divergence
Issue-Trace: cloudhsmv2-cluster-lifecycle-tag-roundtrip-and-modify-rejected
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudhsmv2-cluster-lifecycle-tag-roundtrip-and-modify-rejected
Issue-Shape-Id: com.amazonaws.cloudhsmv2#BaldrApiService
Issue-Key: cloudhsmv2|ModifyCluster|4xx->4xx|$.Message
Issue-Commit: 9bf715a4d9ee1279fdf37cd474c3920896b3e23c

# ModifyCluster reports HsmType unsupported instead of rejecting an UNINITIALIZED cluster

> _Note: this issue was identified against the code base at commit `9bf715a4d9ee1279fdf37cd474c3920896b3e23c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ModifyCluster

## Description
Cause 1 of 1: ModifyCluster on a cluster that is not in a modifiable state returns the wrong error message, because the emulator validates the HsmType value before it checks the cluster's lifecycle state.

AWS: Smithy model com-amazonaws-cloudhsmv2-baldrapiservice ModifyCluster takes a required ClusterId (pattern ^cluster-[2-7a-zA-Z]{11,16}$) plus optional HsmType (@length 0..32, pattern ^((p|)hsm[0-9][a-z.]*\.[a-zA-Z]+)$) and BackupRetentionPolicy, and models CloudHsmInvalidRequestException (client, HTTP 400, "The request was rejected because it is not a valid request"). Beyond the error shapes the model is prose-only about ordering, so for the precedence and the message text this is recorded behavior only: the recording shows AWS answering HTTP 400 with a message of the form "Cluster <ClusterId> is in state <ClusterState> and cannot be modified." In that template the fixed text is "Cluster ", " is in state " and " and cannot be modified."; the variable parts are the cluster id taken from the request's ClusterId member and the cluster's current state taken from emulator state (the recorded run happened to carry cluster-l5M4q7EXajl and UNINITIALIZED — those are values filling the template, not part of it). AWS therefore gates the modification on the cluster's lifecycle state BEFORE it passes judgement on the HsmType value: a cluster that has no HSM in it yet cannot be modified at all, whatever HsmType is asked for.

Emulator: for the same request the emulator answers HTTP 400 but with Message "Provided HsmType is not supported." ($.Message value_mismatch: expected 'Cluster cluster-l5M4q7EXajl is in state UNINITIALIZED and cannot be modified.', got 'Provided HsmType is not supported.'). The status and the error shape line up; only the message diverges, which shows the handler evaluating the HsmType argument first and never reaching (or never emitting) the cluster-state rejection. Hypothesis: the emulator's HsmType allow-list is applied as the first validation step in ModifyCluster, so any non-modifiable cluster is reported as an HsmType problem.

Why: a client relying on AWS's behavior reads the message to decide what to do next. AWS's message says the cluster is in the wrong lifecycle state, so the correct client reaction is to wait for / initialize the cluster and retry the same ModifyCluster call unchanged. The emulator's message says the requested HsmType is unsupported, which tells the client its argument is wrong: SDK users, retry wrappers and operators parsing the message will change or drop the HsmType, give up on a request that would in fact succeed once the cluster is ACTIVE, or report a bogus "unsupported instance type" failure. Tests that assert on CloudHSM lifecycle rejection text fail against the emulator even though the HTTP status and error code agree.

Fix: ModifyCluster's handler/validation in the cloudhsmv2 service crate. The cluster lookup and lifecycle-state check must run before HsmType value validation, and when the cluster is in a state that cannot be modified the handler must emit the state-rejection message templated from the request's ClusterId and the stored cluster state rather than the HsmType message. (Note: the one open cloudhsmv2 issue, "Deleted CloudHSM cluster disappears from DescribeClusters instead of staying describable as the terminal DELETED tombstone", is about DescribeClusters tombstoning and does not cover this ModifyCluster validation-ordering defect.)

Traces: cloudhsmv2-cluster-lifecycle-tag-roundtrip-and-modify-rejected#task#8 (the only member of the cluster).

## Evidence
Fixture cloudhsmv2-cluster-lifecycle-tag-roundtrip-and-modify-rejected, step task#8, operation ModifyCluster.
Expected (recorded AWS): HTTP 400, $.Message = "Cluster cluster-l5M4q7EXajl is in state UNINITIALIZED and cannot be modified."
Actual (emulator):      HTTP 400, $.Message = "Provided HsmType is not supported."
Verdict: mismatch; divergence_key service=cloudhsmv2|ModifyCluster|status=400->400|keys=$.Message. Status and error shape agree; only the message body diverges, so the defect is which validation rule fires first, not the HTTP mapping.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture cloudhsmv2-cluster-lifecycle-tag-roundtrip-and-modify-rejected: CreateCluster, the tag round-trip steps, then step task#8 which calls ModifyCluster on the freshly created (still UNINITIALIZED) cluster, passing an HsmType.
3. Inspect the 400 response body's Message field. Expected the cluster-state rejection "Cluster <ClusterId> is in state <state> and cannot be modified."; the emulator returns "Provided HsmType is not supported."
4. Equivalent by hand: CreateCluster, then immediately ModifyCluster with that ClusterId and any HsmType before the cluster leaves UNINITIALIZED.
