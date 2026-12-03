Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker.attach-cluster-node-volume-cluster-not-found sagemaker.attach-cluster-node-volume-missing-node-not-found
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker.attach-cluster-node-volume-cluster-not-found|run#12|AssertionError|assert msg == expected, f"expected message {expected!r}, got {msg!r}"
Issue-Key: sagemaker.attach-cluster-node-volume-missing-node-not-found|run#12|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Commit: d4a4def73a1e1d0f77776bf98f018b494cd19be5

# sagemaker: AttachClusterNodeVolume's ARN-addressed cluster-not-found refusal answers the bare sentence 'Specified cluster not found' where these recordings show 'ClusterNotExistsException: Specified cluster not found' (conflicts with two already-fixed issues — resolve all three recordings together)

> _Note: this issue was identified against the code base at commit `d4a4def73a1e1d0f77776bf98f018b494cd19be5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachClusterNodeVolume

## Description
One net-new root cause in the emulated SageMaker HyperPod cluster plane, grounded in two failing behavioral checks the suite report lists under `### sagemaker`. Both fail on the SAME assertion of the SAME operation, so they are one cause.

=== Cause 1 of 1: the ResourceNotFound Message for a well-formed ClusterArn that names no HyperPod cluster omits the 'ClusterNotExistsException: ' prefix these two recordings show ===

AWS: Smithy (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json) — AttachClusterNodeVolume declares exactly one error, `ResourceNotFound` (errorKind client, httpError 400, doc "Resource being access is not found."), whose only member is `Message`; `ClusterArn` is required, length 0..256, pattern `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:cluster/[a-z0-9]{12}$`, and `NodeId` is required with pattern `^i-[a-f0-9]{8}(?:[a-f0-9]{9})?$`. The message TEXT is not in the model, so this is recorded behavior only. In both of these recordings, a request whose `VolumeId` is a volume the account really does hold (so the volume precondition does not preempt the cluster lookup) and whose `ClusterArn` is well-formed but names no cluster of the account/region is answered HTTP 400, Error.Code `ResourceNotFound`, Error.Message exactly `ClusterNotExistsException: Specified cluster not found`. The whole message is FIXED text for this error class — the ARN, the account id, the region and the NodeId from the request are NOT echoed into it, so no part of it is a per-run value. Sibling sentences in the same recordings, which stay distinct under the same code: a `NodeId` that names no node of a resolved cluster, and DescribeClusterNode on an absent node, are `Specified cluster node not found` with NO prefix (recorded behavior only), and the same check's DescribeCluster(ClusterName=<that bogus ARN>) is recorded as the prefixed `ClusterNotExistsException: Specified cluster not found` as well, i.e. the prefix belongs to the cluster lookup's sentence rather than to one operation.

Emulator: the status (400) and the code (`ResourceNotFound`) are correct; only the sentence diverges. The emulator answers the bare `Specified cluster not found`. The wording is produced by the shared builder `crate::state::cluster_not_found(identifier)`, which returns the constant `CLUSTER_NOT_FOUND = "Specified cluster not found"` unprefixed whenever the identifier is an ARN (and `Cluster with name <name> not found` for the name form), and whose doc comment states as a rule that "No error class, code or exception name is ever prefixed onto it". That rule is what these two recordings contradict for the ARN-addressed lookup.

CONFLICT the fixer must resolve before touching the builder (not evidence of this defect, but part of it): this exact sentence has already been flipped twice. Issue 20261127T123223Z-sagemaker-6-net-new-causes-runtime-free-condition.md (now fixed) required the PREFIXED form for this input shape; issue 20261129T015158Z-sagemaker-attachclusternodevolume-s-cluster-not-found-refusal-prefixes.md (now fixed) and 20261029T070612Z-sagemaker-attachclusternodevolume-s-cluster-not-found-message-is.md (now fixed) required the BARE form, grounded in check `sagemaker.attach-cluster-node-volume-unknown-node-not-found`, which currently PASSES and is not in this run's failing list. One unconditional sentence cannot satisfy both recordings, so flipping the prefix back on will simply re-break that third check. Observable difference between the recordings, stated without a conclusion: in the two checks filed here the account/region holds NO HyperPod cluster at all and the bogus ARN is the only cluster referenced, while in the passing check a real cluster exists and has already been resolved successfully by earlier calls of the same check before the bogus-ARN control runs. Hypothesis (neither the model nor the recordings state this): the prefixed sentence is what the cluster-directory lookup answers when it resolves nothing for the account/region, and the bare sentence is what a resolved-cluster path answers — a fixer should settle the discriminator against all three recordings rather than toggling the constant.

Why: SageMaker reuses the single wire code `ResourceNotFound` for every missing subject of this operation, so a client can only tell "no such cluster" from "no such node" by the message. A caller that equality- or prefix-matches AWS's recorded sentence to decide whether to retry against another cluster or to re-enumerate the cluster's nodes matches neither against the emulator's answer and falls through to generic error handling; the same bare sentence also reaches user-facing error text and logs where AWS's prefixed one is expected.

Fix: the shared cluster-lookup refusal wording in the SageMaker state slice — `crate::state::cluster_not_found` / `CLUSTER_NOT_FOUND` — as consumed by the AttachClusterNodeVolume handler's cluster lookup and by the DescribeCluster / DescribeClusterNode cluster lookups that share it. The sentence for an ARN that resolves to no cluster must be the one these recordings show, and the resolution must keep the node-not-found sentence unprefixed and keep the currently-passing unknown-node recording satisfied.

Traces: sagemaker.attach-cluster-node-volume-cluster-not-found and sagemaker.attach-cluster-node-volume-missing-node-not-found (both fail on the first AttachClusterNodeVolume assertion). Re-replay also sagemaker.attach-cluster-node-volume-unknown-node-not-found, which currently passes on the bare sentence. Emulator code: services/service-com-amazonaws-sagemaker-sagemaker/src/ops/attach_cluster_node_volume.rs lines 206-211 (cluster lookup, message from crate::state::cluster_not_found) vs. lines 258-270 (node lookup, message from crate::state::CLUSTER_NODE_NOT_FOUND); services/service-com-amazonaws-sagemaker-sagemaker/src/state.rs lines 4140-4188 (CLUSTER_NOT_FOUND, cluster_not_found, CLUSTER_NODE_NOT_FOUND).

## Evidence
Replay output, verbatim from the behavioral suite report under `### sagemaker`:

[mismatch] sagemaker.attach-cluster-node-volume-cluster-not-found
  File "check_sagemaker_attach_cluster_node_volume_cluster_not_found.py", line 41, in run
    assert msg == expected, f"expected message {expected!r}, got {msg!r}"
  AssertionError: expected message 'ClusterNotExistsException: Specified cluster not found', got 'Specified cluster not found'

[mismatch] sagemaker.attach-cluster-node-volume-missing-node-not-found
  File "check_sagemaker_attach_cluster_node_volume_missing_node_not_found.py", line 50, in run
    assert message == expected, f"expected message {expected!r}, got {message!r}"
  AssertionError: expected message 'ClusterNotExistsException: Specified cluster not found', got 'Specified cluster not found'

The failing call, from both check bodies:
  sm.attach_cluster_node_volume(ClusterArn='arn:aws:sagemaker:<region>:<account>:cluster/<12 hex chars naming no cluster>', NodeId='i-<well-formed instance id>', VolumeId=<a real gp3 EBS volume the account holds>)

Expected: HTTP 400, Error.Code 'ResourceNotFound', Error.Message 'ClusterNotExistsException: Specified cluster not found'.
Actual:   HTTP 400, Error.Code 'ResourceNotFound' (correct), Error.Message 'Specified cluster not found'.

Fixed text vs. values: the entire expected message is fixed text for this error class. Nothing in it is taken from the request or from state — the ARN, the region, the account id and the NodeId are not echoed — so the only diverging part is the missing leading 'ClusterNotExistsException: '. The 12-hex cluster id and the i-… node id in the reproduction are per-run values that fill the request, not the message.

Discriminating controls the same checks carry (not reached, because the assertion above fires first):
  - the SAME bogus ARN with NodeId='not-a-real-node-id' must be 'ValidationException' with "1 validation error detected: Value 'not-a-real-node-id' at 'nodeId' failed to satisfy constraint: Member must satisfy regular expression pattern: i-[a-f0-9]{8}(?:[a-f0-9]{9})?" — i.e. the shape failure must preempt the not-found, which localises this finding to the message of the not-found path only;
  - describe_cluster(ClusterName=<the same bogus ARN>) is recorded as 'ResourceNotFound' / 'ClusterNotExistsException: Specified cluster not found';
  - describe_cluster_node(ClusterName=<the same bogus ARN>, NodeId=<well-formed>) is recorded as 'ResourceNotFound' / 'Specified cluster node not found' — unprefixed.

Contradicting recording the fixer must reconcile (not evidence of this defect): check sagemaker.attach-cluster-node-volume-unknown-node-not-found passes in this run with exactly the bare sentence, and the fixed issues 20261129T015158Z / 20261029T070612Z were filed from it.

## Steps to Reproduce
Against the booted emulator with boto3/botocore pointed at it, in one region/account that holds NO HyperPod cluster:

1. Create a real 1 GiB gp3 EBS volume with ec2.create_volume in an available AZ and note its VolumeId (a VolumeId the account does not hold is refused by this operation's volume precondition first and masks the cluster lookup).
2. Call sagemaker.attach_cluster_node_volume(ClusterArn='arn:aws:sagemaker:<region>:<account>:cluster/<any 12 hex chars naming no cluster>', NodeId='i-0123456789abcdef0', VolumeId=<that volume>).
   Observe: HTTP 400, Error.Code 'ResourceNotFound' (correct), Error.Message 'Specified cluster not found' instead of 'ClusterNotExistsException: Specified cluster not found'.
3. Call sagemaker.describe_cluster(ClusterName=<that same bogus ARN>) and observe the same bare sentence where the recording shows the prefixed one.
4. For contrast, repeat step 2 with NodeId='not-a-real-node-id' and observe 'ValidationException' with the nodeId pattern message — the shape failure still preempts the not-found, so only the not-found message diverges.

Replay: sagemaker.attach-cluster-node-volume-cluster-not-found, sagemaker.attach-cluster-node-volume-missing-node-not-found, and (to confirm no regression of the opposite recording) sagemaker.attach-cluster-node-volume-unknown-node-not-found.
