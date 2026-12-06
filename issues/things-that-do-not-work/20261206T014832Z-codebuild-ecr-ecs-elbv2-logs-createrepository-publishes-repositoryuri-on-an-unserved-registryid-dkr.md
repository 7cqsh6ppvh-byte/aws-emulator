Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image|run#2|AssertionError|assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
Issue-Key: codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served|run#2|AssertionError|assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
Issue-Commit: bec8f2975afe0f4437e2d77bf6b289cc3dc2347e

# CreateRepository publishes repositoryUri on an unserved <registryId>.dkr.ecr.<region>.localhost:<port> authority, so the container CI/CD chain can never push or pull the image

> _Note: this issue was identified against the code base at commit `bec8f2975afe0f4437e2d77bf6b289cc3dc2347e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
1 net-new cause, grounded in BOTH surviving failing checks of this service group (0/2, 0% this run). Neither check is marked ALREADY FILED nor OWNED by the suite report, so neither is covered by an existing issue's replay key. A fixer must close this one cause before submitting.

Cause 1 of 1: ECR's CreateRepository returns a repository whose repositoryUri names a host that is not an address the emulator is reached on.
Failing check ids for this cause: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image, codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served.

AWS: Smithy (services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921/smithy-model/com-amazonaws-ecr-amazonec2containerregistry-v20150921.json): CreateRepository -> CreateRepositoryResponse.repository: Repository; Repository.repositoryUri is documented as "The URI for the repository. You can use this URI for container image push and pull operations." On AWS that URI is simultaneously an identity and a dialable address: the authority is the caller's registry DNS name <registryId>.dkr.ecr.<region>.amazonaws.com and the path is /<repositoryName>, and a container client that resolves and connects to that authority reaches the registry that serves the repository. The requirement is that PAIR of properties — the authority carries the registry layout (the fixed '.dkr.ecr.' label and the partition DNS suffix, with registryId, region and repositoryName taken from the request and from the account/region of the call) AND it is a host the serving endpoint actually answers on. The registry id, region, repository name and any port observed in one run are per-run values filling that template, not part of it.

Emulator: CreateRepository answers 200, but repositoryUri's authority is '<registryId>.dkr.ecr.<region>.localhost:<port>' — the AWS registry layout anchored in a '.localhost' zone the emulator serves nothing on, and carrying a port that is not the port the emulator is reached on. The suite's announced-address check reports, verbatim for one run: "the emulator published https://000000000000.dkr.ecr.us-west-2.localhost:34659/sim2real-xsvc-ecr-7e60ddaa9d43: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:45223/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Both checks fail on that assertion immediately after CreateRepository, before any build, push, task placement, target health, served body or rolloutState is exercised at all.

Why: a client that does exactly what the model documents — take repositoryUri from CreateRepository and hand it to a container client for docker login/build/push, or pin it as the image of an ECS task definition — gets a name that resolves to no registry. The call returned 200, so there is no error for the client to react to; the failure surfaces later as a name-resolution or connect failure. The entire standard container CI/CD topology (CodeBuild builds and pushes to ECR, ECS rolls the image out behind an ALB) is unusable, and so is the deployment-circuit-breaker rollback property that depends on a pullable previous image.

Fix: the ECR registry-URI construction shared by every Repository-shaped response (the CreateRepository handler/serializer, and the DescribeRepositories read path that serialises the same field), together with whatever advertises the emulator's registry host and stands up its listeners. Either the '.dkr.ecr.<region>' registry authority must be a host the emulator accepts connections on — announced with the port it actually listens on and resolvable from the emulator's clients and from a build container — or a per-resource listener must be stood up for that authority. The registry identity must survive the change: replacing the authority with a bare host:port fixes reachability and re-breaks identity, which is the opposite divergence several earlier issues in this corpus recorded.

Relation to earlier issues: the open issue 20261129T072206Z-codebuild-ecr-ecs-elbv2-logs-createrepository-publishes-repositoryuri.md lists these same two check ids and describes the '.localhost' authority, but the suite report does NOT mark either check OWNED by it, so it does not cover this run; it also records the authority as carrying NO port, whereas this run publishes a port that still is not one the emulator answers on. The open wire issue 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md describes the same underlying defect on the ECR wire corpus (CreateRepository/DeleteRepository/DescribeRepositories keys) and is the likely shared root cause. The open issues 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261127T202610Z-batch-ecr-lambda-logs-ecr-repositoryuri-carries-no-region-nor-registry-authority.md and 20261205T180558Z-ecr-describerepositories-serves-repositoryuri-as-the-emulator-s--r3.md describe the OPPOSITE mode (a bare host:port authority with no registry identity) and do not carry these checks.

Traces: codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image (assertion at check line 44), codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served (assertion at check line 46).

## Evidence
Suite run simparity-behavioral-aws-v1: 374/431 passed (86.8%). Service group codebuild__ecr__ecs__elbv2__logs scored 0/2 (0%), 2 failed. Neither failure is marked ALREADY FILED or OWNED.

[mismatch] codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image
  File "check_codebuild__ecr__ecs__elbv2__logs_cicdchain_alb_body_tracks_the_latest_codebuild_image.py", line 44, in run
    assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
  AssertionError: the emulator published https://000000000000.dkr.ecr.us-west-2.localhost:34659/sim2real-xsvc-ecr-7e60ddaa9d43: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:45223/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

[mismatch] codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served
  File "check_codebuild__ecr__ecs__elbv2__logs_cicdchain_unhealthy_build_rollout_rejected_and_old_bytes_still_served.py", line 46, in run
    assert not (p := ctx.published_url_mismatch(f"https://{repo_uri}")), p
  AssertionError: the emulator published https://000000000000.dkr.ecr.us-west-2.localhost:41531/sim2real-xsvc-ecr-a5876c3224a1: its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:42143/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

Expected (AWS): CreateRepository returns 200 with repository.repositoryUri whose authority is <registryId>.dkr.ecr.<region>.amazonaws.com and whose path is /<repositoryName> — an address that both identifies the caller's registry and is reachable by a container client for push and pull (Smithy doc on Repository.repositoryUri: "The URI for the repository. You can use this URI for container image push and pull operations."). Against an emulator both properties must hold at once: registry-shaped identity, and a host the emulator answers on.

Actual (emulator): CreateRepository returns 200, but repositoryUri's authority is '<registryId>.dkr.ecr.<region>.localhost:<port>' — a name the emulator serves nothing on, with a port that is not the one it listens on. The emulator in each of the two runs above answered only on a loopback address (127.0.0.1:45223 and 127.0.0.1:42143).

Fixed vs variable: the requirement is the '.dkr.ecr.' label plus the partition DNS suffix in the authority, /<repositoryName> as the path, and the authority being one of the emulator's own served hosts. The registry id (000000000000), the region (us-west-2), the repository names (sim2real-xsvc-ecr-7e60ddaa9d43, sim2real-xsvc-ecr-a5876c3224a1) and every port number above are per-run values from the request and the environment, not part of the requirement.

Note: this is not a refusal — CreateRepository itself succeeds with 200. No status code or error code diverges; the published address does.

## Steps to Reproduce
1. Point an AWS client at the emulator and note the host:port it is actually reached on.
2. Call ecr:CreateRepository with a fresh repositoryName in us-west-2 (imageScanningConfiguration scanOnPush=false, imageTagMutability=MUTABLE, any tags).
3. Read repository.repositoryUri from the 200 response.
   -> AWS: the authority is the caller's registry DNS name <registryId>.dkr.ecr.<region>.amazonaws.com and a client that resolves/connects to it reaches the registry serving /<repositoryName>.
   -> Emulator: the authority is '<registryId>.dkr.ecr.<region>.localhost:<port>' — not one of the emulator's own served hosts, and it resolves to no listener.
4. Use that URI the way AWS documents it: resolve/connect to the authority (plain TCP/TLS connect, or `docker login <authority>`), push a tagged image, then reference '<repositoryUri>@<digest>' as an ECS task definition container image.
   -> AWS: both succeed. Emulator: the connection cannot be made, so no image is pushed and no task can pull one.
5. Re-replay checks codebuild__ecr__ecs__elbv2__logs.cicdchain-alb-body-tracks-the-latest-codebuild-image and codebuild__ecr__ecs__elbv2__logs.cicdchain-unhealthy-build-rollout-rejected-and-old-bytes-still-served to confirm the fix; both call ctx.published_url_mismatch("https://" + repositoryUri) immediately after CreateRepository, before any build or rollout step.
