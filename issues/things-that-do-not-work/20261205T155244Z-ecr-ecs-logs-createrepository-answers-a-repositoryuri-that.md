Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull
Issue-Key: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task|_pull_through_cache_repo#4|AssertionError|assert ".dkr.ecr." in uri, uri
Issue-Key: ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull|_pull_through_cache_repo#3|AssertionError|assert ".dkr.ecr." in uri, uri
Issue-Commit: c0c69dd30b03e55b830ab4b332e3bf6decd0416c

# ecr__ecs__logs: CreateRepository answers a repositoryUri that is the emulator's bare host:port, with no <registryId>.dkr.ecr.<region> registry authority, so neither pull-through-cache container-image-pull scenario can start

> _Note: this issue was identified against the code base at commit `c0c69dd30b03e55b830ab4b332e3bf6decd0416c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
One net-new root cause for this service, grounded in both of its failing checks (neither is marked ALREADY FILED or OWNED in this run's report).

Cause 1 of 1: the `repositoryUri` member that CreateRepository (and the shared Repository serializer behind DescribeRepositories) returns is composed as the emulator's own listening socket address followed by the repository name, instead of an ECR registry DNS authority. Every consumer that must address a private ECR registry — here an ECS task definition's container `image` pointing at a pull-through-cache repository — therefore has no registry host to use. Failing checks: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task, ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull.

AWS: Smithy `com.amazonaws.ecr#Repository$repositoryUri` (target `Url`) — "The URI for the repository. You can use this URI for container image `push` and `pull` operations." AWS composes it as `<registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>`. The FIXED part of that template is the label ordering with the literal labels `dkr` and `ecr` in the positions `<registryId>.dkr.ecr.<region>.`, no port component, and a path component equal exactly to `Repository$repositoryName` (for a pull-through-cache repository, that name is `<ecrRepositoryPrefix>/<upstream-image-path>`, e.g. `<prefix>/docker/library/busybox`, which the model constrains via `Repository$repositoryName` @pattern allowing `/`-separated segments and `PullThroughCacheRule$ecrRepositoryPrefix`). The VARIABLE parts come from state and the request: `registryId` is the 12-digit account id owning the registry (@pattern `^[0-9]{12}$`, and equal to the calling account), `region` is the region of the call, `repositoryName` is the name in the request. The structural rule is the requirement — no single run's account id, region, repository name or DNS suffix is; the checks accept any served DNS suffix and only require the `.dkr.ecr.` authority form.

Emulator: CreateRepository answers HTTP 200 (no status or error-code divergence) with `$.repository.repositoryUri` equal to the emulator's bare socket plus the name. Recorded: `127.0.0.1:46103/sim2real-xsvc-ptc-5294a69909a1/docker/library/busybox` and, in the sibling run, `127.0.0.1:34113/sim2real-xsvc-ptc-786e39b75d97/docker/library/busybox` (the host, port and generated prefix are per-run values; the missing `<registryId>.dkr.ecr.<region>` labels and the presence of a port are the divergence). The assertion `".dkr.ecr." in repositoryUri` fails at the scenario's pre-flight step, so both checks die before any ECS pull, DescribeImages cache-population read or awslogs delivery is exercised — the ECR/ECS/logs behaviour the two scenarios exist to grade (an ECS task pulling through a cache rule, and an execution role missing ecr:GetAuthorizationToken failing with ResourceInitializationError vs one missing the repository actions failing with CannotPullContainerError 403) is never reached.

Why: a client that uses the field as documented cannot. `docker login`/`push`/`pull` against the value addresses the emulator's control-plane socket rather than a registry; and anything that derives an ECS task-definition `image`, a Lambda `ImageUri`, a buildspec push target or an EKS pod image from it, or that parses the authority back into a registry id and region (cross-account/cross-region checks, repository-policy conditions, IaC assertions that an image belongs to this account), gets a value from which none of that is recoverable. Because the authority is the per-run socket, artifacts built from the API's own answer are also not reproducible across runs.

Fix: the ECR Repository serializer / the component that computes `repositoryUri` from state (registry id, region, repository name) must emit a registry DNS authority of the documented shape, and the authority it announces must be one the emulator actually answers on — both halves together (publish the registry-DNS form AND serve that host, e.g. via a host alias), not one traded for the other. The same serializer feeds pull-through-cache repositories, whose name carries the rule prefix.

Note on existing issues, none of which carries either of these checks' replay keys (the report marks neither check OWNED): 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md records the same field for check ecr.ecsdeploy-repository-config-round-trips; 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md and 20261127T202610Z-batch-ecr-lambda-logs-ecr-repositoryuri-carries-no-region-nor-registry-authority.md record the reachability and region-authority halves; 20261124T024116Z-cloudformation-cloudwatch-ecr-ecs-elbv2-logs-a-repository.md records it for a CFN-provisioned repository. Fixing the serializer should close all of them together with this one.

Traces: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task (assertion in _pull_through_cache_repo, line 122), ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull (same helper, line 215).

## Evidence
Suite run (1155/1450 passed): service ecr__ecs__logs scored 0/2 (0%), 2 failed; neither failure is ALREADY FILED or OWNED.

[mismatch] ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task
  File "check_ecr__ecs__logs_ecr_pull_through_cache_image_pulled_by_ecs_task.py", line 122, in _pull_through_cache_repo
    assert ".dkr.ecr." in uri, uri
  AssertionError: 127.0.0.1:46103/sim2real-xsvc-ptc-5294a69909a1/docker/library/busybox:latest

[mismatch] ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull
  File "check_ecr__ecs__logs_ecs_exec_role_without_ecr_auth_cannot_pull.py", line 215, in _pull_through_cache_repo
    assert ".dkr.ecr." in uri, uri
  AssertionError: 127.0.0.1:34113/sim2real-xsvc-ptc-786e39b75d97/docker/library/busybox:latest

Expected (AWS): CreateRepository returns HTTP 200 with $.repository.repositoryUri == <registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName> — the authority's first label is the 12-digit registry id (equal to $.repository.registryId and to the calling account), followed by the literal labels dkr and ecr, the request's region and at least one suffix label, with no port; the path equals the repositoryName sent in the request (for a pull-through-cache repository, <prefix>/docker/library/busybox).
Actual (emulator): HTTP 200 with $.repository.repositoryUri == <emulator-host>:<emulator-port>/<repositoryName> — no registryId label, no dkr label, no ecr label, no region label, and an explicit port.

No status code, error code or error message divergence is involved: the 200 body is wrong. The 127.0.0.1 host, the 46103/34113 ports and the generated sim2real-xsvc-ptc-* prefixes are per-run values filling the template and are not themselves requirements; the authority's label structure is.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Point an AWS client at the emulator's ECR endpoint and call CreatePullThroughCacheRule with ecrRepositoryPrefix=<prefix>, upstreamRegistryUrl='public.ecr.aws'.
3. Call CreateRepository with repositoryName='<prefix>/docker/library/busybox'.
4. Read $.repository.repositoryUri and split it on the first '/'.
   -> AWS: the authority is <registryId>.dkr.ecr.<region>.<dns-suffix> with no port, its first label equals $.repository.registryId and the calling account, and the path is the repositoryName.
   -> Emulator: the authority is the emulator's bare 127.0.0.1:<port>, so '.dkr.ecr.' does not appear anywhere in the value.
5. Try what the field documents — resolve the authority, docker login/pull against it, or use the value as an ECS task definition container image for a Fargate RunTask: none is possible, and the two checks abort here before exercising the ECS pull, the DescribeImages cache population and the awslogs delivery they assert.
6. Re-replay ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task and ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull to confirm the fix.
