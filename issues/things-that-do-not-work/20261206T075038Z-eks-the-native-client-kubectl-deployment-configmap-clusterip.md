Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service
Issue-Shape-Id: com.amazonaws.eks#AWSWesleyFrontend
Issue-Key: eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service|_run#48|Timeout|return proc.stdout
Issue-Commit: 8bf7c153ac51c318416926f03e1110d6adb8cdd6

# eks: the native-client (kubectl) Deployment → ConfigMap → ClusterIP Service serving flow never reaches a verdict — no cluster/node-group/pod state the flow polls for ever settles

> _Note: this issue was identified against the code base at commit `8bf7c153ac51c318416926f03e1110d6adb8cdd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCluster

## Description
ONE net-new root cause in the eks emulator (crate services/service-com-amazonaws-eks-awswesleyfrontend plus the cluster data plane it serves). The failing check below is from the suite's failing list and is marked neither ALREADY FILED nor OWNED — no open issue carries its replay key.

Cause 1 of 1: the full native-client data-plane flow — a kubectl-applied Deployment that runs on a node of a managed node group and serves its mounted ConfigMap bytes to a second pod through a ClusterIP Service — never reaches any comparison at all. The check is cut off while polling, so not one of its assertions is evaluated.

AWS:      Smithy (eks): DescribeCluster is GET /clusters/{name} → 200 with a Cluster whose status walks CREATING → ACTIVE and whose kubernetesNetworkConfig.serviceIpv4Cidr is the CIDR every ClusterIP of that cluster is allocated from; CreateNodegroup is POST /clusters/{clusterName}/node-groups → 200 with a Nodegroup whose NodegroupStatus walks CREATING → ACTIVE. Beyond that the flow is recorded behavior only (it is the cluster's own Kubernetes API, not a modelled EKS operation): on a real cluster `aws eks update-kubeconfig --name <cluster>` writes a kubeconfig whose exec credential reaches the cluster endpoint; `kubectl apply` of a ConfigMap + Deployment produces a pod that reaches phase Running with containerStatuses[0].ready=true and restartCount=0, scheduled onto a node carrying the label eks.amazonaws.com/nodegroup=<nodegroupName>; GET of the ConfigMap reads back data exactly as applied; `kubectl expose` yields a Service whose spec.clusterIP lies inside the serviceIpv4Cidr DescribeCluster advertises; the pod's status.podIP is an address from one of the cluster's VPC subnet CIDRs (the VPC CNI); an EndpointSlice labelled kubernetes.io/service-name=<svc> lists exactly that pod IP as a ready backend; and a second pod's `wget http://<svc>.<ns>.svc.cluster.local:8080/` succeeds (CoreDNS resolves the name, kube-proxy routes to the pod, busybox httpd serves the file the kubelet projected from the ConfigMap), terminating Succeeded with the ConfigMap's bytes as its only log output.
Emulator: the check reports exactly one detail line, `Error: Check timed out after 60.0s`, with no assertion evaluated and no wrong status, body or refusal recorded. Its own budgets are far larger than the cut-off (1500 s for the cluster to go ACTIVE, 900 s for the node group, 420 s for the rollout, 120 s for the EndpointSlice) and every poll loop probes BEFORE sleeping, so a settled state would be seen on the first probe. Hypothesis (the suite reports the cut-off, not which call hung): the earliest wait in the flow — cluster CREATING → ACTIVE, then nodegroup CREATING → ACTIVE, then a pod that actually becomes Running and ready — does not settle, which is the same family the open issues 20261205T033635Z-eks-5-net-new-root-causes-no-multi.md (its Cause 1 lifecycle settlement and Cause 4 node registration) and 20261202T185946Z-eks-the-served-cluster-data-plane-runs-no.md (its Cause 1, a container command that is never executed) describe for OTHER checks; neither carries this check's key, so this flow's downstream surfaces — the kubeconfig the AWS CLI writes, ClusterIP allocation inside serviceIpv4Cidr, pod IP from the VPC subnet CIDRs, the EndpointSlice's ready backend list, and CoreDNS + kube-proxy + ConfigMap-volume serving — have never been observed at all and must not be assumed intact.
Why:      a client that deploys a workload the ordinary way — aws eks update-kubeconfig, kubectl apply, kubectl expose, then fetch the Service by its cluster-local DNS name — gets a hang instead of either a served response or an error. That is the single most common EKS usage path, and a hang is the worst outcome for an automated caller or CI job: nothing times out with a diagnosis, and none of the representation requirements (ClusterIP drawn from serviceIpv4Cidr, pod IP drawn from the VPC subnets, EndpointSlice naming the pod) can be checked by the client either.
Fix:      first the owed-transition settlement of the cluster and node-group slices in the eks crate's state (cluster CREATING → ACTIVE, nodegroup CREATING → ACTIVE) and the node-registration seam that gives the node group a Ready node object labelled eks.amazonaws.com/nodegroup, then the served cluster data plane's pod runtime (a container command that actually runs and serves) and the Service/EndpointSlice/CoreDNS routing plus ConfigMap volume projection this flow reads. Whoever fixes it should re-replay the check with per-wait timing and file separately whatever still fails after the lifecycle and pod-runtime causes land, rather than closing the downstream surfaces unverified.
Traces:   eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 321/365 passed (87.9%); eks 285/319 with 34 failures. Of all 44 failures across the run, 43 are marked "OWNED by" an existing open issue; this one is the only failure marked neither ALREADY FILED nor OWNED.

Cause 1 — eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service [mismatch], reported under the `### eks` heading:
  Error: Check timed out after 60.0s
No assertion was evaluated, so no status code, error code or response body diverged — the flow never got far enough to produce one. The check's declared budgets are _CLUSTER_TIMEOUT_S=1500, _NODEGROUP_TIMEOUT_S=900, _ROLLOUT_TIMEOUT_S=420 and a 120 s EndpointSlice wait, all greater than the 60 s cut-off, and its _wait_for helper evaluates the predicate before its first sleep.

Expected, in order, from a real cluster: describe_cluster → status ACTIVE and kubernetesNetworkConfig.serviceIpv4Cidr present; describe_nodegroup → ACTIVE; `aws eks update-kubeconfig` rc=0; pod phase Running with containerStatuses[0].ready=true and restartCount=0; the pod's node labelled eks.amazonaws.com/nodegroup=<nodegroupName>; the ConfigMap's data read back byte-identical to what was applied; Service spec.clusterIP ∈ serviceIpv4Cidr; pod status.podIP ∈ one of the cluster's subnet CIDRs; the Service's EndpointSlice ready addresses == [podIP]; the client pod phase Succeeded with its log equal to the ConfigMap value.
Actual: none of these were ever observed — the check was interrupted while polling.

Cluster names, node group names, namespaces, pod names, the ConfigMap body and the concrete CIDRs are per-run values; the requirement is that each stage settles for a polling client and that the relationships above hold.

## Steps to Reproduce
Build and boot the emulator from this checkout and point a boto3 eks client, the AWS CLI and kubectl at it.
1. Pick two subnets in two distinct available AZs that offer t3.medium (describe_instance_type_offerings ∩ describe_availability_zones).
2. Create an EKS cluster role and call create_cluster(name=<c>, roleArn=..., resourcesVpcConfig={subnetIds, endpointPublicAccess:true, endpointPrivateAccess:false}, accessConfig={authenticationMode:'API_AND_CONFIG_MAP', bootstrapClusterCreatorAdminPermissions:true}); poll describe_cluster until status is ACTIVE (must settle promptly) and record kubernetesNetworkConfig.serviceIpv4Cidr.
3. Create a node role and call create_nodegroup(clusterName=<c>, nodegroupName=<c>-ng, subnets=..., nodeRole=..., scalingConfig={1,1,1}, instanceTypes=['t3.medium'], amiType='AL2023_x86_64_STANDARD', capacityType='ON_DEMAND', diskSize=20); poll describe_nodegroup until ACTIVE.
4. Run `aws eks update-kubeconfig --name <c> --region <r> --kubeconfig <tmp>` and confirm it exits 0 and the resulting kubeconfig reaches the cluster's Kubernetes API.
5. kubectl create namespace <ns>; kubectl apply a ConfigMap web-content (data index.html=<body>) plus a 1-replica Deployment web running image public.ecr.aws/docker/library/busybox:1.36 with command ["httpd","-f","-p","8080","-h","/www"] and the ConfigMap mounted at /www. Poll the pod: it must reach phase Running with containerStatuses[0].ready=true and restartCount=0, and its node must carry label eks.amazonaws.com/nodegroup=<c>-ng.
6. kubectl get configmap web-content -o json → data must equal {"index.html": <body>}.
7. kubectl expose deployment web --port 8080 --target-port 8080 → the Service's spec.clusterIP must be inside the serviceIpv4Cidr from step 2, and the pod's status.podIP must be inside one of the subnet CIDRs from step 1.
8. kubectl get endpointslices -l kubernetes.io/service-name=web → the ready endpoint addresses must be exactly [podIP].
9. kubectl run client --image busybox:1.36 --restart Never -- sh -c 'wget -q -T 10 -O - http://web.<ns>.svc.cluster.local:8080/' → the pod must end Succeeded and its log must be exactly <body>.
10. Re-replay eks.kubectl-applied-deployment-pod-runs-and-serves-its-configmap-through-a-service with per-wait timing to confirm, and record which wait the cut-off lands in before and after the fix.
