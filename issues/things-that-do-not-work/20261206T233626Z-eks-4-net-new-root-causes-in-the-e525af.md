Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.eks-deployment-pod-is-reachable-through-a-cluster-service eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.eks-deployment-pod-is-reachable-through-a-cluster-service|_wait_for#23|Timeout|val = fn()
Issue-Key: eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied|_wait_for#34|Timeout|return val
Issue-Key: eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod|_hold_while#41|Timeout|val = fn()
Issue-Key: eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied|run#46|AssertionError|assert "(AccessDenied)" in sec["DENIED"][0], (
Issue-Commit: 218b7cc94d822c7e3dcca44975848e243a26449c

# eks: 4 net-new root causes in the served cluster data plane — three in-pod/Node flows reach no verdict inside the check budget, and a pod-identity-scoped S3 refusal carries no AccessDenied error payload

> _Note: this issue was identified against the code base at commit `218b7cc94d822c7e3dcca44975848e243a26449c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCluster

## Description
Four net-new root causes found by replaying the behavioral suite against the emulator. All four are in the EKS served cluster data plane (the cluster endpoint's Kubernetes API, the node/pod lifecycle behind it, and the credentials that surface inside a pod). None of these four checks is marked ALREADY FILED or OWNED in the suite report. Two open issues are adjacent but do not carry these replay keys: 20261130T094500Z-eks-2-root-causes-still-open-in-the-served-cluster-data-plane-in-pod-surfaces.md (pods/exec connection upgrade, in-cluster reachability) and 20261206T050941Z-eks-4-net-new-root-causes-in-the--r3.md (pods/exec POST, HPA flows, ConfigMap mount) — the four causes below are reported against them, not as duplicates of them.

=== Cause 1 of 4: a Deployment applied through the cluster's Kubernetes API never converges to its ready-replica count, so the ClusterIP serving flow reaches no verdict ===
AWS: recorded behavior only (the Kubernetes API served at an EKS cluster endpoint is not in the EKS Smithy model). The recording's flow is: POST /api/v1/namespaces, POST /apis/apps/v1/namespaces/<ns>/deployments (replicas: 2), POST /api/v1/namespaces/<ns>/services (type ClusterIP) all return 200/201; then GET /apis/apps/v1/namespaces/<ns>/deployments/<name> reports status.readyReplicas equal to spec.replicas once the pods' containers pass readiness, the Service's Endpoints list exactly those pods' IPs, and an in-cluster HTTP GET of <svc>.<ns>.svc.cluster.local returns the body the workload serves, byte for byte. The TLS chain presented at cluster.endpoint must validate against the PEM DescribeCluster returns in certificateAuthority.data.
Emulator: the check is killed by the harness at its 60 s cap with no assertion reached ('Check timed out after 60.0s'). Some step in that sequence never returns or never converges — the flow produces no observable verdict at all, where every control-plane step of the same check's fixture (DescribeCluster/CreateNodegroup) answers promptly.
Why: a client that applies a Deployment and a ClusterIP Service and then waits on status.readyReplicas (kubectl rollout status, a CI gate, a CDK/Helm wait) hangs forever instead of either converging or failing, and the in-cluster service URL it then calls never serves.
Fix: the served Kubernetes API surface of the EKS crate — the pod/replica lifecycle that must advance Deployment status (replicas → updatedReplicas → readyReplicas), the Endpoints controller that must publish the selected pods' IPs, and the in-cluster Service address that must route to them.
Traces: eks.eks-deployment-pod-is-reachable-through-a-cluster-service

=== Cause 2 of 4: the IRSA flow (projected service-account token → AssumeRoleWithWebIdentity inside the pod) reaches no verdict ===
AWS: recorded behavior only for the in-pod half; the modeled half is that DescribeCluster returns identity.oidc.issuer and certificateAuthority.data, and that an IAM OIDC provider registered on that issuer lets sts:AssumeRoleWithWebIdentity exchange the pod's projected token for the role named by the ServiceAccount annotation. The recording's flow: a pod with a ServiceAccount whose role trust policy requires StringEquals on <issuer-host>:sub = system:serviceaccount:<ns>:<sa> and <issuer-host>:aud = sts.amazonaws.com gets AWS_WEB_IDENTITY_TOKEN_FILE projected, its in-container SDK reaches a terminal phase (Succeeded/Failed), GET /api/v1/namespaces/<ns>/pods/<pod>/log returns 200, the allowed pod writes its S3 object, and the pod whose subject fails the trust condition gets AccessDenied and leaves no object.
Emulator: the check is killed at the 60 s harness cap ('Check timed out after 60.0s'); no in-pod section (TOKENFILE / WHOAMI / PUT) is ever read, so neither the positive exchange nor the sub-condition denial is answered.
Why: IRSA is the documented way a workload gets AWS credentials on EKS. A client that relies on it gets neither credentials nor a refusal — the pod never terminates and its logs never become readable, so nothing distinguishes a trust-policy denial from a stuck cluster.
Fix: the served cluster data plane — projection of the service-account token volume into an admitted pod, the pod lifecycle that must reach a terminal phase, the pods/log subresource, and the issuer/JWKS material the STS web-identity exchange validates against.
Traces: eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied

=== Cause 3 of 4: a managed node group's taint never reaches a verdict — neither the Node object's spec.taints translation nor the Pending/FailedScheduling repulsion is observable ===
AWS: Smithy: CreateNodegroup takes taints: [Taint{key (@length 1-63), value (@length 0-63), effect: TaintEffect}] and TaintEffect's values are NO_SCHEDULE | NO_EXECUTE | PREFER_NO_SCHEDULE; DescribeNodegroup returns nodegroup.taints in exactly that API spelling. Recorded behavior for the translation: the Node the node group registers carries the same key/value with the KUBERNETES spelling of the effect (NO_SCHEDULE → NoSchedule, NO_EXECUTE → NoExecute, PREFER_NO_SCHEDULE → PreferNoSchedule), a pod without a matching toleration stays phase Pending with a PodScheduled condition of status False and a FailedScheduling Event whose message mentions the untolerated taint, its tolerating twin runs to Succeeded, and removing the taint via UpdateNodegroupConfig lets the pending pod schedule.
Emulator: the check is killed at the 60 s harness cap ('Check timed out after 60.0s'), so the node group never leaves CREATING into ACTIVE, or no Node labelled eks.amazonaws.com/nodegroup=<ng> ever registers with the cluster, or the pods never reach a phase — no assertion about the taint is ever evaluated.
Why: node taints are the supported way to reserve a node group's capacity. A client gets no decision at all: an untolerating pod is neither repelled with a diagnosable FailedScheduling Event nor scheduled, and nothing proves the API enum was translated rather than copied verbatim into the Node.
Fix: the node-group lifecycle in the EKS crate (CREATING → ACTIVE plus Node registration into the served Kubernetes API), the API-enum→Kubernetes-effect translation applied to the registered Node's spec.taints, and the scheduler state that must produce Pending + PodScheduled=False + a FailedScheduling Event naming the untolerated taint.
Traces: eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod

=== Cause 4 of 4: an S3 GetObject refused under pod-identity-vended credentials carries no AccessDenied error payload ===
AWS: Smithy (eks): CreatePodIdentityAssociation binds (clusterName, namespace, serviceAccount) to roleArn; the agent vends that role's credentials at the link-local endpoint injected as AWS_CONTAINER_CREDENTIALS_FULL_URI. Recorded/documented S3 behavior: GetObject on a bucket outside the role's identity policy is refused with HTTP 403 and a REST-XML error body whose Code is the fixed text `AccessDenied` and whose Message is the fixed text `Access Denied` (the RequestId/HostId/Resource members are per-request values, not part of the requirement); the AWS CLI surfaces that on stderr as `An error occurred (AccessDenied) when calling the GetObject operation: Access Denied` — fixed text apart from the operation name, which comes from the request — and exits non-zero.
Emulator: in the same pod, sts:GetCallerIdentity returned a session of the associated role and GetObject on the ALLOWED bucket returned its bytes, so credentials and routing worked; the GetObject on the unallowed bucket exited non-zero but emitted NOTHING — the captured stderr section is the empty string, so no error code and no message reached the caller. Replay assertion: "the refusal on 'sim2real-eks-pi-no-<id>' did not carry the AccessDenied error code: ''" (the bucket name is a per-run value).
Why: a client cannot distinguish an authorization denial from a crash, a truncated response or a network fault. Retry and error-handling logic keyed on the AccessDenied code (botocore ClientError Code, CLI stderr) sees an unclassifiable failure, and an operator debugging a pod-identity policy gets no signal about which bucket was refused or why.
Fix: the S3 GetObject authorization/refusal path exercised by pod-identity-vended credentials — the refusal must serialize a 403 with a REST-XML <Error> whose Code is `AccessDenied` and Message is `Access Denied`, instead of terminating the request with an empty body.
Traces: eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied

## Evidence
Suite report (322/365 passed), service heading `### eks`, four failures not marked ALREADY FILED and not OWNED:

1. [mismatch] eks.eks-deployment-pod-is-reachable-through-a-cluster-service
   Error: Check timed out after 60.0s
   Expected: POST namespace/deployment(replicas=2)/ClusterIP service succeed, then GET /apis/apps/v1/namespaces/<ns>/deployments/<app> reports status.readyReplicas == 2, Endpoints == the pods' IPs, and an in-cluster GET of the Service returns the served body exactly.
   Actual: no assertion reached; the flow produced no verdict within the check's budget.

2. [mismatch] eks.eks-irsa-projected-token-assumed-inside-the-pod-and-sub-condition-denied
   Error: Check timed out after 60.0s
   Expected: the IRSA pod terminates (Succeeded/Failed), GET /api/v1/namespaces/<ns>/pods/<pod>/log returns 200, the OK pod's sts:GetCallerIdentity and s3 PutObject succeed, and the pod whose ServiceAccount fails the role's <issuer-host>:sub condition gets AccessDenied with no object written.
   Actual: no in-pod section observed at all.

3. [mismatch] eks.nodegroup-taint-effect-is-translated-and-repels-an-untolerating-pod
   Error: Check timed out after 60.0s
   Expected: node group with taints=[{key,value,effect:NO_SCHEDULE}] reaches ACTIVE; DescribeNodegroup echoes the taint in the API enum; the registered Node's spec.taints carries the same key/value with effect 'NoSchedule'; the untolerating pod stays Pending with a FailedScheduling Event mentioning the untolerated taint while the tolerating twin reaches Succeeded.
   Actual: no assertion reached.

4. [mismatch] eks.eks-pod-identity-credentials-are-scoped-and-an-unallowed-bucket-is-denied
   AssertionError (check line 692): the refusal on 'sim2real-eks-pi-no-5efe343dabf9' did not carry the AccessDenied error code: ''
   Expected: stderr containing '(AccessDenied)' — AWS CLI renders `An error occurred (AccessDenied) when calling the GetObject operation: Access Denied` from a 403 whose XML <Code> is AccessDenied and <Message> is Access Denied.
   Actual: non-zero exit with completely empty error output; the preceding IDENT (assumed-role ARN of the associated role) and ALLOWED (exact payload read) sections both passed, isolating the refusal path as the only broken step.

Model facts used: eks Smithy — Taint{key @length 1-63, value @length 0-63, effect}, TaintEffect = NO_SCHEDULE|NO_EXECUTE|PREFER_NO_SCHEDULE; DescribeNodegroup -> nodegroup.taints; CreatePodIdentityAssociation(clusterName, namespace, serviceAccount, roleArn) -> association; DescribeUpdate -> Update.status in InProgress|Failed|Cancelled|Successful.

## Steps to Reproduce
1. git clone the repo and boot the emulator (run_behavioral_suite builds and boots it).
2. Re-replay the four checks listed in trace_ids.
3. Cause 1: create a cluster + managed node group, then through the cluster endpoint's Kubernetes API POST a Namespace, a Deployment with replicas=2 serving a fixed body on 8080, and a ClusterIP Service selecting it; poll GET /apis/apps/v1/namespaces/<ns>/deployments/<app> for status.readyReplicas == 2, then GET the Service's in-cluster URL and compare the body byte for byte.
4. Cause 2: register an IAM OIDC provider on the cluster's identity.oidc.issuer, create two roles whose trust policies differ only in the <issuer-host>:sub they allow, run one pod per ServiceAccount, wait for each pod to reach a terminal phase and read /pods/<pod>/log: the allowed pod must write its S3 object, the other must report AccessDenied and write nothing.
5. Cause 3: CreateNodegroup with taints=[{key:'sim2real.io/t-<x>', value:'v-<y>', effect:'NO_SCHEDULE'}]; wait for ACTIVE; assert DescribeNodegroup echoes it; GET the Node labelled eks.amazonaws.com/nodegroup=<ng> and assert spec.taints carries effect 'NoSchedule'; create two otherwise-identical pods differing only in the toleration and assert Pending + FailedScheduling (message mentioning the untolerated taint) vs Succeeded; then UpdateNodegroupConfig removing the taint and assert the pending pod schedules.
6. Cause 4: CreatePodIdentityAssociation for (ns, sa) -> a role whose policy allows s3:GetObject only on arn:aws:s3:::<allowed-bucket>/*; run a pod on that ServiceAccount that calls sts:GetCallerIdentity, GetObject on the allowed bucket, then GetObject on a second bucket; read the pod log and assert the third call's stderr contains '(AccessDenied)' and that the denied bucket's payload appears nowhere.
