Issue-Source: trace-sweep-divergence
Issue-Trace: api-image-layer-upload-and-push-workflow
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: api-image-layer-upload-and-push-workflow api-multi-repository-isolation api-repository-creation-catalog-lifecycle api-repository-policy-management api-repository-uri-arn-alias-scoped-regionless api-resource-tagging-workflow api-repository-deletion-and-non-empty-error-paths ecr-public-describe-repositories-max-results-pagination api-registry-level-operations-and-authorization
Issue-Shape-Id: com.amazonaws.ecrpublic#SpencerFrontendService
Issue-Key: ecr-public|CreateRepository|2xx->2xx|$.repository.repositoryUri
Issue-Key: ecr-public|DeleteRepository|2xx->2xx|$.repository.repositoryUri
Issue-Key: ecr-public|DescribeRepositories|2xx->2xx|$.repositories[*].repositoryUri
Issue-Key: ecr-public|DescribeRegistries|2xx->2xx|$.registries[*].registryUri
Issue-Commit: 8bf7c153ac51c318416926f03e1110d6adb8cdd6

# ECR Public wire: repository and registry URIs carry the emulator's listener domain and port instead of the public.ecr.aws universal prefix

> _Note: this issue was identified against the code base at commit `8bf7c153ac51c318416926f03e1110d6adb8cdd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
Every ECR Public URI the emulator mints on the wire is built from the host it happens to be reached on: it emits the two leading labels `public` and `ecr` but then substitutes its own local domain and appends its bound TCP port, producing a registry component of the form `public.ecr.<local-domain>:<port>` instead of the ECR Public universal prefix. All five causes below are one root cause in one URI-minting helper, but each is a distinct operation/response path and each must be re-replayed before this is closed.

AWS (all causes): Smithy com.amazonaws.ecrpublic — Registry.registryUri is @required, target Url, documented "The URI of a public registry. The URI contains a universal prefix and the registry alias." Repository.repositoryUri targets Url, documented "The URI for the repository. You can use this URI for container image push and pull operations." RegistryAlias.primaryRegistryAlias is documented as the alias that "is displayed in both the repository URL and the image URI used in the docker pull commands". ECR Public is a single global registry addressed by alias, never by account id, region or port, so the shape AWS returns is:
  registryUri   = public.ecr.<partition-domain>/<primary-alias>
  repositoryUri = public.ecr.<partition-domain>/<primary-alias>/<repositoryName>
The registry component is the fixed ECR Public service host — labels `public`.`ecr` followed by the partition's own domain (`aws` in the aws partition, i.e. `public.ecr.aws`), with NO port, no account id, no `dkr` label and no region label. In the requirement, `public.ecr.` plus the partition domain is FIXED TEXT; only the alias and repository-name path segments are values taken from registry state and the request. The alias and port values in the recordings (`a6g2m9v2` vs the emulator's `n7v9k4n5`, ports 42581/45429/43651) are per-environment and are NOT part of the requirement.

Emulator (all causes): the registry component is `public.ecr.localhost:<bound-port>` — the partition domain is replaced by the emulator's own local hostname and the listener port is appended into the registry component of the image name. The alias segment and the repository-name segment (including slash-nested names) are placed correctly after it; only the prefix is wrong. Status stays 200 in every cause, so clients see a success with an unusable URI.

Why (all causes): clients build `docker push` / `docker pull` targets and image references straight out of repositoryUri, and derive the registry alias by splitting registryUri after the universal prefix. A registry component carrying a local domain and an embedded port yields an image reference no registry client can resolve against ECR Public, breaks the `repositoryUri == registryUri + '/' + repositoryName` relation consumers rely on, and defeats the common prefix test used to tell public ECR from private ECR. Because the value varies with where the emulator listens, anything persisting a repositoryUri (manifests, task definitions, CI config) records an address that is invalid in any other environment.

Fix (all causes): the single ecr-public URI construction helper used by the Registry and Repository serializers. It must emit the fixed ECR Public universal prefix `public.ecr.<partition-domain>` derived from the target's configured partition/domain, and must never read the request Host header or the bound socket address, and must never append a port. The alias and name segments already appended after the prefix are correct and should be left alone. repositoryArn is correct in these runs; the defect is confined to the URI prefix.

Cause 1 of 5 — CreateRepository.repository.repositoryUri. Fixture api-image-layer-upload-and-push-workflow, step setup#1. Expected `public.ecr.aws/<alias>/<repositoryName>`, got `public.ecr.localhost:<port>/<alias>/<repositoryName>`. 8 steps in the cluster across api-image-layer-upload-and-push-workflow, api-multi-repository-isolation, api-repository-creation-catalog-lifecycle, api-repository-policy-management, api-repository-uri-arn-alias-scoped-regionless and api-resource-tagging-workflow.

Cause 2 of 5 — DeleteRepository.repository.repositoryUri. Fixture api-image-layer-upload-and-push-workflow, step teardown#17. The deletion echo of the repository carries the same wrong prefix at $.repository.repositoryUri; 8 steps in the cluster, including the non-empty-error teardown paths in api-repository-deletion-and-non-empty-error-paths.

Cause 3 of 5 — DescribeRepositories list entries, multi-repository page. Fixture api-multi-repository-isolation, step task#11. Both $.repositories[0].repositoryUri and $.repositories[1].repositoryUri carry the wrong prefix, so EVERY element of the list is serialized through the same helper, not just the first.

Cause 4 of 5 — DescribeRepositories single-entry / paginated responses. Fixture api-multi-repository-isolation, step task#14. $.repositories[0].repositoryUri carries the wrong prefix on the single-repository and maxResults-paginated reads (also ecr-public-describe-repositories-max-results-pagination task#3/#4 and api-repository-creation-catalog-lifecycle task#2).

Cause 5 of 5 — DescribeRegistries.registries[0].registryUri. Fixture api-registry-level-operations-and-authorization, step task#3. Expected `public.ecr.<domain>/<primary-alias>` (the fixture asserts the shape, not a literal), got `public.ecr.localhost:<port>/<alias>`. This is the aliasless-path twin of causes 1-4: the registry record itself advertises the local address, so even a client that recomputes repositoryUri from registryUri inherits the defect.

Related open issue: 20261205T234024Z-ecr-public-registryuri-and-repositoryuri-are-built-from.md describes the same root cause from the BEHAVIORAL corpus, but it carries only behavioral check ids and no wire replay keys, so none of the five wire clusters above are gated by it. This issue supplies those keys.

## Evidence
Replay of simparity-wire-aws-v1 (16 fixtures, 180 steps, 147 passed, 33 mismatched, score 81.7%). All five clusters are verdict=mismatch with expected_status 200 and actual_status 200 — body value divergence only.

Cause 1 — CreateRepository, api-image-layer-upload-and-push-workflow#setup#1:
  $.repository.repositoryUri: host_not_own — expected 'public.ecr.aws/a6g2m9v2/sim2real-probe-ecr-public-push-repo-02c1a31d', got 'public.ecr.localhost:42581/n7v9k4n5/sim2real-probe-ecr-public-push-repo-02c1a31d'
  affected_count 8: api-image-layer-upload-and-push-workflow#setup#1, api-multi-repository-isolation#setup#1, api-multi-repository-isolation#setup#2, api-repository-creation-catalog-lifecycle#setup#1, api-repository-policy-management#setup#1, api-repository-uri-arn-alias-scoped-regionless#task#2, api-repository-uri-arn-alias-scoped-regionless#task#4, api-resource-tagging-workflow#setup#1

Cause 2 — DeleteRepository, api-image-layer-upload-and-push-workflow#teardown#17:
  $.repository.repositoryUri: host_not_own — expected 'public.ecr.aws/a6g2m9v2/sim2real-probe-ecr-public-push-repo-02c1a31d', got 'public.ecr.localhost:42581/n7v9k4n5/sim2real-probe-ecr-public-push-repo-02c1a31d'
  affected_count 8: ...#teardown#17, api-multi-repository-isolation#task#12, api-multi-repository-isolation#teardown#15, api-repository-creation-catalog-lifecycle#teardown#8, api-repository-deletion-and-non-empty-error-paths#task#14, api-repository-deletion-and-non-empty-error-paths#task#23, api-repository-policy-management#teardown#11, api-resource-tagging-workflow#teardown#11

Cause 3 — DescribeRepositories, api-multi-repository-isolation#task#11:
  $.repositories[0].repositoryUri: host_not_own — expected 'public.ecr.aws/a6g2m9v2/sim2real-probe-ecr-public-frontend-repo-27ed4f43', got 'public.ecr.localhost:45429/n7v9k4n5/sim2real-probe-ecr-public-frontend-repo-27ed4f43'
  $.repositories[1].repositoryUri: host_not_own — expected 'public.ecr.aws/a6g2m9v2/sim2real-probe-ecr-public-backend-repo-27ed4f43', got 'public.ecr.localhost:45429/n7v9k4n5/sim2real-probe-ecr-public-backend-repo-27ed4f43'
  affected_count 2: api-multi-repository-isolation#task#11, ecr-public-describe-repositories-max-results-pagination#task#5

Cause 4 — DescribeRepositories, api-multi-repository-isolation#task#14:
  $.repositories[0].repositoryUri: host_not_own — expected 'public.ecr.aws/a6g2m9v2/sim2real-probe-ecr-public-backend-repo-27ed4f43', got 'public.ecr.localhost:45429/n7v9k4n5/sim2real-probe-ecr-public-backend-repo-27ed4f43'
  affected_count 5: api-multi-repository-isolation#task#14, api-repository-creation-catalog-lifecycle#task#2, api-repository-deletion-and-non-empty-error-paths#task#12, ecr-public-describe-repositories-max-results-pagination#task#3, ecr-public-describe-repositories-max-results-pagination#task#4

Cause 5 — DescribeRegistries, api-registry-level-operations-and-authorization#task#3:
  $.registries[0].registryUri: host_not_own — expected '<shaped-not-asserted>' (fixture asserts the public.ecr.<domain>/<alias> shape), got 'public.ecr.localhost:43651/n7v9k4n5'
  affected_count 2: api-registry-level-operations-and-authorization#task#3, api-repository-uri-arn-alias-scoped-regionless#task#1

The alias values (a6g2m9v2 / n7v9k4n5), repository name suffixes and ports (42581, 45429, 43651) are per-run and illustrative; the asserted requirement is the fixed `public.ecr.<partition-domain>` registry component with no port.

## Steps to Reproduce
1. Boot the emulator and point an ecr-public client (region us-east-1) at it.
2. CreateRepository(repositoryName="some-repo") and read $.repository.repositoryUri — observe `public.ecr.localhost:<port>/<alias>/some-repo` instead of `public.ecr.aws/<alias>/some-repo` (cause 1, api-image-layer-upload-and-push-workflow#setup#1).
3. DescribeRepositories() with two repositories present and read $.repositories[*].repositoryUri — every element carries the same prefix (cause 3, api-multi-repository-isolation#task#11); repeat with repositoryNames=["some-repo"] and with maxResults paging for cause 4 (api-multi-repository-isolation#task#14).
4. DescribeRegistries() and read $.registries[0].registryUri — `public.ecr.localhost:<port>/<alias>` instead of `public.ecr.aws/<alias>` (cause 5, api-registry-level-operations-and-authorization#task#3).
5. DeleteRepository(repositoryName="some-repo", force=true) and read $.repository.repositoryUri in the echo — same wrong prefix (cause 2, api-image-layer-upload-and-push-workflow#teardown#17).
6. Re-replay all five fixture#step bindings after the fix; a fix verified only on CreateRepository leaves the Describe/Delete serializers unexercised.
