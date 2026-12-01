Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action
Issue-Key: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action|run#30|AssertionError|assert _public_ecr_host(host) and path.count("/") >= 1, (
Issue-Commit: 538af8237c4f9cefb14aead3fff1877c7c8f1f36

# ecr-public: repositoryUri (and registryUri) omit the ECR Public universal prefix 'public.ecr.', so the published URI is not a public-registry URI

> _Note: this issue was identified against the code base at commit `538af8237c4f9cefb14aead3fff1877c7c8f1f36`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeRepositories

## Description
One net-new root cause in the ECR Public published-address composition.

Cause 1 of 1: the repository/registry URI this service publishes carries no ECR Public universal prefix.

AWS: `Repository$repositoryUri` is a value a container client DIALS — Smithy (ecr-public) documents it as "The URI for the repository. You can use this URI for container image push and pull operations", and `Registry$registryUri` as "The URI of a public registry. The URI contains a universal prefix and the registry alias". The model states no further constraint, so the FORM is AWS's documented/recorded behaviour: an ECR Public URI is `public.ecr.<dns suffix>/<registry alias>/<repository name>` — the two fixed labels `public` and `ecr` LEAD the authority, then the serving domain, then the alias and the repository name in the path. Those two leading labels are the fixed text of the requirement; the domain, any port, the alias and the repository name are values of the environment, the registry and the request, and are never part of the template. The emulator's own code states the same rule: `GALLERY_HOST_LABELS = ["public", "ecr"]` is documented as "The two fixed labels every ECR Public registry authority AWS publishes LEADS with ... what a client reads to tell a public registry URI apart from a private `<account>.dkr.ecr.<region>` one".

Emulator: `DescribeRepositories` reports — and `CreateRepository` composes — `repositoryUri` as the BARE authority the request arrived on, with no `public.ecr.` labels at all: `<host>[:<port>]/<alias>/<name>`. In replay the repository read back by a second principal carried `127.0.0.1:46273/n7v9k4n5/sim2real-behav-ecrpub-iamrepo-<suffix>` (the host, port, alias and suffix are per-run values; the defect is the absent prefix labels). `Registry$registryUri`, which the repository URI is appended to, has the same shape, since both are built from `published_gallery_authority`.

Why: a client cannot tell this value apart from a private ECR URI, and nothing that reasons about an ECR Public reference matches it — tooling that recovers the universal prefix to compose a `public.ecr.<suffix>/<alias>/<name>` pull reference, gallery links, and any policy/config keyed on `public.ecr.` all fail on a value that announces no public registry. A caller that round-trips the URI it was handed back into a reference parser written for AWS gets no registry at all.

Fix: the published-address composition in the ECR Public state's registry-address module — `published_gallery_authority` / `registry_uri` / `repository_uri` in `src/state/registry_address.rs`, used by the create and describe handlers — must lead the published authority with this service's own `GALLERY_HOST_LABELS` (`public.ecr.<the domain this emulator is served at>`) and the gallery must answer requests addressed there, rather than publishing the announced authority unprefixed. The reading side (`names_this_emulator` / `parse_gallery_reference`) has to accept the prefixed form it then publishes.

Related, and NOT covering this: the open issues on the PRIVATE `ecr` service's authority (20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261127T234055Z-ecr-describerepositories-serves-repositoryuri-as-the-emulator-s--r2.md, 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md) describe the `<registryId>.dkr.ecr.<region>` authority of a different service and a different crate; none names ecr-public or its `public.ecr.` prefix.

Traces: ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action (the check's last beat, a DescribeRepositories by a different principal, after the scoped CreateRepository was correctly denied and then allowed — every earlier beat passed).

## Evidence
Failing check: [mismatch] ecr-public__iam.iam-policy-without-create-repository-blocks-only-that-action

  AssertionError: the repository's URI is
  '127.0.0.1:46273/n7v9k4n5/sim2real-behav-ecrpub-iamrepo-a3a290834757'; an ECR Public
  repository is public.ecr.<domain>/<alias>/<name>

The check's host test is `labels[:2] == ["public", "ecr"] and len(labels) > 2` — it accepts ANY
domain after the two prefix labels (and the port with it), so the only thing it is grading is the
universal prefix. The alias/name path (`/<alias>/<name>`, ending in the repository name) is already
correct in the emulator.

Expected (form): repositoryUri = `public.ecr.<served domain>[:<port>]/<registry alias>/<repository name>`
Actual   (form): repositoryUri = `<served host>[:<port>]/<registry alias>/<repository name>`

The same composition is used on the create path, so CreateRepository's answer carries the same
value: services/service-com-amazonaws-ecrpublic-spencerfrontendservice/src/ops/create_repository.rs:303
`let registry_uri = store.registry_uri(&crate::state::published_gallery_authority(ctx));`, with
src/state/registry_address.rs:117 `published_gallery_authority` returning the announced authority
verbatim and :238 `registry_uri` appending only the alias. The module documents the omission as
deliberate ("a value nothing answers at moves no image bytes at all"), which is why this is filed as
a behaviour decision to revisit rather than a typo: the prefixed authority has to be both published
AND answered at.

## Steps to Reproduce
1. Create an IAM user with an inline policy allowing ecr-public:DescribeRepositories,
   ecr-public:GetAuthorizationToken, sts:GetServiceBearerToken and ecr-public:CreateRepository.
2. As that principal, ecr-public:CreateRepository(repositoryName=<name>) — note
   `repository.repositoryUri` in the answer.
3. As the harness/admin principal, ecr-public:DescribeRepositories(repositoryNames=[<name>]) and read
   `repositories[0].repositoryUri`.
4. Split on the first '/': the authority must begin with the labels `public.ecr.` followed by the
   domain this emulator is served at, and the path must be `<registry alias>/<name>`. Observed: the
   authority is the bare host:port with no `public.ecr.` labels.
5. Also read `Registry$registryUri` from DescribeRegistries — it is built from the same authority and
   shows the same omission.
