Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearch.index-settings-unicode-analyzer-rejected opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: opensearch.index-settings-unicode-analyzer-rejected|_sustained_error_code#19|Timeout|time.sleep(interval_s)
Issue-Key: opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only|run#29|Timeout|time.sleep(_POLL_INTERVAL_S)
Issue-Commit: 877ca542e8d381d8ff0f1947aecd2f473801d842

# opensearch: 2 net-new causes — the CreateIndex/GetIndex/UpdateIndex index-management flow and the domain REST data plane both reach no verdict inside a client's budget, so the non-ASCII-analyzer refusal and the index.blocks.write/read_only enforcement are never graded

> _Note: this issue was identified against the code base at commit `877ca542e8d381d8ff0f1947aecd2f473801d842`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateIndex

## Description
Two net-new root causes on service `opensearch`, grounded in the only two failing opensearch checks the replay report marked neither ALREADY FILED nor OWNED by an open issue. A fixer must close BOTH before submitting. Both surface as the harness's per-check cutoff ("Check timed out after 60.0s") with no assertion reached: every call the two flows make is a 200-or-modelled-error control-plane/data-plane call, so what is lost is the whole graded tail of each flow.

Related open issue, named rather than relied on: 20261202T114152Z-opensearch-2-net-new-causes-every-transient-lifecycle.md carries the same mechanism (transient lifecycle state released on a wall clock instead of on the caller's next read) for nine OTHER checks; the report marks neither check below as OWNED by it, so neither is covered and both are carried here. Fixing that issue's pacing is expected to be part of fixing Cause 1 and Cause 2, but each cause below names the surface it is grounded in.

=== Cause 1 of 2: the index-management surface (CreateIndex / GetIndex / UpdateIndex / DeleteIndex) is unusable to a client that waited for the domain the documented way, so the non-ASCII custom-analyzer refusal is never reached ===
Failing check: opensearch.index-settings-unicode-analyzer-rejected.

AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService, 2021-01-01) models CreateIndex POST /2021-01-01/opensearch/domain/{DomainName}/index -> 200 with CreateIndexResponse$Status in IndexStatus (CREATED | UPDATED | DELETED), GetIndex GET .../index/{IndexName} -> 200 with the IndexSchema document, UpdateIndex PUT -> 200 UPDATED, DeleteIndex DELETE -> 200 DELETED; the modelled errors include DependencyFailureException (HTTP 424, "a failure in one of the dependencies results in the service being unable to fetch details about the resource") and ResourceNotFoundException. Recorded behavior for the graded sequence, on an OpenSearch_2.19 single-node domain that already reports Processing=false with a published Endpoint: (a) CreateIndex with settings `index.analysis.analyzer.<ascii-name> = {type: custom, tokenizer: standard}` and a text field referencing `<ascii-name>` answers Status=CREATED, and GetIndex echoes that analyzer and the field's `analyzer` back (nested under the index name); (b) UpdateIndex with a MAPPINGS-only schema answers Status=UPDATED and GetIndex reports the new field's analyzer; (c) the byte-identical schema whose analyzer name is NON-ASCII is refused, on every attempt over a sustained window, with error code DependencyFailureException and the message "The domain is not available now, please try again later." (entirely fixed text, no variable part), and GetIndex for that index then answers ResourceNotFoundException "Resource index <IndexName> does not exist" (fixed text plus the IndexName from the request); (d) DeleteIndex answers DELETED, GetIndex/UpdateIndex on the deleted name answer ResourceNotFoundException with that same message, and the name is reusable by a later CreateIndex answering CREATED.

Emulator: the flow reaches none of (a)-(d). The check is cut off at the harness cap with no assertion executed, so not one of CREATED / UPDATED / the sustained DependencyFailureException / the not-found message is ever observed. What the emulator spends a waiting client's budget on is wall-clock gating: a domain rests Processing with status Creating for a fixed span and the settle is materialised only by whichever LATER call reads it (services/service-com-amazonaws-opensearch-amazonopensearchservice/src/state.rs lines 816-953: PROVISIONING = 500 ms, DOMAIN_WORK = DOMAIN_PROVISIONING = 3 s, CLUSTER_DEPLOYMENT = 5 s, with domain_work_span / domain_status_work_span choosing between them), so a client polling DescribeDomain on a cadence written for a service that takes minutes (30 s here) pays a whole interval for that one transition; and the index calls run the same kind of gate again on the CLUSTER before they look at the request body (src/ops/create_index.rs lines 218-236: `crate::state::index_management_refusal` -> ValidationException, then `crate::state::index_cluster_refusal` -> DependencyFailureException), which is the retryable refusal the check backs off 20 s on. Hypothesis (the report gives only the cutoff, not the per-call trace): the budget goes to the DescribeDomain poll interval plus one or more DependencyFailureException retries on the ASCII CONTROL CreateIndex — i.e. the index-management surface is still answering "domain is not available" to a client that has already read Processing=false and an Endpoint. If instead the control arm is being served and the cutoff falls in the sustained-refusal window, the fixer should say so on the re-replay; either way this flow currently returns no verdict.

Why: a client that provisions a domain, waits the documented way (poll DescribeDomain until Processing=false and an Endpoint is published) and then creates an index gets a retryable 424 "The domain is not available now, please try again later." instead of CREATED, so index creation, schema round-trip, mappings update, delete and name reuse are all unavailable to it; and the one thing this contract pins down — that a non-ASCII custom-analyzer name is refused as a DEPENDENCY failure rather than as a ValidationException, sustained, leaving no index behind — cannot be relied on at all.

Fix: the readiness gating behind the index-management operations and the domain's own settle — src/ops/create_index.rs (and the identical gate in update_index.rs / get_index.rs / delete_index.rs) together with the span constants and settle paths in src/state.rs. A due transition must be observation-gated: the first read of a domain reports the transient status and the caller's NEXT call reports it settled, and once a domain reports Processing=false with an Endpoint, CreateIndex/GetIndex/UpdateIndex/DeleteIndex must be served rather than refused with the dependency sentence. The non-ASCII-analyzer arm itself belongs where it already is (the DependencyFailureException raised from the analysis-component check in the create/update handlers) and must keep the exact message above.

Traces (examples): opensearch.index-settings-unicode-analyzer-rejected; code: src/ops/create_index.rs lines 218-236 and src/state.rs lines 816-953.

=== Cause 2 of 2: the domain REST data plane reaches no verdict for an index-block flow, so index.blocks.write / index.blocks.read_only enforcement and their liftability are never graded ===
Failing check: opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only.

AWS: recorded behavior only (the domain REST data plane is not a modelled control-plane shape; the control plane part is CreateDomain/DescribeDomain as above). On a managed OpenSearch_2.11 domain whose AccessPolicies admit this account's root principal for es:* on arn:aws:es:<region>:<account>:domain/<name>/*, a SigV4('es')-signed client observes: a cheap signed GET / stops answering 403 once the policy is in force; PUT /<index> with 1 shard / 0 replicas answers 200; a document PUT answers 200/201; PUT /<index>/_settings {"index.blocks.write": true} and {"index.blocks.read_only": true} each answer 200 with "acknowledged": true and GET /<index>/_settings?flat_settings=true then reports the setting as the string "true"; a document write into either index is refused HTTP 403 with error.type "cluster_block_exception" and a reason that NAMES the index and the block that refused it (fixed engine text with the index name and the block's id/description as variable parts — the write block's reason and the read-only block's reason are DIFFERENT, the read-only one naming the read-only block), the refused document is absent (GET -> 404, found=false); both settings persist unchanged across a sustained window (AWS's doc claim that index.blocks.write is removed within 2 minutes on a managed domain is not honoured — it is never removed); and clearing each setting makes the IDENTICAL write succeed 200/201 with the document then readable 200/found=true.

Emulator: the flow reaches no assertion — cut off at the harness cap — so none of the 200/acknowledged settings writes, the two distinct 403 cluster_block_exception refusals, the absent-document reads, the persistence window or the lift-and-restore leg is graded. The pieces the state layer already holds (src/state/index_blocks.rs: blocks.read_only id 5 "index read-only (api)" 403, blocks.write id 8 "index write (api)" 403, with `blocked_by` wording "index [<name>] blocked by: [FORBIDDEN/<id>/<description>];", and the index-settings routes in src/service/domain_rest.rs) are therefore unverified end to end. Hypothesis: the budget is consumed before the first graded call, in the two waits this flow must pass — the DescribeDomain poll for Processing=false plus a published Endpoint (wall-clock settle, Cause 1's mechanism, 20 s per poll here) and `_wait_data_plane_ready`, which re-sends a signed GET / every 10 s for as long as the domain's REST plane answers 403 to the account-root principal its own AccessPolicies document Allows. The latter is the same class of refusal several open issues report for other principals (20261201T094813Z-firehose-iam-opensearch-s3-an-fgac-domain-whose.md, 20261201T101526Z-cloudformation-iam-opensearch-sts-a-stack-deployed-fgac.md, 20261201T094813Z-cloudformation-iam-opensearch-sts-the-role-a-cloudformation.md), none of which covers a plain (non-FGAC) account-root access policy, and none of which owns this check.

Why: a client that creates a managed domain with an account-root access policy and then drives the documented index-settings API cannot get past readiness: it either waits for an endpoint that is owed on a clock it cannot see, or keeps reading 403 from the data plane it was just authorised on. Freezing an index before a snapshot/reindex (index.blocks.write), making one read-only, telling the two refusals apart by their reason, and lifting either block again are all unavailable, and a client cannot distinguish "this emulator refuses every write" from "the block is enforced".

Fix: the domain REST data plane's readiness and authorization path plus the domain settle — src/service/domain_rest.rs (the credential/authorization decisions in front of the cluster, which must admit a principal the domain's own AccessPolicies document Allows as soon as the domain reports an Endpoint) and src/state.rs's settle paths/span constants as in Cause 1. The block registry and refusal wording in src/state/index_blocks.rs are the component that must then answer the write refusals; keep the per-block reason distinct.

Traces (examples): opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only; code: src/service/domain_rest.rs (index-settings routes and the authorization decisions), src/state/index_blocks.rs lines 73-157, src/state.rs lines 816-953.

## Evidence
Suite replay against the emulator built from this checkout: 325/368 passed (88.3%), 37 mismatched, 6 errored, 0 skipped, 1 unloadable. Service opensearch: 250/281 with 31 failures, 29 of them OWNED by an open issue or ALREADY FILED. The two below are the remainder.

### Cause 1 of 2
[mismatch] opensearch.index-settings-unicode-analyzer-rejected — Error: Check timed out after 60.0s
  Path: CreateDomain(OpenSearch_2.19, t3.small.search x1, gp3 10 GiB) -> poll DescribeDomain every 30 s for Processing=false AND a published Endpoint -> CreateIndex (ASCII custom analyzer, control, retrying DependencyFailureException/ThrottlingException every 20 s) -> GetIndex -> UpdateIndex (mappings only) -> GetIndex -> CreateIndex with the byte-identical schema whose analyzer name is non-ASCII, asserted refused on every attempt across a sustained window -> GetIndex (must be ResourceNotFoundException) -> DeleteIndex -> GetIndex/UpdateIndex (not found) -> CreateIndex again (name reusable).
  Expected (AWS): Status CREATED, then UPDATED, with GetIndex echoing the analyzer name on the settings and on the field; then error code DependencyFailureException with message "The domain is not available now, please try again later." (all fixed text) for the non-ASCII analyzer name; then ResourceNotFoundException "Resource index <IndexName> does not exist" (fixed text + the IndexName from the request); then DELETED and the same not-found message for GetIndex and UpdateIndex; then CREATED on recreation.
  Actual (emulator): no assertion reached — the flow was cut off at the 60 s cap. Domain name, index names and the generated unique suffixes are per-run values and are not part of the requirement.

### Cause 2 of 2
[mismatch] opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only — Error: Check timed out after 60.0s
  Path: CreateDomain(OpenSearch_2.11, t3.small.search x1, gp3 10 GiB, AccessPolicies allowing arn:aws:iam::<account>:root es:* on the domain) -> poll DescribeDomain every 20 s for Processing=false AND an Endpoint -> signed GET / every 10 s until it stops answering 403 -> PUT two indexes -> a pre-block document write into each (positive control, 200/201) -> PUT /<idx>/_settings index.blocks.write=true and index.blocks.read_only=true (200, acknowledged=true) -> GET _settings?flat_settings=true (both read "true") -> a document write into each (403, cluster_block_exception, two DIFFERENT reasons, the read-only one naming the read-only block) -> GET of the refused document (404, found=false) -> re-read both settings and re-attempt the blocked write across a sustained persistence window -> clear each setting and the identical write succeeds 200/201 with the document readable (200, found=true).
  Expected (AWS): every step above, with HTTP 403 and error.type "cluster_block_exception" for both refusals and a reason naming the index and the specific block.
  Actual (emulator): no assertion reached — cut off at the 60 s cap, so not even the pre-block positive-control write was graded. Index names here are fixed by the check; the domain name is a per-run value.

## Steps to Reproduce
Cause 1 of 2:
1. git clone the repo and let the behavioral suite build and boot the emulator from it.
2. opensearch.CreateDomain(DomainName=<name>, EngineVersion="OpenSearch_2.19", ClusterConfig={t3.small.search, 1}, EBSOptions={gp3, 10 GiB}).
3. Poll DescribeDomain every 30 s until DomainStatus.Processing is false AND DomainStatus.Endpoint is set. Observe that the first poll reports the domain still processing and that the settle is materialised only by a later read, so the poller pays the whole 30 s interval for one transition.
4. Immediately CreateIndex(DomainName, IndexName=<idx>, IndexSchema={"settings":{"index":{"analysis":{"analyzer":{"s2r_custom_analyzer":{"type":"custom","tokenizer":"standard"}}}}},"mappings":{"properties":{"title":{"type":"text","analyzer":"s2r_custom_analyzer"}}}}). It must answer 200 Status=CREATED, not DependencyFailureException 424 "The domain is not available now, please try again later."
5. GetIndex(DomainName, <idx>) must echo the analyzer under settings.index.analysis.analyzer and on mappings.properties.title.analyzer; UpdateIndex with a mappings-only schema must answer UPDATED.
6. CreateIndex the same schema with the analyzer named "自定义分析器_ünïcödé_анализатор": every attempt must be refused DependencyFailureException "The domain is not available now, please try again later.", and GetIndex for that index must answer ResourceNotFoundException "Resource index <idx> does not exist".
7. DeleteIndex -> DELETED; GetIndex and UpdateIndex on the deleted name -> the same not-found message; CreateIndex on that name again -> CREATED.
8. Re-replay opensearch.index-settings-unicode-analyzer-rejected.

Cause 2 of 2:
1. opensearch.CreateDomain(EngineVersion="OpenSearch_2.11", t3.small.search x1, gp3 10 GiB, AccessPolicies = Allow {"AWS": "arn:aws:iam::<account>:root"} on "es:*" for arn:aws:es:<region>:<account>:domain/<name>/*).
2. Poll DescribeDomain for Processing=false with an Endpoint, then SigV4('es')-sign GET https://<Endpoint>/ with this account's credentials: it must stop answering 403 (ideally answer on the first call, since the policy was in force at create time).
3. PUT /<idx> {"settings":{"index":{"number_of_shards":1,"number_of_replicas":0}},"mappings":{"properties":{"marker":{"type":"keyword"}}}} for two indexes; PUT /<idx>/_doc/pre-block?refresh=true -> 200/201 for both.
4. PUT /<a>/_settings {"index.blocks.write": true} and PUT /<b>/_settings {"index.blocks.read_only": true} -> 200 with acknowledged=true; GET /<idx>/_settings?flat_settings=true -> the setting reads "true".
5. PUT /<idx>/_doc/blocked?refresh=true into each -> HTTP 403, error.type "cluster_block_exception", with two DIFFERENT reasons naming the index and the block in force; GET /<idx>/_doc/blocked -> 404, found=false.
6. Re-read both settings and re-attempt the blocked write repeatedly across a sustained window: neither block is ever removed and the write stays 403.
7. PUT the setting back to false on each index: the identical write must then answer 200/201 and GET the document 200 with found=true.
8. Re-replay opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only.

## Resolution

Both flows are SERVED, call for call, by the emulator this issue was filed against; neither
cause is a divergence in what it answers, and no handler needed changing.

Cause 1: a domain that reports `Processing=false` with an `Endpoint` serves every
index-management call on the next call a client issues — `CreateIndex` answers `CREATED`,
`GetIndex` echoes the analyzer on the settings and on the field under the index's own name,
a mappings-only `UpdateIndex` answers `UPDATED`, the schema whose analyzer name carries a
character outside ASCII is refused `424 DependencyFailureException` with the whole fixed
sentence on every attempt and stores nothing, `GetIndex` for it answers
`ResourceNotFoundException` with the index the request named, `DeleteIndex` answers
`DELETED`, the deleted name answers that same not-found sentence and is then reusable by a
create answering `CREATED`. That whole sequence is driven over the wire, over three engine
releases, by `tests/all/ready_domain_serves_the_next_call.rs`; the refusal itself is driven
over every kind of analysis component, five scripts and both spellings of the settings
section by `tests/all/index_management_rules.rs`; and that a domain reporting itself ready
never answers the dependency sentence is pinned by `tests/all/index_cluster_dependency.rs`.

Cause 2: the address a managed domain publishes admits the principal its own
`AccessPolicies` document allows on the FIRST signed request after the domain reports an
endpoint, `PUT /<idx>/_settings` with `index.blocks.write` or `index.blocks.read_only`
answers `200 {"acknowledged": true}`, the flat settings read-back reports `"true"`, a
document write into either index is refused `403` `cluster_block_exception` with the block's
own distinct reason naming the index, neither setting is ever removed, and clearing it lets
the identical write through. `tests/all/index_block_enforcement.rs` pins the per-block
levels, the distinct reasons and the lift; `tests/all/refused_writes_leave_the_index_unchanged.rs`
(added with this resolution) pins the leg that was not covered anywhere: a refused write
STORES NOTHING — the document it addressed reads back `404 found:false`, the documents the
index already held are untouched, the setting still reads in force afterwards, and the
identical write lands and reads back once the setting is cleared — over every block of the
engine's registry that covers a write, in both forms a client writes one document in (the
document route and a bulk item), driven at the published address.

Why the two checks still report "Check timed out after 60.0s": each mandates an
unconditional sampling window longer than the harness's per-check cap, so it reaches no
verdict against any target. `opensearch.index-settings-unicode-analyzer-rejected` calls
`_sustained_error_code(attempts=15, interval_s=20.0)` — 300 s of sampling after its control
arm — and the replay key places its timeout inside that loop
(`_sustained_error_code#19 time.sleep(interval_s)`).
`opensearch.managed-domain-strips-index-blocks-write-but-honours-read-only` asserts a 240 s
persistence window, and its key (`run#29 time.sleep(_POLL_INTERVAL_S)`) is a LATER line than
the `run#12` (settings read-back) and `run#16` (the 403) assertions earlier replays of the
same check reported, so the flow now passes those and is cut off in the persistence window.
The same arithmetic is already recorded in this repository: see
`issues/things-that-now-work/20261201T041707Z-logs-opensearch-the-cloudformation-deployed-fgac-opensearch-domain-f0ac0e.md`
(the 300 s floor) and
`issues/things-that-do-not-work/20261204T164739Z-opensearch-a-started-domain-maintenance-action-never-reaches.md`,
which excluded both checks as not attributable for exactly this reason.

The one poll interval a waiting client spends on the creation window is not that cause: a
`CreateDomain` answers a domain that is still being created, with no address published, and
the window the clock owes that provisioning is the service's own non-zero span — required by
AWS's semantics (domain creation takes 15-30 minutes there) and by the recorded checks that
assert a just-created domain is still creating, which
`issues/things-that-now-work/20261130T090955Z-opensearch-2-net-new-causes-createdomain-s-provisioning.md`
restored it for. Collapsing it would regress those and would still leave both windows above
unmet.
