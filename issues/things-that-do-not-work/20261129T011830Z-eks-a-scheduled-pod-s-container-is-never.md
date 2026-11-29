Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.eks-coredns-resolves-a-service-to-the-clusterip-the-api-reports eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.eks-coredns-resolves-a-service-to-the-clusterip-the-api-reports|run#19|AssertionError|assert finished["status"]["phase"] == "Succeeded", (
Issue-Key: eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod|run#20|AssertionError|assert placed["status"]["phase"] == "Succeeded", (
Issue-Commit: a683f8311719090b58baa5d52d8795a15e8ca76e

# eks: a scheduled pod's container is never really executed — it terminates immediately with exitCode 127 ('Error') and the pod reports phase 'Failed', so nothing a pod runs ever produces output

> _Note: this issue was identified against the code base at commit `a683f8311719090b58baa5d52d8795a15e8ca76e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Kubernetes data plane (POST/GET /api/v1/namespaces/{ns}/pods, GET .../pods/{name}/log)

## Description
One net-new root cause, in the eks service, found replaying the behavioral suite (simparity-behavioral-aws-v1) against the emulator built from this checkout. Neither failing check is reported ALREADY FILED or OWNED by an open issue's replay key.

Cause 1 of 1: the served cluster's Kubernetes data plane admits, schedules and "starts" a pod, but never executes the container's command — the container terminates at once with exitCode 127 and reason 'Error', ContainersReady/Ready go False with reason 'ContainersNotReady', and the pod settles in phase 'Failed'.
  AWS: recorded behavior only (this is the cluster's Kubernetes API, not the EKS Smithy surface; smithy_query on com.amazonaws.eks#AWSWesleyFrontend models no pod/container shape). On a real EKS cluster with a Ready node, a pod whose container spec is image `public.ecr.aws/docker/library/busybox:1.36` with `command: ["sh","-c", <script>]` and `restartPolicy: Never` has its image pulled (status.containerStatuses[].imageID is a non-empty resolved digest reference), the shell runs the script, and the pod reaches status.phase 'Succeeded' with PodScheduled=True, Initialized=True, and containerStatuses[0].state.terminated = {reason: 'Completed', exitCode: 0}. GET .../pods/<name>/log then returns exactly what the script wrote on stdout. exitCode 127 is the shell's/runtime's "command not found"; AWS does not produce it for a `sh -c` command in an image that contains `sh`.
  Emulator: the pod is recorded as scheduled and gets a podIP (PodScheduled=True, Initialized=True, started=True, a podIP on the node's subnet), but containerStatuses[0] shows imageID '' (empty — the image is never resolved or pulled), ready=false, and state.terminated = {reason: 'Error', exitCode: 127, startedAt==finishedAt (same second)}; ContainersReady and Ready are False with reason 'ContainersNotReady' and message "containers with unready status: [<container name>]" (the container name is taken from the submitted manifest — 'resolver' and 'sentinel' in these two checks; the timestamps are per-run), and status.phase is 'Failed' instead of 'Succeeded'. Because the command never ran, the pod's log subresource carries none of the script's output: the node-pinned check reads back no sentinel string, and the CoreDNS check never gets its nslookup/resolv.conf sections.
  Why: a client cannot run any workload on an emulated cluster. Every behavior that depends on a container actually executing — an init/one-shot job's exit status, a DNS lookup from inside the pod, a `wget` to a Service, a file written to a mounted volume, anything read back through the pod log — is unreachable, and the client additionally sees a terminal 'Failed' pod with an exitCode it never caused, which looks like its own image or command is broken.
  Fix: the pod/container lifecycle in the served Kubernetes data plane of the eks crate — whatever advances an admitted pod from Initialized to running containers (image resolution/pull so containerStatuses[].imageID is populated, execution of spec.containers[].command/args, capture of stdout for the log subresource, and the terminated state + phase derived from the real exit status). The scheduler half is already correct: the node-pinned check confirms spec.nodeName matches the nodeSelector's kubernetes.io/hostname.
  Related open issues (neither carries these checks' replay keys, so neither covers them): 20261126T013437Z-eks-5-net-new-root-causes-the-non.md (its Cause 2 describes an admitted Deployment pod reporting 'Failed'/ContainersNotReady, and its Cause 5 lists eks.eks-coredns-resolves-a-service-to-the-clusterip-the-api-reports as a 60 s budget timeout — this run reaches the assertion instead and shows the exitCode 127 terminated state behind it) and 20261126T000000Z-ecr-eks-logs-a-fargate-pods-containers-are-never-started.md (Fargate pods, a different service token). The exitCode 127 / empty imageID detail here is the concrete symptom those describe only as "not Ready".
  Traces: eks.eks-coredns-resolves-a-service-to-the-clusterip-the-api-reports, eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout. Overall 306/365 passed; service eks 274/319 (86%), 45 failed, of which 2 are neither ALREADY FILED nor OWNED and are clustered here.

1) eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod [mismatch]
   check_eks_eks_managed_nodegroup_node_joins_and_runs_a_targeted_pod.py:483
   AssertionError: the pinned pod ended 'Failed': {'phase': 'Failed', 'conditions': [{'type': 'PodScheduled', 'status': 'True'}, {'type': 'Initialized', 'status': 'True'}, {'type': 'ContainersReady', 'status': 'False', 'reason': 'ContainersNotReady', 'message': 'containers with unready status: [sentinel]'}, {'type': 'Ready', 'status': 'False', 'reason': 'ContainersNotReady', 'message': 'containers with unready status: [sentinel]'}], 'containerStatuses': [{'name': 'sentinel', 'image': 'public.ecr.aws/docker/library/busybox:1.36', 'imageID': '', 'ready': False, 'started': True, 'restartCount': 0, 'state': {'terminated': {'reason': 'Error', 'exitCode': 127, 'startedAt': <t>, 'finishedAt': <t>}}}], 'podIP': <pod ip>}
   Pod submitted: restartPolicy 'Never', nodeSelector {kubernetes.io/hostname: <the nodegroup's node>}, one container {name: 'sentinel', image: public.ecr.aws/docker/library/busybox:1.36, command: ["sh","-c","printf '%s' '<sentinel>'"]}.
   Expected: status.phase 'Succeeded', terminated {reason: 'Completed', exitCode: 0}, and GET .../pods/<pod>/log returning exactly the sentinel string. The check's own words: "an EKS emulator can record a scheduled pod without ever executing its command". (The container name 'sentinel', the sentinel string, the pod ip and the timestamps are this run's values, not part of the requirement.)

2) eks.eks-coredns-resolves-a-service-to-the-clusterip-the-api-reports [mismatch]
   check_eks_eks_coredns_resolves_a_service_to_the_clusterip_the_api_reports.py:514
   AssertionError: the resolver pod ended 'Failed': same shape — PodScheduled=True, Initialized=True, ContainersReady=False/Ready=False reason 'ContainersNotReady' message 'containers with unready status: [resolver]', containerStatuses[0] = {image: public.ecr.aws/docker/library/busybox:1.36, imageID: '', ready: False, started: True, state: {terminated: {reason: 'Error', exitCode: 127, startedAt==finishedAt}}}, podIP assigned.
   Pod submitted: restartPolicy 'Never', one container {name: 'resolver', image busybox:1.36, command: ["sh","-c", <script that nslookups <svc>.<ns>.svc.cluster.local, the short name and a non-existent name, then cats /etc/resolv.conf>]}.
   Expected: status.phase 'Succeeded' with exitCode 0, and the pod log carrying the script's FQDN/SHORT/NXD/RESOLV sections.

Common signature across both: a pod the API reports as scheduled and started, whose single container has imageID '' and state.terminated {reason: 'Error', exitCode: 127} with startedAt == finishedAt, and whose pod phase is 'Failed' rather than 'Succeeded'/'Running'. exitCode 127 with an empty imageID indicates the image is never pulled and the command is never executed — the status is synthesised rather than observed.

## Steps to Reproduce
1. Build and boot the emulator from this checkout; replay the behavioral suite (simparity-behavioral-aws-v1).
2. Create an ACTIVE EKS cluster with a managed nodegroup and wait for a Ready node (both checks use the shared fixture cluster/nodegroup).
3. Reach the cluster's Kubernetes API and POST a pod with restartPolicy 'Never' and one container: image public.ecr.aws/docker/library/busybox:1.36, command ["sh","-c","printf '%s' hello"].
4. GET /api/v1/namespaces/<ns>/pods/<pod> and read status: observe phase 'Failed', containerStatuses[0].imageID '' and state.terminated {reason: 'Error', exitCode: 127} with startedAt == finishedAt, ContainersReady=False / Ready=False reason 'ContainersNotReady'. Expected: phase 'Succeeded' with terminated {reason: 'Completed', exitCode: 0}.
5. GET /api/v1/namespaces/<ns>/pods/<pod>/log: observe none of the script's stdout. Expected: exactly 'hello'.
6. Repeat with a nodeSelector pinning kubernetes.io/hostname to the nodegroup's node (placement is honoured — spec.nodeName matches — only execution is missing), and with a script that runs nslookup against a ClusterIP Service name to reproduce eks.eks-coredns-resolves-a-service-to-the-clusterip-the-api-reports.
