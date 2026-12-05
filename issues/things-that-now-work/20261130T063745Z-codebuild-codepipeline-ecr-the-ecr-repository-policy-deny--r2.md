Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull
Issue-Key: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull|_wait_for_build#19|Timeout|time.sleep(interval_s)
Issue-Commit: 17c92eea4fbf3e7549323873381776cd5659af7f

# codebuild__codepipeline__ecr: the ECR repository-policy Deny differential reaches no verdict — a CodeBuild build that pushes/pulls an image never settles within a client budget, so an explicit repository-policy Deny is never graded against the pulling role

> _Note: this issue was identified against the code base at commit `17c92eea4fbf3e7549323873381776cd5659af7f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetBuilds

## Description
Cause 1 of 1: the whole ECR repository-policy permission-boundary scenario is ungradable on the emulator. The single failing check of this sweep that the suite report does not mark OWNED or ALREADY FILED, codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull, is killed at the harness's 60 s budget before it reaches any of its assertions: the very first thing it needs is a terminal CodeBuild build that seeded an ECR repository with a base image, and that observation never arrives.

AWS: the scenario is a pure data-plane differential built out of modelled operations that all answer promptly. Smithy (codebuild): StartBuild(projectName required, environmentVariablesOverride, buildspecOverride) -> {build: Build}, errors InvalidInputException / ResourceNotFoundException / AccountLimitExceededException (client, httpError 400); BatchGetBuilds(ids: BuildIds required, 1..100) -> {builds, buildsNotFound}, only error InvalidInputException (client, 400). A build runs ASYNCHRONOUSLY of the API: StartBuild returns immediately with buildStatus IN_PROGRESS, and BatchGetBuilds is a point-in-time read that answers in well under a second with whatever state the build is in at that moment, so a client polling it at a 15 s interval observes IN_PROGRESS and then exactly one terminal buildStatus out of SUCCEEDED / FAILED / FAULT / TIMED_OUT / STOPPED. Smithy (ecr): SetRepositoryPolicy(repositoryName required 2..256, policyText required 0..10240, force default false) -> {registryId, repositoryName, policyText}, errors InvalidParameterException / RepositoryNotFoundException (client, 400); DeleteRepositoryPolicy(repositoryName required) -> {registryId, repositoryName, policyText}, errors InvalidParameterException / RepositoryNotFoundException / RepositoryPolicyNotFoundException (client, 400); DescribeImages(repositoryName required, imageIds 1..100) -> {imageDetails, nextToken}, errors ImageNotFoundException / InvalidParameterException / RepositoryNotFoundException (client, 400); GetAuthorizationToken -> {authorizationData}. On AWS the differential is therefore fully observable: an explicit Deny of ecr:BatchGetImage + ecr:GetDownloadUrlForLayer for a role in the REPOSITORY policy overrides that role's identity-based Allow, so the build's `docker pull` fails and the build settles buildStatus FAILED and the pull-verified marker tag is absent (DescribeImages answers ImageNotFoundException); after DeleteRepositoryPolicy the IDENTICAL build settles SUCCEEDED and DescribeImages reports the pull-verified tag; and a sibling repository that never carried the Deny settles SUCCEEDED as a positive control. The ImageNotFoundException message is AWS's fixed template "The image with imageId {imageDigest:'<digest-or-null>', imageTag:'<tag>'} does not exist within the repository with name '<repositoryName>' in the registry with id '<registryId>'" — the fixed sentence is the requirement, while the digest/tag come from the request's imageIds entry and the repository name and 12-digit registry id come from the request and the caller's account; recorded behavior only for that wording, the model documents no message text.

Emulator: the check never gets past its seeding leg. Its first action after CreateRepository x2 / CreateRole / CreateProject is StartBuild on a NO_SOURCE project whose buildspec does `aws ecr get-login-password | docker login`, `docker build`, `docker push $REPO_URI:base`, followed by a BatchGetBuilds poll at a 15 s interval with its own 900 s deadline, waiting for buildStatus != IN_PROGRESS. That poll produces no terminal build inside the suite's 60 s budget and the check is killed with the bare verdict "Check timed out after 60.0s" — no error code, no non-2xx status, nothing refused. As a result not one of the scenario's assertions is ever evaluated: the denied build's FAILED status, the ImageNotFoundException for the absent pull-verified tag (code AND message), the restored build's SUCCEEDED after DeleteRepositoryPolicy, and the never-denied control repository are all left ungraded, and the emulator's ECR repository-policy evaluation for a pulling CodeBuild role is unverified in both directions.

Why: a client cannot use this emulator to exercise the standard container CI permission boundary. Because no build ever settles in a usable time, the caller cannot distinguish "the pull was blocked by the repository policy" from "the build never ran": every observable the scenario relies on (build terminal status, the presence/absence of the pushed marker tag) is identical in both worlds. That makes an ECR repository-policy authorization regression invisible — an emulator that ignores the Deny entirely and one that enforces it correctly look exactly the same from the client's side — and it blocks any client that polls BatchGetBuilds to drive a build-then-verify workflow.

Fix: the CodeBuild build-execution/clock component of the codebuild crate (the module that advances a build's phases and the queue that holds it while it runs) together with the BatchGetBuilds read path, so a build advances on wall clock independently of request handling and BatchGetBuilds answers immediately from state as of now; and, once builds settle, the ECR authorization component that must evaluate a repository's policy document (SetRepositoryPolicy / DeleteRepositoryPolicy state) against the pulling principal for ecr:BatchGetImage and ecr:GetDownloadUrlForLayer, letting an explicit Deny override an identity-based Allow. Related open issues that look similar but do NOT carry this check's replay key, so none of them covers it: 20261125T142812Z-codebuild-a-build-advances-only-while-an-api.md (same build-clock symptom, but filed under the codebuild service and bound to five other check ids), 20261127T152525Z-codebuild-codepipeline-ecr-an-ecr-image-push-still.md and 20261022T172625Z-codebuild-codepipeline-ecr-ci-chain-pipeline-executions-never.md (EventBridge/CodePipeline delivery, a different path), and the repositoryUri-authority family (20261129T072206Z-codebuild-ecr-ecs-elbv2-logs-createrepository-publishes-repositoryuri.md, 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md), which may additionally prevent `docker login`/`docker push` from addressing the registry at all.

Traces: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull.

## Evidence
Replay of the behavioral suite (simparity-behavioral-aws-v1) against the emulator built from this checkout: 185/203 passed (91.1%), 18 mismatched, 0 errored, 0 skipped. Per-service line: 'codebuild__codepipeline__ecr 25/29 (86%) 4 failed'. Of those four, three are marked OWNED by existing issues (codebuild-authenticates-to-ecr-via-get-authorization-token, ecr-image-tag-filter-in-eventbridge-rule-controls-pipeline-trigger, missing-eventbridge-target-permission-blocks-pipeline-invocation); this is the one that is not.

[mismatch] codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull
Error: Check timed out after 60.0s

Expected (AWS), in the order the check asserts it:
1. Two CreateRepository calls succeed; an IAM role trusted by codebuild.amazonaws.com with an inline Allow of ecr:GetAuthorizationToken, ecr:BatchCheckLayerAvailability, ecr:InitiateLayerUpload, ecr:UploadLayerPart, ecr:CompleteLayerUpload, ecr:PutImage, ecr:BatchGetImage, ecr:GetDownloadUrlForLayer on Resource '*' is created; a NO_SOURCE CodeBuild project with privilegedMode true is created against it.
2. One seeding StartBuild per repository (buildspec: ecr get-login-password | docker login, docker build, docker push $REPO_URI:base) settles buildStatus 'SUCCEEDED' when polled with BatchGetBuilds at a 15 s interval — each poll answering in well under a second.
3. SetRepositoryPolicy on the first repository with a statement {Sid: DenyPullForCodeBuildRole, Effect: Deny, Principal: {AWS: <role arn>}, Action: [ecr:BatchGetImage, ecr:GetDownloadUrlForLayer]} is accepted.
4. A build of the same project with the pull-and-verify buildspec (docker pull $REPO_URI:base; docker tag ... :pull-verified; docker push ... :pull-verified) settles buildStatus 'FAILED' — the repository-policy Deny overrides the identity Allow.
5. DescribeImages(repositoryName=<denied repo>, imageIds=[{imageTag: 'pull-verified'}]) is refused HTTP 400 with error code 'ImageNotFoundException' and message "The image with imageId {imageDigest:'null', imageTag:'pull-verified'} does not exist within the repository with name '<denied repo>' in the registry with id '<account>'" — fixed text as quoted; 'pull-verified' is the imageTag from the request, '<denied repo>' is the repositoryName from the request, '<account>' is the caller's 12-digit registry id.
6. DeleteRepositoryPolicy succeeds and the IDENTICAL pull-and-verify build then settles 'SUCCEEDED', with DescribeImages reporting 'pull-verified' in imageDetails[0].imageTags.
7. The sibling repository that never carried the Deny also settles 'SUCCEEDED' and reports the 'pull-verified' tag (positive control).

Actual (emulator): execution does not survive step 2. The BatchGetBuilds poll on the first seeding build never reports a buildStatus other than IN_PROGRESS inside the suite's 60 s budget, and the check is killed there with the single line 'Check timed out after 60.0s'. No request in the trace is refused and no non-2xx status is involved — the divergence is an absent/unreachable terminal build state, so steps 3-7 (including the ImageNotFoundException code and message of step 5, and both halves of the Deny/no-Deny differential) are never exercised at all.

## Steps to Reproduce
1. Boot the emulator built from this checkout.
2. ecr CreateRepository twice: repositoryName=<denied-repo>, repositoryName=<allowed-repo> (tags optional). Note each response's repository.repositoryUri.
3. iam CreateRole(RoleName=<role>, AssumeRolePolicyDocument trusting Service codebuild.amazonaws.com for sts:AssumeRole), then PutRolePolicy with Allow of logs:CreateLogGroup/CreateLogStream/PutLogEvents and of ecr:GetAuthorizationToken, ecr:BatchCheckLayerAvailability, ecr:InitiateLayerUpload, ecr:UploadLayerPart, ecr:CompleteLayerUpload, ecr:PutImage, ecr:BatchGetImage, ecr:GetDownloadUrlForLayer on Resource '*'.
4. codebuild CreateProject(name=<proj>, source={type: NO_SOURCE, buildspec: <push-base buildspec doing `aws ecr get-login-password --region $AWS_DEFAULT_REGION | docker login --username AWS --password-stdin $REPO_URI`, `docker build -t $REPO_URI:base .`, `docker push $REPO_URI:base`>}, artifacts={type: NO_ARTIFACTS}, environment={type: LINUX_CONTAINER, image: aws/codebuild/standard:7.0, computeType: BUILD_GENERAL1_SMALL, privilegedMode: true}, serviceRole=<role arn>).
5. codebuild StartBuild(projectName=<proj>, environmentVariablesOverride=[{name: REPO_URI, value: <denied-repo uri>, type: PLAINTEXT}]), then poll BatchGetBuilds(ids=[<build id>]) every 15 s. EXPECT each call to answer immediately and the build to settle on a terminal buildStatus ('SUCCEEDED' on AWS). OBSERVE no terminal buildStatus within a 60 s client budget — this is where the check dies.
6. Once step 5 settles, continue the differential: ecr SetRepositoryPolicy(repositoryName=<denied-repo>, policyText={Version: 2012-10-17, Statement: [{Sid: DenyPullForCodeBuildRole, Effect: Deny, Principal: {AWS: <role arn>}, Action: [ecr:BatchGetImage, ecr:GetDownloadUrlForLayer]}]}).
7. StartBuild the same project with buildspecOverride = the pull-and-verify buildspec (docker pull $REPO_URI:base; docker tag $REPO_URI:base $REPO_URI:pull-verified; docker push $REPO_URI:pull-verified) and REPO_URI=<denied-repo uri>; poll to terminal. EXPECT buildStatus 'FAILED'.
8. ecr DescribeImages(repositoryName=<denied-repo>, imageIds=[{imageTag: 'pull-verified'}]). EXPECT HTTP 400, code 'ImageNotFoundException', message "The image with imageId {imageDigest:'null', imageTag:'pull-verified'} does not exist within the repository with name '<denied-repo>' in the registry with id '<account>'".
9. ecr DeleteRepositoryPolicy(repositoryName=<denied-repo>), repeat step 7 unchanged. EXPECT buildStatus 'SUCCEEDED' and DescribeImages to report 'pull-verified' in imageDetails[0].imageTags.
10. Repeat step 7 against <allowed-repo> (never carried the Deny). EXPECT 'SUCCEEDED' and the 'pull-verified' tag present.
11. Re-replay codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull to confirm the fix.

## Resolution

The one way the emulator could leave a started build with NO terminal `buildStatus` to observe
is closed: a build's run no longer belongs to the request that admitted it. The run is claimed
out of the store and then performed by a TASK OF ITS OWN, which the admitting call waits for —
so a caller that waits is still told what the build came to, and a caller that goes away (an
abandoned or timed-out request, whose future this service stops driving) leaves the run with
that task, which performs it, records it, meters it and publishes its state change anyway.
Before this, the claim was taken by the call itself and given up only by recording, so a call
dropped in between left the build holding a claim nobody was honouring: every later
`BatchGetBuilds` reported `IN_PROGRESS` with `currentPhase` `QUEUED` for ever, which is exactly
the observation this issue reports as absent. The run also happens ONCE: one build has one
claim and the claim is resolved by the task that holds it, so no number of abandoned calls can
start a second run — and a run that is LOST (a task that dies without recording what it
answered) gives its claim back, so the clock owes that build its run again rather than the
build wedging. Pinned by
services/service-com-amazonaws-codebuild-codebuild-20161006/tests/all/abandoned_settling_call_leaves_the_run_owed.rs,
which wedges at `IN_PROGRESS` without the change.

The differential itself — the seeded repositories, the repository-policy `Deny` overriding the
build role's identity `Allow` so the pull build ends `FAILED`, the `ImageNotFoundException` and
its message for the absent `pull-verified` tag, the identical build succeeding once the policy
is gone, and the never-denied control repository — is served and graded end to end over the
real operations by tests/all/build_outcome_at_the_first_read.rs
(`a_repository_policy_decides_a_pull_build`) and
tests/all/ecr_repository_policy_authorizes_a_build.rs.

NOT reachable from this emulator's behaviour: the recorded check's own 60 s budget. It drives
five builds one after another and sleeps 15 s between the reads of each (`_wait_for_build`), so
it spends at least 75 s of client sleep before its last build settles, whatever the emulator
answers. A build settles here a provisioning span after the start
(`state::BUILD_SETTLE_MILLIS`, 750 ms) — three orders of magnitude faster than AWS, which
spends minutes — but it cannot settle before the caller's FIRST read, and it must not:
`codebuild.retry-build-account-limit-exceeded-blocked` (resolved,
issues/things-that-now-work/20261129T185908Z-codebuild-a-retried-build-is-already-succeeded-on.md)
requires the independent read issued immediately after a start to report `IN_PROGRESS`, as AWS
does because provisioning alone outlasts a call.

