Issue-Source: trace-sweep-divergence
Issue-Trace: ecs-create-service-rejects-daemon-scheduling-on-fargate
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ecs-create-service-rejects-daemon-scheduling-on-fargate
Issue-Shape-Id: com.amazonaws.ecs#AmazonEC2ContainerServiceV20141113
Issue-Key: ecs|DescribeServices|2xx->2xx|$.services[*].deploymentConfiguration.maximumPercent
Issue-Key: ecs|DescribeServices|2xx->2xx|$.services[*].deploymentConfiguration.minimumHealthyPercent
Issue-Related: 20261127T233730Z-ecs-createservice-skips-launch-type-parameter-validation-and.md
Issue-Commit: 0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb

# ECS DescribeServices reports DAEMON scheduling strategy and daemon deploymentConfiguration defaults for a REPLICA service

> _Note: this issue was identified against the code base at commit `0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeServices

## Description
One net-new cause in the ECS DescribeServices read path and in the Service record CreateService stores. Close this one cause before submitting.

Cause 1 of 1: DescribeServices reports a REPLICA service as schedulingStrategy 'DAEMON' and serves it the DAEMON deployment-configuration defaults instead of the REPLICA ones.

AWS: DescribeServices reports the service that actually exists, i.e. the one the successful CreateService created, and reports its scheduling strategy and the strategy-dependent deploymentConfiguration defaults consistently with it. For a service created with schedulingStrategy REPLICA (Smithy: SchedulingStrategy enum [REPLICA, DAEMON]; CreateServiceRequest.schedulingStrategy; DescribeServices -> Service.schedulingStrategy, Service.deploymentConfiguration -> DeploymentConfiguration), the rolling-update defaults are deploymentConfiguration.maximumPercent 200 and deploymentConfiguration.minimumHealthyPercent 100 — Smithy DeploymentConfiguration.maximumPercent doc: 'The default maximumPercent value for a service using the REPLICA service scheduler is 200%'; Smithy DeploymentConfiguration.minimumHealthyPercent doc: 'The default value for a replica service for minimumHealthyPercent is 100%. The default minimumHealthyPercent value for a service using the DAEMON service schedule is 0% for the CLI, the Amazon Web Services SDKs, and the APIs'. A CreateService that AWS refused (here schedulingStrategy=DAEMON with launchType=FARGATE) leaves no service behind, so nothing of the refused request can surface on a later read. Both numbers are modelled defaults, not per-run values.

Emulator: for the same fixture the read-back service carries $.services[0].schedulingStrategy 'DAEMON' with $.services[0].deploymentConfiguration.maximumPercent 100 and $.services[0].deploymentConfiguration.minimumHealthyPercent 0 — the DAEMON-scheduler defaults — because the emulator kept the service created by the request AWS refuses, and because it derives the deploymentConfiguration defaults from that stored DAEMON strategy rather than from the strategy the surviving create asked for. The same step also shows the stored service-revision and deployment identity belonging to the refused create rather than the caller's (the fixture's captured revision/deployment ids never bind); the generated id values themselves are per-run and are not the requirement here.

Why: a client that creates a REPLICA service and reads it back sees a different scheduler than it asked for and different rollout arithmetic. maximumPercent 100 instead of 200 means the client computes a batch size of zero new tasks for a rolling deployment, and minimumHealthyPercent 0 instead of 100 means it believes ECS may take the whole service down during a deploy. Config-diffing clients (CloudFormation drift detection, CDK re-apply, Terraform plan) also see permanent drift on schedulingStrategy and deploymentConfiguration against the definition they submitted.

Fix: the DescribeServices read path plus the Service state CreateService writes — persist the scheduling strategy of the create that actually succeeded, and derive the deploymentConfiguration defaults (maximumPercent, minimumHealthyPercent) from that strategy rather than carrying over a previously stored one. The upstream half of this (no service state should be written for a CreateService that is refused) belongs in the CreateService handler's validation ordering.

Note: open issue 20261127T233730Z-ecs-createservice-skips-launch-type-parameter-validation-and.md describes the CreateService launch-type validation gap this read-path divergence follows from and mentions the schedulingStrategy field; its replay keys do not carry the deploymentConfiguration.maximumPercent / minimumHealthyPercent keys of this cluster, so the replay does not report this step as owned and it is filed here. It can be closed together with that issue if the root cause turns out to be shared.

Traces: ecs-create-service-rejects-daemon-scheduling-on-fargate#task#6.

## Evidence
Fixture ecs-create-service-rejects-daemon-scheduling-on-fargate, step task#6, operation DescribeServices, HTTP 200 expected and HTTP 200 returned, so the divergence is entirely in the body:
- $.services[0].schedulingStrategy: expected 'REPLICA', got 'DAEMON'
- $.services[0].deploymentConfiguration.maximumPercent: expected 200, got 100
- $.services[0].deploymentConfiguration.minimumHealthyPercent: expected 100, got 0
- $.services[0].currentServiceRevisions[0]: expected the service-revision whose arn ends in the revision number minted for the caller's own successful create; got one ending in the emulator's counter value, i.e. the revision minted for the refused create (the concrete id is a per-run value)
- $.services[0].events[1].message: the fixed text '(service <serviceName>) (deployment <deploymentId>) deployment completed.' is correct; its variable parts are the service name from the request (matches) and the deployment id, which must be the one belonging to the caller's own create rather than the refused one (the concrete id is a per-run value)
Expected values are the modelled REPLICA defaults (Smithy DeploymentConfiguration.maximumPercent / .minimumHealthyPercent documentation), not recording-specific numbers.

## Steps to Reproduce
Replay the wire corpus (trace set simparity-wire-aws-v1) and re-run fixture ecs-create-service-rejects-daemon-scheduling-on-fargate:
1. task#4 — CreateService with schedulingStrategy=DAEMON and launchType=FARGATE. AWS refuses this with 400 InvalidParameterException and stores nothing.
2. task#5 — re-issue CreateService under the same cluster/serviceName with schedulingStrategy=REPLICA and valid parameters; expect 200.
3. task#6 — DescribeServices for that service and compare $.services[0].schedulingStrategy (must be 'REPLICA'), $.services[0].deploymentConfiguration.maximumPercent (must be 200) and $.services[0].deploymentConfiguration.minimumHealthyPercent (must be 100), plus that currentServiceRevisions[0].arn and events[].message name the revision/deployment ids returned by the create in step 2.
