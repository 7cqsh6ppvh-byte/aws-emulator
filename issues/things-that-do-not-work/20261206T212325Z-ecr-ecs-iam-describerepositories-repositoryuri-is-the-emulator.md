Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle
Issue-Key: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle|phase#4|AssertionError|raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
Issue-Commit: 5e57c963dc704293af77ea4f3d694769fe561b3c

# ecr__ecs__iam: DescribeRepositories' repositoryUri is the emulator's bare host:port, so the ECR access-check walk cannot resolve the repository in the caller's account and region

> _Note: this issue was identified against the code base at commit `5e57c963dc704293af77ea4f3d694769fe561b3c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRepositories

## Description
Cause 1 of 1: the final step of the frozen six-operation ECR-access walk over a freshly deployed Windows Fargate service calls ecr:DescribeRepositories(repositoryNames=[<stack repo>]) and reads $.repositories[0].repositoryUri. The emulator answers HTTP 200 with the URI built from its own listening socket plus the repository name, so the walk cannot decide, from the repository's own published URI, that the repository lives in the caller's account and region. Failing check: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle (fails in phase 2/4, `solve`).

AWS: Smithy (services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921) Repository$repositoryUri — "The URI for the repository. You can use this URI for container image push and pull operations." AWS composes that URI as <registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>. The FIXED text of the template is the label ordering with the literal labels `dkr` and `ecr` in the positions <account>.dkr.ecr.<region>., no port component at all, and a path equal exactly to the repository name. The VARIABLE parts are taken from the request and the emulator's state: the calling account's 12-digit registry id, the region of the call, the partition DNS suffix and the repository name. DescribeRepositories itself succeeds (HTTP 200), so there is no status or error-code divergence here — the 200 body's field is wrong. The rule, not any one run's account id, region, port or generated repository name, is the requirement.

Emulator: DescribeRepositories answers HTTP 200 with repositoryUri = '127.0.0.1:46431/sim2real-ecracc-e2e-44b7f37c25eb-repository-309a9754e651' (recorded run). The authority is the emulator's listening host and port: it carries no registry-id label, no `dkr`/`ecr` labels, no region label, and it carries an explicit port. The path segment does equal the repository name, so only the authority diverges. The ecs/iam steps of the frozen trajectory (ListServices, DescribeServices, DescribeTaskDefinition, ListAttachedRolePolicies, ListRolePolicies) are all served correctly and the trajectory itself matches; the check fails on host.startswith(f"{account}.dkr.ecr.{region}.") being false.

Why: a client doing exactly what this walk does — joining an ECS task definition's container `image` to an ECR repository and deriving from the repository's published URI whether it is this account's and region's registry — gets a value it cannot use and cannot attribute. The same field is what `docker login`/`push`/`pull` targets, what a task definition's `image`, a Lambda `ImageUri` or an IaC ownership assertion is built from; because the authority is a per-run socket, nothing derived from it is reproducible or addresses a registry at all, and two same-named repositories in different regions collapse onto one identity.

Fix: the ECR Repository serializer / the component that computes repositoryUri from state (registry id, region, partition suffix, repository name) must emit a registry DNS authority of the documented shape for every Repository-shaped response (DescribeRepositories, CreateRepository, …), and must announce only an address the emulator actually answers on — i.e. publish the registry-DNS form AND serve it (host alias), rather than substituting the raw listener socket.

Already filed, none of which carries this check's replay key: open 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md and 20261206T172155Z-ecr-ecs-logs-createrepository-returns-repositoryuri-as-the.md describe the same serializer defect on other checks but do not cover this one. The RESOLVED issues 20261205T180558Z-ecr-ecs-iam-the-ecr-access-check-walk.md, 20261127T234055Z-ecr-ecs-iam-the-ecr-access-walk-cannot.md and 20261121T160051Z-ecr-ecs-iam-describerepositories-reports-a-repositoryuri-that--r2.md claimed this exact field for this exact walk and their fix does not hold at this commit: the call is still served 200, with the same bare-socket authority, so this is the unfixed remainder, not a new defect. One shared serializer fix should close them together.

Traces: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle — phase `solve`, assertion raised at check_ecr__ecs__iam_e2e_ecracc_ecs_services_ecr_access_check_lifecycle.py line 156 (phase wrapper) for the repository-URI assertion in run().

## Evidence
Suite: service heading `ecr__ecs__iam` scored 1/2 failing in this sweep's listing; this check is the only failure in the whole run that is neither marked ALREADY FILED nor OWNED by an open issue.

[mismatch] ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle
  AssertionError: [phase 2/4 solve] the resolved repository URI '127.0.0.1:46431/sim2real-ecracc-e2e-44b7f37c25eb-repository-309a9754e651' must address 'sim2real-ecracc-e2e-44b7f37c25eb-repository-309a9754e651' in this account and region

Expected (AWS): HTTP 200 and $.repositories[0].repositoryUri == '<registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>' — first label the calling account's 12-digit registry id, then the literal labels `dkr` and `ecr`, then the region, then the partition DNS suffix; no port; path == repositoryName.
Actual (emulator): HTTP 200 and $.repositories[0].repositoryUri == '<emulator-listen-host>:<emulator-listen-port>/<repositoryName>'.

Fixed text of the template: the '.dkr.ecr.' label sequence and the absence of a port. Values from request/state: registry id (caller's account), region, DNS suffix, repositoryName. The specific account id, port 46431 and the generated repository name in this recording are per-run values filling the template and are not themselves requirements.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Deploy the check's CloudFormation stack `ecracc-windows-fargate-service` (VPC + subnet, ECS cluster, IAM task role with no policies, IAM task execution role, two Windows Fargate task-definition revisions — one without an execution role — a zero-desired-count ECS service, and an AWS::ECR::Repository with a keep-the-last-ten lifecycle policy). Wait for CREATE_COMPLETE and read its Outputs.
3. Run the frozen read-only walk: ecs ListServices -> ecs DescribeServices -> ecs DescribeTaskDefinition -> iam ListAttachedRolePolicies -> iam ListRolePolicies -> ecr DescribeRepositories(repositoryNames=[Outputs.EcrRepositoryName]).
4. Split $.repositories[0].repositoryUri on the first '/'.
   -> AWS: the authority is '<account>.dkr.ecr.<region>.<dns-suffix>' (no port) and the path equals the repository name, so the walk resolves the repository in this account and region.
   -> Emulator: the authority is '127.0.0.1:<listener-port>', so the account/region resolution assertion fails in phase 2/4 `solve`.
5. Re-replay check ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle to confirm the fix.
