Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public.describe-registries-alias-record-is-fully-populated ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless ecr-public.server-side-repository-uri-server-assigned
Issue-Shape-Id: com.amazonaws.ecrpublic#SpencerFrontendService
Issue-Key: ecr-public.describe-registries-alias-record-is-fully-populated|run#21|AssertionError|assert _public_ecr_host(host) and path == alias, (registry["registryUri"], alias)
Issue-Key: ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless|_assert_repository_shape#11|AssertionError|assert _public_ecr_host(host) and path == f"{alias}/{name}", uri
Issue-Key: ecr-public.server-side-repository-uri-server-assigned|run#7|AssertionError|assert _public_ecr_host(host), f"expected a public.ecr.<domain> host before the path, got {uri!r}"
Issue-Commit: 05a97803afd4949feb84d976e2dc33f06f4c4f1d

# ecr-public: registryUri and repositoryUri are published as the bare serving authority, omitting the mandatory 'public.ecr.' universal prefix (DescribeRegistries / CreateRepository / DescribeRepositories / DeleteRepository)

> _Note: this issue was identified against the code base at commit `05a97803afd4949feb84d976e2dc33f06f4c4f1d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRegistries

## Description
One net-new root cause in how the ECR Public emulator composes every published registry/repository address. It reaches the control plane (DescribeRegistries) and the repository surface (CreateRepository, DescribeRepositories, DeleteRepository) because all of them render the same authority.

Cause 1 of 1: the published authority carries no ECR Public universal prefix.

AWS: Smithy (com.amazonaws.ecrpublic) models Registry$registryUri as @required with the doc "The URI of a public registry. The URI contains a universal prefix and the registry alias", and Repository$repositoryUri as "The URI for the repository. You can use this URI for container image push and pull operations"; RegistryAlias$primaryRegistryAlias is documented as the alias "displayed in both the repository URL and the image URI used in the docker pull commands on the Amazon ECR Public Gallery". The model constrains the member only as a Url, so the FORM is AWS's documented/recorded behaviour: the universal prefix is the two fixed leading labels `public` and `ecr`, so registryUri is `public.ecr.<dns suffix>/<primary registry alias>` and repositoryUri is `public.ecr.<dns suffix>/<primary registry alias>/<repository name>` — i.e. repositoryUri == registryUri + '/' + repositoryName, with the nested path of a slash-containing repository name preserved verbatim. Only the two leading labels are fixed text; the serving domain, any port, the alias, the account id and the repository name are per-environment/per-request values and are not part of the requirement.

Emulator: the emulator publishes the bare authority the request arrived on, with no `public.ecr.` labels. Replay observed `registryUri` = `<host>:<port>/<alias>` (e.g. a value of the form `127.0.0.1:34361/n7v9k4n5`) and `repositoryUri` = `<host>:<port>/<alias>/<name>` (e.g. `127.0.0.1:45493/n7v9k4n5/<repo>`), on CreateRepository's answer, on DescribeRepositories and on DescribeRegistries. The host, port, alias and repository suffix are per-run values and are NOT the defect; the absent two leading prefix labels are. The checks' host test only requires `labels[:2] == ["public","ecr"]` followed by a non-empty domain, so it accepts any serving domain and port — the only thing graded is the universal prefix. The alias/name path portion the emulator produces is already correct.

Why: a client relying on AWS's behaviour cannot distinguish this value from a private-ECR or arbitrary-registry address. Anything that parses an ECR Public reference (gallery links, `docker pull` reference composition, policy or config keyed on `public.ecr.`, code that reconstructs a public repository from registryUri + '/' + name) fails on a value that announces no public registry, and a caller that round-trips the URI it was handed into a reference parser written against AWS resolves no registry at all.

Fix: the published-address composition in the ecr-public state's registry-address module (published_gallery_authority / registry_uri / repository_uri), used by the create/describe/delete repository handlers and the DescribeRegistries handler, must lead the published authority with this service's own public/ecr labels (`public.ecr.<the domain this emulator is served at>`), and the gallery read path (reference parsing / "names this emulator" test) must accept the prefixed form it then publishes, so the address published is also the address answered at.

Related, and NOT covering these checks: open issue 20261129T234638Z-ecr-public-iam-ecr-public-repositoryuri-and-registryuri-omit-the-ecr.md describes the same composition but carries only the replay key of ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action; the three ecr-public checks below are not owned by it. The open ecr (private) authority issues (20261124T024116Z, 20261127T234055Z, 20261129T200734Z) are a different service and crate and do not name ecr-public.

Traces (examples, all three fail on the first authority assertion they reach):
- ecr-public.describe-registries-alias-record-is-fully-populated — DescribeRegistries registryUri
- ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless — CreateRepository/DescribeRepositories repositoryUri (flat and slash-nested names)
- ecr-public.server-side-repository-uri-server-assigned — CreateRepository's server-assigned repositoryUri

## Evidence
Failing checks and their assertions (status 200 in every case — the divergence is the value, not a refusal):

1) [mismatch] ecr-public.describe-registries-alias-record-is-fully-populated
   assert _public_ecr_host(host) and path == alias, (registry["registryUri"], alias)
   AssertionError: ('127.0.0.1:34361/n7v9k4n5', 'n7v9k4n5')
   Expected (form): registryUri = public.ecr.<served domain>[:<port>]/<primary alias>
   Actual   (form): registryUri = <served host>[:<port>]/<primary alias>
   (The same check also requires repositoryUri == registryUri + '/' + name, which holds only once the prefix is present on both.)

2) [mismatch] ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless
   assert _public_ecr_host(host) and path == f"{alias}/{name}", uri
   AssertionError: 127.0.0.1:45493/n7v9k4n5/sim2real-behav-ecrpub-repo-5c8745d09d03
   Expected (form): repositoryUri = public.ecr.<served domain>[:<port>]/<alias>/<name>
   Actual   (form): repositoryUri = <served host>[:<port>]/<alias>/<name>

3) [mismatch] ecr-public.server-side-repository-uri-server-assigned
   assert _public_ecr_host(host), f"expected a public.ecr.<domain> host before the path, got {uri!r}"
   AssertionError: expected a public.ecr.<domain> host before the path, got '127.0.0.1:35857/n7v9k4n5/sim2real-behav-ecrpub-uri-7b2f8ac06126'

Host predicate used by all three: labels[:2] == ["public", "ecr"] and len(labels) > 2 and all(labels[2:]) — any domain/port after the prefix is accepted.

Smithy grounding: Registry$registryUri (@required, Url) doc "The URI of a public registry. The URI contains a universal prefix and the registry alias"; Repository$repositoryUri (Url) doc "The URI for the repository. You can use this URI for container image push and pull operations"; RegistryAlias$primaryRegistryAlias doc "displayed in both the repository URL and the image URI used in the docker pull commands on the Amazon ECR Public Gallery". The per-run host, port, alias (n7v9k4n5) and repository suffixes above are environment values, not requirements.

## Steps to Reproduce
1. Boot the emulator and point an ecr-public client at it (the control plane is us-east-1 only).
2. ecr_public.create_repository(repositoryName=<name>) — read repository.repositoryUri from the answer.
3. ecr_public.describe_registries() — read registries[0].registryUri and the alias flagged primaryRegistryAlias.
4. Split each value on the first '/': the authority must begin with the labels `public.ecr.` followed by the domain the emulator is served at (port allowed); the path must be `<primary alias>` for the registry and `<primary alias>/<name>` for the repository. Observed: the authority is the bare serving host:port with no `public.ecr.` labels.
5. ecr_public.describe_repositories(repositoryNames=[<name>]) and delete_repository(repositoryName=<name>, force=True) — both echo the same unprefixed authority.
6. Repeat step 2 with a slash-nested name (e.g. `<prefix>/team/app`): the nested path survives, but the prefix is still missing, so the URI still carries only three slashes instead of four.
7. Check that repositoryUri == registryUri + '/' + repositoryName: it holds, so both sides must be fixed together.
