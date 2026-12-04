Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-ecsdep-traj-redeploy-same-revision-vs-force-new-deployment
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-ecsdep-traj-redeploy-same-revision-vs-force-new-deployment ecs-service-awsvpc-subnet-count-limit
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|ListServiceDeployments|2xx->2xx|$.serviceDeployments[*]
Issue-Key: ecs|CreateService|4xx->4xx|$.message
Issue-Commit: 16c1d8ca2c6c9c3c20e44e363e974224bd9dd432

# ecs: 2 net-new service-call divergences — a no-change UpdateService records an extra service deployment, and CreateService's subnet refusal names the wrong subnet

> _Note: this issue was identified against the code base at commit `16c1d8ca2c6c9c3c20e44e363e974224bd9dd432`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListServiceDeployments

## Description
Two net-new ECS wire divergences, both on service-mutating calls, bundled under one service. They are independent causes and BOTH must be closed.

Cause 1 of 2 — UpdateService that re-specifies the SAME task-definition revision without forceNewDeployment still creates a second service deployment (ListServiceDeployments, fixture ecs-ecsdep-traj-redeploy-same-revision-vs-force-new-deployment, step task#10).
AWS: Smithy: UpdateService.forceNewDeployment (member doc) — "Determines whether to force a new deployment of the service. By default, deployments aren't forced. You can use this option to start a new deployment with no service definition changes." The member is `@default(false)`. So an UpdateService whose request does not change the service definition (same taskDefinition revision, same desiredCount/network config) and leaves forceNewDeployment at its default does NOT start a new deployment: the service keeps its existing service revision and its existing service deployment, and ListServiceDeployments (Smithy: output serviceDeployments -> ServiceDeploymentsBrief) continues to report exactly the deployments that were actually started. A new ServiceDeploymentBrief appears only when the target service revision changes or forceNewDeployment is true.
Emulator: ListServiceDeployments for the service returns one serviceDeployments entry MORE than the recording. The extra brief is a fully-formed, already-finished deployment (status SUCCESSFUL, statusReason "ECS deployment <deploymentId> completed.", startedAt/createdAt/finishedAt populated) whose targetServiceRevisionArn is the SAME service revision (revision suffix 0000000000000000001) as the deployment already listed — i.e. the emulator minted a second service-deployment record for an update that changed nothing and did not ask for a forced deployment. Replay detail: `$.serviceDeployments[1]: extra (expected None, got {... 'status': 'SUCCESSFUL', 'targetServiceRevisionArn': '...service-revision/.../0000000000000000001' ...})`.
Why: a client that counts or walks service deployments to decide whether a rollout happened (the standard "did my update roll the service?" check, and the ListServiceDeployments -> DescribeServiceDeployment drill-down) sees a rollout that AWS never performed. Idempotent reconciliation loops that call UpdateService on every pass accumulate one phantom deployment per pass, so deployment history, "latest deployment" selection and any force-vs-no-force differential all give the wrong answer. It also makes forceNewDeployment indistinguishable from the default.
Fix: the UpdateService handler's deployment decision and the service-deployment state it writes — a service deployment (and a new service revision) must be created only when the resolved service definition differs from the current service revision or forceNewDeployment is true; otherwise the existing deployment record must be left untouched. ListServiceDeployments then needs no change.
Traces: ecs-ecsdep-traj-redeploy-same-revision-vs-force-new-deployment#task#10 (ListServiceDeployments, expected 200 / actual 200, one extra brief).

Cause 2 of 2 — CreateService's awsvpc subnet-lookup refusal names the first subnet in the request instead of the first subnet that does not exist (CreateService, fixture ecs-service-awsvpc-subnet-count-limit, step task#4).
AWS: recorded behavior only (the Smithy model types networkConfiguration.awsvpcConfiguration.subnets as a string list and models the refusal as InvalidParameterException httpError 400, but does not specify the message). The recording shows status 400 with __type InvalidParameterException and message "Error retrieving subnet information for [<all subnet ids from the request, in request order, comma-space separated>]: The subnet ID '<id>' does not exist (ErrorCode: InvalidSubnetID.NotFound)". Fixed text: "Error retrieving subnet information for [", "]: The subnet ID '", "' does not exist (ErrorCode: InvalidSubnetID.NotFound)". Variable parts taken from the request and from state: the bracketed list is every subnet id the request passed, and the quoted single id is the subnet the lookup actually failed on — the FIRST id in the request that does not exist in the emulator's subnet state. In the recording the first eight subnets exist and the quoted id is the ninth (the first missing one), not the first element of the list.
Emulator: same status 400 and same __type InvalidParameterException, same bracketed list, but the quoted id is the request's FIRST subnet — a subnet that does exist. Replay detail: `$.message: value_mismatch (expected "... The subnet ID 'subnet-...009' does not exist ...", got "... The subnet ID 'subnet-...001' does not exist ...")`. Hypothesis: the message template is interpolated with subnets[0] rather than with the id whose lookup failed, so the emulator reports a nonexistent-subnet error against an existing subnet.
Why: the quoted id is the only actionable part of the refusal — it tells the caller which subnet to fix. A client (or a human reading a CreateService/CloudFormation failure) is pointed at a healthy subnet while the broken one is never named, so the error is unactionable and, worse, actively misleading: validating the named subnet shows it exists and the refusal looks spurious.
Fix: the CreateService awsvpc network-configuration validation that resolves the subnet list — the error must carry the id of the subnet whose resolution failed (the first unresolvable id in request order), not subnets[0]. The bracketed request-order list and the error code/__type are already correct.
Traces: ecs-service-awsvpc-subnet-count-limit#task#4 (CreateService, expected 400 / actual 400, message only).

Neither cause is covered by an open issue. The closest open ECS issues are 20261118T095322Z-ec2-ecs-elasticache-ecs-createservice-subnets-spanning-two-vpcs-are-refused.md (a DIFFERENT CreateService subnet refusal: subnets spanning two VPCs, wrong sentence entirely) and 20261129T011524Z-ecs-2-net-new-causes-stoptask-reports-a.md / 20261202T130928Z-ecs-3-net-new-causes-the-circuit-breaker.md (deployment transitions that never settle, not a spurious deployment record); the replay report attributes neither of these two steps to any open issue.

## Evidence
Replay of trace set simparity-wire-aws-v1 (149 fixtures, 1661 steps, 1586 passed, score 95.5%, emulator_up=true, bootstrap_signal=false) reported 31 divergence clusters; 29 are already owned by open issues and these 2 are net-new (no stub_path, empty owned_by).

Cause 1 — fixture ecs-ecsdep-traj-redeploy-same-revision-vs-force-new-deployment, step task#10, operation ListServiceDeployments, verdict mismatch, expected_status 200, actual_status 200:
  $.serviceDeployments[1]: extra (expected None, got {'serviceDeploymentArn': 'arn:aws:ecs:...:service-deployment/<cluster>/<service>/EC9Rzo1nbzoO2YPvehasL', 'serviceArn': ..., 'clusterArn': ..., 'startedAt': ..., 'createdAt': ..., 'finishedAt': ..., 'targetServiceRevisionArn': 'arn:aws:ecs:...:service-revision/<cluster>/<service>/0000000000000000001', 'status': 'SUCCESSFUL', 'statusReason': 'ECS deployment ecs-svc/0000000000000000001 completed.'})
Expected: exactly one serviceDeployments entry. Actual: two, the second targeting the same service revision as the first.

Cause 2 — fixture ecs-service-awsvpc-subnet-count-limit, step task#4, operation CreateService, verdict mismatch, expected_status 400, actual_status 400:
  $.message: value_mismatch
  expected: "Error retrieving subnet information for [subnet-...001, ..., subnet-...010]: The subnet ID 'subnet-00000000000000009' does not exist (ErrorCode: InvalidSubnetID.NotFound)"
  actual:   "Error retrieving subnet information for [subnet-...001, ..., subnet-...010]: The subnet ID 'subnet-00000000000000001' does not exist (ErrorCode: InvalidSubnetID.NotFound)"
Status (400) and __type (InvalidParameterException) match; only the quoted subnet id diverges — the emulator names the request's first subnet, AWS names the first subnet that does not exist.

Model grounding: Smithy UpdateService.forceNewDeployment is @default(false) and documented as "By default, deployments aren't forced. You can use this option to start a new deployment with no service definition changes."; ListServiceDeployments output serviceDeployments -> ServiceDeploymentsBrief; CreateService models InvalidParameterException at httpError 400.

## Steps to Reproduce
Cause 1 (ecs-ecsdep-traj-redeploy-same-revision-vs-force-new-deployment#task#10):
1. CreateCluster, RegisterTaskDefinition (revision 1), CreateService on that revision; let the initial deployment settle.
2. Call UpdateService naming the SAME taskDefinition revision, with no other service-definition change and WITHOUT forceNewDeployment (leave it at its default false).
3. Call ListServiceDeployments for that service.
4. AWS returns one serviceDeployments brief (the original deployment); the emulator returns two, the extra one SUCCESSFUL and targeting the same service revision.

Cause 2 (ecs-service-awsvpc-subnet-count-limit#task#4):
1. Create a cluster and a VPC with a few real subnets, and register a task definition with networkMode awsvpc.
2. Call CreateService with awsvpcConfiguration.subnets listing those existing subnet ids first and then several subnet ids that do not exist.
3. The call is refused 400 InvalidParameterException with "Error retrieving subnet information for [<all requested ids>]: The subnet ID '<id>' does not exist (ErrorCode: InvalidSubnetID.NotFound)".
4. AWS quotes the first id in the list that does not exist; the emulator quotes the first id in the list (an existing subnet).

Replay the whole corpus to confirm both steps pass afterwards.
