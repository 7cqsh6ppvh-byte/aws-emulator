Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.k8s-deployment-apply-runs-pods-on-real-nodes eks.k8s-deployment-scale-converges-to-the-requested-replicas eks.eks-pod-ip-is-a-secondary-address-on-a-real-vpc-eni eks.hpa-min-replicas-above-max-replicas-rejected eks.eks-deployment-pod-is-reachable-through-a-cluster-service eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.k8s-deployment-apply-runs-pods-on-real-nodes|run#15|AssertionError|assert log.strip() == f"serving {_SENTINEL}", (
Issue-Key: eks.k8s-deployment-scale-converges-to-the-requested-replicas|run#31|AssertionError|assert log.strip() == f"serving {_SENTINEL}", (
Issue-Key: eks.eks-pod-ip-is-a-secondary-address-on-a-real-vpc-eni|run#21|KeyError|allocatable_pods = int(node["status"]["allocatable"]["pods"])
Issue-Key: eks.hpa-min-replicas-above-max-replicas-rejected|run#20|AssertionError|assert adopted["status"]["currentReplicas"] == _MIN, (
Issue-Key: eks.eks-deployment-pod-is-reachable-through-a-cluster-service|_wait_for#23|Timeout|val = fn()
Issue-Key: eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod|run#36|Timeout|mentioned = _failed_scheduling_mentions(ctx, conn, ns, "sim2real-untolerating", _TAINT_MARKER)
Issue-Key: eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops|_wait_for#10|Timeout|val = fn()
Issue-Key: eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling|_wait_for#14|Timeout|val = fn()
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# eks: the served cluster data plane runs no container command (a toy shell refuses the form and writes its own text into the pod log), nodes report no allocatable/capacity, HPA status is all zeros, and four serving flows never converge (4 causes)

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Kubernetes data plane (POST/GET /apis/apps/v1/.../deployments, GET /api/v1/namespaces/{ns}/pods/{pod}/log, GET /api/v1/nodes, /apis/autoscaling/v2 HorizontalPodAutoscaler)

## Description
Four net-new root causes in the Kubernetes API an EKS cluster serves. All are grounded in checks that failed in this replay and that the report marks neither ALREADY FILED nor OWNED. Related open issues record the same family for other flows and do NOT carry these replay keys: 20261129T011830Z-eks-a-scheduled-pod-s-container-is-never.md (container never executed, exitCode 127) for Cause 1, 20261201T170658Z-eks-the-served-cluster-data-plane-never-yields.md (its Cause 3 described the HPA checks as pure 60 s timeouts; one of them now reaches an assertion, which is Cause 3 here) and 20261129T213620Z-eks-4-root-causes-still-open-in-the-served-cluster-data-plane.md / 20261127T122603Z-eks-7-net-new-root-causes-in-the.md for neighbouring subresource gaps.

Cause 1 of 4: a pod's container command is never executed — an in-emulator shell interpreter refuses the command form and writes its own diagnostics into the pod's log instead of the container's output.
  AWS: recorded behavior only (this is the cluster's Kubernetes API, not a modelled EKS operation). A Deployment whose container runs `sh -c '<script>'` executes that script in the container: whatever the script prints is the container's stdout, which GET /api/v1/namespaces/<ns>/pods/<pod>/log returns verbatim, and a process the script exec's (e.g. an HTTP server) keeps running and serves. The log contains the container's output and nothing else.
  Emulator: the script is partially interpreted by something inside the emulator and then abandoned. The pod log contains the container's first printf output followed by the emulator's own lines `sh: exec: command not found` and `sh: sh -c <the whole script>: this command form is not performed` — text no Kubernetes cluster and no busybox shell ever emits. The `exec` builtin is unsupported and the compound command form is rejected, so the long-running server the container was supposed to become never exists.
  Why: a client deploys a workload to run it. A pod recorded as scheduled whose command never ran means nothing the client deploys ever serves, and the log it reads to diagnose that is polluted with emulator-authored text that looks like application output — so a correct manifest appears broken, in a way no real log would show.
  Fix: the container execution component of the served cluster data plane (the pod runtime that runs a container's command/args and captures its stdout) — the same seam 20261129T011830Z-eks-a-scheduled-pod-s-container-is-never.md names; the pod log reader must return only the container's own bytes.
  Traces: eks.k8s-deployment-apply-runs-pods-on-real-nodes; eks.k8s-deployment-scale-converges-to-the-requested-replicas.

Cause 2 of 4: a node object carries no status.allocatable (and no capacity), so nothing can be read about what the node can schedule.
  AWS: recorded behavior only. GET /api/v1/nodes (and GET /api/v1/nodes/<name>) on an EKS cluster returns each node with `status.capacity` and `status.allocatable` maps containing at least `cpu`, `memory`, `pods` and `ephemeral-storage`; on EKS the `pods` value is the VPC CNI's max-pods for the instance type, which is exactly how a client reasons about pod density per ENI.
  Emulator: the node's status has no `allocatable` member at all — reading `node["status"]["allocatable"]["pods"]` raises KeyError 'allocatable'.
  Why: the scheduler-visible contract of a node is its capacity/allocatable; a client sizing a workload, checking max-pods, or writing any capacity assertion gets a node object that cannot answer the most basic question about it, and tools that index these maps crash rather than degrade.
  Fix: the node representation in the served cluster data plane (the component that builds a Node's status from the node group's instance type — capacity and allocatable, including the CNI-derived pods value).
  Traces: eks.eks-pod-ip-is-a-secondary-address-on-a-real-vpc-eni.

Cause 3 of 4: a HorizontalPodAutoscaler's status never reflects its scale target — currentReplicas and desiredReplicas stay 0 for a target that is running replicas.
  AWS: recorded behavior only. Once the HPA controller adopts an HPA (autoscaling/v2), its `status.currentReplicas` equals the scale target's current replica count and `status.desiredReplicas` the count the controller wants — for a target running 1 replica and an HPA with minReplicas 1 both read 1; the controller also publishes AbleToScale/ScalingActive conditions.
  Emulator: the HPA is adopted but reports `status={'currentReplicas': 0, 'desiredReplicas': 0}` for a scale target running 1 replica, i.e. the status is a fixed zero-filled stub rather than an observation of the target.
  Why: every client and operator reads HPA status to know whether autoscaling is live and where the replica count is; a permanent 0/0 reads as "target has no pods", so no scaling decision, no `kubectl get hpa` output and no readiness gate built on an HPA is usable.
  Fix: the autoscaling/v2 slice of the served cluster data plane — the HPA controller that must compute status from the scale target's live replica count (and write the matching conditions), not the HPA object admission.
  Traces: eks.hpa-min-replicas-above-max-replicas-rejected.

Cause 4 of 4: four data-plane flows never converge and are cut off at the replay bound, so not one of their comparisons is ever made.
  AWS: recorded behavior only. Each of these flows reaches a verdict against a real cluster: a Deployment's pod is reachable through a ClusterIP Service and returns the body it serves; a node group taint is translated to a Kubernetes taint that leaves an untolerating pod Pending with the FailedScheduling/`node(s) had untolerated taint` event while a tolerating pod schedules; an HPA over a CPU-loaded target scales out and back in when the load stops; an HPA whose target declares no `resources.requests.cpu` reports ScalingActive=False with reason FailedGetResourceMetric and leaves the replica count unchanged.
  Emulator: all four report exactly `Check timed out after 60.0s` with no assertion evaluated. Each one first waits for a pod that actually runs and serves — an HTTP body through a Service, a `kubectl exec` that burns CPU, a tolerating pod that comes up — which Cause 1 makes impossible, so the wait never ends. Hypothesis: Cause 1 is the whole mechanism; whoever fixes this should re-replay these four with per-wait timing after Cause 1 lands and file what remains separately rather than assume the surfaces beneath (Service routing, taint translation, the HPA controller of Cause 3) are intact.
  Why: a client gets no serving pod behind a Service, no taint-based placement and no autoscaling at all — the three things the Kubernetes data plane exists to provide — and gets a hang rather than an error, which is the worst failure mode for an automated caller.
  Fix: the container execution component of Cause 1 first (pods that actually run), then the Service/endpoint routing, node-group-taint translation and the HPA controller these flows exercise.
  Traces: eks.eks-deployment-pod-is-reachable-through-a-cluster-service; eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod; eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops; eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 316/365 passed; the eight checks below failed under the `### eks` heading and are marked neither ALREADY FILED nor OWNED.

Cause 1 — eks.k8s-deployment-apply-runs-pods-on-real-nodes [mismatch]:
  AssertionError: pod '<pod>' printed 'serving <sentinel>\nsh: exec: command not found\nsh: sh -c mkdir -p /www && printf \'%s %s\' "$SENTINEL" "$POD_NAME" > /www/index.html && printf \'serving %s\\n\' "$SENTINEL" && exec httpd -f -p 8080 -h /www: this command form is not performed\n'; want 'serving <sentinel>' -- an emulator can record a scheduled pod without ever executing its container command
  eks.k8s-deployment-scale-converges-to-the-requested-replicas [mismatch]: the same two emulator-authored lines in the surviving pod's log, where only the container's own line is expected.
  The pod names and the sentinel string are per-run values; the requirement is that the log is the container's stdout and that the exec'd server runs.

Cause 2 — eks.eks-pod-ip-is-a-secondary-address-on-a-real-vpc-eni [error]:
  KeyError: 'allocatable' at `allocatable_pods = int(node["status"]["allocatable"]["pods"])`
  Expected: status.allocatable (and status.capacity) present with cpu/memory/pods/ephemeral-storage.

Cause 3 — eks.hpa-min-replicas-above-max-replicas-rejected [mismatch]:
  AssertionError: the controller adopted '<hpa>' but reports currentReplicas=0 for a target running 1 replica(s): status={'currentReplicas': 0, 'desiredReplicas': 0}
  Expected: status.currentReplicas == the target's replica count (1 here).

Cause 4 — eks.eks-deployment-pod-is-reachable-through-a-cluster-service, eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod, eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops, eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling [all mismatch]:
  Error: Check timed out after 60.0s — no assertion evaluated in any of the four. Their first waits are for a pod that serves an HTTP body / is exec-able / schedules against a taint, which Cause 1 prevents.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. CreateCluster (valid cluster role, two AZ-distinct subnets), wait ACTIVE, CreateNodegroup and wait ACTIVE — the shared data-plane fixture.
3. Cause 1: apply a Deployment whose container command is `sh -c 'mkdir -p /www && printf ... > /www/index.html && printf "serving %s\n" "$SENTINEL" && exec httpd -f -p 8080 -h /www'`, then GET /api/v1/namespaces/<ns>/pods/<pod>/log: observe the container's first line followed by `sh: exec: command not found` and `sh: sh -c <script>: this command form is not performed`, instead of only the container's output, and observe that nothing listens on the container port.
4. Cause 2: GET /api/v1/nodes and read status.allocatable / status.capacity of a node backed by the node group — both are absent.
5. Cause 3: apply a Deployment with 1 replica plus an autoscaling/v2 HorizontalPodAutoscaler targeting it, wait for adoption, then GET the HPA: status.currentReplicas / status.desiredReplicas read 0 instead of the target's replica count.
6. Cause 4: replay eks.eks-deployment-pod-is-reachable-through-a-cluster-service, eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod, eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops and eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling with per-wait timing and record which wait the 60 s interrupt lands in.
7. Re-replay all eight check ids in trace_ids to confirm.
