Issue-Source: trace-sweep-divergence
Issue-Trace: opensearch-catalog-describe-packages
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearch-catalog-describe-packages opensearch-catalog-describe-reserved-instance-offerings opensearch-catalog-get-package-version-history opensearch-catalog-list-instance-type-details
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: opensearch|DescribePackages|2xx->2xx|$.PackageDetailsList[*]
Issue-Key: opensearch|DescribeReservedInstanceOfferings|2xx->2xx|$.ReservedInstanceOfferings[*]
Issue-Key: opensearch|GetPackageVersionHistory|2xx->4xx|$.PackageID
Issue-Key: opensearch|GetPackageVersionHistory|2xx->4xx|$.PackageVersionHistoryList
Issue-Key: opensearch|GetPackageVersionHistory|2xx->4xx|status
Issue-Key: opensearch|ListInstanceTypeDetails|2xx->2xx|$.InstanceTypeDetails[*]
Issue-Commit: 5034db0535983295b54cf0277a537a4d8fce7c73

# opensearch: 7 net-new causes — the published instance-type, reserved-instance and package catalogs are emulator-authored, and GetPackageVersionHistory refuses a published package id with 400

> _Note: this issue was identified against the code base at commit `5034db0535983295b54cf0277a537a4d8fce7c73`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInstanceTypeDetails

## Description
The opensearch crate's four published-catalog read paths (DescribePackages, DescribeReservedInstanceOfferings, GetPackageVersionHistory, ListInstanceTypeDetails) do not serve AWS's published catalogs. They serve an emulator-authored substitute instead: emulator-minted identifiers, reworded descriptive text, a stale legacy instance-type list, and — for GetPackageVersionHistory — no row at all, so a published package id is refused. 7 net-new causes, all in the `opensearch` service.

This bundle must close SEVEN causes before submitting. Several earlier issues on this surface (e.g. 20261203T115308Z-opensearch-published-catalog-plane-diverges-again-package-reserved.md, 20261129T141931Z-opensearch-published-catalog-reads-diverge-package-reserved-instance.md, 20261124T122846Z-opensearch-instance-type-and-reserved-instance-catalogs-serve.md) are RESOLVED and therefore cover none of what follows; no open issue carries these replay keys.

=== Cause 1 of 7: DescribePackages serves an emulator-authored package catalog ===
AWS: Smithy: DescribePackages, POST /2021-01-01/packages/describe, 200 DescribePackagesResponse.PackageDetailsList (list of PackageDetails); errors AccessDeniedException 403, ValidationException 400, ResourceNotFoundException 409, InternalException 500. The model does not state which packages the account can see, so recorded behavior only for the catalog contents: the recorded page is AWS's published plugin catalog, and every row carries the catalog's own values — the catalog-assigned PackageID (`pkg-<lowercase hex>`, matching the PackageID @pattern ^([FG][0-9]+)$|^(pkg-[a-f0-9]+)$), PackageName, PackageType, the vendor's PackageDescription text verbatim, PackageOwner, PackageStatus, EngineVersion, CreatedAt/LastUpdatedAt, AvailablePackageVersion, AvailablePackageConfiguration (ConfigurationRequirement, LicenseFilepath, LicenseRequirement, RequiresRestartForConfigurationUpdate) and AvailablePluginProperties (ClassName, Description, Name, UncompressedSizeInBytes, Version).
Emulator: answers 200, but every row of the page diverges (the cluster's key list spans PackageDetailsList[0]..[91]). For the same PackageName the emulator reports a different `pkg-<hex>` PackageID than the catalog assigned, a PackageDescription that is emulator-written prose rather than the vendor's published text, and no AvailablePackageConfiguration / AvailablePackageVersion / AvailablePluginProperties / EngineVersion / CreatedAt / LastUpdatedAt / PackageOwner at the published values.
Why: this is the only way a client discovers a package's id. A client that resolves a package by name here and then calls AssociatePackage, GetPackageVersionHistory or UpdatePackage with the returned PackageID is using an id the real catalog never issued, so the follow-on call cannot be made to match AWS. A client that gates on EngineVersion compatibility or on LicenseRequirement reads emulator text instead of the plugin's declared requirement.
Fix: the published-package catalog the DescribePackages handler reads — services/service-com-amazonaws-opensearch-amazonopensearchservice/src/ops/describe_packages.rs and the package table it is seeded from in that crate's state.
Traces: opensearch-catalog-describe-packages#task#1.

=== Cause 2 of 7: DescribeReservedInstanceOfferings serves an emulator-minted offering catalog ===
AWS: Smithy: DescribeReservedInstanceOfferings, GET /2021-01-01/opensearch/reservedInstanceOfferings, 200 DescribeReservedInstanceOfferingsResponse.ReservedInstanceOfferings; each ReservedInstanceOffering carries ReservedInstanceOfferingId (target GUID, @length 36, @pattern ^\p{XDigit}{8}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{4}-\p{XDigit}{12}$), InstanceType, Duration, FixedPrice, UsagePrice, CurrencyCode, PaymentOption and RecurringCharges; errors DisabledOperationException 409, ResourceNotFoundException 409, ValidationException 400, InternalException 500. The model does not state the catalog's contents, so recorded behavior only there: the recorded page is AWS's published offering catalog in the catalog's own ReservedInstanceOfferingId order, where an ALL_UPFRONT row carries a non-zero FixedPrice with a zero RecurringChargeAmount and a NO_UPFRONT row carries FixedPrice 0 with the whole price as an Hourly RecurringCharge.
Emulator: answers 200, but the entire list is synthesized — the cluster's key list spans ReservedInstanceOfferings[0] through [1439]. At index 0 the published offering (an ALL_UPFRONT c7i.xlarge.search 94608000s offering) is replaced by a NO_UPFRONT oi2.16xlarge.search row; at index 1 the published NO_UPFRONT or1.12xlarge.search row is replaced by an ALL_UPFRONT m4.4xlarge.search row with a different Duration. The ReservedInstanceOfferingId values are emulator-derived UUIDs, not the ids the catalog publishes.
Why: an offering id is the only input PurchaseReservedInstanceOffering takes, so no id a client obtained from AWS's catalog resolves here, and no id obtained here resolves against AWS. Any cost projection a client computes from FixedPrice/UsagePrice/PaymentOption is wrong for the instance type it names.
Fix: the reserved-instance-offering catalog behind the DescribeReservedInstanceOfferings handler (src/ops/describe_reserved_instance_offerings.rs and the offering table it is seeded from in the crate's state).
Traces: opensearch-catalog-describe-reserved-instance-offerings#task#1.

=== Cause 3 of 7: GetPackageVersionHistory refuses a published package id with HTTP 400 instead of returning its version history ===
AWS: Smithy: GetPackageVersionHistory, GET /2021-01-01/packages/{PackageID}/history, PackageID is a required httpLabel with @pattern ^([FG][0-9]+)$|^(pkg-[a-f0-9]+)$; success is 200 GetPackageVersionHistoryResponse echoing PackageID and carrying PackageVersionHistoryList, one PackageVersionHistory per version with CommitMessage, CreatedAt, PackageConfiguration and PluginProperties. The modelled refusals are ValidationException (400) for a malformed request and ResourceNotFoundException (409) for a package that does not exist; InternalException is 500.
Emulator: answers 400 for a pattern-valid, catalog-published PackageID, with neither PackageID nor PackageVersionHistoryList in the body — the replay records `status: expected 200, got 400`, `$.PackageID: missing`, `$.PackageVersionHistoryList: missing`. The recording for the same request is 200 with two history entries (PackageVersion 'v2' then 'v1', each with its PackageConfiguration and PluginProperties). The refusal follows from Cause 1: the package is absent from the emulator's catalog, so no version history exists to serve. The replay detail does not capture the 400's error code or message, so the requirement asserted here is the 200 response and its body; separately, AWS's not-found for this operation is ResourceNotFoundException at HTTP 409, never 400, so a 400 is the wrong status for a missing package even where a refusal is correct.
Why: the largest cluster in this bundle (90 affected steps). Package version enumeration is unavailable for every published package, so a client cannot pick a version to associate with a domain, and a client that distinguishes "bad request" (400) from "no such package" (409) is told the wrong one.
Fix: the package lookup in src/ops/get_package_version_history.rs together with the catalog it consults; the not-found path must raise ResourceNotFoundException (409), not a 400.
Traces: opensearch-catalog-get-package-version-history#task#1 (representative of 90 affected steps, task#1..task#90 of that fixture).

=== Cause 4 of 7: ListInstanceTypeDetails serves a stale legacy instance-type list (unfiltered engine-release reads) ===
AWS: Smithy: ListInstanceTypeDetails, GET /2021-01-01/opensearch/instanceTypeDetails/{EngineVersion}; EngineVersion is required with @length 14..18 and @pattern ^Elasticsearch_[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$; optional domainName, instanceType, retrieveAZs and maxResults (@range max 100) query members; 200 ListInstanceTypeDetailsResponse.InstanceTypeDetails, each row carrying InstanceType, EncryptionEnabled, CognitoEnabled, AppLogsEnabled, AdvancedSecurityEnabled, WarmEnabled, InstanceRole and AvailabilityZones; errors ValidationException 400, ResourceNotFoundException 409, InternalException 500. The model does not enumerate the catalog, so recorded behavior only there: for the recorded engine release the published list leads with the current-generation search families (m7i, c8g, oi2, r7i, c7i, i7i, i8g, r8g, om2, or1/or2 …) in the catalog's own order, and each row's InstanceRole states the roles that type may actually hold (some rows are ['data'] only, others ['data','master'] or ['data','master','coordinator']).
Emulator: answers 200 with a stale legacy list — index 0 is c5.large.search where the catalog publishes m7i.2xlarge.search, index 2 c5.2xlarge.search where the catalog publishes c8g.12xlarge.search, index 3 c5.4xlarge.search where the catalog publishes oi2.8xlarge.search (and the emulator reports InstanceRole ['data','master','coordinator'] for it where the catalog publishes ['data']), index 4 c5.9xlarge.search where the catalog publishes r7i.12xlarge.search. The divergence spans essentially every index of the page.
Why: this is the published list a client reads to choose an instance type for CreateDomain or UpdateDomainConfig. Choosing from this response yields a type AWS does not offer for that release (and which CreateDomain itself refuses), while every current-generation type AWS does offer is invisible. A client checking whether a type supports warm storage, FGAC or a dedicated master role reads the wrong row.
Fix: the instance-type catalog behind src/ops/list_instance_type_details.rs and the per-type role/capability table it is seeded from in the crate's state.
Traces: opensearch-catalog-list-instance-type-details#task#1 (representative of 5 affected steps: task#1..task#5).

=== Cause 5 of 7: ListInstanceTypeDetails serves the same stale list on the task#6 request shape ===
AWS: as Cause 4 (Smithy: ListInstanceTypeDetails, GET /2021-01-01/opensearch/instanceTypeDetails/{EngineVersion}).
Emulator: a separate divergence cluster with its own key set (InstanceTypeDetails[1], [5], [6], [9], [13], [15], [17]..[85]) — this request shape produces a different set of diverging indices from Cause 4, so it is reported and must be re-replayed separately. index 1 is c5.xlarge.search against the published m7i.2xlarge.search, index 6 i3.large.search against r7i.12xlarge.search, index 9 i3.4xlarge.search against c7i.16xlarge.search, index 13 m5.xlarge.search against i7i.4xlarge.search (with InstanceRole ['data','master','coordinator'] where the catalog publishes ['data']).
Why: as Cause 4 — the per-request filtering path also resolves against the stale table, so no filter combination reaches AWS's catalog.
Fix: as Cause 4 — the shared instance-type catalog; the fix must be verified under this request shape too.
Traces: opensearch-catalog-list-instance-type-details#task#6.

=== Cause 6 of 7: ListInstanceTypeDetails serves the stale list on the AdvancedSecurityEnabled=false request shape ===
AWS: as Cause 4.
Emulator: a third cluster, whose rows carry AdvancedSecurityEnabled false on both sides, so the flag is not the divergence — the InstanceType sequence is. index 1 c5.xlarge.search against the published m7i.2xlarge.search, index 6 i3.large.search against r7i.12xlarge.search, index 9 i3.4xlarge.search against c7i.16xlarge.search, index 13 m5.xlarge.search against i7i.4xlarge.search; the key set spans [1]..[89].
Why: as Cause 4.
Fix: as Cause 4.
Traces: opensearch-catalog-list-instance-type-details#task#7 (representative of 6 affected steps: task#7..task#12).

=== Cause 7 of 7: ListInstanceTypeDetails serves the stale list on the task#13 request shape ===
AWS: as Cause 4.
Emulator: a fourth cluster with its own key set ([1], [5], [6], [9], [13], [15], [17]..[87]) and the same substitution pattern — c5/i3/m5 legacy rows where the catalog publishes m7i/r7i/c7i/i7i rows, and a blanket InstanceRole on rows the catalog restricts to ['data'].
Why: as Cause 4.
Fix: as Cause 4.
Traces: opensearch-catalog-list-instance-type-details#task#13 (representative of 3 affected steps: task#13..task#15).

## Evidence
Replay of trace set simparity-wire-aws-v1 (99 fixtures, 492 steps, 381 passed, 111 mismatched, score 77.4%). All seven clusters below carry service="opensearch", stub_path="" and owned_by=[] (no open issue owns them).

Cause 1 — opensearch-catalog-describe-packages#task#1, DescribePackages, expected 200 / actual 200, verdict mismatch.
  Expected PackageDetailsList[0] = {PackageID 'pkg-10b3c5c4ab016794431c100a4963d8d1e07e3673', PackageName 'babel-street-match', PackageType 'ZIP-PLUGIN', PackageOwner 'Babel Street Rosette Ltd', PackageStatus 'AVAILABLE', EngineVersion 'OpenSearch_2.17', AvailablePackageVersion 'v2', AvailablePackageConfiguration {ConfigurationRequirement 'OPTIONAL', LicenseFilepath 'bt_root/rlp/rlp/licenses/rlp-license.xml', LicenseRequirement 'REQUIRED', RequiresRestartForConfigurationUpdate true}, AvailablePluginProperties {ClassName 'com.basistech.rni.os.plugin.RNIPlugin', Name 'babel-street-match', Version '2.17.0.1', UncompressedSizeInBytes 8099290254}, CreatedAt/LastUpdatedAt from the catalog, and the vendor's PackageDescription text}.
  Got PackageDetailsList[0] = {PackageID 'pkg-f129c95d3478cdaac516e1fce94cb409454728c1', PackageName 'babel-street-match', PackageType 'ZIP-PLUGIN', PackageDescription = emulator-written prose ('Babel Street Match is an AI-powered name screening solution for high-stakes name matching. It finds, scores and ranks matches ...'), with the configuration/plugin-properties/version/timestamp members not at the published values}.
  divergence_key keys span $.PackageDetailsList[0] .. $.PackageDetailsList[91].

Cause 2 — opensearch-catalog-describe-reserved-instance-offerings#task#1, DescribeReservedInstanceOfferings, expected 200 / actual 200, verdict mismatch.
  Expected ReservedInstanceOfferings[0] = {ReservedInstanceOfferingId '00787c52-292d-465f-81d8-beb2fca1e90b', InstanceType 'c7i.xlarge.search', Duration 94608000, FixedPrice 3602.673, UsagePrice 0.0, PaymentOption 'ALL_UPFRONT', RecurringCharges [{0.0, 'Hourly'}], CurrencyCode 'USD'}.
  Got ReservedInstanceOfferings[0] = {ReservedInstanceOfferingId '0002502b-2194-514b-8318-652bc23750c4', InstanceType 'oi2.16xlarge.search', Duration 94608000, FixedPrice 0.0, UsagePrice 2.6624, PaymentOption 'NO_UPFRONT', RecurringCharges [{2.6624, 'Hourly'}]}.
  Expected [1] = {'007bf4aa-20f7-464d-90f4-dfb0d63174a6', or1.12xlarge.search, 94608000, NO_UPFRONT, recurring 2.61}; got [1] = {'000bb2ab-68a0-5cf1-ad21-4e2cc886dc32', m4.4xlarge.search, 31536000, ALL_UPFRONT, FixedPrice 7241.67}.
  divergence_key keys span $.ReservedInstanceOfferings[0] .. $.ReservedInstanceOfferings[1439].

Cause 3 — opensearch-catalog-get-package-version-history#task#1, GetPackageVersionHistory, expected 200 / actual 400, verdict mismatch, affected_count 90 (task#1 .. task#90 of that fixture).
  detail: "status: expected 200, got 400; $.PackageID: missing (expected 'pkg-10b3c5c4ab016794431c100a4963d8d1e07e3673', got None); $.PackageVersionHistoryList: missing (expected [{PackageVersion 'v2', CreatedAt 1753272650.518, PackageConfiguration {...}, PluginProperties {...}}, {PackageVersion 'v1', CreatedAt 1745506273.179, ...}], got None)".
  Modelled refusals for this operation: ValidationException 400, ResourceNotFoundException 409 — so 400 is not the status AWS uses for an unknown package.

Cause 4 — opensearch-catalog-list-instance-type-details#task#1, ListInstanceTypeDetails, expected 200 / actual 200, affected_count 5 (task#1..task#5).
  Expected [0] InstanceType 'm7i.2xlarge.search'; got 'c5.large.search'. Expected [2] 'c8g.12xlarge.search'; got 'c5.2xlarge.search'. Expected [3] 'oi2.8xlarge.search' with InstanceRole ['data']; got 'c5.4xlarge.search' with InstanceRole ['data','master','coordinator']. Expected [4] 'r7i.12xlarge.search'; got 'c5.9xlarge.search'.

Cause 5 — opensearch-catalog-list-instance-type-details#task#6, ListInstanceTypeDetails, expected 200 / actual 200, affected_count 1.
  Expected [1] 'm7i.2xlarge.search'; got 'c5.xlarge.search'. Expected [6] 'r7i.12xlarge.search'; got 'i3.large.search'. Expected [9] 'c7i.16xlarge.search'; got 'i3.4xlarge.search'. Expected [13] 'i7i.4xlarge.search' InstanceRole ['data']; got 'm5.xlarge.search' InstanceRole ['data','master','coordinator'].

Cause 6 — opensearch-catalog-list-instance-type-details#task#7, ListInstanceTypeDetails, expected 200 / actual 200, affected_count 6 (task#7..task#12). Same substitution pattern with AdvancedSecurityEnabled false on both sides (so the flag is not the divergence): expected [1] 'm7i.2xlarge.search' got 'c5.xlarge.search'; expected [6] 'r7i.12xlarge.search' got 'i3.large.search'; expected [9] 'c7i.16xlarge.search' got 'i3.4xlarge.search'; expected [13] 'i7i.4xlarge.search' got 'm5.xlarge.search'.

Cause 7 — opensearch-catalog-list-instance-type-details#task#13, ListInstanceTypeDetails, expected 200 / actual 200, affected_count 3 (task#13..task#15). Same substitution pattern; divergence_key key set [1],[5],[6],[9],[13],[15],[17]..[87].

Note on per-run values: the specific pkg-<hex> ids, UUIDs, prices and epoch timestamps quoted above are the recorded run's values and are cited only to show WHICH row diverges — the requirement is that each catalog read serve AWS's published catalog rows (ids assigned by the catalog, vendor text verbatim, the current-generation instance-type list in catalog order, and per-type InstanceRole), not these literals.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from the checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus). All seven clusters reproduce deterministically.
3. Per cause, re-replay the named fixture step:
   - opensearch-catalog-describe-packages#task#1 — POST /2021-01-01/packages/describe (DescribePackages). Compare every PackageDetailsList row against the recording: PackageID, PackageDescription, PackageOwner, EngineVersion, AvailablePackageVersion, AvailablePackageConfiguration, AvailablePluginProperties, CreatedAt/LastUpdatedAt.
   - opensearch-catalog-describe-reserved-instance-offerings#task#1 — GET /2021-01-01/opensearch/reservedInstanceOfferings (DescribeReservedInstanceOfferings). Compare ReservedInstanceOfferingId / InstanceType / Duration / FixedPrice / UsagePrice / PaymentOption / RecurringCharges at each index.
   - opensearch-catalog-get-package-version-history#task#1 (and task#2..task#90) — GET /2021-01-01/packages/{PackageID}/history for a published PackageID. Observe HTTP 400 with an empty body where the recording is 200 with a two-entry PackageVersionHistoryList. Also confirm that a genuinely unknown PackageID is refused with ResourceNotFoundException at HTTP 409, not 400.
   - opensearch-catalog-list-instance-type-details#task#1 (and task#2..task#5), #task#6, #task#7 (and task#8..task#12), #task#13 (and task#14..task#15) — GET /2021-01-01/opensearch/instanceTypeDetails/{EngineVersion} with each fixture's query members. Compare the InstanceTypeDetails sequence (InstanceType order) and each row's InstanceRole against the recording.
4. A fix is confirmed only when all four fixtures above replay clean; closing on the DescribePackages step alone leaves the reserved-instance, package-history and four instance-type clusters unexercised.
