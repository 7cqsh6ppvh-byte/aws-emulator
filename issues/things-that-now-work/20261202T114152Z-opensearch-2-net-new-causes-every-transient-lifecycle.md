Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearch.associate-dissociate-packages-concurrent-race-conflict opensearch.disabled-operation-gating-across-readonly-apis opensearch.domain-maintenance-lifecycle opensearch.e2e-package-association-search-flow opensearch.package-dissociation-blocks-dependent-index-creation-rejected opensearch.update-index-dependency-failure-on-unavailable-package opensearch.update-vpc-endpoint-out-of-range-subnet-rejected opensearch.upgrade-domain-server-managed-progress-tracking opensearch.visibility-timeout-ttl-service-software-rollback-window-accepted opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: opensearch.associate-dissociate-packages-concurrent-race-conflict|_wait_association_gone_or_status#26|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.disabled-operation-gating-across-readonly-apis|_wait_domain_active#24|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.domain-maintenance-lifecycle|_wait_maintenance_terminal#10|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.e2e-package-association-search-flow|_wait_domain_package_status#22|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.package-dissociation-blocks-dependent-index-creation-rejected|_poll_until#12|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.update-index-dependency-failure-on-unavailable-package|_wait_domain_package_dissociation_failed#16|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.update-vpc-endpoint-out-of-range-subnet-rejected|_wait_endpoint_active#24|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.upgrade-domain-server-managed-progress-tracking|_wait_domain_active#8|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.visibility-timeout-ttl-service-software-rollback-window-accepted|_wait_service_software_settled#6|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching|run#22|AssertionError|assert _hit_ids(flat) == ["c1", "c2"], (
Issue-Commit: 515a8b35f5c88a7c224fbfac891737cef781b31b

# opensearch: 2 net-new causes — every transient lifecycle state (domain, package, association, VPC endpoint, maintenance, upgrade, service software) is released on a wall clock instead of on the caller's next read, so nine chained-wait flows reach no verdict; and an `object`-mapped array field is not flattened, so a term query on its sub-fields matches nothing

> _Note: this issue was identified against the code base at commit `515a8b35f5c88a7c224fbfac891737cef781b31b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDomain

## Description
Two net-new root causes on service `opensearch`, grounded in the ten failing opensearch checks the replay report marked neither ALREADY FILED nor OWNED (two further opensearch failures were excluded as not attributable to the emulator; see the run summary). A fixer must close BOTH before submitting.

=== Cause 1 of 2: transient lifecycle statuses are owed on a wall clock, so each transition costs a polling client a whole poll interval and chained waits never finish ===
Failing checks: opensearch.associate-dissociate-packages-concurrent-race-conflict, opensearch.disabled-operation-gating-across-readonly-apis, opensearch.domain-maintenance-lifecycle, opensearch.e2e-package-association-search-flow, opensearch.package-dissociation-blocks-dependent-index-creation-rejected, opensearch.update-index-dependency-failure-on-unavailable-package, opensearch.update-vpc-endpoint-out-of-range-subnet-rejected, opensearch.upgrade-domain-server-managed-progress-tracking, opensearch.visibility-timeout-ttl-service-software-rollback-window-accepted.

AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService, 2021-01-01) models each of these lifecycles as a sequence of statuses a client polls to a terminal value: DomainStatus$Processing ("True if OpenSearch Service is processing configuration changes. False if the configuration is active") with DomainProcessingStatusType (Creating | Active | Modifying | UpgradingEngineVersion | UpdatingServiceSoftware | Isolated | Deleting); PackageStatus (COPYING | VALIDATING | AVAILABLE | ...); DomainPackageStatus (ASSOCIATING | ACTIVE | DISSOCIATING | DISSOCIATION_FAILED | ASSOCIATION_FAILED); VpcEndpointStatus (CREATING | ACTIVE | UPDATING | ...); MaintenanceStatus (PENDING | IN_PROGRESS | COMPLETED | FAILED | TIMED_OUT, with a finished action reported as SUCCESS in recorded behavior); and GetUpgradeStatus's UpgradeStep/StepStatus. Every call in these flows answers HTTP 200; no refusal is involved. The model fixes no durations, so pacing is recorded behavior only — on AWS the spans are minutes and a client polls at 5-30 s, so every status a client must observe is observable, and the NEXT poll it issues after a transition is due reports the new status.

Emulator: each transient state is held for a fixed wall-clock span that is materialised by whatever call reads it after the span elapses — services/service-com-amazonaws-opensearch-amazonopensearchservice/src/state.rs: PROVISIONING = 500 ms, DOMAIN_WORK = DOMAIN_PROVISIONING = 3 s, CLUSTER_DEPLOYMENT = 5 s, PACKAGE_ASSOCIATION_CHANGE = 750 ms, VPC_ENDPOINT_CHANGE = 3 s. A client that polls on a cadence written for a service that takes minutes therefore reads the transient status on its first sample and, because the window is wall-clock-bound rather than due on its next read, pays its WHOLE poll interval (10-30 s in these checks) for every single transition. Chained flows multiply that: domain Creating -> VPC endpoint CREATING -> VPC endpoint UPDATING (update-vpc-endpoint-out-of-range-subnet-rejected: 30 s + 15 s + 15 s), package COPYING -> association ASSOCIATING -> DISSOCIATING -> removal (associate-dissociate-packages-concurrent-race-conflict, e2e-package-association-search-flow, package-dissociation-blocks-dependent-index-creation-rejected, update-index-dependency-failure-on-unavailable-package), domain Modifying -> node registry -> maintenance start (disabled-operation-gating-across-readonly-apis at 20-30 s per retry, domain-maintenance-lifecycle at 30 s per retry), domain settle -> UpgradeDomain -> GetUpgradeStatus (upgrade-domain-server-managed-progress-tracking), domain settle -> three identical ServiceSoftwareOptions reads 20 s apart (visibility-timeout-ttl-service-software-rollback-window-accepted). All nine are cut off at the harness's per-check cap ("Check timed out after 60.0s") with no assertion reached: not one of the statuses, refusals or terminal reads these flows exist to grade is ever observed. Nothing in the emulator sleeps, so the cost is purely the choice to gate on elapsed time instead of on the caller's next read.

Why: a client that uses the documented way to wait — poll DescribeDomain / DescribeVpcEndpoints / ListPackagesForDomain / GetDomainMaintenanceStatus / GetUpgradeStatus until the status is terminal — makes no progress per call, so any workflow that chains two or more of these lifecycles (associate a package then index against it, create then update a VPC endpoint, scale a domain then start maintenance, upgrade an engine version) exhausts its own budget and concludes the resource is stuck, on sequences AWS completes. The transient states and the refusals keyed on them (ConflictException for a concurrent associate/dissociate, DISSOCIATION_FAILED "in use", ResourceNotFoundException for an ineligible maintenance node) are consequently ungraded.

Fix: the pacing of transient state in the opensearch state module (state.rs: PROVISIONING, DOMAIN_WORK, DOMAIN_PROVISIONING, CLUSTER_DEPLOYMENT, PACKAGE_ASSOCIATION_CHANGE, VPC_ENDPOINT_CHANGE and the settle paths that materialise them, plus the maintenance, upgrade and service-software progressions that reuse them) must make a due transition observation-gated: the first read of a resource reports the transient status, and the client's NEXT read reports the settled one, independent of elapsed wall clock. That preserves what the windows exist for (a sequential caller still observes Creating / ASSOCIATING / CREATING / IN_PROGRESS and the refusals keyed on them, which open issue 20261130T090955Z-opensearch-2-net-new-causes-createdomain-s-provisioning.md requires) without charging a poller an interval per transition. Prior work on the same mechanism: 20261121T121321Z-opensearch-wall-clock-transient-windows-cost-a-client.md and 20261127T000652Z-opensearch-the-wall-clock-domain-work-window-costs.md were both filed and marked fixed for exactly this and the behaviour is back across more lifecycles; open issue 20261201T094813Z-opensearch-3-net-new-causes-the-domain-rest.md names opensearch.upgrade-domain-server-managed-progress-tracking but carries a different replay key (an AssertionError on GetUpgradeStatus), and the report marks the check neither ALREADY FILED nor OWNED, so it is carried here as a live grounded example.

Traces (examples): the nine check ids above; code: services/service-com-amazonaws-opensearch-amazonopensearchservice/src/state.rs lines 816-953 (the span constants and their rationale) and 894-924 (domain_work_span / domain_status_work_span).

=== Cause 2 of 2: an array of objects under an `object` mapping is not flattened, so a term query on `<field>.<subfield>` matches nothing ===
Failing check: opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching.

AWS: recorded behavior only (this is the domain REST data plane, not a modelled control-plane shape). On an OpenSearch domain, a field mapped `{"type": "object", "properties": {"assignee": {"type": "keyword"}, "state": {"type": "keyword"}}}` that holds an ARRAY of sub-objects is flattened at index time into multi-valued leaf fields: every sub-object's `assignee` lands in `<field>.assignee` and every `state` in `<field>.state`, with no association between the values that came from the same array element. A `bool.must` of `term <field>.assignee = alice` and `term <field>.state = closed` therefore matches a document that has `alice` in one array element and `closed` in another, as well as one that has both in the same element — the cross-matching that makes `nested` necessary. The request answers HTTP 200 and the hits are the documents described, ordered by the request's `sort`.

Emulator: the identical index creation and writes are accepted (PUT index 200 acknowledged, each PUT /_doc 201 "created", _refresh 200), but the conjunction over the object-mapped sub-fields answers HTTP 200 with ZERO hits: "an `object` mapping must flatten the array, so alice+closed matches BOTH documents; got [] (total 0)". So neither the cross-matching document nor the one whose single sub-object literally holds both values is found — i.e. the leaf sub-fields of an array-valued `object` field are not indexed as searchable terms at all.

Why: a client that models repeated sub-structures as a plain `object` (the default and by far the most common mapping) gets empty results for every term/match query on their sub-fields, so counting, filtering and faceting over such documents silently returns nothing instead of the documents it indexed; and the whole point of choosing `nested` over `object` — sub-document isolation versus flattening — cannot be observed or relied upon.

Fix: the domain REST data plane's indexing/search path for object-typed fields — flatten an array of sub-objects into multi-valued leaf terms under `<field>.<subfield>` when the mapping type is `object`, so term/match queries on those paths match the parent document, while `nested`-mapped fields keep their per-sub-document isolation.

Traces (example): opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching.

## Evidence
Suite replay against the emulator built from this checkout: 322/368 passed (87.5%), 40 mismatched, 6 errored, 0 skipped, 1 unloadable. Service opensearch: 249/281 with 32 failures, 22 of them OWNED by an open issue. Of the ten remaining, nine ground Cause 1 and one grounds Cause 2.

### Cause 1 of 2 — chained waits never finish (all nine report the same signature)
[mismatch] opensearch.associate-dissociate-packages-concurrent-race-conflict — Error: Check timed out after 60.0s
  Path: CreatePackage -> poll DescribePackages for AVAILABLE (15 s interval) -> CreateDomain -> poll DescribeDomain for Created && !Processing (30 s) -> AssociatePackages -> concurrent AssociatePackages/DissociatePackages -> poll ListPackagesForDomain for ACTIVE (10 s) -> DissociatePackages -> poll for removal (10 s).
  Expected (AWS): both racing calls refused ConflictException "Operation not allowed. A concurrent operation (associate/dissociate) is in progress for this domain." (fixed text, no variable part), then exactly one ACTIVE entry, then a clean solo dissociation. Actual: no assertion reached — the chained polls consumed the whole budget.
[mismatch] opensearch.disabled-operation-gating-across-readonly-apis — Error: Check timed out after 60.0s
  Expected: StartDomainMaintenance(RESTART_SEARCH_PROCESS) on a 1-data-node domain refused ResourceNotFoundException and recorded nowhere, then after UpdateDomainConfig to InstanceCount=3 the same call accepted and listed. Actual: the domain-active poll (30 s) and the eligibility retry (20 s) exhausted the budget.
[mismatch] opensearch.domain-maintenance-lifecycle — Error: Check timed out after 60.0s
  Expected: DescribeDomainNodes lists a node, StartDomainMaintenance is accepted, GetDomainMaintenanceStatus reaches SUCCESS, ListDomainMaintenances lists the action before and after. Actual: the combined node-discovery/maintenance-start retry (30 s per attempt) never got past its first wait.
[mismatch] opensearch.e2e-package-association-search-flow — Error: Check timed out after 60.0s (package AVAILABLE 15 s + domain active 30 s + association ACTIVE 15 s chained).
[mismatch] opensearch.package-dissociation-blocks-dependent-index-creation-rejected — Error: Check timed out after 60.0s (association ACTIVE and removal polls at 10 s, package AVAILABLE at 10 s, domain active at 30 s).
[mismatch] opensearch.update-index-dependency-failure-on-unavailable-package — Error: Check timed out after 60.0s (domain active 30 s -> package AVAILABLE 10 s -> association ACTIVE 15 s -> DISSOCIATION_FAILED 15 s -> index gone 10 s -> removal 15 s).
[mismatch] opensearch.update-vpc-endpoint-out-of-range-subnet-rejected — Error: Check timed out after 60.0s
  Expected: UpdateVpcEndpoint with a subnet from a different VPC refused ValidationException with the endpoint's SubnetIds unchanged, then a same-VPC security-group update persisted. Actual: DomainProcessingStatus poll (30 s) + two VpcEndpointStatus ACTIVE polls (15 s each) = the whole cap.
[mismatch] opensearch.upgrade-domain-server-managed-progress-tracking — Error: Check timed out after 60.0s
  Expected: after UpgradeDomain, GetUpgradeStatus alone advances to UpgradeStep=UPGRADE with a terminal StepStatus, GetUpgradeHistory's newest entry reaches a terminal UpgradeStatus with a non-empty StepsList, and DescribeDomain reports EngineVersion == TargetVersion. Actual: no status read taken inside the budget.
[mismatch] opensearch.visibility-timeout-ttl-service-software-rollback-window-accepted — Error: Check timed out after 60.0s
  Expected: RollbackServiceSoftwareUpdate on a fresh domain answers HTTP 200 with RollbackServiceSoftwareOptions.RollbackAvailable=false and CurrentVersion equal to the domain's own ServiceSoftwareOptions.CurrentVersion, and DescribeDomain's CurrentVersion is unchanged. Actual: the domain-active poll (20 s) plus the three-identical-reads settle detector (20 s apart) hit the cap before the call was made. (Release strings and domain names in these flows are per-run values and are not part of the requirement.)

### Cause 2 of 2 — object mapping does not flatten an array
[mismatch] opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching
  File "check_opensearch_nested_mapping_isolates_sub_documents_from_flattened_object_matching.py", line 292, in run
  AssertionError: an `object` mapping must flatten the array, so alice+closed matches BOTH documents; got [] (total 0)
  Setup: index with `{"tickets": {"type": "object", "properties": {"assignee": keyword, "state": keyword}}}`, 1 shard, refresh_interval -1; documents c1 = tickets[{alice,open},{bob,closed}] and c2 = tickets[{alice,closed}], both written 201 and _refresh'd 200.
  Query: {"bool":{"must":[{"term":{"tickets.assignee":"alice"}},{"term":{"tickets.state":"closed"}}]}} with sort on `case`.
  Expected (AWS): HTTP 200 with hits c1 and c2 (flattened leaf terms, no sub-object association). Actual (emulator): HTTP 200 with hits.total.value = 0 and an empty hits array.

## Steps to Reproduce
Cause 1 of 2 (pick any lifecycle; the VPC endpoint one is the shortest):
1. git clone the repo and let the behavioral suite build and boot the emulator from it.
2. ec2.CreateVpc + two subnets in different VPCs + a security group; opensearch.CreateDomain(t3.small.search x1, gp3 10 GiB) with VPCOptions in VPC A.
3. Poll DescribeDomain every 30 s until DomainProcessingStatus == "Active". Observe that the FIRST poll reports "Creating" and the settle is not materialised until the 3 s wall-clock window has passed, so the poller pays the full 30 s.
4. CreateVpcEndpoint, then poll DescribeVpcEndpoints every 15 s for Status == ACTIVE — again one full interval per transition; repeat for UpdateVpcEndpoint (UPDATING -> ACTIVE). The three waits alone exceed a 60 s client budget, so UpdateVpcEndpoint's cross-VPC ValidationException and the effect-absent read are never reached.
5. Same shape with packages: CreatePackage -> DescribePackages (COPYING -> AVAILABLE), AssociatePackages -> ListPackagesForDomain (ASSOCIATING -> ACTIVE), DissociatePackages -> (DISSOCIATING -> removed); and with maintenance (DescribeDomainNodes + StartDomainMaintenance -> GetDomainMaintenanceStatus) and UpgradeDomain -> GetUpgradeStatus.
6. After the fix, each transient status must be visible on one read and the settled status on the client's NEXT read, regardless of elapsed time. Re-replay the nine check ids listed in trace_ids.

Cause 2 of 2:
1. CreateDomain (OpenSearch_2.11+, t3.small.search x1, gp3 10 GiB) with an access policy admitting the account root; wait for Processing=false with an Endpoint.
2. SigV4('es') PUT https://<Endpoint>/<idx> with body {"settings":{"index":{"number_of_shards":1,"number_of_replicas":0,"refresh_interval":"-1"}},"mappings":{"properties":{"case":{"type":"keyword"},"tickets":{"type":"object","properties":{"assignee":{"type":"keyword"},"state":{"type":"keyword"}}}}}}.
3. PUT /<idx>/_doc/c1 {"case":"c1","tickets":[{"assignee":"alice","state":"open"},{"assignee":"bob","state":"closed"}]} and PUT /<idx>/_doc/c2 {"case":"c2","tickets":[{"assignee":"alice","state":"closed"}]}; POST /<idx>/_refresh.
4. POST /<idx>/_search {"query":{"bool":{"must":[{"term":{"tickets.assignee":"alice"}},{"term":{"tickets.state":"closed"}}]}},"sort":[{"case":"asc"}]}. Observe hits.total.value = 0; AWS returns both c1 and c2.
5. Re-replay opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching.

## Resolution

Cause 2 of 2 — FIXED. A field path addresses a document's own members, and an array standing
at any step of that path is now walked element-wise, so the leaves of an `object` field's
sub-objects are read as multi-valued fields of the document holding them: the conjunction over
`<field>.<leaf>` selects the document whose values came from different sub-objects as readily
as the one whose single sub-object carries both. A field mapped `nested` keeps its
sub-documents apart: the top-level query and a top-level aggregation read none of their leaves,
and the `nested` query clause and the `nested` aggregation — both added here — ask their
question of one sub-object at a time, with a path the index maps as no `nested` field refused
rather than answered empty. `tests/all/object_field_flattening.rs` pins the rule over the array
shapes, the leaf types, the clause forms, a bucketing and an order, and the replayed check
`opensearch.nested-mapping-isolates-sub-documents-from-flattened-object-matching` passes.

Cause 1 of 2 — DECLINED, no code change. The rule this control plane follows is already in
place and already pinned: a resource answered in a non-terminal status reaches its terminal one
once the ONE span the clock owes it has passed, every read materialises what the clock already
owed (nothing sleeps), and the span is deliberately not zero so the caller that started the
work still observes the transient status and the refusals keyed on it —
`tests/all/clock_owed_readiness.rs` and its `chained_client_waits.rs` child assert the terminal
status is published on the FIRST read taken past the span, over the domain, a package, an
association, a VPC endpoint and the change to one, the dissociation that fails and the one that
removes, and the service-software read; `upgrade_walk_observability.rs`,
`upgrade_progress_convergence.rs` and `maintenance_walk_observability.rs` do the same for the
upgrade and maintenance walks (`MAINTENANCE_STEP` is 250 ms, so a whole run falls due inside one
poll gap).

Making a due move observation-gated instead of span-gated cannot change what the nine checks
pay: a polling client's FIRST look is taken one round trip after the mutating call, so that look
is the first observation and the settled status is still only visible on its second look — one
of its own 10–30 s intervals later. Their sleeps sum to 60–70 s against the harness's 60 s cap,
so the only emulator behaviour that removes the cost is for the first look to find the resource
already settled, i.e. a zero-length window. That is the defect filed and fixed as
20261130T090955Z (five checks: no observable creation window, data-source PENDING and its
ConflictException, UpdateIndex's DependencyFailureException, RollbackServiceSoftwareUpdate's
in-progress refusal) and 20261130T024358Z, and `provisioning_is_observable_after_a_create.rs`
pins against it. The model fixes no duration for any of these lifecycles, and AWS documents
domain creation as 15–30 minutes, so the emulator's one-interval cost is already far faster than
the service it emulates: every call in those nine flows answers HTTP 200 with the modelled
status values in the modelled order, and the replay reports no wrong status, code, message or
value for any of them.
