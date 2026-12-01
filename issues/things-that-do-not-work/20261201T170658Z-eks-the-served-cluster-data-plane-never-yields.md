Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service eks.k8s-deployment-scale-converges-to-the-requested-replicas eks.hpa-min-replicas-above-max-replicas-rejected eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service|run#29|AssertionError|assert status["phase"] == "Running", (
Issue-Key: eks.k8s-deployment-scale-converges-to-the-requested-replicas|_sh#30|AssertionError|raise AssertionError(
Issue-Key: eks.hpa-min-replicas-above-max-replicas-rejected|_wait_for#9|Timeout|val = fn()
Issue-Key: eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling|_wait_for#8|Timeout|val = fn()
Issue-Key: eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops|_wait_for#8|Timeout|val = fn()
Issue-Commit: 1712ffcdfcc152e3d068b5c7770be0f07bbb0cde

# eks: the served cluster data plane never yields a usable pod — an applied Deployment's pod ends phase 'Failed', pods/log is 405, and no HPA flow reaches a verdict (3 causes)

> _Note: this issue was identified against the code base at commit `1712ffcdfcc152e3d068b5c7770be0f07bbb0cde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Kubernetes data plane (POST/GET /apis/apps/v1/.../deployments, GET /api/v1/namespaces/{ns}/pods/{pod}/log, /apis/autoscaling/v2 HorizontalPodAutoscaler)

## Description
Three net-new root causes in the Kubernetes API an EKS cluster serves. All are grounded in behavioral checks that failed in this replay and that no open issue carries the replay key of (the replay report marks none of the five as ALREADY FILED or OWNED). Related open issues record the same SHAPE of failure for OTHER flows and do not cover these: 20261129T011830Z-eks-a-scheduled-pod-s-container-is-never.md (container terminates with exitCode 127) for Cause 1, and 20261127T122603Z-eks-7-net-new-root-causes-in-the.md plus 20261129T213620Z-eks-5-net-new-root-causes-in-the.md (pods/log and pods/exec are 405 for other checks) for Cause 2. Cause 3's checks were claimed by the RESOLVED issue 20261124T090000Z-eks-the-kubernetes-data-plane-serves-no-hpa-and-four-checks-still-time-out.md (its Cause 1), and a resolved issue covers nothing: those three checks still reach no verdict, now with a different failure shape (a 60 s interrupt rather than the kubectl OpenAPI 406 that issue described), so they are re-filed here rather than left recorded as working.

Cause 1 of 3: a Deployment applied to a cluster gets a pod that never reaches Running — the pod settles in phase 'Failed' with its container permanently unready, so no workload a client deploys can be observed serving.
  AWS: recorded behavior only (this is the cluster's Kubernetes API, not a modelled EKS operation). A Deployment whose container image can be pulled produces a pod whose status reaches `phase: "Running"` with conditions PodScheduled=True, Initialized=True, ContainersReady=True and Ready=True, and the container then serves; a client reads that settled status back from GET /api/v1/namespaces/<ns>/pods/<pod>.
  Emulator: the pod is scheduled and initialized, then stops there: `phase='Failed'` with ContainersReady=False and Ready=False, both carrying reason `ContainersNotReady` and the message `containers with unready status: [<container names>]` (the names come from the applied manifest's spec.template.spec.containers — in the failing check the single container `web`). PodScheduled and Initialized are True, so the pod record exists and was placed; only the container never runs.
  Why: every client that deploys a workload to EKS waits for its pods to become Ready before using them (kubectl rollout status, a Deployment's readiness gate, a Service's endpoints, an operator's reconcile loop). A pod that reports Failed with no running container makes the entire workload path unusable and makes a correct manifest look broken.
  Fix: the pod lifecycle slice of the served cluster data plane — the component that runs a scheduled pod's containers and computes pod phase/conditions from them (the emulator's kubernetes pod state and its container execution, the same component 20261129T011830Z-eks-a-scheduled-pod-s-container-is-never.md names).
  Traces: eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service (AssertionError: "the applied Deployment's pod never reached Running: phase='Failed' conditions=[... ContainersNotReady 'containers with unready status: [web]' ...]").

Cause 2 of 3: the pod log subresource is not served for the scale flow — GET of a pod's /log answers 405 MethodNotAllowed, so a client cannot read what a pod printed.
  AWS: recorded behavior only. `GET /api/v1/namespaces/<ns>/pods/<pod>/log` is a GET-able subresource of a pod: the API server answers 200 with the container's stdout as plain text, which is exactly what `kubectl logs <pod> -n <ns>` does.
  Emulator: the request is refused with HTTP 405 and the Kubernetes status message `the server does not allow GET on /api/v1/namespaces/<ns>/pods/<pod>/log`; kubectl surfaces it as `Error from server (MethodNotAllowed): ...`. The fixed text is `the server does not allow GET on ` plus the request path; the namespace and pod name in it come from the request. AWS sends no such refusal for this path at all — it answers 200 with a body.
  Why: reading a pod's log is the primary way a client confirms a workload did its work; a 405 makes `kubectl logs` and every log-scraping client fail against this cluster, and it masks Cause 1 (a client cannot even see why the container is unready).
  Fix: the routing/handler of the pod subresources in the served cluster Kubernetes API (the same component the two open pods/log issues name), extended to the namespaces/<ns>/pods/<pod>/log path for this flow.
  Traces: eks.k8s-deployment-scale-converges-to-the-requested-replicas (AssertionError: DATAPLANE_UNIMPLEMENTED: `kubectl logs <pod> -n <ns>` rc=1, stderr `Error from server (MethodNotAllowed): the server does not allow GET on /api/v1/namespaces/<ns>/pods/<pod>/log`).

Cause 3 of 3: no HorizontalPodAutoscaler flow reaches a single comparison — all three HPA checks are interrupted at the replay bound before any admission refusal, status condition or replica move is observed.
  AWS: recorded behavior only. The API server serves `autoscaling/v2`: an HPA whose `spec.minReplicas` is above `spec.maxReplicas` is refused by validation with a Kubernetes `is invalid` status naming the field `spec.maxReplicas`, and nothing is stored (a follow-up GET of that HPA answers NotFound); an HPA whose scale target declares no `resources.requests.cpu` reports `ScalingActive=False` with reason `FailedGetResourceMetric` and leaves the target's replica count unchanged; an HPA over a target that IS above its target CPU utilisation scales the target out and back in when the load stops.
  Emulator: each of the three checks is cut off with `Check timed out after 60.0s` — none of these refusals or statuses is ever compared. The flows wait, before the HPA work, for the scale target's pods to be Running AND Ready and then `kubectl exec` into them to start and stop the CPU load, which Cause 1 makes impossible (pods settle Failed/ContainersNotReady) and which the pods/exec gap of Cause 2's sibling issues also blocks. Hypothesis: the HPA surface itself may still be missing on top of that (the resolved issue above reported `/apis/autoscaling/v2` answering 404); this replay cannot separate the two, so whoever takes this should re-run the three checks with per-wait timing and record which wait the interrupt lands in before changing code.
  Why: an HPA is how a Kubernetes client scales a workload; a client gets neither the validation refusal that protects it from an unreachable replica range, nor the FailedGetResourceMetric diagnosis that tells it why its autoscaler is inert, nor any actual scaling.
  Fix: the autoscaling/v2 slice of the served cluster Kubernetes API (HPA object admission, validation and the controller that writes status/replicas back), on top of the pod-execution component of Cause 1 that its load generation depends on.
  Traces: eks.hpa-min-replicas-above-max-replicas-rejected, eks.hpa-target-without-a-cpu-request-is-blocked-from-scaling, eks.hpa-scales-out-under-cpu-load-and-back-in-when-it-stops.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 310/365 passed; these five eks checks failed and are marked neither ALREADY FILED nor OWNED by any open issue.

Cause 1 — eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service:
  AssertionError: the applied Deployment's pod never reached Running: phase='Failed' conditions=[{'status': 'True', 'type': 'PodScheduled'}, {'status': 'True', 'type': 'Initialized'}, {'message': 'containers with unready status: [web]', 'reason': 'ContainersNotReady', 'status': 'False', 'type': 'ContainersReady'}, {'message': 'containers with unready status: [web]', 'reason': 'ContainersNotReady', 'status': 'False', 'type': 'Ready'}]
  Expected: phase 'Running' with ContainersReady=True and Ready=True. (The container name 'web' and the namespace/pod names are values of that run's manifest, not part of the requirement.)

Cause 2 — eks.k8s-deployment-scale-converges-to-the-requested-replicas:
  AssertionError: DATAPLANE_UNIMPLEMENTED: command failed (rc=1): kubectl logs <pod> -n <ns>
  stderr: Error from server (MethodNotAllowed): the server does not allow GET on /api/v1/namespaces/<ns>/pods/<pod>/log
  Expected: HTTP 200 with the container's stdout as the body.

Cause 3 — all three eks.hpa-* checks report exactly `Error: Check timed out after 60.0s`, with no assertion evaluated. The assertions they never reach are: the `is invalid` refusal naming `spec.maxReplicas` for minReplicas>maxReplicas (and the HPA absent afterwards), the `ScalingActive=False` / `FailedGetResourceMetric` condition for a target with no CPU request with its replica count unchanged while the control workload scales, and a scale-out/scale-in across a CPU burn. Their fixtures first wait for Running+Ready pods of the scale target and then `kubectl exec` into them, which Cause 1 blocks.

The resolved issue 20261124T090000Z-eks-the-kubernetes-data-plane-serves-no-hpa-and-four-checks-still-time-out.md carried all three hpa check ids and reported a different shape for them (kubectl `error validating data: the server was unable to respond with a content type that the client supports`, from /openapi/v2 answering 406); that shape is gone, the checks still fail.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. CreateCluster with a valid cluster role and two AZ-distinct subnets, wait for ACTIVE, CreateNodegroup and wait for ACTIVE (the shared data-plane fixture).
3. POST a Namespace and then a Deployment (one container, any pullable image) to the cluster's Kubernetes API, then GET /api/v1/namespaces/<ns>/pods?labelSelector=app=<app>: the pod reports phase 'Failed' with ContainersReady=False / reason ContainersNotReady / message 'containers with unready status: [<container>]' instead of phase 'Running'.
4. GET /api/v1/namespaces/<ns>/pods/<pod>/log (or run `kubectl logs <pod> -n <ns>`): the API answers 405 with 'the server does not allow GET on /api/v1/namespaces/<ns>/pods/<pod>/log' instead of 200 with the container's stdout.
5. `kubectl apply` a Deployment plus a HorizontalPodAutoscaler (autoscaling/v2) with minReplicas above maxReplicas: observe whether the apply is refused with 'is invalid' naming spec.maxReplicas, and whether GET horizontalpodautoscalers.v2.autoscaling/<name> then answers NotFound.
6. Replay the five check ids in trace_ids; for the three hpa ones record which wait the 60 s interrupt lands in (ready-pod wait, exec, or the HPA call itself).
