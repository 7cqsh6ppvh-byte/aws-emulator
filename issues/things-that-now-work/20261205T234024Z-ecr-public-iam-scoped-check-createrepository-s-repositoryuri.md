Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action
Issue-Key: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action|run#30|AssertionError|assert _public_ecr_host(host) and path.count("/") >= 1, (
Issue-Commit: 16915e9899ba0755211c74be1ace0f6b0ed78ab1

# ECR Public (IAM-scoped check): CreateRepository's repositoryUri is the emulator's host:port, not public.ecr.<domain>/<alias>/<name>

> _Note: this issue was identified against the code base at commit `16915e9899ba0755211c74be1ace0f6b0ed78ab1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
Cause 1 of 1: the repositoryUri returned by CreateRepository is built from the emulator's listening host:port instead of the ECR Public universal prefix, which fails the cross-service IAM check at the point where it validates the repository shape the authorized principal created. Failing check: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action. This is the SAME root cause as the ecr-public issue filed in this same sweep (registryUri/repositoryUri prefix); it is filed separately only because it is listed under a different service heading and should be closed together with it. The IAM authorization behavior the check targets (a policy omitting ecr-public:CreateRepository blocking only that action) passed up to this assertion — the failure is purely the URI shape.

AWS: Smithy (com.amazonaws.ecrpublic): Repository.repositoryUri targets Url, "The URI for the repository. You can use this URI for container image push and pull operations."; Registry.registryUri is @required and "contains a universal prefix and the registry alias"; RegistryAlias.primaryRegistryAlias is the alias "displayed in both the repository URL and the image URI". So repositoryUri = public.ecr.<domain>/<primary-alias>/<repositoryName>: the host's first two DNS labels are literally `public` and `ecr`, followed by the partition's non-empty domain, with no port, no account id, no `dkr` label and no region label.

Emulator: CreateRepository returns '127.0.0.1:35195/n7v9k4n5/<repositoryName>' — the bound listener address replaces the `public.ecr.<domain>` prefix. The alias and name segments are correct. The literal host and port vary per run and are not themselves the requirement; the leading `public.ecr.` labels and the absence of a port are.

Why: a client that composed a docker push/pull target from this repositoryUri gets an image reference that cannot resolve against ECR Public, and any consumer that parses the URI to recover the registry alias or to tell public ECR from private ECR mis-reads it.

Fix: the ecr-public repository/registry URI builder shared by the Repository and Registry serializers (CreateRepository, DescribeRepositories, DeleteRepository, DescribeRegistries) — emit the configured ECR Public universal prefix `public.ecr.<domain>` rather than the request Host / bound socket address, and append no port.

Traces: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action.

## Evidence
Expected (AWS): repositoryUri = "public.ecr.<domain>/<alias>/<repositoryName>".

Actual (emulator), check ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action line 258:
AssertionError: the repository's URI is '127.0.0.1:35195/n7v9k4n5/sim2real-behav-ecrpub-iamrepo-d7206c0aa90a'; an ECR Public repository is public.ecr.<domain>/<alias>/<name>

The host:port value is per-run and illustrative; the divergence is the missing `public.ecr.<domain>` prefix.

## Steps to Reproduce
1. Create an IAM user with an inline policy allowing ecr-public:DescribeRepositories, ecr-public:GetAuthorizationToken and sts:GetServiceBearerToken, plus an access key.
2. With admin credentials, CreateRepository(repositoryName="some-repo") against the emulator's ecr-public endpoint (us-east-1).
3. Read repository.repositoryUri from the response.
4. Observe it begins with the emulator's host:port instead of `public.ecr.<domain>`; expected `public.ecr.<domain>/<alias>/some-repo` where <alias> is the primaryRegistryAlias from DescribeRegistries.
