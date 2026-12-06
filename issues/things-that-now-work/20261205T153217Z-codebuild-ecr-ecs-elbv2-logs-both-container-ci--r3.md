Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image|_poll_until#2|Timeout|time.sleep(interval_s)
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served|_poll_until#2|Timeout|time.sleep(interval_s)
Issue-Commit: c0c69dd30b03e55b830ab4b332e3bf6decd0416c

# codebuild__ecr__ecs__elbv2__logs: both container CI/CD chain scenarios reach no observable step — the CodeBuild→ECR→ECS/ALB rollout produces no build outcome, no served ALB body and no deployment rolloutState

> _Note: this issue was identified against the code base at commit `c0c69dd30b03e55b830ab4b332e3bf6decd0416c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBuild

## Description
One net-new root cause, grounded in the two surviving failing checks of this service group (both of its checks fail; neither is marked ALREADY FILED or OWNED in this run).

Cause 1 of 1: the cross-service container CI/CD chain never advances to its first assertable observation, so neither the roll-forward scenario (an ALB body that tracks the newest CodeBuild image, deployed by digest, with the PRIMARY deployment reaching rolloutState COMPLETED) nor the circuit-breaker rejection scenario (a health-check-failing revision rolled back while the ALB keeps serving the previous build's bytes) is observable at all. Both checks are cut off by the harness budget with no step completed and no response captured ('Check timed out after 60.0s'): no terminal buildStatus, no pushed image digest, no RUNNING task, no target health, no ALB response and no deployment rolloutState is ever produced. Failing check ids: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image, codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served.

AWS: CodeBuild models the build state machine as StatusType {SUCCEEDED, FAILED, FAULT, TIMED_OUT, IN_PROGRESS, STOPPED} and the phase vocabulary as BuildPhaseType {SUBMITTED, QUEUED, PROVISIONING, DOWNLOAD_SOURCE, INSTALL, PRE_BUILD, BUILD, POST_BUILD, UPLOAD_ARTIFACTS, FINALIZING, COMPLETED} (Smithy: com.amazonaws.codebuild#StatusType, com.amazonaws.codebuild#BuildPhaseType). ECS models the rollout vocabulary as DeploymentRolloutState {COMPLETED, FAILED, IN_PROGRESS} and the circuit breaker as DeploymentCircuitBreaker{enable, rollback} (Smithy: com.amazonaws.ecs#DeploymentRolloutState, com.amazonaws.ecs#DeploymentCircuitBreaker — "Determines whether to configure Amazon ECS to roll back the service if a service deployment fails"). On AWS a StartBuild of a project whose buildspec succeeds returns buildStatus IN_PROGRESS and walks those phases until BatchGetBuilds reports SUCCEEDED; the image the buildspec docker-pushes is then addressable in ECR by a digest beginning 'sha256:' with non-zero imageSizeInBytes; an ECS Fargate service on a task definition pinning repoUri@digest reaches exactly one RUNNING task whose ENI address the ELBv2 target group reports 'healthy'; a GET through the HTTP listener answers 200 with the bytes the image bakes; a subsequent task-definition revision rolls forward with the PRIMARY deployment reaching rolloutState COMPLETED on that revision; and for a revision whose image fails the target group's health check on a service with deploymentCircuitBreaker enable+rollback, that deployment reaches rolloutState FAILED with a circuit-breaker rolloutStateReason, the service rolls back to the last COMPLETED revision, and the load balancer serves the previous revision's bytes throughout (AWS docs: ECS deployment circuit breaker). Recorded behavior only for the rest: the scenarios' own recordings are the only statement of the intermediate values.

Emulator: nothing in the chain is answered observably. For both checks the only captured result is the harness cutting the check off with no completed step — there is no status code, no error code and no mismatched field, because the flow produced none. Hypothesis (neither the model nor any captured response in this run states it): the chain's first blocker is the CodeBuild build-execution gap this corpus records elsewhere, where a build walks to (PROVISIONING, FAULT) and ends buildStatus FAULT instead of SUCCEEDED, so no image digest exists and nothing downstream can; secondary candidates, each independently recorded in this corpus for other service groupings, are an ECS task never being registered as an ELBv2 target (so target health never leaves 'initial'), and an ALB that never answers 200 at its published DNSName.

Note on existing issues: open issue 20261105T082918Z-codebuild-ecr-ecs-elbv2-logs-the-circuit-breaker.md describes this same chain and lists the circuit-breaker check among its trace ids, but it does not carry either check's replay key for this run (its recorded key is a teardown step, '_delete_net#2'), so this run's failures are not covered by it and the roll-forward check is not named by any open issue at all. Related open issues 20261110T220525Z-ecr-ecs-elbv2-the-ecs-container-health-alb.md and 20261108T200250Z-ecs-elbv2-logs-an-alb-fronted-awsvpc-fargate.md cover other service groupings and carry none of this group's keys.

Why: building a container image in CodeBuild, pushing it to ECR and rolling it out to an ECS service behind an ALB is the standard container CI/CD topology. A client depends on two properties here: a new build becomes the bytes the load balancer serves once its deployment reports COMPLETED, and a bad build must not take the service down because the circuit breaker fails that deployment and the old bytes keep being served. Against the emulator the client gets no chain at all: the build never reports a terminal successful outcome, no digest exists, no task becomes healthy, the ALB answers nothing, and no deployment ever reports a rolloutState — so code that polls for these documented steady states hangs instead of completing or failing, which is strictly worse than a wrong answer.

Fix: the CodeBuild build-execution state machine behind StartBuild/BatchGetBuilds (phase progression and terminal buildStatus) must drive a succeeding buildspec to SUCCEEDED so the chain's first observation exists; then each downstream steady state this flow waits on must settle rather than stay pending — the ECR image/manifest digest written by the build (DescribeImages/BatchGetImage state), the ECS service's task placement and its PRIMARY deployment rolloutState including the circuit-breaker FAILED/rollback path and its rolloutStateReason (the ECS service-deployment reconciler), and the ELBv2 target-group health plus the listener data path that must serve the running task's bytes.

Traces: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image (roll-forward by digest), codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served (circuit-breaker rejection).

## Evidence
Suite run (191/203 passed, 94.1%): service codebuild__ecr__ecs__elbv2__logs scored 0/2 (0%), 2 failed. Neither failure is marked ALREADY FILED or OWNED.

[mismatch] codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image
  Error: Check timed out after 60.0s
[mismatch] codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
  Error: Check timed out after 60.0s

Expected (AWS): StartBuild answers buildStatus 'IN_PROGRESS'; BatchGetBuilds polls to 'SUCCEEDED'; DescribeImages for the pushed tag returns a digest beginning 'sha256:' with non-zero size; a Fargate service on a task definition pinning repoUri@digest reaches exactly one RUNNING task whose private address lies in the check's VPC CIDR and is reported 'healthy' by the target group; a GET through the ALB answers HTTP 200 whose body equals the bytes the image bakes. A second build then rolls forward: the new task definition is the previous revision + 1, the ALB serves the new build's body, and the PRIMARY deployment reports rolloutState 'COMPLETED' on that revision with runningCount == desiredCount. In the rejection scenario the health-check-failing revision's deployment reports rolloutState 'FAILED' with a circuit-breaker rolloutStateReason, the service rolls back to the last COMPLETED revision, and every ALB sample taken throughout returns 200 with the previous build's body.

Actual (emulator): none of these assertions was reached in either check. No buildStatus, image digest, task, target-health entry, ALB response or rolloutState was captured — the harness cut both checks off at 60 s with no completed step. The requirement is the enum vocabulary and the transitions themselves (buildStatus IN_PROGRESS -> SUCCEEDED; target health 'initial' -> 'healthy'; rolloutState IN_PROGRESS -> COMPLETED, and -> FAILED with rollback under the circuit breaker); the project name, build ids, image tags, digests, task addresses and the load balancer's DNS name in any one run are values minted by that run and are not part of the requirement.

## Steps to Reproduce
1. Create an ECR repository and two CloudWatch log groups (one for the build, one for the ECS tasks).
2. Create a CodeBuild service role trusted by codebuild.amazonaws.com with ECR push/pull and logs permissions, and an execution role trusted by ecs-tasks.amazonaws.com with ECR pull permissions.
3. CreateProject with a buildspec that builds a tiny HTTP-serving image (baking a token, the build id and the tag into the body it serves at '/') and docker-pushes it to that repository under a tag.
4. StartBuild with environmentVariablesOverride carrying the token, the tag and the Dockerfile; the returned buildStatus must be 'IN_PROGRESS'.
5. Create a public VPC with subnets, an ALB security group open on tcp/80 to the caller, a task security group admitting tcp/80 only from the ALB group, a target group, an ALB and an HTTP listener forwarding to it; create an ECS cluster.
6. Poll BatchGetBuilds until the build leaves IN_PROGRESS and assert buildStatus == 'SUCCEEDED'; read the pushed tag's digest and size from ECR.
   -> AWS: SUCCEEDED, digest 'sha256:...', size > 0. Emulator: the chain reaches no observable outcome and the check is cut off at the harness budget with nothing captured.
7. RegisterTaskDefinition pinning repoUri@digest, CreateService (Fargate, awsvpc, deploymentCircuitBreaker enable+rollback) behind the target group, and poll for one RUNNING task, a 'healthy' target for that task's private address, and an HTTP 200 through the ALB whose body equals the baked body.
8. Roll forward: start a second build with a new tag, register it as the next revision of the same family, UpdateService onto it, and poll for the ALB to serve the second build's body and for the PRIMARY deployment to report rolloutState 'COMPLETED' on that revision with runningCount == desiredCount == 1.
9. Roll back: start a build whose image serves its payload off the health-check path, register it, UpdateService onto it, and poll for that deployment's rolloutState 'FAILED' with the circuit-breaker rolloutStateReason, for the service to return to the last COMPLETED revision, and for every ALB sample taken throughout to have returned 200 with the previous build's body.

## Resolution

Three things the chain needs were missing, and each is now implemented and pinned by tests:

1. **Amazon ECR published a repository at a name no client of this emulator resolves.**
   `Repository$repositoryUri` carried the registry's documented labels
   (`<account>.dkr.ecr.<region>.`) written over the loopback zone, which a stock resolver answers
   for `localhost` alone — so the value a container client splits off and DIALS resolved nowhere. A
   repository is now published at the `host:port` of the socket serving its registry, and which
   registry holds it is reported beside the address (`registryId`, the Region its ARN names) and
   read off the address itself for a reference written on one.
2. **A container of an image a build pushed could not run.** The create refused any image whose
   configuration declared a program, on the premise that a repository holds blobs rather than a
   filesystem. A container whose definition names no vector now runs the vector the image declares
   — the "default command from the Docker image" `ContainerOverride$command` names — exactly as it
   runs one the definition states; only an image declaring neither leaves nothing to exec.
3. **An image carried no filesystem.** `docker build` tarred the raw build context, and a container
   started with an empty layer, so the bytes a Dockerfile baked were nowhere. The layer a build
   composes is now the image's own filesystem — what its `COPY`/`ADD` instructions place and what
   its `RUN` commands wrote, over the base its `FROM` names — and a container starts with the files
   its image's layers carry, so a static server the image's own command starts serves the document
   the build baked and answers a path the image holds nothing at with its own refusal.

Pinned by `core/router/tests/all/cicd_chain_image_bytes_are_what_a_container_serves.rs` (four
Dockerfile shapes, end to end from `StartBuild` to a GET through the load balancer) and
`core/router/tests/all/zzz_chain_timing_probe.rs` (every steady state the chain's own polls wait on
settles: VPC, subnet, load balancer, build, running count, container health, target health, the
bytes the published address serves, the rollout and a deleted service's own end).

STILL FAILING, not reproducible from this report: both recorded checks continue to exhaust the 60 s
harness budget with no captured step, and nothing in the report or the replay says which of their
own polls does not settle. Driven end to end through the real operations the report lists — a
privileged CodeBuild build of a tiny HTTP-serving image, the push, the digest, a Fargate service on
a revision pinned to it behind an ALB with the circuit breaker on, and the teardown — every state
those steps wait on settles in about seven seconds, including the bytes the published address
answers over a real socket. What the checks' own images and polls are remains unknown here.
