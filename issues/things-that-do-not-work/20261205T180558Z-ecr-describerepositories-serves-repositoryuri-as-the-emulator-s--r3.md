Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr.ecracc-describe-unknown-repository-rejected
Issue-Shape-Id: com.amazonaws.ecr#AmazonEC2ContainerRegistry_V20150921
Issue-Key: ecr.ecracc-describe-unknown-repository-rejected|run#9|AssertionError|assert host.startswith(f"{found[0]['registryId']}.dkr.ecr.{ctx.region}."), (
Issue-Commit: 2c055b736f3dd268d4939bc0b531b3d16a047dd6

# ecr: DescribeRepositories serves repositoryUri as the emulator's bare host:port, so the authority carries no <registryId>.dkr.ecr.<region> registry labels

> _Note: this issue was identified against the code base at commit `2c055b736f3dd268d4939bc0b531b3d16a047dd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRepositories

## Description
Cause 1 of 1: the `repositoryUri` member of the ECR `Repository` shape is serialized as the emulator's own listening socket address followed by the repository name, instead of an ECR registry DNS authority. Failing check: ecr.ecracc-describe-unknown-repository-rejected.

AWS: Smithy (services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921) `Repository$repositoryUri` — "The URI for the repository. You can use this URI for container image `push` and `pull` operations." AWS composes the value as `<registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>`. The FIXED part of that template is the label ordering with the literal labels `dkr` and `ecr` in the positions `<registryId>.dkr.ecr.<region>.`, no port component, and a path component equal exactly to `Repository$repositoryName`. The VARIABLE parts come from state and the request: `registryId` is `Repository$registryId` (the 12-digit account id owning the registry, equal to the calling account), `region` is the region of the call, `repositoryName` is the name in the request. The structural rule — not any one run's account id, region, name, port or DNS suffix — is the requirement; the check accepts any served DNS suffix, so `amazonaws.com` specifically is not required. No status or error-code divergence is involved: DescribeRepositories answers HTTP 200 and the 200 body's field is wrong.

Emulator: DescribeRepositories answers HTTP 200 with `$.repositories[0].repositoryUri` equal to the emulator's bare socket plus the name — recorded run `127.0.0.1:40313/sim2real-ecracc-repo-142df6b22d48`. There is no registry-id label, no `dkr` label, no `ecr` label and no region label, and an explicit port is present, so `repositoryUri.split('/',1)[0].startswith(f"{registryId}.dkr.ecr.{region}.")` is false. Everything else the same check reads on the same body is correct (the path component equals the repository name, and `repositoryArn` ends with `:repository/<name>`); only the authority diverges.

Why: a client that uses the field as documented cannot. `docker login`/`push`/`pull` against the value addresses the emulator's control-plane socket rather than a registry, and any consumer that derives an ECS task-definition `image`, a Lambda `ImageUri`, a buildspec push target or an EKS pod image from it, or that parses the authority to recover the registry id and region (cross-account/cross-region checks, resource-policy conditions, IaC assertions that an image belongs to this account), gets a value from which none of that is recoverable. Because the authority is the per-run socket, artifacts built from the API's own answer are not reproducible across runs either.

Fix: the ECR `Repository` serializer / the component that computes `repositoryUri` from state (registry id, region, repository name) must emit a registry DNS authority of the documented shape, and the authority it announces must be one the emulator actually answers on — both halves together (publish the registry-DNS form AND serve that host, e.g. via a host alias), not one traded for the other.

Related already-filed issues, none of which carries this check's replay key: open 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md (same field, check ecr.ecsdeploy-repository-config-round-trips), open 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md, and the resolved 20261123T002251Z-ecr-describerepositories-reports-repositoryuri-as-the-emulator-s.md / 20261127T234055Z-ecr-describerepositories-serves-repositoryuri-as-the-emulator-s--r2.md, whose fixes did not make this check's assertion hold at this commit. Fixing the single shared serializer should close them together.

Traces: ecr.ecracc-describe-unknown-repository-rejected (assertion at check_ecr_ecracc_describe_unknown_repository_rejected.py line 28).

## Evidence
Suite: service `ecr` scored 220/226 (97%), 6 failed; 5 of those are owned by open issues, this one is not.

[mismatch] ecr.ecracc-describe-unknown-repository-rejected
  check_ecr_ecracc_describe_unknown_repository_rejected.py line 28:
    assert host.startswith(f"{found[0]['registryId']}.dkr.ecr.{ctx.region}.")
  AssertionError: the URI host must start with registry id and region; '127.0.0.1:40313/sim2real-ecracc-repo-142df6b22d48'

Expected (AWS): HTTP 200 and `$.repositories[0].repositoryUri` == `<registryId>.dkr.ecr.<region>.<dns-suffix>/<repositoryName>` — first label is the 12-digit registry id (equal to `registryId` in the same body and to the calling account), then `dkr`, `ecr`, the request region, then at least one suffix label; no port; path == repositoryName.
Actual (emulator): HTTP 200 and `$.repositories[0].repositoryUri` == `<emulator-host>:<emulator-port>/<repositoryName>` — a bare socket authority with none of the required labels and with a port.

The recorded account id, region, repository name and port are per-run values filling the template and are not themselves requirements.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. Point an AWS client at the emulator's ECR endpoint and call CreateRepository with a valid repositoryName.
3. Call DescribeRepositories with repositoryNames=[that name] and split `$.repositories[0].repositoryUri` on the first '/'.
   -> AWS: the authority is `<registryId>.dkr.ecr.<region>.<dns-suffix>` with no port, whose first label equals `registryId` in the body and the calling account; the path is the repository name.
   -> Emulator: the authority is the emulator's bare `127.0.0.1:<port>`, so the host does not start with `<registryId>.dkr.ecr.<region>.`.
4. Attempt what the field documents — resolve the authority, `docker login`/`push` against it, or extract the registry id and region from it: none is possible.
5. Re-replay check ecr.ecracc-describe-unknown-repository-rejected to confirm the fix.
