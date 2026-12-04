Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery
Issue-Key: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery|_poll_log_events#29|Timeout|time.sleep(interval_s)
Issue-Commit: 50a43c49022f24834b8ce7dbfa4651be8e1bafe2

# ecr__eks__logs: the Fargate pod-execution-role log-delivery differential still reaches no verdict — the previously resolved flow produces no graded step at all

> _Note: this issue was identified against the code base at commit `50a43c49022f24834b8ce7dbfa4651be8e1bafe2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFargateProfile

## Description
1 net-new root cause, grounded in the one failing check under the suite heading '### ecr__eks__logs' that the report marks neither ALREADY FILED nor OWNED (the group scored 13/17, 4 failed; the other three are OWNED by 20261201T041515Z-ecr-eks-logs-2-net-new-root-causes-0f9af0.md).

SCOPE NOTE (read before changing code): this check reports only 'Error: Check timed out after 60.0s'. Its own waits (a 420 s pod-phase wait, then a 600 s 'nothing was delivered' hold and a 600 s post-grant delivery poll, on top of cluster/Fargate-profile ACTIVE waits) exceed the replay ceiling, so the replay proves only that nothing the check awaited had appeared while it ran; it does not isolate which wait blocks, and no HTTP status, error code or error message of the emulator diverges here — there is no response to grade. The non-observed parts are labelled Hypothesis below. The check imports the `kubernetes` client at its top with the note that a runner lacking it raises ImportError (which would NOT be a finding); the reported failure is a timeout, not an ImportError, so the runner had it and the emulator was being polled throughout.

PRIOR WORK: the resolved issue 20261128T132002Z-ecr-eks-logs-2-net-new-root-causes--r2.md recorded exactly this check under the replay key `...|_poll_log_events#29|Timeout`, and the resolved issues 20261127T090706Z-ecr-eks-logs-nothing-delivers-a-fargate-pod.md, 20261126T000000Z-ecr-eks-logs-a-fargate-pods-containers-are-never-started.md and 20261123T225753Z-ecr-eks-logs-a-fargate-pod-admitted-by.md covered the same family. All are resolved, so none covers this failure, and the suite marks the check neither OWNED nor ALREADY FILED. This is not a refusal of a call those fixes claimed to repair (the emulator answers every call it is asked); it is the same flow still not converging — and this run does not even reach the log-events poll that was that issue's key.

Cause 1 of 1: a Fargate pod admitted by an ACTIVE Fargate profile still never yields an observable log-delivery outcome, so the 'pod execution role has no CloudWatch Logs write permission' differential reaches no verdict — neither the denied half nor the granted half.
Failing check ids for this cause: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery.

AWS: Smithy (eks) CreateFargateProfile — POST /clusters/{clusterName}/fargate-profiles -> 200 {fargateProfile: FargateProfile}; required members fargateProfileName, clusterName (httpLabel), podExecutionRoleArn, plus subnets, selectors, clientRequestToken (idempotencyToken) and tags (@length 1..50); errors ClientException 400, InvalidParameterException 400, InvalidRequestException 400, ResourceLimitExceededException 400, ServerException 500, UnsupportedAvailabilityZoneException 400. The podExecutionRoleArn is the identity every pod matching the profile's selectors runs its log router under. The delivery itself is recorded behavior only (the EKS model describes no data-plane emission): on a Fargate-only cluster whose aws-observability namespace holds an aws-logging ConfigMap with an [OUTPUT] block 'Name cloudwatch_logs / Match kube.* / region <region> / log_group_name <group> / log_stream_prefix <prefix> / auto_create_group true', a pod admitted by the profile reaches phase Running or Succeeded; while its pod execution role carries only the baseline Fargate pod-execution policy (no logs write), NOTHING carrying that pod's marker is delivered to <group>; attaching logs:CreateLogGroup/CreateLogStream/DescribeLogStreams/PutLogEvents to that SAME role (nothing recreated) makes a newly created pod's marker arrive in <group> under a stream whose name starts with the configured prefix. The group name, the stream prefix and the markers are values from the ConfigMap and the request; 'Running'/'Succeeded' are the fixed phase strings.

Emulator: no assertion of the check is reached; it ends on the replay ceiling ('Check timed out after 60.0s'). The check's first graded step is `assert phase1 in {"Running", "Succeeded"}` after a 420 s pod-phase wait, which is itself preceded by the private-subnet VPC build, the cluster ACTIVE wait, the Fargate profile ACTIVE wait and the ConfigMap writes through the served cluster Kubernetes API. Hypothesis (not attributable from this replay): the serial ACTIVE waits plus a Fargate pod that does not leave Pending consume the whole budget, and the log-router side effect of the aws-logging ConfigMap is not produced at all, so the granted half could not have passed even with time. Which wait blocks is not attributable from this run.

Why: a client cannot tell 'the pod execution role is not authorized to write logs' from 'Fargate pods never run and nothing is ever delivered'. Every workflow that gates on a Fargate pod's stdout — validating an aws-logging ConfigMap, a log-based deployment assertion, or an IAM negative control proving the pod execution role's permissions are enforced — hangs instead of resolving, and the differential that proves the permission is actually enforced cannot be expressed, because an unauthorized role and a working one both look like an empty log group.

Fix: the served EKS cluster's Fargate pod admission/runtime path and the log-router side effect it owns — an admitted Fargate pod must leave Pending for Running/Succeeded promptly enough for a polling client, and its stdout must be written into cloudwatchlogs state under the aws-logging ConfigMap's log_group_name with the configured log_stream_prefix, gated on the Fargate profile's podExecutionRoleArn being authorized for logs:CreateLogStream/PutLogEvents. Named so one fix can be shared: 20261201T041515Z-ecr-eks-logs-2-net-new-root-causes-0f9af0.md (same service heading, other causes) and 20261130T015441Z-eks-nine-multi-step-flows-never-reach-their.md (every asynchronous EKS transition costs a polling client a whole poll interval — the cluster-ACTIVE and profile-ACTIVE waits this check pays are exactly that family); neither carries this check's replay key.

Traces: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery ('Check timed out after 60.0s').

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 1151/1450 passed (79.4%), 235 mismatched, 64 errored, bootstrap_signal false. Service heading '### ecr__eks__logs': 13/17 (76%), 4 failed; three are OWNED by 20261201T041515Z-ecr-eks-logs-2-net-new-root-causes-0f9af0.md, this issue is grounded in the fourth.

[mismatch] ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery — Error: Check timed out after 60.0s

Expected (AWS):
1. With a private-subnet VPC, an ACTIVE cluster and an ACTIVE Fargate profile whose podExecutionRoleArn carries only the baseline Fargate pod-execution policy, and with the aws-observability namespace holding an aws-logging ConfigMap whose output.conf is '[OUTPUT] Name cloudwatch_logs / Match kube.* / region <region> / log_group_name <group> / log_stream_prefix from-fluent-bit- / auto_create_group true', the first echo pod reaches phase Running or Succeeded (the check asserts "pod <name> never left Pending (phase=...)" otherwise).
2. FilterLogEvents over <group> for the denied marker returns [] for the whole 600 s hold (otherwise: "marker <m> was delivered to <group> despite the pod execution role having no logs:CreateLogStream/PutLogEvents permission").
3. After granting the CloudWatch Logs actions to the SAME role and creating a second pod, that pod reaches Running/Succeeded and its marker DOES appear in <group> within 600 s (otherwise: "marker <m> never appeared after granting the missing CloudWatch Logs permission").

Actual (emulator): none of 1-3 is graded; the check is cut off at the 60 s replay ceiling with no assertion reached and no error response to grade. The log group name, pod names and markers are per-run values; 'from-fluent-bit-' is the recording's prefix, not a requirement.

Smithy consulted: eks CreateFargateProfile — POST /clusters/{clusterName}/fargate-profiles, 200 {fargateProfile}, required fargateProfileName/clusterName/podExecutionRoleArn, optional subnets/selectors/clientRequestToken/tags; errors ClientException, InvalidParameterException, InvalidRequestException, ResourceLimitExceededException (400), ServerException (500), UnsupportedAvailabilityZoneException (400). The Fluent Bit aws-logging ConfigMap contract and the delivery gate on the pod execution role are recorded behavior only.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the id in trace_ids; it reproduces as 'Check timed out after 60.0s'.
2. Create a VPC with two private (NAT-routed) subnets, as a Fargate profile requires.
3. CreateCluster and wait for ACTIVE.
4. CreateFargateProfile naming a pod execution role that trusts eks-fargate-pods.amazonaws.com and carries ONLY arn:aws:iam::aws:policy/AmazonEKSFargatePodExecutionRolePolicy (no CloudWatch Logs actions), with selectors matching the test namespace and the private subnets; wait for the profile to be ACTIVE.
5. Pre-create a CloudWatch Logs log group with your own credentials.
6. Through the served cluster Kubernetes API create the aws-observability namespace and an aws-logging ConfigMap whose output.conf is '[OUTPUT] Name cloudwatch_logs / Match kube.* / region <region> / log_group_name <group> / log_stream_prefix from-fluent-bit- / auto_create_group true'.
7. Create a pod that echoes a unique denied-marker and poll its phase, recording how long each transition takes.
   -> AWS: Running or Succeeded within the pod-phase wait.
   -> Emulator: no graded step is reached inside the replay ceiling.
8. (Unreachable on the emulator) FilterLogEvents on <group> for the denied marker for 600 s — expect nothing; then PutRolePolicy logs:CreateLogGroup/CreateLogStream/DescribeLogStreams/PutLogEvents on the SAME pod execution role, create a second pod with a new marker, and poll <group> 600 s — expect its marker to arrive.
9. Re-replay the id in trace_ids with per-wait timing recorded to confirm the fix and to settle which wait blocks.
