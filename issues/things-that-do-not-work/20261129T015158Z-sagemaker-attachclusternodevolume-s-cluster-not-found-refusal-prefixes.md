Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker.attach-cluster-node-volume-unknown-node-not-found
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker.attach-cluster-node-volume-unknown-node-not-found|run#34|AssertionError|assert bogus_message == expected_bogus, f"expected message {expected_bogus!r}, got {bogus_message!r}"
Issue-Commit: 62c5445c9e0727bd97f8fa2195dff7bb046bd210

# sagemaker: AttachClusterNodeVolume's cluster-not-found refusal prefixes the internal class name onto the message ("ClusterNotExistsException: Specified cluster not found"), while the node-not-found refusal on the same operation does not

> _Note: this issue was identified against the code base at commit `62c5445c9e0727bd97f8fa2195dff7bb046bd210`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachClusterNodeVolume

## Description
One net-new root cause in the emulated SageMaker HyperPod cluster plane, grounded in a failing behavioral check the suite report lists under `### sagemaker`.

=== Cause 1 of 1: the ResourceNotFound message for an ARN that resolves to no HyperPod cluster carries an "ClusterNotExistsException: " prefix the recorded response for this flow does not have ===

AWS: Smithy (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json) — AttachClusterNodeVolume models exactly one error, `ResourceNotFound` (errorKind client, HTTP 400, doc "Resource being access is not found."), whose only member is `Message`; `ClusterArn` is required with pattern `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:cluster/[a-z0-9]{12}$`. The message text itself is NOT in the model, so this is recorded behavior only: for a well-formed `ClusterArn` that names no cluster of the account/region — with a `VolumeId` the account really does hold, so the volume precondition does not preempt the cluster lookup — the recording shows HTTP 400, Error.Code `ResourceNotFound`, Error.Message exactly `Specified cluster not found`. The whole sentence is fixed text for this error class: no part of it is taken from the request (the ARN is not echoed). The sibling refusal in the same recording — a `NodeId` that names no node of a cluster that DOES resolve — is the same code with the different fixed sentence `Specified cluster node not found`, and the two must stay distinguishable by message, which the recording also asserts explicitly.

Emulator: the status (400) and the code (`ResourceNotFound`) are right, and the node-not-found sentence is right (`Specified cluster node not found`, asserted earlier in the same check and passing). The cluster-not-found sentence is wrong: it comes back as `ClusterNotExistsException: Specified cluster not found` — the internal raising class name, a colon and a space, prepended to the fixed sentence. The prefix is produced deliberately by the shared cluster lookup message builder `crate::state::cluster_not_found(..)`, which (per the handler's own comment) "decides this from the FORM the identifier arrived in" and so prefixes the class name whenever the cluster is addressed by ARN — exactly the form AttachClusterNodeVolume's required `ClusterArn` always arrives in. The result is also internally inconsistent: one refusal of this operation carries a class-name prefix and the other does not.

NOTE for the fixer — this contradicts Cause 2 of the still-open issue 20261127T123223Z-sagemaker-6-net-new-causes-runtime-free-condition.md, which asserts the opposite for the same operation and the same input form (bogus `ClusterArn`): that AWS's message IS `ClusterNotExistsException: Specified cluster not found` and the emulator was dropping the prefix. The emulator has since been changed to emit the prefix, and that change is what this check now fails on. The checks that issue cites (sagemaker.attach-cluster-node-volume-cluster-not-found, sagemaker.attach-cluster-node-volume-missing-node-not-found) no longer appear in the failing list, while sagemaker.attach-cluster-node-volume-unknown-node-not-found now does. The two recordings cannot both be satisfied by one unconditional sentence, so resolve the wording for the ARN-addressed cluster lookup against the recordings of BOTH checks before changing the builder, and re-replay all three ids rather than flipping the prefix back on and off.

Why: SageMaker reuses the single wire code `ResourceNotFound` for many missing subjects and a client can only tell them apart by the message. A caller that branches on the documented sentence to distinguish "no such cluster" from "no such node" (retry against another cluster vs. re-enumerate nodes) matches neither an equality nor a prefix test against `ClusterNotExistsException: Specified cluster not found`, and falls through to generic error handling. The internal exception class name also leaks into caller logs and user-facing error text where AWS's bare sentence is expected.

Fix: the shared cluster-lookup refusal message builder `crate::state::cluster_not_found` in services/service-com-amazonaws-sagemaker-sagemaker/src/state.rs, as consumed by the AttachClusterNodeVolume handler (and by the DescribeCluster / DescribeClusterNode cluster lookups that share it) — the message for a cluster that resolves to nothing must be one fixed sentence for this error class, not one that varies with whether the caller addressed the cluster by name or by ARN, and it must match the sentence the recordings show for the ARN-addressed lookup.

Traces: sagemaker.attach-cluster-node-volume-unknown-node-not-found (the assertion that fails is on the bogus-ARN control at the end of the check; the earlier node-not-found and the positive DescribeCluster control pass, so the cluster, the volume and the node lookups are all genuinely exercised). Emulator code: services/service-com-amazonaws-sagemaker-sagemaker/src/ops/attach_cluster_node_volume.rs lines 208-213 (cluster lookup, message from crate::state::cluster_not_found) vs. lines 260-272 (node lookup, message from crate::state::CLUSTER_NODE_NOT_FOUND).

## Evidence
Replay output, verbatim from the behavioral suite report under `### sagemaker`:

[mismatch] sagemaker.attach-cluster-node-volume-unknown-node-not-found
  File "check_sagemaker_attach_cluster_node_volume_unknown_node_not_found.py", line 121, in run
    assert bogus_message == expected_bogus, f"expected message {expected_bogus!r}, got {bogus_message!r}"
  AssertionError: expected message 'Specified cluster not found', got 'ClusterNotExistsException: Specified cluster not found'

The failing call, from the check body:
  sm.attach_cluster_node_volume(ClusterArn=<arn:aws:sagemaker:<region>:<account>:cluster/<12 hex chars naming no cluster>>, NodeId='i-00000000', VolumeId=<a real available gp3 volume>)

Expected: HTTP 400, Error.Code 'ResourceNotFound', Error.Message 'Specified cluster not found'.
Actual:   HTTP 400, Error.Code 'ResourceNotFound' (correct), Error.Message 'ClusterNotExistsException: Specified cluster not found'.

Fixed text vs. values: the entire expected message is fixed text for this error class — nothing in it comes from the request or from state (the ARN, the account id and the region in the request are NOT part of the message). The diverging part is purely the added prefix 'ClusterNotExistsException: '.

The same check's earlier assertions PASSED, which localises the defect:
  - attach_cluster_node_volume(ClusterArn=<the real cluster's ARN>, NodeId='i-00000000', ...) -> ('ResourceNotFound', 'Specified cluster node not found')  [correct, no prefix]
  - describe_cluster_node(ClusterName=<real cluster>, NodeId='i-00000000')                   -> ('ResourceNotFound', 'Specified cluster node not found')  [correct, no prefix]
  - describe_cluster(ClusterName=<real cluster>) returned the expected ClusterArn/ClusterName [positive control]
  - describe_volumes(<the volume>)[0].State == 'available'                                   [effect absent: the rejected call touched nothing]
So only the cluster-not-found sentence diverges, and it diverges by carrying a class-name prefix the node-not-found sentence does not.

Conflicting prior recording (for the fixer, not evidence of this defect): open issue 20261127T123223Z-sagemaker-6-net-new-causes-runtime-free-condition.md, Cause 2, records the prefixed form as AWS's answer for the same operation and input form.

## Steps to Reproduce
Against the booted emulator with boto3/botocore pointed at it, in one region/account:

1. Create an IAM role SageMaker can assume (trust principal sagemaker.amazonaws.com) and create a minimal one-instance-group Slurm HyperPod cluster with sagemaker.create_cluster; wait for it to be describable.
2. Create a real 1 GiB gp3 EBS volume with ec2.create_volume and wait for it to be 'available' (a VolumeId the account does not hold is refused by the volume precondition first and masks the cluster lookup).
3. Call sagemaker.attach_cluster_node_volume(ClusterArn='arn:aws:sagemaker:<region>:<account>:cluster/<any 12 hex chars that name no cluster>', NodeId='i-00000000', VolumeId=<that volume>).
   Observe: HTTP 400, Error.Code 'ResourceNotFound', Error.Message 'ClusterNotExistsException: Specified cluster not found' instead of 'Specified cluster not found'.
4. For contrast, call the same operation with ClusterArn=<the real cluster's ARN> and the same bogus NodeId. Observe Error.Code 'ResourceNotFound' with Error.Message 'Specified cluster node not found' — no class-name prefix — showing the two refusals of one operation are worded inconsistently.

Replay: sagemaker.attach-cluster-node-volume-unknown-node-not-found.
