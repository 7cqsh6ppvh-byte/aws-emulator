Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod eks.k8s-rolling-update-replaces-pods-without-dropping-the-service eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod|run#23|AssertionError|assert status == 200, f"could not read the pinned pod's logs: {status} {log[:300]!r}"
Issue-Key: eks.k8s-rolling-update-replaces-pods-without-dropping-the-service|_sh#18|AssertionError|raise AssertionError(
Issue-Key: eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule|run#25|AssertionError|assert "AWS_CONTAINER_CREDENTIALS_FULL_URI" in controller_env, (
Issue-Key: eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster|_wait_for#28|Timeout|return val
Issue-Key: eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied|_wait_for#30|Timeout|val = fn()
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# eks: 5 net-new root causes in the served cluster data plane — pods/log GET and pods/exec POST are 405 for two more flows, add-on controller pods get no pod-identity credential environment, and the add-on pin and IRSA in-pod flows never converge

> _RESOLVED FOR CAUSE 1 ONLY. Cause 1 — the core/v1 pod `log` subresource accepting no
> GET — is fixed: the served cluster Kubernetes API routes `GET
> /api/v1/namespaces/{namespace}/pods/{name}/log` and answers the bytes the node's log
> file holds for the container asked for
> (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_logs.rs`,
> with `tests/all/kubernetes_pod_logs.rs`), and the check it was grounded in
> (`eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod`) replays clean. Causes
> 2, 3, 4 and 5 are NOT fixed by that change and were SPLIT OUT, unchanged, into
> `issues/things-that-do-not-work/20261129T213620Z-eks-4-root-causes-still-open-in-the-served-cluster-data-plane.md`,
> which carries their four `Issue-Key` lines and stays open; cause 4's asserted end state
> is pinned there by `tests/all/addon_version_pin_in_cluster.rs`. This report is filed
> here for cause 1 so a later scan does not re-file it._

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCluster (served cluster Kubernetes API) / CreateAddon

## Description
FIVE net-new root causes in the Kubernetes data plane the emulator serves at the address DescribeCluster publishes as cluster.endpoint, each grounded in a failing check that no filed issue owns (the replay report marks the other eks failures OWNED/ALREADY FILED and does not mark these). Smithy (services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json) types only the control-plane records these flows start from (DescribeCluster -> Cluster.endpoint / Cluster.certificateAuthority.data; CreateAddon/DescribeAddon -> addonVersion, status, health; CreatePodIdentityAssociation -> clusterName/namespace/serviceAccount/roleArn); everything reached THROUGH the published endpoint is recorded behavior only. Each cause below is a SEPARATE defect and must be closed separately; each carries its own failing check ids. Nearest filed issues, none of which carries these checks' replay keys: 20261127T122603Z-eks-7-net-new-root-causes-in-the.md (its Cause 1 and Cause 2 are the same two subresources, for DIFFERENT checks), 20261129T052000Z-eks-pod-identity-credential-injection-never-converges.md (pod identity for a different check), 20261124T090000Z-eks-the-kubernetes-data-plane-serves-no-hpa-and-four-checks-still-time-out.md (four OTHER timed-out checks), 20261129T011830Z-eks-a-scheduled-pod-s-container-is-never.md.

Cause 1 of 5: the core/v1 pod `log` subresource still accepts no GET, so a managed-nodegroup flow cannot read the output of the pod it pinned to a node.
  AWS:      recorded behavior only. A real apiserver routes GET /api/v1/namespaces/<ns>/pods/<pod>/log and answers HTTP 200 with the container's stdout/stderr as text/plain (400 BadRequest with a Status object when the pod has several containers and no container= parameter). GET is the verb this subresource routes, so a method-level refusal is never the answer.
  Emulator: HTTP 405 with {"kind":"Status","apiVersion":"v1","metadata":{},"status":"Failure","message":"the server does not allow GET on /api/v1/namespaces/<ns>/pods/<pod>/log","reason":"MethodNotAllowed","details":null,"code":405}. Fixed text: "the server does not allow GET on " followed by the request path; the namespace and pod name inside that path are per-run values taken from the request.
  Why:      reading a workload's output is the only way a client confirms the workload ran and what it produced (kubectl logs, a CI smoke test, an operator inspecting a failing pod). With 405 a sentinel a pinned pod prints can never be observed, so "the node joined and ran my pod" is unverifiable.
  Fix:      the request routing of the served cluster Kubernetes API (the EKS cluster data-plane handler's verb/resource table for core/v1 pods subresources) plus the pod log store it reads.
  Traces:   eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod.

Cause 2 of 5: the core/v1 pod `exec` subresource still accepts no POST, so a rolling-update flow cannot probe its Service from inside a client pod.
  AWS:      recorded behavior only. A real apiserver answers POST /api/v1/namespaces/<ns>/pods/<pod>/exec?command=...&stdout=true&stderr=true by upgrading the connection (SPDY or WebSocket) with HTTP 101 Switching Protocols and streaming the command's output, so `kubectl exec <pod> -n <ns> -- <cmd>` exits 0 with that output.
  Emulator: the upgrade never happens — `error: unable to upgrade connection: the server does not allow POST on /api/v1/namespaces/<ns>/pods/<pod>/exec` (HTTP 405 MethodNotAllowed, Status body shaped as in Cause 1 with "POST" and the exec path). Fixed text: "the server does not allow POST on " followed by the request path; namespace and pod name are per-run values.
  Why:      exec is how a client reads state that exists only inside the cluster — here, whether a Service kept serving while its Deployment's pods were replaced. Without it the whole class of in-cluster reachability verification is impossible.
  Fix:      the request routing and connection-upgrade path of the served cluster Kubernetes API (the EKS cluster data-plane handler's pods/exec subresource).
  Traces:   eks.k8s-rolling-update-replaces-pods-without-dropping-the-service.

Cause 3 of 5: an add-on's controller pods are admitted with NO pod-identity credential environment, so the aws-ebs-csi-driver controller can never call EC2 to provision a volume.
  AWS:      recorded behavior only for the in-cluster effect; Smithy models the control-plane records it depends on (CreateAddon/DescribeAddon for eks-pod-identity-agent and aws-ebs-csi-driver, CreatePodIdentityAssociation echoing clusterName/namespace/serviceAccount/roleArn). On a real cluster, once the eks-pod-identity-agent add-on is ACTIVE and an association exists for the driver's ServiceAccount, every container of the controller pods carries the pod-identity credential-delivery environment (the agent's credential URI variable AWS_CONTAINER_CREDENTIALS_FULL_URI plus the authorization-token-file variable) and a projected pod-identity token volume with audience pods.eks.amazonaws.com, so the driver obtains session credentials for the association's role and provisions an EBS volume.
  Emulator: the running controller pods' container env is EMPTY — the check reads the admitted controller pods and finds no AWS_CONTAINER_CREDENTIALS_FULL_URI at all ("the running CSI controller pods carry no injected pod-identity credential environment, so the driver cannot call EC2 to provision a volume: []").
  Why:      an add-on that needs AWS credentials cannot work: no PersistentVolume is ever provisioned, so no data written by a pod can survive a reschedule, and a client cannot tell a correctly associated driver from an unassociated one.
  Fix:      the pod admission/mutation seam of the served cluster Kubernetes API (the pod-identity webhook injection of the credential URI/token-file environment and the projected token volume) as it applies to add-on-managed controller pods. Open issue 20261129T052000Z-eks-pod-identity-credential-injection-never-converges.md describes the same injection seam for a user pod and does not carry this check.
  Traces:   eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule.

Cause 4 of 5: pinning an add-on version never reaches the in-cluster DaemonSet — the flow is still polling when the budget expires.
  AWS:      recorded behavior only for the in-cluster effect; Smithy models DescribeAddonVersions (the compatibility catalogue), CreateAddon(addonVersion, resolveConflicts) and DescribeAddon -> addon.addonVersion/status. On a real cluster CreateAddon with a pinned kube-proxy version drives the addon to ACTIVE with addonVersion equal to the pin, rewrites the kube-system DaemonSet's container image tag to exactly that version, and the DaemonSet converges with numberReady == updatedNumberScheduled == desiredNumberScheduled == the node count of the node group.
  Emulator: `Check timed out after 60.0s` with no assertion reached — the flow is interrupted inside one of its convergence polls (addon ACTIVE, DaemonSet image tagged with the pin, DaemonSet fully rolled out), so none of the final assertions ever run. Hypothesis: the add-on's version pin is not projected onto the in-cluster DaemonSet and its rollout status never settles, so the wait cannot be satisfied; the exact wait must be measured on replay.
  Why:      the whole point of a managed add-on is that the version the control plane reports is the version running in the cluster. A client that pins a version has no way to observe the cluster honouring it, and a flow that never settles is reported as a timeout rather than a wrong answer.
  Fix:      the add-on reconciliation of the served cluster Kubernetes API (the EKS add-on handler's projection of addonVersion onto the kube-system DaemonSet, and the DaemonSet status reconciliation that reports numberReady/updatedNumberScheduled/desiredNumberScheduled).
  Traces:   eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster.

Cause 5 of 5: the IRSA in-pod flow never converges — the projected-token / assume-role / sub-condition-denial differential is interrupted at the budget with nothing asserted.
  AWS:      recorded behavior only for the in-pod effect; Smithy models the surrounding calls (EKS CreateCluster/DescribeCluster with the OIDC issuer, IAM CreateOpenIDConnectProvider, STS AssumeRoleWithWebIdentity -> InvalidIdentityToken 400 / AccessDenied for a trust-condition mismatch). On a real cluster both pods are mutated by the IRSA webhook with AWS_ROLE_ARN and AWS_WEB_IDENTITY_TOKEN_FILE and a full-size projected token, the pod whose role trusts its ServiceAccount's subject exchanges the token and writes its object, and the pod whose role's trust condition names a ServiceAccount that does not exist is refused AccessDenied with "Not authorized to perform sts:AssumeRoleWithWebIdentity" while its container still exits 0 in phase Succeeded.
  Emulator: `Check timed out after 60.0s`, no assertion reached — the flow is still polling for the pods to be admitted, mutated and finished. Hypothesis: it depends on the same unserved in-pod surfaces as Causes 2 and 3 (nothing executes inside a container and no credential environment is projected), so neither the permitted exchange nor the denial is ever observable; the interrupted wait must be measured on replay.
  Why:      IRSA is the supported way a workload gets AWS credentials. A client cannot verify that a correct subject is federated, and — worse for a negative test — cannot verify that a wrong subject is DENIED, so a misconfigured trust policy looks exactly like a working one.
  Fix:      the pod admission/mutation and in-pod execution seam of the served cluster Kubernetes API (the IRSA webhook's AWS_ROLE_ARN / AWS_WEB_IDENTITY_TOKEN_FILE injection and projected token volume) together with the STS web-identity trust-condition evaluation behind it, so both halves of the differential settle inside the flow's budget.
  Traces:   eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 309/365 overall, eks 277/319 with 42 failures; these five are eks failures the report marks neither OWNED nor ALREADY FILED.

Cause 1 — eks.eks-managed-nodegroup-node-joins-and-runs-a-targeted-pod [mismatch]: "could not read the pinned pod's logs: 405 b'{\"kind\":\"Status\",\"apiVersion\":\"v1\",\"metadata\":{},\"status\":\"Failure\",\"message\":\"the server does not allow GET on /api/v1/namespaces/<ns>/pods/<pod>/log\",\"reason\":\"MethodNotAllowed\",\"details\":null,\"code\":405}'". Expected: 200 text/plain with the container's stdout. The namespace and pod name in the recorded path are per-run values.

Cause 2 — eks.k8s-rolling-update-replaces-pods-without-dropping-the-service [mismatch]: "DATAPLANE_UNIMPLEMENTED: command failed (rc=1): kubectl exec <client-pod> -n <ns> -- wget -q -T 5 -O- http://<svc>.<ns>.svc.cluster.local:8080/index.html" / "stderr: error: unable to upgrade connection: the server does not allow POST on /api/v1/namespaces/<ns>/pods/<client-pod>/exec". Expected: HTTP 101 upgrade and the fetched body.

Cause 3 — eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule [mismatch]: AssertionError at the read of the admitted aws-ebs-csi-driver controller pods — 'the running CSI controller pods carry no injected pod-identity credential environment, so the driver cannot call EC2 to provision a volume: []' (the assertion is `"AWS_CONTAINER_CREDENTIALS_FULL_URI" in controller_env`, and controller_env is empty). The eks-pod-identity-agent and aws-ebs-csi-driver add-ons were installed by the same flow and the control-plane calls answered.

Cause 4 — eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster [mismatch]: "Check timed out after 60.0s", no response asserted. The check's own budgets are far larger than the interrupt (addon and rollout waits poll at 10 s intervals), and its asserted end state is DescribeAddon.addonVersion == the pinned version AND the kube-system DaemonSet image tagged ":<pinned>" AND numberReady == updatedNumberScheduled == desiredNumberScheduled == the node-group node count.

Cause 5 — eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied [mismatch]: "Check timed out after 60.0s", no response asserted. Its asserted end state includes the two pods' injected AWS_ROLE_ARN / token-file env being identical except for the role, a projected token larger than 500 bytes in the BAD pod, the BAD pod's in-pod call refused with AccessDenied carrying "Not authorized to perform sts:AssumeRoleWithWebIdentity", that pod ending phase Succeeded with exitCode 0, and the bucket holding only the OK key with HeadObject on the denied key answering 404.

Smithy consulted: EKS DescribeCluster (GET /clusters/{name}) -> Cluster.endpoint / Cluster.certificateAuthority.data, CreateAddon/DescribeAddon/DescribeAddonVersions, CreatePodIdentityAssociation; STS AssumeRoleWithWebIdentity errors (InvalidIdentityToken 400, IDPRejectedClaim 403). Behaviour behind the published cluster endpoint is recorded behavior only, as labelled per cause. All namespaces (sim2real-*), pod/service/add-on instance names, IPs, bucket names and sentinels in the failures above are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout. CreateCluster with two eligible subnets and a cluster service role; wait ACTIVE; create a managed node group; build a kubeconfig from cluster.endpoint + cluster.certificateAuthority.data with an access entry for the caller.
2. Cause 1: apply a pod pinned to a node-group node that prints a sentinel, then GET <endpoint>/api/v1/namespaces/<ns>/pods/<pod>/log (or `kubectl logs <pod> -n <ns>`) -> 405 MethodNotAllowed; expect 200 text/plain with the sentinel.
3. Cause 2: apply a Deployment behind a ClusterIP Service plus a client pod, then `kubectl exec <client-pod> -n <ns> -- wget -q -T 5 -O- http://<svc>.<ns>.svc.cluster.local:8080/index.html` -> 'unable to upgrade connection: the server does not allow POST on .../exec'; expect the upgrade and the fetched body, including while the Deployment's pods are being replaced.
4. Cause 3: CreateAddon eks-pod-identity-agent and aws-ebs-csi-driver, wait ACTIVE, create a pod identity association for the driver's ServiceAccount, then read the running controller pods' spec.containers[].env -> no AWS_CONTAINER_CREDENTIALS_FULL_URI (env empty); expect the credential URI and authorization-token-file variables plus the projected pod-identity token volume, and a PersistentVolumeClaim to bind.
5. Cause 4: DescribeAddonVersions(addonName=kube-proxy, kubernetesVersion=<cluster version>), CreateAddon pinning a compatible non-default version with resolveConflicts=OVERWRITE, then poll DescribeAddon for ACTIVE and GET the kube-system kube-proxy DaemonSet -> the flow never settles inside the budget; record which wait is interrupted. Expect addonVersion == the pin, the DaemonSet image tagged with it, and the rollout counters equal to the node count.
6. Cause 5: run the IRSA differential (OIDC provider registered for the cluster issuer, role A trusting the pod's ServiceAccount subject, role B trusting a ServiceAccount that never exists, one pod per role) -> the flow never settles inside the budget; record which wait is interrupted. Expect role A's exchange to succeed and write its object, and role B's exchange to be refused AccessDenied with 'Not authorized to perform sts:AssumeRoleWithWebIdentity' while the container exits 0.
7. Replay every check id in trace_ids.
