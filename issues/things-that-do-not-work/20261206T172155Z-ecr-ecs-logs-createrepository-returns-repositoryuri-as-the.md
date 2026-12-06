Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull
Issue-Key: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task|_pull_through_cache_repo#4|AssertionError|assert ".dkr.ecr." in uri, uri
Issue-Key: ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull|_pull_through_cache_repo#3|AssertionError|assert ".dkr.ecr." in uri, uri
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# ecr__ecs__logs: CreateRepository returns repositoryUri as the emulator's bare host:port, with no <registryId>.dkr.ecr.<region> registry authority, so no pull-through-cache image URI can be formed

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
Cause 1 of 1: the repositoryUri an ECR repository reads back with carries no ECR registry authority — it is the emulator's own bare listener host:port — so a task definition built from it names no registry and both pull-through-cache scenarios stop at repository creation. Failing checks: ecr__ecs__logs.ecr-pull-through-cache-image-pulled-by-ecs-task, ecr__ecs__logs.ecs-exec-role-without-ecr-auth-cannot-pull.

AWS: Smithy: ecr#Repository$repositoryUri — "The URI for the repository. You can use this URI for container image push and pull operations." In AWS that URI is always <registryId>.dkr.ecr.<region>.<dnsSuffix>/<repositoryName>: the registry account id, the fixed label 'dkr.ecr', the region and the partition DNS suffix, followed by the repository name. The fixed parts are the '.dkr.ecr.' label and the '/'-separated repository name; the variable parts are the registry id (the account owning the registry), the region of the request, and the repositoryName as given. No port is present. A client appends ':<tag>' and hands the result to ECS as a container image.

Emulator: repositoryUri is served as the emulator's bare listener authority — '127.0.0.1:<port>/<repositoryName>' — losing the '.dkr.ecr.' registry label, the registry id and the region entirely. Both checks fail at the create step with AssertionError: 127.0.0.1:44609/sim2real-xsvc-ptc-<id>/docker/library/busybox:latest (and 127.0.0.1:32979/... in the second), the assertion being that the URI contains '.dkr.ecr.'.

Why: a client that does what the model documents — take repositoryUri, append a tag, and use it as a container image or as a docker push/pull target — gets a URI that identifies no registry, no account and no region. Two repositories of the same name in different regions or registries collapse to the same identity, `docker login` against the published authority does not match the registry the authorization token was minted for, and the ECS pull-through-cache scenarios (image materialised in the private repository by the task's pull, and the execution role lacking ecr:GetAuthorizationToken failing the pull) cannot be driven at all.

Fix: the ECR CreateRepository handler's repositoryUri construction and the DescribeRepositories serializer that reads it back: derive the authority from the registry id, region and partition DNS suffix rather than from the emulator's listening socket, and serve the registry on that authority.

Traces: the two check ids above, both aborting on the repositoryUri returned by CreateRepository. Related open issues describe the same field under other headings but do not carry these checks: 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261205T180558Z-ecr-describerepositories-serves-repositoryuri-as-the-emulator-s--r3.md, 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md, 20261127T202610Z-batch-ecr-lambda-logs-ecr-repositoryuri-carries-no-region-nor-registry-authority.md.

## Evidence
Expected: CreateRepository(repositoryName=<prefix>/docker/library/busybox).repository.repositoryUri == '<registryId>.dkr.ecr.<region>.amazonaws.com/<prefix>/docker/library/busybox', so '<uri>:latest' is a usable container image.
Actual: the URI contains no '.dkr.ecr.' label at all — 'AssertionError: 127.0.0.1:44609/sim2real-xsvc-ptc-e04f448dcbcb/docker/library/busybox:latest' (check 1) and 'AssertionError: 127.0.0.1:32979/sim2real-xsvc-ptc-0f51e0bed718/docker/library/busybox:latest' (check 2). The host:port is per-run; the defect is the missing registry authority.

## Steps to Reproduce
1. CreatePullThroughCacheRule(ecrRepositoryPrefix=<prefix>, upstreamRegistryUrl='public.ecr.aws').
2. CreateRepository(repositoryName='<prefix>/docker/library/busybox').
3. Read repository.repositoryUri from the response (or from DescribeRepositories).
4. The value is '127.0.0.1:<port>/<prefix>/docker/library/busybox' instead of '<registryId>.dkr.ecr.<region>.amazonaws.com/<prefix>/docker/library/busybox', so it cannot be used as an ECS container image.
