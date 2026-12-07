Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served|_poll_until#2|Timeout|last = probe()
Issue-Commit: cf49605ab458de749af9a6c5eb0ab3f61cffef70

# codebuild__ecr__ecs__elbv2__logs: the unhealthy-build rollback scenario still reaches no verdict — no build status, image digest or served ALB body is observable within the check budget

> _Note: this issue was identified against the code base at commit `cf49605ab458de749af9a6c5eb0ab3f61cffef70`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBuild

## Description
One net-new root cause, grounded in the one surviving failing check of the `codebuild__ecr__ecs__elbv2__logs` suite that no open issue carries the replay key for.

NOTE: open issue 20261206T232043Z-codebuild-ecr-ecs-elbv2-logs-both-ci-cd.md lists this check name in its Issue-Trace-Ids and keys it on a timeout inside the check's `_poll_until#2` frame (`Timeout|time.sleep(interval_s)`); the check no longer fails with that key — it is now killed at the harness's per-check budget with no frame at all, so that issue does not cover today's failure. Open issues 20261105T082918Z-codebuild-ecr-ecs-elbv2-logs-the-circuit-breaker.md (the same circuit-breaker scenario), 20261206T172155Z-codebuild-ecr-ecs-elbv2-logs-the-ci-cd.md (unserved `.elb.localhost` DNSName) and 20261206T014832Z-codebuild-ecr-ecs-elbv2-logs-createrepository-publishes-repositoryuri-on-an-unserved-registryid-dkr.md (unserved `repositoryUri`) describe neighbouring symptoms of the same chain and do not carry this key either.

Cause 1 of 1: the CodeBuild → ECR → ECS → ELBv2 chain never settles any of its links, so the ECS deployment-circuit-breaker safety property — a build whose image fails the ALB health check is rolled back while the ALB keeps serving the previous build's bytes — cannot be observed at all.

AWS: Smithy CodeBuild `StartBuild` returns a `Build` whose status settles to one of `StatusType` = SUCCEEDED | FAILED | FAULT | TIMED_OUT | IN_PROGRESS | STOPPED; a build that ran its buildspec reports `buildStatus=SUCCEEDED` through `BatchGetBuilds`. The image that build pushed is then readable through ECR `DescribeImages` with an `imageDigest` of the form `sha256:<64 hex>` and `imageSizeInBytes > 0`. An ECS service updated to a task definition pinned to that digest reaches a steady state and its task becomes a healthy ELBv2 target, so a GET on the load balancer's `DNSName` (Smithy: "The public DNS name of the load balancer") returns the bytes baked into that image. Per the recorded behavior and AWS's documented deployment circuit breaker, a rollout whose new tasks never pass the health check does NOT reach a COMPLETED deployment — it is rolled back, the previous task definition stays the primary revision, and the ALB continues to answer 200 with the previous build's body; a repaired build then rolls forward and the body changes. The requirements here are the settled terminal `buildStatus`, the digest/size shape, the HTTP 200 and which build's body is served; the marker token, build ids, generated repository/cluster/service names and the digest hex are values from the request and the emulator's state.

Emulator: the check ends with `Error: Check timed out after 60.0s` and no assertion is reached. No link of the chain produces an observable result inside the budget: no terminal `buildStatus` from BatchGetBuilds, no `imageDigest`/`imageSizeInBytes` from DescribeImages for the pushed tag, no HTTP response on the published `DNSName`, and therefore no rollback-or-roll-forward verdict. Hypothesis: a build stays non-terminal (or FAULTs without pushing), so no image is ever registered for the tag, no task can be pinned to a digest, and no target is ever registered behind the listener — every downstream poll loop then runs to the end of the budget.

Why: a client cannot exercise a container CI/CD pipeline against the emulator, and specifically cannot verify the negative control that matters most — that a bad build does NOT take over live traffic. A caller waiting on the build, the image or the deployed body never settles, and a pipeline that relies on the circuit breaker to protect the serving revision gets no signal that the protection exists.

Fix: the chain's settlement path — CodeBuild's build lifecycle (StartBuild/BatchGetBuilds must settle a build to a terminal `buildStatus`), the ECR image state a succeeded build must leave behind for DescribeImages, and the ECS deployment/circuit-breaker state plus ELBv2 target registration and health that decide which revision the load balancer serves.

Traces: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served.

## Evidence
Expected (cause 1): BatchGetBuilds reports `buildStatus=SUCCEEDED` for the first (good) build; DescribeImages reports its tag with `imageDigest` matching `sha256:<64 hex>` and `imageSizeInBytes > 0`; a GET on the ALB's `DNSName` returns HTTP 200 with the good build's body (the check's marker token plus the build id and version); after a second build whose image fails the target-group health check is rolled out, the deployment for that revision does not reach COMPLETED, the previous revision stays primary, and the ALB keeps answering with the previous build's body; a repaired build then rolls forward and the served body changes.

Actual: `Error: Check timed out after 60.0s`. No build status, no image digest, no HTTP body and no rollback verdict is ever produced, so no assertion in the check is reached. (Generated repository/build/cluster/service names, the digest hex and the loopback port are per-run values; the requirement is that each link settles to an observable result and that the unhealthy rollout does not displace the serving revision.)

## Steps to Reproduce
1. CreateRepository (ECR), CreateLogGroup (Logs) for build and task logs, create the CodeBuild service role, CreateProject, then StartBuild for a project that builds and pushes an image tagged `good1`.
2. Poll BatchGetBuilds for that build id: observe it never reaches a terminal `buildStatus` within the check budget.
3. Call DescribeImages for tag `good1`: no `sha256:` digest with a non-zero `imageSizeInBytes` is available.
4. Create the VPC/subnets/security groups, CreateTargetGroup, CreateLoadBalancer, CreateListener; RegisterTaskDefinition pinned to the image digest and CreateService (Fargate) behind the target group.
5. GET the load balancer's published `DNSName`: no body is ever served.
6. Start a second build whose image fails the health check and update the service to it: no rolled-back/COMPLETED deployment verdict is produced and the previously served body cannot be confirmed — the check is killed at its 60 s budget.
