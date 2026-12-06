Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull
Issue-Key: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull|_wait_for_build#19|Timeout|time.sleep(interval_s)
Issue-Commit: ce4e647af9d024a580139dbf910245ec861daa74

# codebuild__codepipeline__ecr: the ECR repository-policy Deny differential reaches no verdict — the CodeBuild docker push/pull builds against repositoryUri never settle, so the check is cut off at its 60 s cap

> _Note: this issue was identified against the code base at commit `ce4e647af9d024a580139dbf910245ec861daa74`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SetRepositoryPolicy

## Description
Cause 1 of 1: an ECR repository policy that explicitly Denies a CodeBuild service role's pull actions is never observably enforced, because the scenario that exercises it never produces any observable step — the whole walk (seed push build -> SetRepositoryPolicy(Deny) -> pull build -> DescribeImages -> DeleteRepositoryPolicy -> pull build again -> control build) burns the check's entire 60 s budget and is killed with no assertion ever reached. Failing check id: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull.

AWS: on AWS this walk settles end to end. CodeBuild StartBuild on a NO_SOURCE project with a buildspec that runs `aws ecr get-login-password | docker login $REPO_URI`, `docker build`, `docker push $REPO_URI:base` reaches a terminal BatchGetBuilds buildStatus (SUCCEEDED or FAILED) — never an indefinite IN_PROGRESS. ECR SetRepositoryPolicy (Smithy: SetRepositoryPolicy, required repositoryName + policyText, errors InvalidParameterException / RepositoryNotFoundException / ServerException, all 400/500) attaches a resource policy whose explicit Deny of ecr:BatchGetImage and ecr:GetDownloadUrlForLayer for that role's principal overrides the role's identity-based Allow, so the pull leg of the build fails and the build ends FAILED; the pull-verified marker tag is therefore never pushed and ECR DescribeImages for imageTag 'pull-verified' answers its modeled ImageNotFoundException (Smithy: DescribeImages errors ImageNotFoundException, client, HTTP 400) with AWS's wording — fixed text "The image with imageId {imageDigest:'<digest>', imageTag:'<tag>'} does not exist within the repository with name '<repositoryName>' in the registry with id '<registryId>'", where the digest/tag come from the request's imageIds entry (digest 'null' when only a tag was given), the repository name from the request and the registry id from the caller's account — none of those values are fixed text. After DeleteRepositoryPolicy the identical pull-and-verify build succeeds and DescribeImages lists the 'pull-verified' tag.

Emulator: no part of that sequence is observable. The check is killed by the harness at its 60 s cap ("Check timed out after 60.0s") before any of its assertions execute, so neither the negative leg (Deny blocks the pull, build FAILED, marker tag absent with ImageNotFoundException) nor the restore leg (policy deleted, identical build SUCCEEDED, marker tag present) nor the positive control on the never-denied repository ever produces a result. The builds that must carry the docker login/pull/push against the repository's published repositoryUri never reach a terminal state inside the budget, so the resource-policy-vs-identity-policy precedence this check grades is simply never graded.

Why: a client cannot use the emulator to validate ECR resource-policy enforcement at all. Code that relies on an explicit repository-policy Deny to keep a role from pulling an image gets no signal that the Deny is in effect, and the CI pattern of "build, push to ECR, pull back in a later build" never terminates — a pipeline or test harness polling BatchGetBuilds hangs instead of seeing SUCCEEDED/FAILED.

Hypothesis: the builds cannot reach the registry authority the emulator publishes in repositoryUri, so the docker legs stall rather than fail. Open issue 20261206T014832Z-codebuild-ecr-ecs-elbv2-logs-createrepository-publishes-repositoryuri-on-an-unserved-registryid-dkr.md reports CreateRepository publishing repositoryUri on an unserved <registryId>.dkr.ecr.<region>.localhost:<port> authority, and 20261127T152525Z-codebuild-codepipeline-ecr-an-ecr-image-push-still.md reports ECR pushes not driving pipeline triggers; neither carries this check's replay key, so this check is not covered by either and is filed here.

Fix: the CodeBuild build-execution path that runs a project's buildspec against ECR (the registry authority it hands the build, and the build's terminal-state transition in BatchGetBuilds), plus the ECR repository-policy authorization check consulted by the pull data-plane operations (BatchGetImage / GetDownloadUrlForLayer) so an explicit Deny for the build's service-role principal refuses the pull, and the DescribeImages ImageNotFoundException serializer's message template.

Traces: codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull (mismatch, "Check timed out after 60.0s").

## Evidence
Suite report, service heading ### codebuild__codepipeline__ecr (25/29 passed, 4 failed):

#### [mismatch] codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull
Error: Check timed out after 60.0s

Expected (AWS): the seed push builds end SUCCEEDED; after SetRepositoryPolicy with Effect=Deny / Principal={AWS: <role arn>} / Action=[ecr:BatchGetImage, ecr:GetDownloadUrlForLayer], the pull-and-verify build ends FAILED and DescribeImages(repositoryName=<denied repo>, imageIds=[{imageTag:'pull-verified'}]) is refused HTTP 400 ImageNotFoundException with message "The image with imageId {imageDigest:'null', imageTag:'pull-verified'} does not exist within the repository with name '<denied repo>' in the registry with id '<account>'"; after DeleteRepositoryPolicy the identical build ends SUCCEEDED and DescribeImages lists 'pull-verified' in imageDetails[0].imageTags; the control repository's build also ends SUCCEEDED with the tag present.

Actual (emulator): no assertion is reached. The check consumes its full 60 s budget and is terminated, so every status, error code and message above is unobserved — the builds driving the docker login/pull/push against the repository's repositoryUri do not settle to a terminal buildStatus within the budget.

## Steps to Reproduce
1. Clone the repo and boot the emulator; run the behavioral suite.
2. Replay check codebuild__codepipeline__ecr.ecr-repository-policy-denies-codebuild-role-blocks-pull. Equivalently, by hand:
   a. ecr.create_repository twice (a 'denied' and an 'allowed' repository); note each repository.repositoryUri.
   b. iam.create_role with a codebuild.amazonaws.com trust policy and an inline Allow of ecr:GetAuthorizationToken, ecr:BatchCheckLayerAvailability, ecr:InitiateLayerUpload, ecr:UploadLayerPart, ecr:CompleteLayerUpload, ecr:PutImage, ecr:BatchGetImage, ecr:GetDownloadUrlForLayer on Resource '*'.
   c. codebuild.create_project with source {type: NO_SOURCE, buildspec: <docker login/build/push $REPO_URI:base>}, artifacts NO_ARTIFACTS, environment LINUX_CONTAINER aws/codebuild/standard:7.0 BUILD_GENERAL1_SMALL privilegedMode=true, serviceRole=<role arn>.
   d. codebuild.start_build with environmentVariablesOverride REPO_URI=<repositoryUri> for each repository and poll codebuild.batch_get_builds until buildStatus != IN_PROGRESS. Observe that the build does not settle (the check's 60 s budget expires here).
   e. ecr.set_repository_policy(repositoryName=<denied repo>, policyText=<explicit Deny of ecr:BatchGetImage and ecr:GetDownloadUrlForLayer for the role ARN>), then start_build with a pull-and-verify buildspecOverride and poll: AWS ends FAILED and ecr.describe_images(imageIds=[{imageTag:'pull-verified'}]) is refused ImageNotFoundException.
   f. ecr.delete_repository_policy(repositoryName=<denied repo>) and repeat (e)'s build: AWS ends SUCCEEDED and describe_images lists the 'pull-verified' tag.
