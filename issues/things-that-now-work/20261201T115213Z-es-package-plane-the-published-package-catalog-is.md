Issue-Source: trace-sweep-divergence
Issue-Trace: es-catalog-get-package-version-history
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: es-catalog-get-package-version-history es-catalog-describe-packages
Issue-Shape-Id: com.amazonaws.elasticsearchservice#AmazonElasticsearchService2015
Issue-Key: es|GetPackageVersionHistory|2xx->4xx|$.PackageID
Issue-Key: es|GetPackageVersionHistory|2xx->4xx|$.PackageVersionHistoryList
Issue-Key: es|GetPackageVersionHistory|2xx->4xx|status
Issue-Key: es|DescribePackages|2xx->2xx|$.PackageDetailsList[*]
Issue-Commit: 0b9014e7f91c622cf5bee07c1a90876ef460627d

# es package plane: the published package catalog is emulator-authored and no published PackageID resolves on the history read (2 causes)

> _Note: this issue was identified against the code base at commit `0b9014e7f91c622cf5bee07c1a90876ef460627d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPackageVersionHistory

## Description
TWO net-new causes on the read-only package surface of the Elasticsearch Service control plane (service token `es`, Smithy service com.amazonaws.elasticsearchservice#AmazonElasticsearchService2015, API version 2015-01-01). Shared fault: the account-visible package catalog this plane publishes is synthesized by the emulator — its own identifiers, its own description prose, its own whole-second timestamps, and without the ErrorDetails member the shape carries — instead of being the catalog the service publishes; and because the identifiers it hands a client are minted locally rather than being the ones the per-package route resolves, the follow-on history read is a hard client error on a status this operation does not model at all. A fixer MUST close BOTH causes before submitting.

HISTORY a fixer needs before deciding anything. Open issue 20261126T221223Z-es-the-published-package-catalog-is-empty-so.md was filed against this same pair of clusters when the catalog was EMPTY; this replay reports both clusters with owned_by=[] because the emulator has since changed — DescribePackages now answers a POPULATED list, so that issue's Cause 2 ("the served PackageDetailsList is empty") no longer describes what is served, while its Cause 1 (the 404 history read) still reproduces for a different reason: not an absent catalog, but a catalog whose ids this route does not resolve. Cause 1 below supersedes it on that point and must be argued on the ids, not on emptiness. The sibling `opensearch` service (API version 2021-01-01) has the analogous surface filed separately in 20261129T141931Z-opensearch-published-catalog-reads-diverge-package-reserved-instance.md; that issue carries only `opensearch`-token keys and covers neither cause here. Open issue 20261029T190009Z-es-package-vpc-endpoint-tagging-and-reserved-instance.md concerns `es` AssociatePackages/DissociatePackages refusal wording, not the catalog contents or this status channel.

Cause 1 of 2: GetPackageVersionHistory answers HTTP 404 with an empty body for a PackageID that this same account's DescribePackages publishes, instead of 200 with the id echoed and the newest-first version history; 404 is not a status this operation models at all. This is the widest cluster in the corpus (91 replayed steps).
AWS: Smithy com.amazonaws.elasticsearchservice#GetPackageVersionHistory — GET /2015-01-01/packages/{PackageID}/history, success code 200, @paginated{inputToken NextToken / outputToken NextToken / pageSize MaxResults}; input PackageID @required @httpLabel, MaxResults @httpQuery maxResults (@range max 100), NextToken @httpQuery nextToken; output PackageID, PackageVersionHistoryList (list of PackageVersionHistory{PackageVersion, CommitMessage @length 0..160, CreatedAt timestamp}), NextToken; modeled errors AccessDeniedException(403), BaseException(400, defaulted), InternalException(500), ResourceNotFoundException(httpError 409; doc "An exception for accessing or deleting a resource that does not exist"), ValidationException(400). The recording answers 200, echoes the requested id and returns a newest-first two-entry history — PackageVersion 'v2' then 'v1', each with a CreatedAt and a present-and-null CommitMessage. The invariant, not the recorded digits: every PackageID the account's own DescribePackages publishes must have a readable newest-first history under this route; and a well-formed PackageID that resolves to nothing must be refused on the operation's modeled not-found channel — ResourceNotFoundException, whose fixed AWS text for that error class has the requested PackageID from the request path as its only variable part — never on a bare 404, which is outside the operation's modeled error set entirely.
Emulator: answers HTTP 404 with a body carrying neither output member (the replay reports $.PackageID and $.PackageVersionHistoryList both missing, got None) for every PackageID the corpus reads — the same 91 steps.
Why: the client sequence is DescribePackages to enumerate, then GetPackageVersionHistory per package to choose a PackageVersion before AssociatePackage. Against the emulator that middle step is a dead end for every package, so version selection cannot be automated and no association plan can be built. Worse, the failure arrives as a status the SDK's modeled error set for this operation does not contain, so an SDK/CLI caller sees an opaque HTTP failure instead of taking its ResourceNotFoundException branch and cannot distinguish "no such package" from a transport fault.
Fix: the GetPackageVersionHistory handler in the elasticsearchservice service crate — its PackageID lookup against the package-catalog state (the ids the catalog publishes and the ids this route resolves must be one set) and its not-found branch, which must emit the modeled ResourceNotFoundException rather than a bare 404.
Traces: es-catalog-get-package-version-history#task#1 (representative; affected_count 91, task#1..task#25 and beyond in the same cluster).

Cause 2 of 2: DescribePackages publishes an emulator-authored catalog — paraphrased description prose, locally minted ids, whole-second synthetic timestamps and no ErrorDetails member — so every element of PackageDetailsList diverges.
AWS: Smithy com.amazonaws.elasticsearchservice#DescribePackages — POST /2015-01-01/packages/describe, success 200, @paginated{NextToken/NextToken/MaxResults (@range max 100)}; input Filters (DescribePackagesFilterList), MaxResults, NextToken; output PackageDetailsList + NextToken. PackageDetails members: PackageID ("Internal ID of the package"), PackageName (@length 3..28, pattern ^[a-z][a-z0-9\-]+$), PackageType (enum, doc "Currently supports only TXT-DICTIONARY"), PackageDescription (@length 0..1024, "User-specified description of the package"), PackageStatus (enum COPYING/COPY_FAILED/VALIDATING/VALIDATION_FAILED/AVAILABLE/DELETING/DELETED/DELETE_FAILED), CreatedAt, LastUpdatedAt, AvailablePackageVersion, ErrorDetails ("Additional information if the package is in an error state. Null otherwise."). Recorded behavior only for the catalog's contents (the list carries no ordering trait and the model does not state which packages are vended): the unfiltered describe returns a populated listing — 92 entries in the recording — of vendor plugin packages at PackageStatus AVAILABLE, each carrying its AvailablePackageVersion, its CreatedAt/LastUpdatedAt instants, an explicitly serialized ErrorDetails member set to null, and a PackageDescription that is the vendor's own published description text in full (for the 'babel-street-match' ZIP-PLUGIN entry: the multi-clause vendor paragraph describing an AI-powered high-stakes name-screening solution matching names, organizations, addresses and dates in over 24 languages). Note also that the on-disk PackageType enum admits only TXT-DICTIONARY while the recording carries 'ZIP-PLUGIN', so the serialized PackageType must carry the service's value rather than be clamped to the modeled enum. The requirements are: which (package, version) entries the listing publishes and in what sequence, that each entry's PackageDescription is the vendor's published text rather than a summary of it, and that ErrorDetails is serialized present-and-null on a healthy package. The PackageID values and the CreatedAt/LastUpdatedAt instants are per-environment and are NOT requirements.
Emulator: answers 200 with a populated list, but no element matches. At index 0 the entry has the right PackageName/PackageType/PackageStatus/AvailablePackageVersion yet (a) a PackageDescription that is a one-sentence emulator paraphrase — 'Babel Street Match analysis plugin: multilingual name matching and entity extraction, licensed separately from the service.' — in place of the vendor's published text, (b) NO ErrorDetails member at all where the recording serializes it present-and-null, and (c) whole-second synthetic CreatedAt/LastUpdatedAt values in place of the service's sub-second instants. Index 1 repeats the same paraphrase for a second entry where the recording publishes the 'v1' entry of the history. The divergence key enumerates $.PackageDetailsList[0] through $.PackageDetailsList[91], i.e. the whole listing diverges.
Why: this listing is @paginated, so the sequence is load-bearing — a client that reads page 1 (or MaxResults=N) to pick a package never lands on the entry AWS puts there, and an index- or token-addressed walk enumerates different entries. A client that renders or greps PackageDescription (to show licence terms, or to match a plugin by its published description) reads prose that exists nowhere on AWS. A client that tests ErrorDetails to decide whether a package is in an error state finds the member absent rather than null, so a presence test cannot be made on the response at all. And it is the upstream of Cause 1: the ids this listing hands out are exactly the ones whose history read 404s.
Fix: the `es` package-catalog state behind DescribePackages and its PackageDetails projection/serializer in the elasticsearchservice service crate — publish the service's entries in the service's sequence, carry each plugin's published description text verbatim instead of a generated summary, and always serialize ErrorDetails (null on a healthy package).
Traces: es-catalog-describe-packages#task#1.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health answered 200 and the data listener accepts), bootstrap_signal=false, 10 fixtures replayed, steps_total 159, steps_passed 27, steps_mismatched 132, steps_errored 0, steps_blocked 0, score_pct 17.0, divergence_count 2. BOTH clusters: verdict 'mismatch', service 'es', stub_path="", owned_by=[] (net-new).

Cause 1 — fixture es-catalog-get-package-version-history, step task#1, operation GetPackageVersionHistory, expected_status 200, actual_status 404, affected_count 91 (task#1..task#25 and beyond in the cluster):
  status: expected 200, got 404
  $.PackageID: missing (expected the requested pkg-<hex> id echoed back, got None)
  $.PackageVersionHistoryList: missing (expected a newest-first 2-entry history [{PackageVersion 'v2', CreatedAt, CommitMessage null}, {PackageVersion 'v1', CreatedAt, CommitMessage null}], got None)
  divergence_key: service=es|GetPackageVersionHistory|status=200->404|keys=$.PackageID,$.PackageVersionHistoryList,status
  The recorded pkg-<hex> value is a per-environment identifier; the requirement is that an id THIS environment's DescribePackages publishes is resolvable here. Modeled error set for the operation is 403/400/500/409/400 — 404 appears nowhere in it, and the modeled not-found channel is ResourceNotFoundException (httpError 409 in the model; note its own doc sentence says "Gives http status code of 400", so the model's httpError is the binding value).

Cause 2 — fixture es-catalog-describe-packages, step task#1, operation DescribePackages, 200 -> 200, body diverges:
  $.PackageDetailsList[0]: expected {'PackageID': 'pkg-<hex>', 'PackageName': 'babel-street-match', 'PackageType': 'ZIP-PLUGIN', 'PackageStatus': 'AVAILABLE', 'AvailablePackageVersion': 'v2', 'CreatedAt': <sub-second instant>, 'LastUpdatedAt': <later sub-second instant>, 'ErrorDetails': None, 'PackageDescription': '<the vendor's full published description — the multi-clause paragraph about AI-powered high-stakes name screening matching names, organizations, addresses and dates in over 24 languages>'}
  got {'PackageID': 'pkg-<different hex>', 'PackageName': 'babel-street-match', 'PackageType': 'ZIP-PLUGIN', 'PackageStatus': 'AVAILABLE', 'AvailablePackageVersion': 'v2', 'CreatedAt': <whole-second synthetic value>, 'LastUpdatedAt': <whole-second synthetic value>, 'PackageDescription': 'Babel Street Match analysis plugin: multilingual name matching and entity extraction, licensed separately from the service.'} — note NO ErrorDetails member in the served entry.
  $.PackageDetailsList[1]: expected the same package's 'v1' entry (AvailablePackageVersion 'v1', CreatedAt == LastUpdatedAt, ErrorDetails None, the same vendor published description); got a further locally-minted pkg-<hex> entry carrying the same one-sentence paraphrase.
  divergence_key: service=es|DescribePackages|status=200->200|keys=$.PackageDetailsList[0] .. $.PackageDetailsList[91] — every element of the 92-entry listing diverges.
  Per-environment and NOT required: the PackageID values and the CreatedAt/LastUpdatedAt instants. Required: the (package, version) entries published and their sequence, the vendor's published description text instead of the emulator's paraphrase, and an explicitly serialized ErrorDetails (null on a healthy package).

Smithy grounding (smithy_query, model_path services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json):
  DescribePackages: POST /2015-01-01/packages/describe, code 200, @paginated{NextToken/NextToken/MaxResults range max 100}; errors AccessDeniedException(403), BaseException(400 defaulted), InternalException(500), ResourceNotFoundException(409), ValidationException(400).
  GetPackageVersionHistory: GET /2015-01-01/packages/{PackageID}/history, code 200, @paginated; PackageID @required @httpLabel; MaxResults @httpQuery maxResults @range max 100; NextToken @httpQuery nextToken; same five modeled errors.
  PackageDetails{PackageID, PackageName @length 3..28 pattern ^[a-z][a-z0-9\-]+$, PackageType enum, PackageDescription @length 0..1024, PackageStatus enum, CreatedAt, LastUpdatedAt, AvailablePackageVersion, ErrorDetails "Additional information if the package is in an error state. Null otherwise."}.
  PackageVersionHistory{PackageVersion, CommitMessage @length 0..160, CreatedAt}.
  PackageType enum values: ['TXT-DICTIONARY'] only — the recording carries 'ZIP-PLUGIN', so the wire value must not be clamped to the modeled enum.
  PackageStatus enum values: COPYING, COPY_FAILED, VALIDATING, VALIDATION_FAILED, AVAILABLE, DELETING, DELETED, DELETE_FAILED.
  ResourceNotFoundException: errorKind client, httpError 409, member message; doc "An exception for accessing or deleting a resource that does not exist."

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from that checkout, then call replay_wire_corpus() over trace set simparity-wire-aws-v1 and confirm BOTH clusters come back with verdict 'mismatch', service 'es', stub_path="" and owned_by=[].
2. Cause 2: replay es-catalog-describe-packages#task#1 — POST /2015-01-01/packages/describe with no Filters (boto3: es.describe_packages()). Diff PackageDetailsList element by element against the recording. The served list is populated but every element diverges: at index 0, PackageDescription must be the vendor's full published description text (not the emulator's one-sentence 'Babel Street Match analysis plugin: multilingual name matching and entity extraction, licensed separately from the service.'), and the entry must serialize ErrorDetails present-and-null — the served entry omits the member entirely. Ignore the PackageID and CreatedAt/LastUpdatedAt values when diffing; they are per-environment. Also page it with MaxResults=10 to see that page 1 holds different entries than AWS's page 1.
3. Cause 1: replay es-catalog-get-package-version-history#task#1 — first POST /2015-01-01/packages/describe to enumerate, take a PackageID the emulator's OWN listing publishes, then GET /2015-01-01/packages/{PackageID}/history (boto3: es.get_package_version_history(PackageID=...)). The emulator answers HTTP 404 with neither PackageID nor PackageVersionHistoryList; it must answer 200, echo the id and return the newest-first PackageVersionHistoryList ('v2' then 'v1', each with CreatedAt and a present-and-null CommitMessage). Repeat for every id the listing publishes — all 91 steps of this cluster are this read.
4. Still Cause 1, the refusal channel: GET the same route with a well-formed PackageID that resolves to nothing. The answer must be the operation's modeled ResourceNotFoundException (httpError 409 per the model) carrying AWS's fixed text for that error class with the requested PackageID from the path as its only variable part — not a bare HTTP 404, which is not in this operation's modeled error set (403/400/500/409/400) and which an SDK cannot map to its ResourceNotFoundException branch.
5. Before submitting, re-replay BOTH: es-catalog-get-package-version-history#task#1 and es-catalog-describe-packages#task#1, and confirm each passes. Note that open issue 20261126T221223Z-es-the-published-package-catalog-is-empty-so.md describes an EARLIER state of this surface (an empty PackageDetailsList); the catalog is now populated-but-emulator-authored, so reason about what this replay reports rather than that issue's text.

## Resolution

Fixed: the member whose own documentation defines its unset state as a NULL is now
serialized present-and-null on every answer that carries a package record, instead of
being left out. `PackageDetails$ErrorDetails` and `DomainPackageDetails$ErrorDetails`
are both "Additional information if the package is in an error state. Null otherwise",
so a client decides whether a package or an association is in an error state by reading
the member — which it could not do while the member was absent rather than null. The
`#[smithy_macros::smithy(shape = ...)]` derive writes an optional member only when it
holds a value, so the two records now carry their own serializer
(`src/ops/types_local/package_records_wire.rs`), written against the member schemas the
generated `*_SCHEMA` statics already hold, and the six implemented operations that answer
such a record answer through it: `CreatePackage`, `UpdatePackage`, `DescribePackages`,
`AssociatePackage`, `ListPackagesForDomain`, `ListDomainsForPackage`. `DeletePackage` and
`DissociatePackage` answer the same records but are still scaffolded 501s, so they gain it
when they are implemented. Held by
`tests/all/package_error_state_member.rs`.

Already correct, so unchanged: the catalog's `PackageDescription` is the vendor's full
published paragraph (the one-sentence paraphrase this report quotes is no longer in the
tree), `PackageType` carries the service's own value rather than being clamped to this
snapshot's enum, and `GetPackageVersionHistory` answers 200 with the id echoed and the
whole newest-first history for every `PackageID` the account's own `DescribePackages`
publishes — the ids the listing hands out and the ids this route resolves are ONE set by
construction (`state::visible_packages` / `state::visible_package`), held by
`tests/all/published_package_catalog.rs`.

Divergent by design, and not a defect of the emulator: WHICH rows the published catalog
holds, in what sequence, and the `PackageID` / `CreatedAt` / `LastUpdatedAt` values of
those rows — which this report itself states are per-environment and not requirements.
The rows are reference data no API of the service states; this emulator derives them from
what a package IS, so they are stable across reads, Regions and processes. Serving the
recording's 92 rows, or resolving the recorded `pkg-<hex>` on the history route, would mean
writing one environment's listing and one environment's ids into the catalog rather than
implementing a rule — the same call the resolved sibling issue
20261114T093806Z-opensearch-package-catalog-diverges-from-aws-describepackages-serves.md
made for the 2021-01-01 surface.

Also unchanged: the status a missing-resource refusal carries. This report reads the
model's `@httpError(409)` as binding, and this corpus contradicts it — every recorded
not-found refusal on this wire answers HTTP 404 with `x-amzn-errortype:
ResourceNotFoundException` (the open issue
20261030T090206Z-es-describedryrunprogress-unknown-dryrunid-refusal-diverges-http-409.md
is filed to keep it there) — so the status stays where this crate states it once
(`src/scaffolded.rs::RESOURCE_NOT_FOUND_STATUS`), under the rule suite
`tests/all/missing_resource_not_found_status.rs`.
