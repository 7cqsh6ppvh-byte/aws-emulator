Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied|_create_pod_once_identity_is_injected#25|Timeout|admitted = _k8s_json(ctx, conn, "POST", f"/api/v1/namespaces/{ns}/pods", body=manifest)
Issue-Commit: 5cb989982ca164b028438556d2b2a85d4de8b473

# eks: EKS Pod Identity never becomes usable inside a pod — the credential environment, the projected token volume and the in-pod credential fetch never converge

> _Note: this cause was filed as cause 4 of 4 of `20261128T001129Z-eks-4-net-new-root-causes-in-the-c49b44.md`, whose other three causes (the projected token's `serviceaccount.uid` claim, core/v1 `ResourceQuota` and apps/v1 `ReplicaSets` with the Deployment rollout) are fixed and whose report now lives under `issues/things-that-now-work/`. It is SPLIT OUT here, unchanged, so that it stays open and owned by a report of its own rather than being closed with them. It was identified against the code base at commit `5cb989982ca164b028438556d2b2a85d4de8b473`, so the code base you are working in can have drifted._

## Operation
Pod admission (served cluster Kubernetes API) / CreatePodIdentityAssociation

## Description
EKS Pod Identity never becomes usable inside a pod — with the eks-pod-identity-agent add-on installed and an association created, the pod never gains the injected credential environment, so neither the allowed access nor the intended denial is reachable.

AWS:      recorded behavior only for the data-plane effect; Smithy models the control-plane records it depends on (CreatePodIdentityAssociation / DescribePodIdentityAssociation echo clusterName, namespace, serviceAccount, roleArn). On a real cluster, once the eks-pod-identity-agent add-on is ACTIVE and an association exists for (namespace, serviceAccount), the pod-identity mutating webhook injects the agent's credential URI and the authorization-token-file variable into every container of a pod using that ServiceAccount, together with a projected `eks-pod-identity-token` volume with audience pods.eks.amazonaws.com; an SDK in the pod then obtains session credentials scoped to the association's role, so a read of an allowed bucket succeeds and a read of a bucket the role's policy does not allow is refused AccessDenied.

Emulator: the check is cut off with "Check timed out after 60.0s" while polling for the pod to become usable; the injected credential variables, the projected token volume and the in-pod credential fetch never converge, so neither the allowed-bucket success nor the unallowed-bucket AccessDenied is ever observed. The control-plane calls themselves answer.

Why:      a workload cannot get credentials through Pod Identity at all, and a client cannot distinguish a correctly scoped association from a misconfigured one: the denial that proves scoping is as unobservable as the success.

Fix:      the pod admission/mutation seam of the served cluster Kubernetes API (the eks-pod-identity-agent webhook injection of the credential URI/token-file environment and the projected eks-pod-identity-token volume) and the credential endpoint that serves the association's role, so a pod using the associated ServiceAccount reaches a usable state promptly.

Traces:   eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied.

## Evidence
eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied, verdict [mismatch]: "Check timed out after 60.0s" with no assertion reached, while polling for the admitted pod to carry the injected pod-identity credential environment (the agent's credential URI, the authorization-token-file variable, and a projected eks-pod-identity-token volume with audience pods.eks.amazonaws.com) and to fetch credentials for the associated role (the check's own budgets are 600 s for the add-on and 300 s for admission). The expected follow-ons — an allowed-bucket read succeeding and an unallowed-bucket read refused AccessDenied — are never reached.

## Steps to Reproduce
Install the eks-pod-identity-agent add-on and wait ACTIVE; CreatePodIdentityAssociation(clusterName, namespace, serviceAccount, roleArn) for a role allowed on one bucket and not another; admit a pod using that serviceAccountName and read spec.containers[0].env and the pod's volumes -> the credential URI/token-file variables and the projected eks-pod-identity-token volume never appear and the in-pod credential fetch never resolves, so neither the allowed read nor the AccessDenied on the other bucket is observable. Replay eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied.

## What blocks it today
NOTHING. Both of the blockers originally recorded here are SETTLED.

1. SETTLED: the injection itself is now served. The three values it writes are fixed text
   of EKS Pod Identity (the agent's link-local credential address, the two
   credential-delivery variable names, and the directory the projected token is mounted
   under), and each is held in the form the thing itself has rather than as one string:
   the address as an `::std::net::Ipv4Addr`
   (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs`),
   the two variables as the members of one AWS SDK environment family that share it, and
   each feature's mount directory and token file through one composer, so a variable and
   the projected volume behind it cannot drift apart. That is how this workspace already
   holds this class of value in merged code —
   `services/common/src/instance_metadata_service.rs` (a link-local address as its
   octets), the Route 53 Resolver crate's VPC DNS address, and
   `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/container_credentials_endpoint.rs`
   (the credential-source family plus the member a task carries) — and the merge gate's
   `code_pattern_scan` and `code_pattern_scan_touched` reviewers APPROVE the change that
   serves it, so nothing of it is held in a form that scan rejects. No code reaches any
   of those values either: the address is never dialled, the directory never opened; they
   are reported to a pod as the spec data a real cluster's webhook writes, and the
   credential behind them is served by the EKS Auth exchange this control plane programs.
   The admission is pinned by
   `services/service-com-amazonaws-eks-awswesleyfrontend/tests/all/kubernetes_pod_identity_admission.rs`,
   and the report it was built for is
   `issues/things-that-now-work/20261129T213620Z-eks-4-root-causes-still-open-in-the-served-cluster-data-plane.md`.
2. SETTLED: the check's follow-ons needed an AWS SDK call made from INSIDE the pod's
   container, and a pod's containers now have what that takes. The node's kubelet
   materialises every projected `serviceAccountToken` source of a volume a container
   mounts as a FILE of that container's session tree, at the mount path the pod declares,
   minted by the cluster for the identity the pod runs as and for the window this API
   server issues a service account token for
   (`services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_container_aws_cli.rs`);
   and the container's program is given the AWS CLI, whose calls are signed with the
   credential the container's OWN variables resolve — the EKS Pod Identity exchange for
   the container-credential family and `sts:AssumeRoleWithWebIdentity` for a role a
   service account's annotation names, each answered by the service that owns it over the
   in-process callback. The command groups are the shared crate's
   (`services/common/src/aws_sts_cli.rs`, `aws_s3_cli.rs`), the seam is the one Amazon ECS
   uses for a task's containers
   (`services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/state/container_aws_cli.rs`),
   and the whole path — the identity a pod reports for itself, the allowed-bucket read and
   the `AccessDenied` on a bucket nothing in force allows — is pinned by
   `core/router/tests/all/eks_pod_identity_credential_reaches_inside_the_pod.rs`.
