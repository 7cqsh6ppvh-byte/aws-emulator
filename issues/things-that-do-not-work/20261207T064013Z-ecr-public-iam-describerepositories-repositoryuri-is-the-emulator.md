Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action
Issue-Key: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action|run#30|AssertionError|assert _public_ecr_host(host) and path.count("/") >= 1, (
Issue-Commit: ce27716db548c44d204f324387b5ab57a1ba441f

# ecr-public__iam: DescribeRepositories' repositoryUri is the emulator's bare host:port, so a cross-principal ECR Public repository read never carries the public.ecr.<domain> universal prefix

> _Note: this issue was identified against the code base at commit `ce27716db548c44d204f324387b5ab57a1ba441f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRepositories

## Description
Cause 1 of 1: ECR Public's Repository.repositoryUri is minted from the emulator's own listening address instead of the ECR Public universal registry prefix, so the terminal read of the ecr-public/IAM authorization differential fails even though every authorization beat in that check behaves correctly (the read-only principal's DescribeRepositories/GetAuthorizationToken succeed, the CreateRepository without ecr-public:CreateRepository is refused with AccessDeniedException and the documented message, and the identical call succeeds once the action is added). Failing check: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action.

Related open issue: 20261205T234024Z-ecr-public-registryuri-and-repositoryuri-are-built-from.md describes the same root cause from the single-service ecr-public checks, and 20261206T070346Z-ecr-public-wire-repository-and-registry-uris-carry.md records it on the wire side; neither carries this cross-service check's replay key, so this check is still unaccounted for and is filed here with its own replay key. A fixer closing the URI-prefix defect should re-replay this check too.

AWS: ECR Public is one global registry per account addressed by a registry alias, never by account id and region. Smithy (com.amazonaws.ecrpublic): Repository.repositoryUri targets Url, documented "The URI for the repository. You can use this URI for container image push and pull operations."; Registry.registryUri is @required and documented "The URI of a public registry. The URI contains a universal prefix and the registry alias." The shape AWS serves is therefore repositoryUri = public.ecr.<domain>/<primary-alias>/<repositoryName>: the authority's first two DNS labels are literally `public` and `ecr`, followed by the partition's own non-empty domain (public.ecr.aws in the aws partition), with NO port, no account id, no `dkr` label and no region label — that `<acct>.dkr.ecr.<region>` form belongs to private ECR, which is why the ecr-public ARN's region field is empty (arn:aws:ecr-public::<acct>:repository/<name>). The repository name is the final path segment.

Emulator: DescribeRepositories answers 200 with a repository whose repositoryUri is the bound listener authority followed by the alias and the name — observed as '127.0.0.1:39183/n7v9k4n5/<repositoryName>'. The alias segment and the name segment are placed correctly; only the universal prefix is wrong. The literal host and port in that recording are environment-specific and are NOT the requirement: the requirement is the leading `public`.`ecr` labels plus a non-empty domain and no port.

Why: a client builds `docker push`/`docker pull` targets and image references straight out of repositoryUri. A bare host:port authority with no `public.ecr.` prefix produces an image reference no registry client can resolve against ECR Public, and it embeds a port into the registry component of an image name. Tooling that splits repositoryUri to recover the registry alias, or that tests for the ECR Public prefix to tell public from private ECR, mis-derives the alias or rejects the response; and a consumer checking repositoryUri == registryUri + '/' + repositoryName sees a pair that shifts with wherever the emulator happens to be listening. Here it also masks an otherwise-correct IAM authorization differential, so the check cannot reach its verdict.

Fix: the ecr-public Repository/Registry serializer's URI construction — the single helper that mints the registry prefix for repositoryUri on CreateRepository/DescribeRepositories/DeleteRepository and for registryUri on DescribeRegistries. It must emit the ECR Public universal prefix public.ecr.<domain> derived from the target's configured domain/partition, never the request Host header or the bound socket address, and must append no port; the alias and name segments appended after the prefix are already correct.

Traces: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action (DescribeRepositories read back by the harness principal after the scoped principal created the repository).

## Evidence
Expected (AWS): repositoryUri = "public.ecr.<domain>/<alias>/<repositoryName>" — authority's first two labels exactly `public`.`ecr`, then a non-empty domain, no port, no account id, no `dkr`, no region label; final path segment equal to the repository name.

Actual (emulator), from check ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action:
  AssertionError: the repository's URI is '127.0.0.1:39183/n7v9k4n5/sim2real-behav-ecrpub-iamrepo-f79fe6f1b95e'; an ECR Public repository is public.ecr.<domain>/<alias>/<name>
raised at `assert _public_ecr_host(host) and path.count("/") >= 1` where `_public_ecr_host` requires host.split('.')[:2] == ['public','ecr'] with a non-empty remaining domain.

The host:port and the alias/name values in that line are per-run and illustrative; the divergence is the missing `public.ecr.<domain>` universal prefix. Everything else in the check matched AWS: DescribeRepositories and GetAuthorizationToken were served for the read-only principal, CreateRepository was refused AccessDeniedException with "User: <arn> is not authorized to perform: ecr-public:CreateRepository on resource: arn:aws:ecr-public::<account>:repository/<name> because no identity-based policy allows the ecr-public:CreateRepository action", the denied repository read back RepositoryNotFoundException, and the same call succeeded after the action was added.

## Steps to Reproduce
1. Point an ecr-public client (region us-east-1) at the emulator.
2. Create an IAM user with an inline policy allowing only ecr-public:DescribeRepositories, ecr-public:GetAuthorizationToken and sts:GetServiceBearerToken, plus an access key, and sign a second ecr-public client with it.
3. Confirm the scoped principal's DescribeRepositories and GetAuthorizationToken succeed and its CreateRepository(repositoryName="some-repo") is refused AccessDeniedException naming ecr-public:CreateRepository.
4. Add ecr-public:CreateRepository to the same inline policy and repeat CreateRepository(repositoryName="some-repo") until it succeeds.
5. As the admin principal, call DescribeRepositories(repositoryNames=["some-repo"]) and read repositories[0].repositoryUri.
6. Observe the URI begins with the emulator's listening host:port (e.g. '127.0.0.1:39183/<alias>/some-repo') instead of 'public.ecr.<domain>/<alias>/some-repo'.
