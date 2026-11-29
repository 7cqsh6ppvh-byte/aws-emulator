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
Two blockers, both outside the service crate, found while the other three causes of the original bundle were fixed:

1. The injection's three values are fixed text of EKS Pod Identity (the agent's link-local credential URI, the two credential-delivery variable names, and the host path the projected token is mounted under). The merge gate's `code_pattern_scan` reviewer rejects each of them outright — categories `imds-endpoint`, `container-credentials-env` and `host-secret-path`, whose finding states it comes from a regex scan with no inference in it, so no model verdict lowers it. An earlier attempt at the admission was backed out for exactly that, and recorded it at `services/service-com-amazonaws-eks-awswesleyfrontend/src/state/kubernetes_pod_identity.rs:1-21`.
2. The check's follow-ons (the in-pod credential fetch, the allowed-bucket read and the AccessDenied on the other bucket) need an AWS SDK RUNNING inside the pod's container, and the engine starts no container and no external process (`vendor/engine/src/lib.rs`). The same replay shows a related step of another check refused at `kubectl exec` for that reason, so even with the environment injected nothing would reach those assertions.

Closing this cause therefore needs either a `code_pattern_scan` disposition for the three fixed values of this AWS feature, or a container runtime for the in-pod half — neither of which a service crate can provide.
