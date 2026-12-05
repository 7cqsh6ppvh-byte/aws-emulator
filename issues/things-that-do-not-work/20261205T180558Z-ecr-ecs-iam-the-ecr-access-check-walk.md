Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle
Issue-Key: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle|phase#4|AssertionError|raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
Issue-Commit: 2c055b736f3dd268d4939bc0b531b3d16a047dd6

# ecr__ecs__iam: the ECR access-check walk cannot resolve a repository — DescribeRepositories' repositoryUri is the emulator's bare host:port, addressing no registry in this account/region

> _Note: this issue was identified against the code base at commit `2c055b736f3dd268d4939bc0b531b3d16a047dd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRepositories

## Description
Cause 1 of 1: in the frozen six-operation ECR-access walk over a freshly deployed Fargate service, the final `ecr:DescribeRepositories` step answers a `repositoryUri` that is the emulator's own listening socket plus the repository name, so the walk cannot resolve the repository it must join to the task definition's image. Failing check: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle (phase 2/4, `solve`).

AWS: Smithy (services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921) `Repository$repositoryUri` — "The URI for the repository. You can use this URI for container image `push` and `pull` operations." AWS composes it as `<registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>`: the FIXED part is the label ordering with the literal labels `dkr` and `ecr` in the positions `<account>.dkr.ecr.<region>.`, no port component, and a path equal exactly to the repository name; the VARIABLE parts are the calling account's 12-digit registry id, the region of the call and the repository name from request/state. The rule, not any one run's account, region, name or suffix, is the requirement. DescribeRepositories itself answers HTTP 200, so there is no status or error-code divergence — the 200 body's field is wrong.

Emulator: DescribeRepositories answers HTTP 200 with the URI `127.0.0.1:38739/sim2real-ecracc-e2e-18d93d3d82af-repository-57f24d0e9a2b` (recorded run). The authority has no registry-id label, no `dkr`/`ecr` labels and no region label, and carries an explicit port, so `host.startswith(f"{account}.dkr.ecr.{region}.")` is false and the walk's phase-2 assertion fails. The preceding ecs/iam steps of the frozen trajectory are served correctly; only this field diverges.

Why: a client doing exactly what this walk does — joining an ECS task definition's `image` to an ECR repository and deciding, from the repository's own published URI, whether it is the account's and region's registry — gets an answer it cannot use. The same value is what `docker login`/`push`/`pull`, a task-definition `image`, a Lambda `ImageUri` or an IaC assertion about image ownership would be built from, and the authority is a per-run socket, so nothing derived from it is reproducible across runs or addresses a registry at all.

Fix: the ECR `Repository` serializer / the component that computes `repositoryUri` from state (registry id, region, repository name) must emit a registry DNS authority of the documented shape, and must announce only a host the emulator actually answers on (publish the registry-DNS form AND serve it, e.g. via a host alias).

Related already-filed issues, none of which carries this check's replay key: open 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md and 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md; the resolved 20261121T160051Z-ecr-ecs-iam-describerepositories-reports-a-repositoryuri-that--r2.md and 20261127T234055Z-ecr-ecs-iam-the-ecr-access-walk-cannot.md claimed this walk's field and did not make it hold at this commit. One shared serializer fix should close them together.

Traces: ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle (phase `solve`, assertion at check_ecr__ecs__iam_e2e_ecracc_ecs_services_ecr_access_check_lifecycle.py line 156 reporting the phase-2 failure).

## Evidence
Suite: service `ecr__ecs__iam` scored 11/12 (92%), 1 failed, not owned by any open issue.

[mismatch] ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle
  AssertionError: [phase 2/4 solve] the resolved repository URI '127.0.0.1:38739/sim2real-ecracc-e2e-18d93d3d82af-repository-57f24d0e9a2b' must address 'sim2real-ecracc-e2e-18d93d3d82af-repository-57f24d0e9a2b' in this account and region

Expected (AWS): HTTP 200 and `$.repositories[0].repositoryUri` == `<account>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>` — no port, first label the calling account's 12-digit registry id, then `dkr`, `ecr`, the region, then a suffix; path == repositoryName.
Actual (emulator): HTTP 200 and `$.repositories[0].repositoryUri` == `<emulator-host>:<emulator-port>/<repositoryName>`.

The account id, region, port and generated repository name in the recording are per-run values filling the template and are not requirements.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Deploy the check's Fargate-service stack (ECR repository + ECS cluster/service + two task-definition revisions + IAM task role).
3. Run the read-only walk: ecs ListServices -> DescribeServices -> DescribeTaskDefinition -> iam ListAttachedRolePolicies -> ListRolePolicies -> ecr DescribeRepositories with repositoryNames=[the stack's repository].
4. Split `$.repositories[0].repositoryUri` on the first '/'.
   -> AWS: the authority starts with `<account>.dkr.ecr.<region>.` and the path equals the repository name, so the walk resolves the repository in this account and region.
   -> Emulator: the authority is `127.0.0.1:<port>`, so the walk's account/region resolution assertion fails in phase `solve`.
5. Re-replay check ecr__ecs__iam.e2e-ecracc-ecs-services-ecr-access-check-lifecycle to confirm the fix.
