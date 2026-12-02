Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action
Issue-Key: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action|run#30|AssertionError|assert _public_ecr_host(host) and path.count("/") >= 1, (
Issue-Commit: a9e65ba524fb2647d805dd81315dc6c0bb200092

# ecr-public (IAM-scoped arm): DescribeRepositories publishes repositoryUri as the bare serving authority, omitting the mandatory 'public.ecr.' universal prefix

> _Note: this issue was identified against the code base at commit `a9e65ba524fb2647d805dd81315dc6c0bb200092`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRepositories

## Description
One net-new root cause, reached on the cross-service ecr-public__iam check. The check's IAM arms all behave correctly (the read-only principal is allowed DescribeRepositories/GetAuthorizationToken, CreateRepository is refused AccessDeniedException with AWS's wording, the denied repository is absent, and after adding ecr-public:CreateRepository the identical call succeeds). It fails only at its terminal read-at-the-destination beat, on the ADDRESS the service publishes.

Cause 1 of 1: the published repository authority carries no ECR Public universal prefix.

AWS: Smithy (com.amazonaws.ecrpublic) models Repository$repositoryUri (target Url) with the doc "The URI for the repository. You can use this URI for container image push and pull operations", and Registry$registryUri (target Url, @required) with the doc "The URI of a public registry. The URI contains a universal prefix and the registry alias"; RegistryAlias$primaryRegistryAlias is the alias "displayed in both the repository URL and the image URI used in the docker pull commands on the Amazon ECR Public Gallery". The model constrains the member only as a Url, so the FORM is AWS's documented behaviour: the universal prefix is the two fixed leading labels `public` and `ecr`, so repositoryUri is `public.ecr.<dns suffix>/<primary registry alias>/<repository name>` (and registryUri is `public.ecr.<dns suffix>/<primary registry alias>`). FIXED text: the two leading labels `public.ecr.` and the `/` separators. VARIABLE parts: the serving domain, any port, the registry alias, and the repository name taken from the request. Status 200 — this is a wrong value in a successful response, not a refusal.

Emulator: status 200 (correct), but DescribeRepositories reports repositories[0].repositoryUri as the bare authority the request arrived on, with no `public.ecr.` labels: the replayed value had the form `<serving host>:<port>/<alias>/<name>` (observed `127.0.0.1:33851/n7v9k4n5/sim2real-behav-ecrpub-iamrepo-...`; the host, port, alias and name are per-run values and are NOT the defect — the two absent leading prefix labels are). The check's host predicate only requires labels[:2] == ["public","ecr"] followed by a non-empty domain, so it accepts any serving domain and port; the alias/name path segment the emulator produces is already correct, and repositoryUri does end in `/<repositoryName>`.

Why: repositoryUri is the only ADDRESS in this API's answer; everything else about a repository (repositoryArn, registryId, repositoryName) is a label. A client relying on AWS's behaviour cannot tell this value from a private-ECR or arbitrary-registry address: anything that parses an ECR Public reference (gallery links, `docker pull` reference composition, policy or config keyed on `public.ecr.`, code that reconstructs a public repository from registryUri + '/' + name) fails on a value that announces no public registry. Because the defect also lands on the read path a DIFFERENT principal uses to rediscover a repository it did not create, an authorization-scoped workflow that creates with one identity and reads with another is handed an undialable address.

Fix: the published-address composition in the ecr-public state's registry-address module (published_gallery_authority / answered_gallery_endpoint / registry_uri / repository_uri), consumed by the create/describe/delete repository handlers and the DescribeRegistries handler, must lead the published authority with this service's own public/ecr labels (`public.ecr.<the domain this emulator is served at>`), and the gallery read path (reference parsing / "names this emulator" test) must accept the prefixed form it then publishes, so the address published is also an address this process answers at. One composer fixes every call site.

Related open issues, and why they do NOT cover this check: 20261130T010320Z-ecr-public-registryuri-and-repositoryuri-are-published-as.md describes the same composition but carries only the replay keys of the three ecr-public.* checks (describe-registries-alias-record-is-fully-populated, repository-uri-and-arn-are-alias-scoped-and-regionless, server-side-repository-uri-server-assigned) — the suite did not mark this ecr-public__iam check owned by it. 20261201T193724Z-ecr-public-published-registry-and-repository-uris-announce.md is a WIRE issue about a prefixed-but-unserved `public.ecr.localhost:<client-stated port>` authority; the behaviour replayed here is the UNPREFIXED bare host:port, so a fix must land both the prefix and an address the emulator answers on. Earlier same-family issues (20261117T002111Z, 20261122T162711Z, 20261129T234638Z) are marked fixed and so cover nothing here.

Traces (example): ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action — fails at the terminal DescribeRepositories assertion after all six IAM beats pass.

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 86/92 passed; the five ecr-public.* failures are marked OWNED/already filed and skipped. The one surviving failure:

[mismatch] ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action
  File "check_ecr_public__iam_iam_policy_without_create_repository_blocks_only_that_action.py", line 258, in run
    assert _public_ecr_host(host) and path.count("/") >= 1, (
  AssertionError: the repository's URI is '127.0.0.1:33851/n7v9k4n5/sim2real-behav-ecrpub-iamrepo-1329ca84b3a1'; an ECR Public repository is public.ecr.<domain>/<alias>/<name>

Status was 200 on every call in the check — the divergence is the published value, not a refusal, and no error code or message is involved.

Expected (form): repositories[0].repositoryUri = public.ecr.<served domain>[:<port>]/<primary registry alias>/<repository name>
Actual   (form): repositories[0].repositoryUri = <served host>[:<port>]/<primary registry alias>/<repository name>

Host predicate used by the check: labels = host.split("."); labels[:2] == ["public", "ecr"] and len(labels) > 2 and all(labels[2:]) — any serving domain and port after the prefix is accepted, so only the universal prefix is graded. The companion assertion repositoryUri.endswith(f"/{repo_name}") already holds.

Everything the check asserts BEFORE this point passes, which isolates the fault: sts:GetCallerIdentity resolves the scoped key to the created user ARN; the read-only inline policy permits DescribeRepositories and GetAuthorizationToken; CreateRepository from the principal lacking ecr-public:CreateRepository is refused AccessDeniedException with the message "User: <user arn> is not authorized to perform: ecr-public:CreateRepository on resource: arn:aws:ecr-public::<account>:repository/<name> because no identity-based policy allows the ecr-public:CreateRepository action"; the denied repository reads back RepositoryNotFoundException; after ecr-public:CreateRepository is added the identical call succeeds and the repository's registryId equals the caller's account.

Smithy grounding (services/service-com-amazonaws-ecrpublic-spencerfrontendservice/smithy-model/com-amazonaws-ecrpublic-spencerfrontendservice.json):
* Repository = repositoryArn (Arn, length 1..2048), registryId (RegistryId, pattern ^[0-9]{12}$), repositoryName (length 2..205), repositoryUri (Url) "The URI for the repository. You can use this URI for container image push and pull operations", createdAt (timestamp).
* Registry = registryId (required), registryArn (required), registryUri (Url, REQUIRED) "The URI of a public registry. The URI contains a universal prefix and the registry alias", verified (required), aliases (required).

Per-run values that are NOT requirements and must not be hard-coded by a fix: the host and port (127.0.0.1:33851), the registry alias (n7v9k4n5), and the generated repository name suffix.

Bootstrap gate: get_bootstrap_status reports the only pending service as service-com-amazonaws-context-context; both constituent services of this check are stood up (service-com-amazonaws-ecrpublic-spencerfrontendservice and service-com-amazonaws-iam-awsidentitymanagementv20100508 are listed under bootstrapped), and ecr-public answers 86/91 of its own checks. This is a fidelity defect, not a bootstrap gap. Note the composite heading 'ecr-public__iam' does not join the bootstrap vocabulary by exact equality.

## Steps to Reproduce
1. Boot the emulator and point an ecr-public client at it (the control plane is us-east-1 only), plus an iam and an sts client.
2. Create an IAM user, attach an inline policy Allowing only ecr-public:DescribeRepositories, ecr-public:GetAuthorizationToken and sts:GetServiceBearerToken on Resource "*", and create an access key for it. Confirm sts:GetCallerIdentity with that key resolves to the new user's ARN.
3. With the scoped credential, call ecr-public DescribeRepositories (succeeds) and GetAuthorizationToken (succeeds) — the Allow is real.
4. With the scoped credential, call CreateRepository(repositoryName=<name>) — it is correctly refused AccessDeniedException naming ecr-public:CreateRepository, and the admin principal's DescribeRepositories for <name> correctly answers RepositoryNotFoundException.
5. Add ecr-public:CreateRepository to the same inline policy, changing nothing else, and repeat the identical CreateRepository — it now succeeds.
6. As the ADMIN principal, call describe_repositories(repositoryNames=[<name>]) and read repositories[0].repositoryUri. Split it on the first '/': the authority must begin with the labels `public.ecr.` followed by the domain the emulator is served at (a port is allowed), and the path must be `<primary registry alias>/<name>`. Observed: the authority is the bare serving host:port with no `public.ecr.` labels (e.g. `127.0.0.1:<port>/<alias>/<name>`), so the URI carries two slashes where an ECR Public reference carries the prefix plus two.
7. Cross-check the same composer on the other call sites: create_repository's own answer, delete_repository(force=True)'s echoed repository, and describe_registries()'s registries[0].registryUri must all carry the prefix, and repositoryUri must equal registryUri + '/' + repositoryName.
8. Regression guard: after the authority changes, a reference composed on the published URI must still resolve to this emulator's gallery, and repositoryArn / registryId / repositoryName must stay byte-identical — only the URI authority changes.
9. Re-replay ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action to confirm.
