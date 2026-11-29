Issue-Source: trace-sweep-divergence
Issue-Trace: api-image-push-via-layer-upload
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: api-image-push-via-layer-upload api-image-scanning-and-findings api-immutable-tag-conflict-and-image-deletion api-lifecycle-policy-preview-and-apply api-registry-policy-and-scanning-configuration api-repository-lifecycle-with-policy-and-tags ecr-duplicate-push-and-tag-based-storage-class-update ecr-image-and-repo-not-found-errors ecr-image-lookup-errors ecr-image-push-and-inspect ecr-immutable-tag-conflict ecr-layer-upload-lifecycle-and-errors ecr-multi-image-isolation-in-shared-repository ecr-push-multi-layer-image ecr-put-image-missing-layers-error ecr-put-image-missing-layers-error-then-recover ecr-repository-create-verify-delete ecr-repository-explicit-mutable-tags-defaults-read-back-tag-change-remove-last-and-not-found ecr-repository-immutable-aes256-scan-off-own-account-policy-and-lifecycle-round-trip ecr-repository-lifecycle-and-errors ecr-repository-pagination-and-scoping-conflict
Issue-Shape-Id: com.amazonaws.ecr#AmazonEC2ContainerRegistry_V20150921
Issue-Key: ecr|CreateRepository|2xx->2xx|$.repository.repositoryUri
Issue-Key: ecr|DeleteRepository|2xx->2xx|$.repository.repositoryUri
Issue-Key: ecr|DescribeRepositories|2xx->2xx|$.repositories[*].repositoryUri
Issue-Commit: 8565bd0ec89e2366fe173af47a88d7e42266b5ba

# ecr: repositoryUri is published on the unserved .localhost zone instead of the registry DNS authority

> _Note: this issue was identified against the code base at commit `8565bd0ec89e2366fe173af47a88d7e42266b5ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
4 net-new causes, one per replay divergence cluster, all of them the SAME underlying defect surfacing on every Repository-shaped response: the authority the emulator writes into Repository.repositoryUri ends in the '.localhost' zone instead of the registry DNS suffix AWS uses, and that host is not an address the emulator is reached on. None of the four clusters is marked stub_path or owned_by in the replay report, so none of them is covered by an existing issue's replay key. A fixer must close all four before submitting.

Cause 1 of 4: CreateRepository's response repository.repositoryUri.
AWS: Smithy (com-amazonaws-ecr-amazonec2containerregistry-v20150921): CreateRepository -> CreateRepositoryResponse.repository: Repository; Repository.repositoryUri is documented as "The URI for the repository. You can use this URI for container image push and pull operations." The URI's authority is the caller's registry DNS name — <registryId>.dkr.ecr.<region>.amazonaws.com — and its path is /<repositoryName>. The fixed part of that template is the '.dkr.ecr.' label and the '.amazonaws.com' (partition DNS) suffix; the registryId, region and repositoryName are values taken from the request and from the account/region of the call. The URI must simultaneously (a) carry that registry identity and (b) be an address the serving endpoint actually answers on, since AWS documents it as usable for push and pull.
Emulator: CreateRepository answers 200, but repositoryUri's authority ends in '.localhost' — the replay reports expected '<registryId>.dkr.ecr.<region>.amazonaws.com/<repositoryName>' and got '<registryId>.dkr.ecr.<region>.localhost/<repositoryName>' (verdict host_not_own). The zone label is wrong and nothing is served on that name; the emulator for this run accepts connections only on its loopback data listener (127.0.0.1:42209).
Why: a client that does exactly what the model documents — take repositoryUri from the create response and hand it to a container client for docker login/push/pull, or pin it as an ECS/EKS/Batch task image — gets a name that resolves to no registry. The call succeeded, so there is no error for the client to react to; the failure shows up later as a name-resolution or connect failure, and the emulator cannot be used for any push/pull flow.
Fix: the ECR registry-URI construction shared by every Repository serializer (the CreateRepository handler/serializer and whatever computes the registry host for the account/region), plus the listener/host advertisement so the registry authority is a host the emulator answers on. The registry-identity layout must survive the change: replacing it with a bare host:port fixes reachability and re-breaks identity, which is the opposite divergence several earlier issues recorded.
Traces: api-image-push-via-layer-upload#setup#1 (cluster representative; 20 affected steps across api-image-scanning-and-findings, api-immutable-tag-conflict-and-image-deletion, api-lifecycle-policy-preview-and-apply, api-registry-policy-and-scanning-configuration, api-repository-lifecycle-with-policy-and-tags, ecr-duplicate-push-and-tag-based-storage-class-update, ecr-image-and-repo-not-found-errors, ecr-image-lookup-errors, ecr-image-push-and-inspect, ecr-immutable-tag-conflict, ecr-layer-upload-lifecycle-and-errors, ecr-multi-image-isolation-in-shared-repository, ecr-push-multi-layer-image, ecr-put-image-missing-layers-error, ecr-put-image-missing-layers-error-then-recover, ecr-repository-create-verify-delete, ecr-repository-explicit-mutable-tags-..., ecr-repository-immutable-aes256-..., ecr-repository-lifecycle-and-errors).

Cause 2 of 4: DeleteRepository's echoed repository.repositoryUri.
AWS: Smithy: DeleteRepository -> DeleteRepositoryResponse.repository: Repository. The deleted repository is echoed back with the same Repository shape, so repositoryUri carries the same '<registryId>.dkr.ecr.<region>.amazonaws.com/<repositoryName>' authority as on create.
Emulator: DeleteRepository answers 200 with repositoryUri on the '<registryId>.dkr.ecr.<region>.localhost' authority (host_not_own).
Why: a client that records the deleted repository's URI (for audit, for cache invalidation, or to assert the identity it just removed) stores an identity that names no AWS registry and will never match the URI of a repository recreated through a corrected path.
Fix: the DeleteRepository handler/serializer must use the same corrected registry-URI construction as cause 1 rather than re-deriving the host.
Traces: api-image-push-via-layer-upload#teardown#14 (cluster representative; 20 affected steps, including ecr-repository-create-verify-delete#task#4 and ecr-image-push-and-inspect#task#12).

Cause 3 of 4: DescribeRepositories' repositories[*].repositoryUri on a single-repository read-back.
AWS: Smithy: DescribeRepositories -> DescribeRepositoriesResponse.repositories: RepositoryList of Repository. Every element's repositoryUri carries the registry DNS authority; a read-back of a repository must publish the same URI the create returned.
Emulator: DescribeRepositories answers 200 with repositories[0].repositoryUri on the '.localhost' zone (host_not_own), matching the create-path defect.
Why: the documented discovery path for an existing repository's push/pull address is DescribeRepositories. A client that resolves a repository by name and then dials the URI it published cannot reach the registry, and a client that compares the described URI against a URI built from the registry DNS name sees them differ.
Fix: the DescribeRepositories read path must serialize repositoryUri through the same corrected registry-URI construction (it is the same Repository serializer as cause 1).
Traces: api-repository-lifecycle-with-policy-and-tags#task#2 (cluster representative; 6 affected steps, including ecr-repository-create-verify-delete#task#3 and ecr-repository-immutable-aes256-...#task#2 and #task#9).

Cause 4 of 4: DescribeRepositories' repositoryUri across a multi-element page.
AWS: as cause 3; every element of the page independently carries its own registry DNS authority with its own repositoryName in the path.
Emulator: a two-element DescribeRepositories page answers 200 with BOTH repositories[0].repositoryUri and repositories[1].repositoryUri on the '.localhost' zone (host_not_own on both keys), so the defect is per-element and not confined to the first element of a page.
Why: a client enumerating a registry (pagination/scoping flows) gets an unusable address for every repository it lists, not just the first, so no listing-driven push/pull or image-reference workflow can work.
Fix: same Repository serializer as causes 1 and 3 — the fix must apply to every element of the list, not to a single-item fast path.
Traces: ecr-repository-pagination-and-scoping-conflict#task#4 (cluster representative).

Relation to earlier issues: several open issues describe a repositoryUri defect but none carries these replay keys. 20261129T072206Z-codebuild-ecr-ecs-elbv2-logs-createrepository-publishes-repositoryuri.md is a BEHAVIORAL issue keyed on two check ids and describes exactly this '.localhost' authority; 20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261127T231533Z-ecr-ecs-logs-createrepository-s-repositoryuri-is-the--r2.md, 20261127T234055Z-ecr-describerepositories-serves-repositoryuri-as-the-emulator-s--r2.md and 20261127T202610Z-batch-ecr-lambda-logs-ecr-repositoryuri-carries-no-region-nor-registry-authority.md describe the OPPOSITE mode (a bare host:port authority with no registry identity). Fixing this must not reintroduce that one: both properties (registry-shaped identity and a served host) are required at once.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator (emulator_up=true, 536/592 steps passed, score 90.5%). All four clusters have stub_path="" and owned_by=[], i.e. not already filed.

[mismatch] service=ecr CreateRepository, expected 200 / actual 200 — fixture api-image-push-via-layer-upload step setup#1, 20 affected steps:
  $.repository.repositoryUri: host_not_own (expected '000000000000.dkr.ecr.us-west-2.amazonaws.com/sim2real-probe-ecr-ecr-repo-bab899a5', got '000000000000.dkr.ecr.us-west-2.localhost/sim2real-probe-ecr-ecr-repo-bab899a5')

[mismatch] service=ecr DeleteRepository, expected 200 / actual 200 — fixture api-image-push-via-layer-upload step teardown#14, 20 affected steps:
  $.repository.repositoryUri: host_not_own (expected '000000000000.dkr.ecr.us-west-2.amazonaws.com/sim2real-probe-ecr-ecr-repo-bab899a5', got '000000000000.dkr.ecr.us-west-2.localhost/sim2real-probe-ecr-ecr-repo-bab899a5')

[mismatch] service=ecr DescribeRepositories, expected 200 / actual 200 — fixture api-repository-lifecycle-with-policy-and-tags step task#2, 6 affected steps:
  $.repositories[0].repositoryUri: host_not_own (expected '000000000000.dkr.ecr.us-west-2.amazonaws.com/sim2real-probe-ecr-ecr-repo-d36f360b', got '000000000000.dkr.ecr.us-west-2.localhost/sim2real-probe-ecr-ecr-repo-d36f360b')

[mismatch] service=ecr DescribeRepositories, expected 200 / actual 200 — fixture ecr-repository-pagination-and-scoping-conflict step task#4:
  $.repositories[0].repositoryUri: host_not_own (expected '000000000000.dkr.ecr.us-west-2.amazonaws.com/sim2real-probe-ecr-pag-6b64f0c0', got '000000000000.dkr.ecr.us-west-2.localhost/sim2real-probe-ecr-pag-6b64f0c0')
  $.repositories[1].repositoryUri: host_not_own (expected '000000000000.dkr.ecr.us-west-2.amazonaws.com/sim2real-probe-ecr-pag-108a8a3b', got '000000000000.dkr.ecr.us-west-2.localhost/sim2real-probe-ecr-pag-108a8a3b')

Expected (AWS): Repository.repositoryUri = <registryId>.dkr.ecr.<region>.amazonaws.com/<repositoryName>, an authority that both names the caller's registry and is reachable for push/pull (Smithy doc on Repository.repositoryUri: "The URI for the repository. You can use this URI for container image push and pull operations.").

Actual (emulator): the same layout but anchored in the '.localhost' zone, which the emulator serves nothing on (its data listener for this run was 127.0.0.1:42209).

Fixed vs variable: the requirement is the '.dkr.ecr.' label plus the partition's DNS suffix in the authority and /<repositoryName> as the path, on a host the serving endpoint answers on. The registry id (000000000000), the region (us-west-2), the repository names (sim2real-probe-ecr-*) and the listener port in the lines above are per-run values from the request/environment, not part of the requirement.

## Steps to Reproduce
1. Point an AWS client at the emulator, noting the host:port it is actually reached on.
2. Call ecr:CreateRepository with a fresh repositoryName in us-west-2 and read repository.repositoryUri from the 200 response.
   -> AWS: authority is <registryId>.dkr.ecr.us-west-2.amazonaws.com, path /<repositoryName>.
   -> Emulator: authority is <registryId>.dkr.ecr.us-west-2.localhost — wrong zone, and nothing listens on it.
3. Call ecr:DescribeRepositories for that name, then again with two repositories present (no repositoryNames filter, maxResults>=2), and read repositories[*].repositoryUri.
   -> Emulator: every element carries the '.localhost' authority.
4. Call ecr:DeleteRepository on it and read repository.repositoryUri from the 200 response.
   -> Emulator: same '.localhost' authority.
5. Try to use any of those URIs as AWS documents (resolve/connect to the authority, docker login/push/pull, or pin it as a container image reference) -> the name resolves to no registry.
6. Re-replay the bundled fixture steps to confirm the fix: api-image-push-via-layer-upload#setup#1 (CreateRepository), api-image-push-via-layer-upload#teardown#14 (DeleteRepository), api-repository-lifecycle-with-policy-and-tags#task#2 (DescribeRepositories) and ecr-repository-pagination-and-scoping-conflict#task#4 (DescribeRepositories, two-element page).
