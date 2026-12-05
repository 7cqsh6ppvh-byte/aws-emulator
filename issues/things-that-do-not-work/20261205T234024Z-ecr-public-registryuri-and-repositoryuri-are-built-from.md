Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public.describe-registries-alias-record-is-fully-populated ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless ecr-public.server-side-repository-uri-server-assigned
Issue-Shape-Id: com.amazonaws.ecrpublic#SpencerFrontendService
Issue-Key: ecr-public.describe-registries-alias-record-is-fully-populated|run#21|AssertionError|assert _public_ecr_host(host) and path == alias, (registry["registryUri"], alias)
Issue-Key: ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless|_assert_repository_shape#11|AssertionError|assert _public_ecr_host(host) and path == f"{alias}/{name}", uri
Issue-Key: ecr-public.server-side-repository-uri-server-assigned|run#7|AssertionError|assert _public_ecr_host(host), f"expected a public.ecr.<domain> host before the path, got {uri!r}"
Issue-Commit: 16915e9899ba0755211c74be1ace0f6b0ed78ab1

# ECR Public: registryUri and repositoryUri are built from the emulator's listening host:port instead of the ECR Public universal prefix public.ecr.<domain>

> _Note: this issue was identified against the code base at commit `16915e9899ba0755211c74be1ace0f6b0ed78ab1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
Cause 1 of 1: every ECR Public URI the emulator mints — Registry.registryUri from DescribeRegistries and Repository.repositoryUri from CreateRepository / DescribeRepositories / DeleteRepository — uses the emulator's own endpoint host (and port) in place of the ECR Public universal registry prefix. Failing checks: ecr-public.describe-registries-alias-record-is-fully-populated, ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless, ecr-public.server-side-repository-uri-server-assigned.

AWS: ECR Public is a single global registry per account, addressed by a public registry alias, not by account id and region. Smithy (com.amazonaws.ecrpublic): Registry.registryUri is @required, target Url, documented as "The URI of a public registry. The URI contains a universal prefix and the registry alias." Repository.repositoryUri targets Url and is documented as "The URI for the repository. You can use this URI for container image push and pull operations." RegistryAlias.primaryRegistryAlias is documented as the alias that "is displayed in both the repository URL and the image URI used in the docker pull commands". So the shape AWS returns is:
  registryUri   = public.ecr.<domain>/<primary-alias>
  repositoryUri = public.ecr.<domain>/<primary-alias>/<repositoryName>
The host is the ECR Public service host: the two leading DNS labels are literally `public` and `ecr`, followed by the partition's own non-empty domain (public.ecr.aws in the aws partition), with no port. It carries no account id, no `dkr` label and no region label — that `<acct>.dkr.ecr.<region>.<domain>/<name>` form is private ECR's, and the ecr-public ARN's region field is correspondingly empty (arn:aws:ecr-public::<acct>:repository/<name>).

Emulator: it returns the raw bound listener address followed by the alias and name, e.g. registryUri `127.0.0.1:39149/n7v9k4n5` and repositoryUri `127.0.0.1:44419/n7v9k4n5/<repositoryName>`. The alias segment and the repository-name segment (including slash-nested names) are correct; only the universal prefix is wrong. The literal host and port in those recordings are environment-specific and are NOT the requirement — the requirement is the leading `public.ecr.` labels plus a non-empty domain and no port. The repositoryArn is correct in these runs; the defect is confined to the URI prefix.

Why: clients build `docker push`/`docker pull` targets and image references directly out of repositoryUri. A bare host:port with no `public.ecr.` prefix yields an image reference that no registry client can resolve against ECR Public, and it silently embeds a port into the registry component of an image name. Tooling that splits registryUri to recover the registry alias (or that asserts the ECR Public prefix to distinguish public from private ECR) mis-derives the alias or rejects the response, and consumers that compare `repositoryUri == registryUri + '/' + repositoryName` see an inconsistent pair of fields because both are derived from an address that varies with where the emulator happens to listen.

Fix: the ecr-public URI construction used by the Repository and Registry serializers — the single helper that mints the registry prefix for DescribeRegistries' registryUri and for repositoryUri on CreateRepository, DescribeRepositories and DeleteRepository. It must emit the ECR Public universal prefix `public.ecr.<domain>` (derived from the target's configured domain/partition), not the incoming request's Host header or the bound socket address, and must not append a port. The alias and name segments already appended after the prefix are correct and should be left as-is.

Traces: ecr-public.server-side-repository-uri-server-assigned (CreateRepository repositoryUri), ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless (CreateRepository/DescribeRepositories/DeleteRepository repositoryUri, flat and slash-nested names), ecr-public.describe-registries-alias-record-is-fully-populated (DescribeRegistries registryUri and its agreement with repositoryUri).

## Evidence
Expected (AWS): registryUri = "public.ecr.<domain>/<alias>"; repositoryUri = "public.ecr.<domain>/<alias>/<repositoryName>" — host's first two labels exactly `public`.`ecr`, then a non-empty domain, no port, no account id, no `dkr`, no region label.

Actual (emulator):
- ecr-public.describe-registries-alias-record-is-fully-populated: AssertionError: ('127.0.0.1:39149/n7v9k4n5', 'n7v9k4n5') — registryUri host is the listener address, not public.ecr.<domain>.
- ecr-public.repository-uri-and-arn-are-alias-scoped-and-regionless: AssertionError: 127.0.0.1:44419/n7v9k4n5/sim2real-behav-ecrpub-repo-436d04f62337 at `assert _public_ecr_host(host) and path == f"{alias}/{name}"`.
- ecr-public.server-side-repository-uri-server-assigned: AssertionError: expected a public.ecr.<domain> host before the path, got '127.0.0.1:33049/n7v9k4n5/sim2real-behav-ecrpub-uri-972b4400069f'.

The alias (`n7v9k4n5`) and the repository name are placed correctly after the prefix; the host:port values differ per run and are illustrative only.

## Steps to Reproduce
1. Point an ecr-public client (region us-east-1) at the emulator.
2. CreateRepository(repositoryName="some-repo") and read repository.repositoryUri.
3. DescribeRegistries() and read registries[0].registryUri plus the alias flagged primaryRegistryAlias.
4. Observe both URIs start with the emulator's host:port instead of `public.ecr.<domain>`; expected `public.ecr.<domain>/<alias>` and `public.ecr.<domain>/<alias>/some-repo`.
5. DescribeRepositories(repositoryNames=["some-repo"]) and DeleteRepository(force=True) echo the same wrong prefix.
