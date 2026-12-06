Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull
Issue-Key: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull|_wait_for_build#19|Timeout|time.sleep(interval_s)
Issue-Commit: 4d97da6ee8f91223680f966b51ec923ea0fdfc83

# codebuild__codepipeline__ecr: the ECR repository-policy Deny vs IAM-Allow pull differential reaches no verdict — the check is killed at its 60 s cap before any build settles

> _Note: this issue was identified against the code base at commit `4d97da6ee8f91223680f966b51ec923ea0fdfc83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBuild

## Description
Cause 1 of 1: a CodeBuild → ECR push/pull chain never settles, so the ECR repository-policy enforcement differential it carries can never be observed.

AWS: StartBuild creates a build that CodeBuild drives to a terminal state; BatchGetBuilds then reports Build.buildStatus from com.amazonaws.codebuild#StatusType (Smithy: StatusType values SUCCEEDED | FAILED | FAULT | TIMED_OUT | IN_PROGRESS | STOPPED; Build.buildComplete is true once the build is complete). A build that executes the recorded buildspec logs into ECR (GetAuthorizationToken), pushes a tag, and later pulls it. On the pull side, an explicit Deny in the repository policy stored by ecr:SetRepositoryPolicy for the build's service-role principal on ecr:BatchGetImage / ecr:GetDownloadUrlForLayer blocks that pull even though the role's identity policy Allows the same actions (an explicit Deny always wins over an Allow), so the pull build ends non-SUCCEEDED and the `pull-verified` tag never appears in the denied repository; removing the Deny makes the identical pull succeed and the tag appear. The paired repository with no Deny is the positive control and must succeed throughout.

Emulator: the check produces no verdict at all. The only output recorded for the replay is `Error: Check timed out after 60.0s` — the whole per-check budget is consumed before the first assertion (`seed push failed` on the two seed builds) is ever evaluated. No step of the scenario completes: the chain does not progress from StartBuild to a terminal BatchGetBuilds status within the budget, so neither the denied-pull refusal nor the allow-after-policy-removal recovery is exercised. Related but NOT covering this check: 20261022T172625Z-codebuild-codepipeline-ecr-ci-chain-pipeline-executions-never.md (builds FAULT at PROVISIONING in the CI-chain scenario) and 20261129T072206Z-codebuild-ecr-ecs-elbv2-logs-createrepository-publishes-repositoryuri.md (repositoryUri published on an unserved authority, which would also stop a docker login/push inside a build). Hypothesis: the build either never leaves IN_PROGRESS or its ECR steps block on an unreachable registry authority, so every poll of BatchGetBuilds keeps returning a non-terminal build until the budget ends.

Why: a client that gates on build completion (BatchGetBuilds polled until buildStatus != IN_PROGRESS) hangs forever instead of getting SUCCEEDED/FAILED, and a client that relies on an ECR repository policy as a pull boundary gets no signal at all — it can neither confirm that an explicit Deny blocks a pull it has IAM permission for, nor that removing the Deny restores the pull. A permission boundary that cannot be observed reads to CI tooling as absent.

Fix: the CodeBuild build-execution path (StartBuild → build phase progression → terminal buildStatus/buildComplete in BatchGetBuilds) and the ECR authorization path it drives (GetAuthorizationToken plus the repository-policy evaluation applied to BatchGetImage / GetDownloadUrlForLayer, where an explicit Deny must override an identity-policy Allow).

Traces: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull (mismatch, 'Check timed out after 60.0s').

## Evidence
Expected: both seed builds reach buildStatus SUCCEEDED; after SetRepositoryPolicy stores the explicit Deny for the build role, the pull build against the denied repository ends non-SUCCEEDED and the `pull-verified` tag is absent from that repository, while the identical pull against the un-denied repository SUCCEEDS and its `pull-verified` tag exists; after the Deny is deleted, the denied repository's pull SUCCEEDS too.

Actual: no assertion is ever reached. The replay reports only `Error: Check timed out after 60.0s` for codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull — the scenario consumes the entire per-check budget without a single build settling into a terminal state, so the Deny-vs-Allow differential is unobservable.

## Steps to Reproduce
1. ecr.create_repository twice (a 'denied' and an 'allowed' repository).
2. iam.create_role + put_role_policy granting the role ecr:GetAuthorizationToken, BatchCheckLayerAvailability, InitiateLayerUpload, UploadLayerPart, CompleteLayerUpload, PutImage, BatchGetImage, GetDownloadUrlForLayer on Resource '*'.
3. codebuild.create_project with source type NO_SOURCE, privilegedMode true, and a buildspec that docker-logins to $REPO_URI via `aws ecr get-login-password`, builds a tiny image and pushes :base.
4. start_build once per repository with environmentVariablesOverride REPO_URI, then poll batch_get_builds until buildStatus != IN_PROGRESS — observe it never becomes terminal within the budget.
5. Intended continuation: ecr.set_repository_policy on the denied repository with {Effect: Deny, Principal: {AWS: <role arn>}, Action: [ecr:BatchGetImage, ecr:GetDownloadUrlForLayer]}, start the pull-and-verify build against each repository, and compare outcomes; then delete_repository_policy and re-run the denied pull.

## Resolution

The behaviour this reports as unreachable is served, and it is now pinned END TO END on the
emulator as the binary assembles it (`aws_emulator_router::build_router`) by
core/router/tests/all/codebuild_ecr_repository_policy_deny_blocks_a_builds_pull.rs: every
build the suite starts reaches a terminal `buildStatus` within a provisioning span of the
start, the seeded `base` image is in the registry afterwards, a repository policy's explicit
`Deny` of `ecr:BatchGetImage`/`ecr:GetDownloadUrlForLayer` for the build role overrides that
role's identity-policy `Allow` so the pull build ends non-`SUCCEEDED` and the `pull-verified`
tag is refused `ImageNotFoundException` with the sentence AWS words for that class, an
explicit `Allow` and no policy at all both let the identical pull succeed and leave the tag,
and deleting the `Deny` restores it. The whole suite — four repositories, eight builds, both
directions of the differential — runs in about 7 s.

NOT reachable from this emulator's behaviour: the recorded check's own 60 s budget. It drives
five builds one after another and sleeps 15 s between the reads of each (`_wait_for_build`),
so it spends about 75 s of CLIENT sleep whatever the emulator answers. A build settles here a
provisioning span after the start (`state::BUILD_SETTLE_MILLIS`, 750 ms), which is three
orders of magnitude faster than AWS, but it cannot settle before the caller's FIRST read and
it must not: `codebuild.retry-build-account-limit-exceeded-blocked` (resolved,
issues/things-that-now-work/20261129T185908Z-codebuild-a-retried-build-is-already-succeeded-on.md)
and the crate's own suite tests/all/minted_build_is_in_flight.rs both require the independent
read issued immediately after a start to report `IN_PROGRESS`, as AWS does because
provisioning alone outlasts a call. Removing one of the client's five sleeps is therefore not
something any emulator-side change can do.
