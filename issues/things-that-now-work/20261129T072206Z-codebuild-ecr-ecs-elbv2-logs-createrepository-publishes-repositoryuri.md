Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image|run#2|AssertionError|assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served|run#2|AssertionError|assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
Issue-Commit: f3684add7d6e03828fe43c1a604779fba5b6d12a

# codebuild__ecr__ecs__elbv2__logs: CreateRepository publishes repositoryUri on an unserved <registryId>.dkr.ecr.<region>.localhost authority, so the container CI/CD chain can never push or pull the image

> _Note: this issue was identified against the code base at commit `f3684add7d6e03828fe43c1a604779fba5b6d12a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
1 net-new cause, grounded in BOTH surviving failing checks of this service group (0/2, 0% this run). Neither check is marked ALREADY FILED or OWNED by the suite report, so this run's failure is not covered by an existing issue's replay key.

Cause 1 of 1: ECR's CreateRepository returns a repository whose repositoryUri names a host that is not an address the emulator is reached on. The emulator mints the AWS registry-DNS LAYOUT (<registryId>.dkr.ecr.<region>.<zone>/<repositoryName>) but anchors it in a '.localhost' zone that resolves to no listener and carries no port, while the emulator itself is served on a loopback host:port. Every consumer of repositoryUri in this flow (the CodeBuild buildspec's docker login/build/push, and the ECS task definition's image reference) is therefore handed an address it cannot dial, and the chain stops at its very first observable step.
Failing check ids for this cause: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image, codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served.

AWS: Smithy (com-amazonaws-ecr-amazonec2containerregistry-v20150921): CreateRepository -> CreateRepositoryResponse.repository: Repository; Repository.repositoryUri is documented as "The URI for the repository. You can use this URI for container image push and pull operations." On AWS that URI is both an identity and a dialable address: its authority is the caller's registry DNS name <registryId>.dkr.ecr.<region>.amazonaws.com and its path is /<repositoryName>, and a container client that resolves and connects to that authority reaches the registry that serves the repository. The requirement is the pair of properties — the authority carries the registry identity (registry id, region, repository name in the path) AND it is an address the serving endpoint actually answers on. The registry id, region and repository name in any one run are values taken from the request and the account/region of the call, not part of the template.

Emulator: CreateRepository answers 200 with repositoryUri set to '<registryId>.dkr.ecr.<region>.localhost/<repositoryName>' — e.g. a repository created in us-west-2 came back on host '000000000000.dkr.ecr.us-west-2.localhost' with no port, while the emulator for that run was reached only on 127.0.0.1:39993. The replay harness's own check of announced addresses reports: "the emulator published https://<registryId>.dkr.ecr.<region>.localhost/<repositoryName>: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Both checks fail on that assertion immediately after CreateRepository, so nothing downstream (build phases, image digest, task placement, target health, served bytes, rolloutState) is exercised at all this run.

Why: a client that does what AWS documents — take repositoryUri from CreateRepository/DescribeRepositories and use it to docker login/push/pull, or pin it as an ECS task definition's image — gets name resolution or connection failure instead of a registry. The whole standard container CI/CD topology (CodeBuild builds and pushes an image to ECR, ECS rolls it out behind an ALB) is unusable, and so is the circuit-breaker rollback safety property that depends on a pullable previous image. Code does not get a wrong answer it can detect; it gets an unreachable address from a successful call.

Fix: the ECR registry-URI publication shared by every Repository-shaped response (CreateRepository's handler/serializer and the DescribeRepositories path that reads the same field), together with whatever advertises the emulator's registry host. Either the '.dkr.ecr.<region>' registry authority must be a host the emulator actually accepts connections on (announced with the port it listens on, resolvable from inside the emulator's clients and from a build container), or a per-resource listener must be stood up for that authority. The registry identity in the URI must survive the change: a bare host:port fixes reachability but re-breaks identity, which is the divergence that several earlier issues in this corpus recorded.

Relation to earlier issues: the identical divergence was recorded and marked FIXED twice — 20261124T134157Z-codebuild-ecr-ecs-elbv2-logs-ecr-repositoryuri-announces-registryid-dkr-ecr-region-localhost.md and 20261126T025732Z-codebuild-ecr-ecs-elbv2-logs-createrepository-announces-repositoryuri.md — and it is present again at the same assertion in this run. The open issue 20261125T110100Z-codebuild-ecr-ecs-elbv2-logs-both-container-ci--r2.md lists these two check ids but keys them on a later timeout ('_poll_until#2|Timeout'), i.e. on the chain never settling once the published URL was accepted; it does not cover this run's published-address failure, which happens before any of it. The open bare-host:port repositoryUri issues (20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261127T231533Z-ecr-ecs-logs-createrepository-s-repositoryuri-is-the--r2.md, 20261127T234055Z-ecr-describerepositories-serves-repositoryuri-as-the-emulator-s--r2.md) describe the opposite failure mode (authority with no registry identity) and do not carry these checks.

Traces: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image (assertion at check line 44), codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served (assertion at check line 46).

## Evidence
Suite run (184/203 passed, 90.6%): service codebuild__ecr__ecs__elbv2__logs scored 0/2 (0%), 2 failed. Neither failure is marked ALREADY FILED or OWNED.

[mismatch] codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image
  File "check_...cicdchain_alb_body_tracks_the_latest_codebuild_image.py", line 44, in run
    assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
  AssertionError: the emulator published https://000000000000.dkr.ecr.us-west-2.localhost/sim2real-xsvc-ecr-7aa23481bf37: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:39993/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

[mismatch] codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
  File "check_...cicdchain_unhealthy_build_rollout_rejected_and_old_bytes_still_served.py", line 46, in run
    assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
  AssertionError: the emulator published https://000000000000.dkr.ecr.us-west-2.localhost/sim2real-xsvc-ecr-efc7fbb8ccc8: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:36413/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

Expected (AWS): CreateRepository returns 200 with repository.repositoryUri = <registryId>.dkr.ecr.<region>.amazonaws.com/<repositoryName>, an authority that both identifies the caller's registry (registry id + region, repository name as the path) and is reachable by a container client for push and pull (Smithy doc on Repository.repositoryUri: "The URI for the repository. You can use this URI for container image push and pull operations."). Against an emulator the same two properties must hold simultaneously: registry-shaped identity, and an address the emulator answers on.

Actual (emulator): CreateRepository returns 200, but repositoryUri's authority is '<registryId>.dkr.ecr.<region>.localhost' with no port — a name the emulator serves nothing on and that resolves to no listener. The emulator for each run answers only on a loopback host:port (127.0.0.1:39993 and 127.0.0.1:36413 in the two runs above). The registry id, region, repository name and the loopback port in those two lines are per-run values; the requirement being violated is that the published authority be one of the emulator's own served hosts while still carrying the registry layout.

Note: this is not a refusal — CreateRepository itself succeeds. The same divergence was previously filed and marked fixed (20261124T134157Z-..., 20261126T025732Z-...), and it is reproduced here at the same assertion.

## Steps to Reproduce
1. Point an AWS client at the emulator (note the host:port it is actually reached on).
2. Call ecr:CreateRepository with a fresh repositoryName in us-west-2 (imageScanningConfiguration scanOnPush=false, imageTagMutability=MUTABLE, any tags).
3. Read repository.repositoryUri from the 200 response.
   -> AWS: the authority is the caller's registry DNS name (<registryId>.dkr.ecr.<region>.amazonaws.com) and a client that resolves/connects to it reaches the registry serving /<repositoryName>.
   -> Emulator: the authority is '<registryId>.dkr.ecr.<region>.localhost' with no port; it is not one of the emulator's own hosts and resolves to no listener.
4. Attempt to use that URI the way AWS documents it: resolve/connect to the authority (e.g. `docker login <authority>` or a plain TCP/TLS connect) and attempt a push of a tagged image, then reference '<repositoryUri>@<digest>' as an ECS task definition container image.
   -> AWS: both succeed. Emulator: the connection cannot be made, so no image is ever pushed and no task can pull it.
5. Re-replay checks codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image and codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served to confirm the fix; both assert ctx.published_url_mismatch("https://" + repositoryUri) immediately after CreateRepository, before any build or rollout step.
