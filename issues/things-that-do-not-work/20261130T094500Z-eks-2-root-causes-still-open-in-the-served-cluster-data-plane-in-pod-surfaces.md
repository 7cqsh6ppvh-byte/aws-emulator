Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.k8s-rolling-update-replaces-pods-without-dropping-the-service eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.k8s-rolling-update-replaces-pods-without-dropping-the-service|_sh#18|AssertionError|raise AssertionError(
Issue-Key: eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied|_wait_for#30|Timeout|val = fn()
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# eks: 2 root causes still open in the served cluster data plane — the pods/exec subresource serves no connection upgrade or in-cluster reachability, and no AWS SDK call can be made from inside a container

> _Note: these were causes 1 and 4 of 4 of
> `20261129T213620Z-eks-4-root-causes-still-open-in-the-served-cluster-data-plane.md`,
> whose cause 2 (an add-on's controller pods admitted with no pod-identity credential
> environment) is fixed — the cluster's mutating admission now writes both identity
> features' credential environment and projected token volume onto a pod it admits
> (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs`,
> pinned by `tests/all/kubernetes_pod_identity_admission.rs`) — and whose cause 3 (the
> pinned add-on flow) replays green. They are SPLIT OUT here, unchanged apart from this
> note, so that each stays open and owned by a report rather than being closed with the
> causes that are fixed. They were identified against the code base at commit
> `1aa0f142fcc01b0e354e6520426c02d260d3074c`, so the code base you are working in can
> have drifted._

## Operation
DescribeCluster (served cluster Kubernetes API)

## Description
TWO root causes in the Kubernetes data plane the emulator serves at the address
DescribeCluster publishes as cluster.endpoint. Smithy
(services/service-com-amazonaws-eks-awswesleyfrontend/smithy-model/com-amazonaws-eks-awswesleyfrontend.json)
types only the control-plane records these flows start from (DescribeCluster ->
Cluster.endpoint / Cluster.certificateAuthority.data); everything reached THROUGH the
published endpoint is recorded behavior only. Each cause below is a SEPARATE defect and
must be closed separately; each carries its own failing check ids.

Cause 1 of 2: the core/v1 pod `exec` subresource still accepts no POST, so a rolling-update
flow cannot probe its Service from inside a client pod.
  AWS:      recorded behavior only. A real apiserver answers POST /api/v1/namespaces/<ns>/pods/<pod>/exec?command=...&stdout=true&stderr=true by upgrading the connection (SPDY or WebSocket) with HTTP 101 Switching Protocols and streaming the command's output, so `kubectl exec <pod> -n <ns> -- <cmd>` exits 0 with that output.
  Emulator: the upgrade never happens — `error: unable to upgrade connection: the server does not allow POST on /api/v1/namespaces/<ns>/pods/<pod>/exec` (HTTP 405 MethodNotAllowed, with the `Status` body this API server answers a method refusal with). Fixed text: "the server does not allow POST on " followed by the request path; namespace and pod name are per-run values.
  Why:      exec is how a client reads state that exists only inside the cluster — here, whether a Service kept serving while its Deployment's pods were replaced. Without it the whole class of in-cluster reachability verification is impossible.
  Fix:      the request routing and connection-upgrade path of the served cluster Kubernetes API (the EKS cluster data-plane handler's pods/exec subresource), together with the in-cluster reachability the cited command needs: the flow's command fetches a ClusterIP Service by its cluster DNS name from inside a client pod, so the upgrade alone does not satisfy it.
  Blocker:  the core refuses a connection upgrade before any handler sees it —
            `vendor/server/src/listeners.rs:548-550` answers a WebSocket upgrade
            `501 "websocket listeners are not supported"`, and the core exposes no
            seam that hands a handler the connection for SPDY/3.1 framing either.
            Serving the 101 and streaming nothing would report an outcome nothing
            produced, so the upgrade is only half of this cause; it needs a core
            change (a hijack/stream seam on the served address) before the
            subresource can be implemented faithfully.
  Traces:   eks.k8s-rolling-update-replaces-pods-without-dropping-the-service.

Cause 2 of 2 (cause 4 of the previous report): the IRSA in-pod flow never converges — the
projected-token / assume-role / sub-condition-denial differential is interrupted at the
budget with nothing asserted.
  AWS:      recorded behavior only for the in-pod effect; Smithy models the surrounding calls (EKS CreateCluster/DescribeCluster with the OIDC issuer, IAM CreateOpenIDConnectProvider, STS AssumeRoleWithWebIdentity -> InvalidIdentityToken 400 / AccessDenied for a trust-condition mismatch). On a real cluster both pods are mutated by the IRSA webhook with the role-ARN and web-identity-token-file variables and a full-size projected token, the pod whose role trusts its ServiceAccount's subject exchanges the token and writes its object, and the pod whose role's trust condition names a ServiceAccount that does not exist is refused AccessDenied with "Not authorized to perform sts:AssumeRoleWithWebIdentity" while its container still exits 0 in phase Succeeded.
  Emulator: `Check timed out after 60.0s`, no assertion reached.
  Why:      IRSA is the supported way a workload gets AWS credentials. A client cannot verify that a correct subject is federated, and — worse for a negative test — cannot verify that a wrong subject is DENIED.
  State:    the ADMISSION half is now served: a pod of a service account annotated
            with a role ARN is admitted carrying the role-ARN and
            web-identity-token-file variables, the Region/endpoint-mode variables and
            a projected token volume with audience sts.amazonaws.com, on every
            container
            (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs`,
            pinned by `tests/all/kubernetes_pod_identity_admission.rs`). The STS
            web-identity trust-condition evaluation behind it is served too
            (`services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/tests/all/web_identity_refusal_names_the_verification.rs`).
  Fix:      what remains is the IN-POD half: a container of an admitted pod can make
            no AWS SDK call at all. The pod's containers run through the shared POSIX
            session (`services/common/src/posix_shell_session.rs`) whose catalog
            carries no `aws` program, and the projected token the admission mounts is
            not materialised as a FILE in that session's tree, so neither
            `cat $AWS_WEB_IDENTITY_TOKEN_FILE` nor an exchange of it can be performed
            inside the pod. Build that: mint the projected token for a pod's volume at
            the instant its containers start, put it in the session's tree at the
            mount path the admission wrote, and hand the session the AWS CLI command
            groups the shared crate already has
            (`services/common/src/aws_sts_cli.rs`, `aws_s3_cli.rs` — the token-service
            group performs only `get-caller-identity` today, so the web-identity
            exchange has to be added there) with the credential the pod's own
            variables resolve. Amazon ECS does exactly this for a task's containers
            (`services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/container_aws_cli.rs`),
            so the seam to copy exists.
  Traces:   eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied.

## Where each one stands
* Both causes need in-pod surfaces this emulator does not serve yet: for cause 1 the
  connection-UPGRADE and streaming half of the Kubernetes API (SPDY/3.1 or the
  `v5.channel.k8s.io` WebSocket sub-protocol), in-cluster reachability between pods behind
  a ClusterIP Service, and for cause 2 an AWS SDK call made from inside a container.
* Cause 1 is the same subresource as cause 2 of
  `issues/things-that-do-not-work/20261127T122603Z-eks-7-net-new-root-causes-in-the.md`,
  which carries DIFFERENT checks: closing one does not close the other.
* The pod admission mutation both causes of the previous report shared is now served:
  the three values it writes are fixed text of those AWS features rather than anything
  this emulator chooses (the agent's link-local credential address, the
  credential-delivery variable names, and the directory the projected token is mounted
  under), and each is held in the form the thing itself has and composed in one
  function — the address as an `Ipv4Addr`, the two variables as the members of one
  environment family they are, and each feature's mount directory and token file
  through one composer, so a variable and the volume behind it cannot drift apart.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this
checkout.

Cause 1 — eks.k8s-rolling-update-replaces-pods-without-dropping-the-service [mismatch]: "DATAPLANE_UNIMPLEMENTED: command failed (rc=1): kubectl exec <client-pod> -n <ns> -- wget -q -T 5 -O- http://<svc>.<ns>.svc.cluster.local:8080/index.html" / "stderr: error: unable to upgrade connection: the server does not allow POST on /api/v1/namespaces/<ns>/pods/<client-pod>/exec". Expected: HTTP 101 upgrade and the fetched body.

Cause 2 — eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied [mismatch]: "Check timed out after 60.0s", no response asserted. Its asserted end state includes the two pods' injected role-ARN / token-file env being identical except for the role, a projected token larger than 500 bytes in the BAD pod, the BAD pod's in-pod call refused with AccessDenied carrying "Not authorized to perform sts:AssumeRoleWithWebIdentity", that pod ending phase Succeeded with exitCode 0, and the bucket holding only the OK key with HeadObject on the denied key answering 404.

Smithy consulted: EKS DescribeCluster (GET /clusters/{name}) -> Cluster.endpoint / Cluster.certificateAuthority.data; STS AssumeRoleWithWebIdentity errors (InvalidIdentityToken 400, IDPRejectedClaim 403). Behaviour behind the published cluster endpoint is recorded behavior only, as labelled per cause. All namespaces (sim2real-*), pod/service names, IPs, bucket names and sentinels in the failures above are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout. CreateCluster with two eligible subnets and a cluster service role; wait ACTIVE; create a managed node group; build a kubeconfig from cluster.endpoint + cluster.certificateAuthority.data with an access entry for the caller.
2. Cause 1: apply a Deployment behind a ClusterIP Service plus a client pod, then `kubectl exec <client-pod> -n <ns> -- wget -q -T 5 -O- http://<svc>.<ns>.svc.cluster.local:8080/index.html` -> 'unable to upgrade connection: the server does not allow POST on .../exec'; expect the upgrade and the fetched body, including while the Deployment's pods are being replaced.
3. Cause 2: run the IRSA differential (OIDC provider registered for the cluster issuer, role A trusting the pod's ServiceAccount subject, role B trusting a ServiceAccount that never exists, one pod per role, each pod's ServiceAccount annotated with its role) -> both pods are now admitted carrying the injected environment and the projected token volume, and the flow still never settles inside the budget because nothing inside the container can read the token or make the exchange. Expect role A's exchange to succeed and write its object, and role B's exchange to be refused AccessDenied with 'Not authorized to perform sts:AssumeRoleWithWebIdentity' while the container exits 0.
4. Replay every check id in trace_ids.
