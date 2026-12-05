Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery
Issue-Key: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery|_poll_log_events#29|Timeout|time.sleep(interval_s)
Issue-Commit: b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19

# ecr__eks__logs: the Fargate pod-execution-role log-delivery differential again reaches no verdict — the Fargate pod/log-router lifecycle does not converge inside the replay budget

> _Note: this issue was identified against the code base at commit `b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFargateProfile

## Description
One net-new root cause, grounded in the one failing check under `### ecr__eks__logs` (13/17, 4 failed) that the report marks neither "ALREADY FILED" nor "OWNED by" an open issue. The other three failures under that heading are OWNED by 20261205T015630Z-ecr-eks-logs-2-net-new-root-causes--r3.md and are excluded here.

SCOPE NOTE (read before changing code): the check reports only `Error: Check timed out after 60.0s`. Its own budgets (a 1500 s cluster-ACTIVE wait, a 600 s Fargate-profile-ACTIVE wait, NAT-gateway and VPC waiters, two 420 s pod-phase waits and two 600 s log-delivery polls) far exceed the replay ceiling, so the replay proves only that nothing the check awaited had happened while it ran. NO HTTP status, error code or error message of the emulator diverges here: every call it was asked it answered, and no refusal is being graded. Statements about WHICH wait blocks are labelled Hypothesis.

PRIOR WORK (none covers this failure; the check is marked neither OWNED nor ALREADY FILED): 20261204T141201Z-ecr-eks-logs-the-fargate-pod-execution-role.md is RESOLVED and recorded exactly this differential reaching no verdict; before it, 20261123T225753Z (a Fargate pod admitted by an ACTIVE profile never leaves Pending), 20261126T000000Z (a Fargate pod's containers are never started), 20261127T090706Z and 20261128T132002Z (nothing delivers a Fargate pod's stdout into the aws-logging ConfigMap's group) all recorded the same flow. This is not a call those fixes left refused — it is the same asynchronous effect still not converging, so it is recorded as a continuation rather than a new defect class. Related open issues that do NOT carry this check's replay key, named so one fix can be shared: 20261127T122603Z-eks-7-net-new-root-causes-in-the.md and 20261201T170658Z-eks-the-served-cluster-data-plane-never-yields.md (the served cluster data plane never yields a usable pod).

Cause 1 of 1: the EKS Fargate pod log-router permission differential reaches no verdict — a pod admitted by an ACTIVE Fargate profile whose pod execution role has NO CloudWatch Logs write permission must deliver nothing to the aws-logging ConfigMap's log group, and granting that SAME role logs:CreateLogStream/logs:PutLogEvents must make a NEW pod's stdout arrive; neither half is observable.
Failing check ids for this cause: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery.

AWS: Smithy (eks) CreateFargateProfile — POST /clusters/{clusterName}/fargate-profiles -> 200 {fargateProfile}; required fargateProfileName, clusterName (httpLabel), podExecutionRoleArn; optional subnets, selectors, clientRequestToken, tags (@length 1..50); errors ClientException 400, InvalidParameterException 400, InvalidRequestException 400, ResourceLimitExceededException 400, UnsupportedAvailabilityZoneException 400, ServerException 500. DescribeFargateProfile — GET /clusters/{clusterName}/fargate-profiles/{fargateProfileName} -> 200 {fargateProfile}, with status reaching ACTIVE (CREATE_FAILED being the failure terminal). The log delivery is recorded behavior only (the EKS model describes no CloudWatch side effect): on a cluster with an ACTIVE Fargate profile selecting namespace 'default', an 'aws-observability' namespace labelled aws-observability=enabled and an 'aws-logging' ConfigMap whose output.conf configures the cloudwatch_logs output with log_group_name=<group> and log_stream_prefix=from-fluent-bit-, a Fargate pod reaches phase Running or Succeeded and the built-in log router ships its stdout into <group> — but only while the pod execution role is authorized for logs:CreateLogStream/logs:PutLogEvents; with that permission absent nothing is delivered for the whole hold, and attaching it (here an inline policy allowing logs:CreateLogGroup/CreateLogStream/DescribeLogStreams/PutLogEvents) makes a newly created pod's marker appear. 'from-fluent-bit-' and the ConfigMap/namespace names are the fixed identities; the cluster name, profile name, log group name, pod names and markers in any one run are per-run values, not requirements.

Emulator: no assertion of the check is reached; it ends on the replay ceiling (`Error: Check timed out after 60.0s`). Its first graded step is `assert phase1 in {Running, Succeeded}` after a 420 s pod-phase wait, itself preceded by VPC/NAT/subnet creation with waiters, role creation, CreateCluster + a 1500 s ACTIVE wait, CreateFargateProfile + a 600 s ACTIVE wait, CreateLogGroup, and the namespace/ConfigMap writes against the served cluster API. Hypothesis (not attributable from this replay): the serial CREATE waits exhaust the budget, and — as the four resolved issues above recorded for the same flow — the positive half would still not be satisfied with more time, because no Fargate pod stdout is ever delivered into the configured log group.

Why: a client cannot distinguish 'the pod execution role is not authorized to write logs' from 'Fargate pods never deliver logs at all'. An operator onboarding Fargate logging cannot verify it works, and the IAM negative control that proves the pod execution role's permissions are enforced is inexpressible, because an unauthorized role and a correctly granted one both present as an empty log group.

Fix: the eks Fargate profile admission and pod runtime behind the served cluster API, plus the log-router emission path it owns — a pod admitted by an ACTIVE Fargate profile must reach phase Running/Succeeded and, when the aws-logging ConfigMap configures a cloudwatch_logs output AND the pod execution role is authorized for logs:CreateLogStream/logs:PutLogEvents, must write its stdout into that log group in cloudwatchlogs state under the configured stream prefix, and write nothing when the role lacks those actions; and the CreateCluster/CreateFargateProfile status transitions this flow waits on must settle promptly enough for a polling client.

Traces: ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery ('Check timed out after 60.0s').

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 1156/1450 passed (79.7%), 229 mismatched, 65 errored, 0 skipped, bootstrap_signal false. Service heading '### ecr__eks__logs': 13/17 (76%), 4 failed; three of those are OWNED by 20261205T015630Z-ecr-eks-logs-2-net-new-root-causes--r3.md, and this issue is grounded in the fourth, which the report marks neither OWNED nor ALREADY FILED.

Failing check, verbatim from the report:
[mismatch] ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery — Error: Check timed out after 60.0s

Expected (AWS):
1. With a VPC carrying two NAT-routed private subnets, a cluster role trusting eks.amazonaws.com (AmazonEKSClusterPolicy) and a pod execution role trusting eks-fargate-pods.amazonaws.com with ONLY AmazonEKSFargatePodExecutionRolePolicy (no CloudWatch Logs actions), CreateCluster reaches status ACTIVE and CreateFargateProfile(selectors=[{namespace:'default'}]) reaches status ACTIVE.
2. The destination log group is pre-created with the caller's own credentials, so the only thing missing from the pod execution role is logs:CreateLogStream/logs:PutLogEvents.
3. Namespace 'aws-observability' (label aws-observability=enabled) and ConfigMap 'aws-logging' with output.conf naming [OUTPUT] Name cloudwatch_logs, Match kube.*, log_group_name <group>, log_stream_prefix from-fluent-bit-, auto_create_group true are accepted by the cluster API.
4. A pod in namespace 'default' echoing a marker reaches phase Running or Succeeded.
5. For a 600 s hold, FilterLogEvents(logGroupName=<group>, filterPattern='"<marker>"') returns no events — the role is unauthorized.
6. PutRolePolicy attaching logs:CreateLogGroup/CreateLogStream/DescribeLogStreams/PutLogEvents to that SAME role, then a NEW pod with a new marker: that marker DOES appear in <group> within 600 s, with nothing recreated.

Actual (emulator): none of steps 1-6 is graded. The check is cut off at the 60 s replay ceiling before its first assertion (the pod-phase check). No HTTP status, error code or error message diverges — the emulator refused nothing; what is missing is the Fargate pod runtime, the log-router emission and timely status settlement. Cluster names, profile names, log group names, pod names, subnet ids and markers in any single run are per-run values and are not requirements.

Smithy consulted (eks): CreateFargateProfile — POST /clusters/{clusterName}/fargate-profiles, 200 {fargateProfile}, required fargateProfileName/clusterName(httpLabel)/podExecutionRoleArn, optional subnets/selectors/clientRequestToken/tags(@length 1..50); errors ClientException 400, InvalidParameterException 400, InvalidRequestException 400, ResourceLimitExceededException 400, UnsupportedAvailabilityZoneException 400, ServerException 500. DescribeFargateProfile — GET /clusters/{clusterName}/fargate-profiles/{fargateProfileName}, 200 {fargateProfile}; errors add ResourceNotFoundException 404. The pod log delivery and the 'from-fluent-bit-' stream prefix are recorded behavior only.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay ecr__eks__logs.eks-fargate-logging-without-execution-role-permission-no-delivery; it reproduces as 'Check timed out after 60.0s'.
2. Create a VPC (10.62.0.0/16) with DNS support/hostnames, an IGW, one public subnet, two private subnets in distinct AZs, an EIP + NAT gateway in the public subnet, and route tables so the private subnets egress via NAT. Record each waiter's latency.
3. Create an EKS cluster role trusting eks.amazonaws.com with AmazonEKSClusterPolicy, and a pod execution role trusting eks-fargate-pods.amazonaws.com with ONLY AmazonEKSFargatePodExecutionRolePolicy.
4. eks CreateCluster(name, roleArn, resourcesVpcConfig={subnetIds:[private subnets]}) and poll DescribeCluster until status is ACTIVE; record the latency (AWS: ACTIVE).
5. eks CreateFargateProfile(clusterName, fargateProfileName, podExecutionRoleArn, subnets=[private subnets], selectors=[{namespace:'default'}]) and poll DescribeFargateProfile until status is ACTIVE; record the latency.
6. logs CreateLogGroup(<group>) with the caller's own credentials.
7. Against the cluster endpoint, create namespace 'aws-observability' (label aws-observability=enabled) and ConfigMap 'aws-logging' in it with output.conf = '[OUTPUT]\n Name cloudwatch_logs\n Match kube.*\n region <region>\n log_group_name <group>\n log_stream_prefix from-fluent-bit-\n auto_create_group true'.
8. Create a pod in namespace 'default' running `sh -c "echo <marker-denied>; sleep 900"` and poll its phase.
   -> AWS: Running or Succeeded.
   -> Emulator: record the phase actually reached.
9. Poll logs FilterLogEvents(logGroupName=<group>, filterPattern='"<marker-denied>"') for 600 s.
   -> AWS: nothing (the pod execution role is unauthorized).
   -> Emulator: also nothing, but the denied half is never graded inside the ceiling.
10. iam PutRolePolicy on the SAME pod execution role allowing logs:CreateLogGroup, logs:CreateLogStream, logs:DescribeLogStreams, logs:PutLogEvents on '*'. Create a NEW pod echoing <marker-fixed> and poll the same group for 600 s.
    -> AWS: <marker-fixed> arrives without recreating the cluster, profile or ConfigMap.
    -> Emulator: observe whether any event ever arrives.
11. Re-replay the check id in trace_ids with per-wait timing recorded, to confirm the fix and to settle which wait blocks.
