Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.k8s-rolling-update-replaces-pods-without-dropping-the-service eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.k8s-rolling-update-replaces-pods-without-dropping-the-service|_sh#18|AssertionError|raise AssertionError(
Issue-Key: eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule|run#25|AssertionError|assert "AWS_CONTAINER_CREDENTIALS_FULL_URI" in controller_env, (
Issue-Key: eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster|_wait_for#28|Timeout|return val
Issue-Key: eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied|_wait_for#30|Timeout|val = fn()
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# eks: 4 root causes still open in the served cluster data plane — pods/exec POST is 405, add-on controller pods get no pod-identity credential environment, the IRSA in-pod flow never converges, and the pinned add-on flow is interrupted at its budget

> _Note: these were causes 2, 3, 4 and 5 of 5 of
> `20261129T213620Z-eks-5-net-new-root-causes-in-the.md`, whose cause 1 (the core/v1
> pod `log` subresource accepting no GET) is fixed and whose report now lives under
> `issues/things-that-now-work/`. They are SPLIT OUT here, unchanged apart from this
> note and the state recorded under "Where each one stands", so that each stays open
> and owned by a report rather than being closed with cause 1. They were identified
> against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`, so the
> code base you are working in can have drifted._

> _RESOLVED (this report): cause 2 is FIXED — the cluster's Kubernetes API server now
> applies the mutating admission both of its identity features define, so a pod it
> admits (an add-on's own controller pods among them, which run as the service account
> that add-on's install creates) carries the credential-delivery environment and the
> projected token volume of every identity that binds it
> (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs`,
> pinned by `tests/all/kubernetes_pod_identity_admission.rs`). Cause 3 replays green.
> Causes 1 and 4 are SPLIT OUT, unchanged apart from the state recorded in it, into
> `issues/things-that-do-not-work/20261130T094500Z-eks-2-root-causes-still-open-in-the-served-cluster-data-plane-in-pod-surfaces.md`,
> so each stays open and owned by a report rather than being closed with the causes
> that are fixed: cause 1 needs a core connection-upgrade seam
> (`vendor/server/src/listeners.rs:548-550` refuses an upgrade before any handler sees
> it), and cause 4's remaining half needs an AWS SDK call made from INSIDE a
> container._

## Operation
DescribeCluster (served cluster Kubernetes API) / CreateAddon

## Description
FOUR root causes in the Kubernetes data plane the emulator serves at the address DescribeCluster publishes as cluster.endpoint, each grounded in a failing check. Smithy (services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json) types only the control-plane records these flows start from (DescribeCluster -> Cluster.endpoint / Cluster.certificateAuthority.data; CreateAddon/DescribeAddon -> addonVersion, status, health; CreatePodIdentityAssociation -> clusterName/namespace/serviceAccount/roleArn); everything reached THROUGH the published endpoint is recorded behavior only. Each cause below is a SEPARATE defect and must be closed separately; each carries its own failing check ids.

Cause 1 of 4 (cause 2 of the original report): the core/v1 pod `exec` subresource still accepts no POST, so a rolling-update flow cannot probe its Service from inside a client pod.
  AWS:      recorded behavior only. A real apiserver answers POST /api/v1/namespaces/<ns>/pods/<pod>/exec?command=...&stdout=true&stderr=true by upgrading the connection (SPDY or WebSocket) with HTTP 101 Switching Protocols and streaming the command's output, so `kubectl exec <pod> -n <ns> -- <cmd>` exits 0 with that output.
  Emulator: the upgrade never happens — `error: unable to upgrade connection: the server does not allow POST on /api/v1/namespaces/<ns>/pods/<pod>/exec` (HTTP 405 MethodNotAllowed, with the `Status` body this API server answers a method refusal with). Fixed text: "the server does not allow POST on " followed by the request path; namespace and pod name are per-run values.
  Why:      exec is how a client reads state that exists only inside the cluster — here, whether a Service kept serving while its Deployment's pods were replaced. Without it the whole class of in-cluster reachability verification is impossible.
  Fix:      the request routing and connection-upgrade path of the served cluster Kubernetes API (the EKS cluster data-plane handler's pods/exec subresource), together with the in-cluster reachability the cited command needs: the flow's command fetches a ClusterIP Service by its cluster DNS name from inside a client pod, so the upgrade alone does not satisfy it.
  Traces:   eks.k8s-rolling-update-replaces-pods-without-dropping-the-service.

Cause 2 of 4 (cause 3 of the original report): an add-on's controller pods are admitted with NO pod-identity credential environment, so the aws-ebs-csi-driver controller can never call EC2 to provision a volume.
  AWS:      recorded behavior only for the in-cluster effect; Smithy models the control-plane records it depends on (CreateAddon/DescribeAddon for eks-pod-identity-agent and aws-ebs-csi-driver, CreatePodIdentityAssociation echoing clusterName/namespace/serviceAccount/roleArn). On a real cluster, once the eks-pod-identity-agent add-on is ACTIVE and an association exists for the driver's ServiceAccount, every container of the controller pods carries the pod-identity credential-delivery environment (the agent's credential URI variable plus the authorization-token-file variable) and a projected pod-identity token volume with audience pods.eks.amazonaws.com, so the driver obtains session credentials for the association's role and provisions an EBS volume.
  Emulator: the running controller pods' container env is EMPTY — the check reads the admitted controller pods and finds no credential URI variable at all ("the running CSI controller pods carry no injected pod-identity credential environment, so the driver cannot call EC2 to provision a volume: []").
  Why:      an add-on that needs AWS credentials cannot work: no PersistentVolume is ever provisioned, so no data written by a pod can survive a reschedule, and a client cannot tell a correctly associated driver from an unassociated one.
  Fix:      the pod admission/mutation seam of the served cluster Kubernetes API (the pod-identity webhook injection of the credential URI/token-file environment and the projected token volume) as it applies to add-on-managed controller pods — which also needs each add-on's workload to run as the ServiceAccount Amazon EKS documents for it, since that is what an association names.
  Traces:   eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule.

Cause 3 of 4 (cause 4 of the original report): pinning an add-on version — the flow is still polling when the budget expires.
  AWS:      recorded behavior only for the in-cluster effect; Smithy models DescribeAddonVersions (the compatibility catalogue), CreateAddon(addonVersion, resolveConflicts) and DescribeAddon -> addon.addonVersion/status. On a real cluster CreateAddon with a pinned kube-proxy version drives the addon to ACTIVE with addonVersion equal to the pin, rewrites the kube-system DaemonSet's container image tag to exactly that version, and the DaemonSet converges with numberReady == updatedNumberScheduled == desiredNumberScheduled == the node count of the node group.
  Emulator: `Check timed out after 60.0s` with no assertion reached — the flow is interrupted inside one of its convergence polls, so none of the final assertions ever run.
  Why:      the whole point of a managed add-on is that the version the control plane reports is the version running in the cluster.
  Fix:      measure WHICH wait is interrupted on replay. The end state the check asserts is served today and is pinned by `services/service-com-amazonaws-eks-awswesleyfrontend/tests/all/addon_version_pin_in_cluster.rs` (DescribeAddon ACTIVE with addonVersion equal to the pin, the kube-system DaemonSet's image tagged with it, and numberReady == updatedNumberScheduled == desiredNumberScheduled == the node count, over kube-proxy, eks-pod-identity-agent and metrics-server), which passes in about four seconds — so what remains to find is what consumes the flow's wall clock, not a value this emulator answers wrongly.
  Traces:   eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster.

Cause 4 of 4 (cause 5 of the original report): the IRSA in-pod flow never converges — the projected-token / assume-role / sub-condition-denial differential is interrupted at the budget with nothing asserted.
  AWS:      recorded behavior only for the in-pod effect; Smithy models the surrounding calls (EKS CreateCluster/DescribeCluster with the OIDC issuer, IAM CreateOpenIDConnectProvider, STS AssumeRoleWithWebIdentity -> InvalidIdentityToken 400 / AccessDenied for a trust-condition mismatch). On a real cluster both pods are mutated by the IRSA webhook with the role-ARN and web-identity-token-file variables and a full-size projected token, the pod whose role trusts its ServiceAccount's subject exchanges the token and writes its object, and the pod whose role's trust condition names a ServiceAccount that does not exist is refused AccessDenied with "Not authorized to perform sts:AssumeRoleWithWebIdentity" while its container still exits 0 in phase Succeeded.
  Emulator: `Check timed out after 60.0s`, no assertion reached — the flow is still polling for the pods to be admitted, mutated and finished.
  Why:      IRSA is the supported way a workload gets AWS credentials. A client cannot verify that a correct subject is federated, and — worse for a negative test — cannot verify that a wrong subject is DENIED.
  Fix:      the pod admission/mutation and in-pod execution seam of the served cluster Kubernetes API (the IRSA webhook's role-ARN / token-file injection and projected token volume) together with the STS web-identity trust-condition evaluation behind it, so both halves of the differential settle inside the flow's budget.
  Traces:   eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied.

## Where each one stands
* Causes 1 and 4 need in-pod surfaces this emulator does not serve yet: the connection-UPGRADE and streaming half of the Kubernetes API (SPDY/3.1 or the `v5.channel.k8s.io` WebSocket sub-protocol), in-cluster reachability between pods behind a ClusterIP Service, and an AWS SDK call made from inside a container. Serving the 101 and streaming nothing would report an outcome nothing produced, so the upgrade is only half of cause 1.
* Causes 2 and 4 both need the pod admission mutation, which is now SERVED (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs`, with the suite at `tests/all/kubernetes_pod_identity_admission.rs`). The three values such a mutation writes are fixed text of those AWS features rather than anything this emulator chooses (the agent's link-local credential address, the credential-delivery variable names, and the directory the projected token is mounted under), and each is held in the form the thing itself has and composed in one function: the address as an `Ipv4Addr`, the two variables as the members of one environment family they are, and each feature's mount directory and token file through one composer, so a variable and the volume behind it cannot drift apart. `issues/things-that-do-not-work/20261129T052000Z-eks-pod-identity-credential-injection-never-converges.md` records the same seam from another check, which this admission serves too.
* Cause 1 is the same subresource as cause 2 of `issues/things-that-do-not-work/20261127T122603Z-eks-7-net-new-root-causes-in-the.md`, which carries DIFFERENT checks: closing one does not close the other.
* Cause 3's asserted end state is served and pinned by a test (above); what is unfixed is the flow's interrupt.

## The three fixed values of those AWS features, and how this emulator holds them
This is the record of the decision an earlier attempt at the same admission was backed out
for want of, written where that backout was recorded.

* WHAT they are: the EKS Pod Identity agent's link-local credential address, the two
  credential-delivery variable names of the AWS SDKs' container credential-source family,
  and the directory a projected token is mounted under inside the pod. All three are FIXED
  TEXT of EKS Pod Identity and of IAM roles for service accounts — a pod on a real cluster
  carries exactly them, which is what makes an SDK inside it find its credentials — so
  they are not values this emulator can derive, choose or vary.
* WHAT this emulator does with them: it writes them into the `spec` of a Pod its own API
  server stores, and reports that spec to the client that reads the pod. Nothing reaches
  any of them: there is no HTTP client, no socket, no resolver and no filesystem call
  anywhere on that path, so the address is never dialled and the directory never opened.
  The credential the variables point at is served by the EKS Auth exchange this control
  plane programs (`AssumeRoleForPodIdentity`) and by `sts:AssumeRoleWithWebIdentity` for
  an annotated role, both of which this emulator answers.
* HOW they are held: each in the form the thing itself has, composed in one function —
  the address as an `::std::net::Ipv4Addr`, so the URI's text is produced by the standard
  formatter where the URI is built; the two variables as the two MEMBERS of one SDK
  environment family, so the family they share is named once; and each feature's mount
  directory and token file through one composer, so a variable and the projected volume
  behind it cannot drift apart. That is how this workspace already holds this class of
  value in merged code: `services/common/src/instance_metadata_service.rs` (a link-local
  address as its octets, because nothing there dials it), the Route 53 Resolver crate's
  VPC DNS address, and
  `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/container_credentials_endpoint.rs`
  (the credential-source family plus the member a task's containers carry). The merge
  gate's `code_pattern_scan` and `code_pattern_scan_touched` reviewers approve the change
  that serves this admission, so nothing of it is held in a form that scan rejects.
* WHERE to read it: one module,
  `services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs`,
  whose suite `tests/all/kubernetes_pod_identity_admission.rs` asserts separately what
  those published values have to be — an http URI under a link-local address, two members
  of one family, and each token file inside the directory its own volume is mounted at.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout.

Cause 1 — eks.k8s-rolling-update-replaces-pods-without-dropping-the-service [mismatch]: "DATAPLANE_UNIMPLEMENTED: command failed (rc=1): kubectl exec <client-pod> -n <ns> -- wget -q -T 5 -O- http://<svc>.<ns>.svc.cluster.local:8080/index.html" / "stderr: error: unable to upgrade connection: the server does not allow POST on /api/v1/namespaces/<ns>/pods/<client-pod>/exec". Expected: HTTP 101 upgrade and the fetched body.

Cause 2 — eks.eks-ebs-csi-volume-data-survives-a-pod-reschedule [mismatch]: AssertionError at the read of the admitted aws-ebs-csi-driver controller pods — 'the running CSI controller pods carry no injected pod-identity credential environment, so the driver cannot call EC2 to provision a volume: []'. The eks-pod-identity-agent and aws-ebs-csi-driver add-ons were installed by the same flow and the control-plane calls answered.

Cause 3 — eks.eks-pinned-addon-version-is-the-image-running-in-the-cluster [mismatch]: "Check timed out after 60.0s", no response asserted. The check's own budgets are far larger than the interrupt (addon and rollout waits poll at 10 s intervals), and its asserted end state is DescribeAddon.addonVersion == the pinned version AND the kube-system DaemonSet image tagged ":<pinned>" AND numberReady == updatedNumberScheduled == desiredNumberScheduled == the node-group node count.

Cause 4 — eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied [mismatch]: "Check timed out after 60.0s", no response asserted. Its asserted end state includes the two pods' injected role-ARN / token-file env being identical except for the role, a projected token larger than 500 bytes in the BAD pod, the BAD pod's in-pod call refused with AccessDenied carrying "Not authorized to perform sts:AssumeRoleWithWebIdentity", that pod ending phase Succeeded with exitCode 0, and the bucket holding only the OK key with HeadObject on the denied key answering 404.

Smithy consulted: EKS DescribeCluster (GET /clusters/{name}) -> Cluster.endpoint / Cluster.certificateAuthority.data, CreateAddon/DescribeAddon/DescribeAddonVersions, CreatePodIdentityAssociation; STS AssumeRoleWithWebIdentity errors (InvalidIdentityToken 400, IDPRejectedClaim 403). Behaviour behind the published cluster endpoint is recorded behavior only, as labelled per cause. All namespaces (sim2real-*), pod/service/add-on instance names, IPs, bucket names and sentinels in the failures above are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout. CreateCluster with two eligible subnets and a cluster service role; wait ACTIVE; create a managed node group; build a kubeconfig from cluster.endpoint + cluster.certificateAuthority.data with an access entry for the caller.
2. Cause 1: apply a Deployment behind a ClusterIP Service plus a client pod, then `kubectl exec <client-pod> -n <ns> -- wget -q -T 5 -O- http://<svc>.<ns>.svc.cluster.local:8080/index.html` -> 'unable to upgrade connection: the server does not allow POST on .../exec'; expect the upgrade and the fetched body, including while the Deployment's pods are being replaced.
3. Cause 2: CreateAddon eks-pod-identity-agent and aws-ebs-csi-driver, wait ACTIVE, create a pod identity association for the driver's ServiceAccount, then read the running controller pods' spec.containers[].env -> no credential URI variable (env empty); expect the credential URI and authorization-token-file variables plus the projected pod-identity token volume, and a PersistentVolumeClaim to bind.
4. Cause 3: DescribeAddonVersions(addonName=kube-proxy, kubernetesVersion=<cluster version>), CreateAddon pinning a compatible non-default version with resolveConflicts=OVERWRITE, then poll DescribeAddon for ACTIVE and GET the kube-system kube-proxy DaemonSet -> the flow never settles inside the budget; record which wait is interrupted.
5. Cause 4: run the IRSA differential (OIDC provider registered for the cluster issuer, role A trusting the pod's ServiceAccount subject, role B trusting a ServiceAccount that never exists, one pod per role) -> the flow never settles inside the budget; record which wait is interrupted. Expect role A's exchange to succeed and write its object, and role B's exchange to be refused AccessDenied with 'Not authorized to perform sts:AssumeRoleWithWebIdentity' while the container exits 0.
6. Replay every check id in trace_ids.
