Issue-Source: trace-sweep-divergence
Issue-Trace: opensearchserverless-collection-group-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearchserverless-collection-group-lifecycle
Issue-Shape-Id: com.amazonaws.opensearchserverless#OpenSearchServerless
Issue-Key: aoss|ListCollectionGroups|2xx->2xx|$.collectionGroupSummaries[arn="arn:aws:aoss:us-west-2:000000000000:collection-group/vaup17q041trc18lbzn7"].storageConfiguration
Issue-Commit: 3ee2c8a2d2554dd0d8ae514c852e800a32de128f

# aoss ListCollectionGroups 200 body drops the per-group storageConfiguration object

> _Note: this issue was identified against the code base at commit `3ee2c8a2d2554dd0d8ae514c852e800a32de128f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCollectionGroups

## Description
1 cause: the ListCollectionGroups summary projection renders no `storageConfiguration` member, so every enumerated collection group reports its storage generation as absent.

Cause 1 of 1: ListCollectionGroups.collectionGroupSummaries[].storageConfiguration is missing from every row.
  AWS: recorded behavior only. This service's on-disk Smithy model is stale with respect to the recorded wire: smithy_query(query="shape", shape="CollectionGroupSummary,StorageConfiguration", model_path="services/service-com-amazonaws-opensearchserverless-opensearchserverless/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json") lists CollectionGroupSummary members id, arn, name, numberOfCollections, createdDate, capacityLimits, generation only, and returns "shape 'StorageConfiguration' not found". smithy_query(query="shape", shape="ListCollectionGroupsResponse") shows the output is collectionGroupSummaries + nextToken, and the operation's modeled errors are InternalServerException (500) and ValidationException (400) only — there is no error path involved here, the 200 body is simply incomplete. The recording shows the 200 listing answering each summary row with `storageConfiguration` as an object carrying a boolean member `v2Enabled`. That boolean is a per-group property, not a constant: in this corpus a create recording of a newly created group carries v2Enabled=true while the listed/read group carries v2Enabled=false. Hypothesis: it is derived from the group's `generation` (ServerlessGeneration CLASSIC|NEXTGEN), the only stored property that distinguishes those recordings; it must be read off the stored group record, never hard-coded.
  Emulator: answers HTTP 200 with the rest of each row correct (id, arn, name, numberOfCollections, createdDate, capacityLimits, generation) but `$.collectionGroupSummaries[*].storageConfiguration` absent, so an SDK deserializes it as None. No status or error-code divergence: expected 200, got 200.
  Why: a client enumerating collection groups to discover which ones sit on the v2 storage stack can never filter or branch, because the discriminating member is null on every row; list-then-describe reconciliation and IaC drift detection over collection groups see a property that never materialises from the list API.
  Fix: the ListCollectionGroups handler's summary projection (services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/ops/list_collection_groups.rs, whose handler maps each paged record through `record.summary(...)`) and the shared summary renderer on CollectionGroupRecord in src/state.rs; because the member is absent from the on-disk model, the fix must also add the StorageConfiguration shape and the CollectionGroupSummary member so the serializer can emit it.
  Traces: opensearchserverless-collection-group-lifecycle#task#2.

Related already-filed OPEN issues — neither owns this replay's cluster (the replay reported owned_by=[] for it), so it is filed on its own evidence; fixing the shared renderer plus the model will likely close all of them together:
  - 20261129T164137Z-aoss-listcollectiongroups-summary-rows-omit-storageconfiguration.md describes this same cause, but its Issue-Key embeds a collection-group id generated in an earlier run (collection-group/2f202jn4gvzz2ncbx7wy) while this replay's cluster key carries collection-group/vaup17q041trc18lbzn7, so its replay key does not bind to this cluster.
  - 20261129T141750Z-aoss-collection-group-reads-and-creates-omit-storageconfiguration.md covers the same shared fault for CreateCollectionGroup and BatchGetCollectionGroup and lists a ListCollectionGroups cause, but its ListCollectionGroups key likewise embeds a stale generated id (collection-group/wjy4f0ehfbg03vvu992c).
The per-run collection-group id inside those keys is why this step keeps coming back unowned; the requirement itself contains no generated id.

## Evidence
Replay of trace set simparity-wire-aws-v1 (service aoss), 164 steps, 11 mismatched. Divergence cluster service=aoss|ListCollectionGroups|status=200->200|keys=$.collectionGroupSummaries[...].storageConfiguration, verdict=mismatch, affected_count=1, stub_path empty, owned_by=[] (net-new to this replay).

ListCollectionGroups — expected HTTP 200, got HTTP 200; body diverges:
  $.collectionGroupSummaries[arn="arn:aws:aoss:<region>:<account>:collection-group/<group-id>"].storageConfiguration: missing (expected {'v2Enabled': False}, got None)

Raw replay detail: `$.collectionGroupSummaries[arn="arn:aws:aoss:us-west-2:000000000000:collection-group/vaup17q041trc18lbzn7"].storageConfiguration: missing (expected {'v2Enabled': False}, got None)`. The region, account and collection-group id in that selector are per-environment/per-run values filling the ARN template and are NOT part of the requirement; the requirement is that EVERY summary row carries a storageConfiguration object whose v2Enabled boolean is derived from the stored group record.

Fixture/step: opensearchserverless-collection-group-lifecycle step task#2.

Model evidence: CollectionGroupSummary has no storageConfiguration member and StorageConfiguration is not a shape in the on-disk model (queries quoted in the description), so the serializer cannot emit the member until the model is extended.

## Steps to Reproduce
1. Clone this checkout, boot the emulator from it, and replay trace set simparity-wire-aws-v1.
2. Replay fixture opensearchserverless-collection-group-lifecycle: its setup creates a collection group, then step task#2 issues ListCollectionGroups.
3. Inspect the 200 ListCollectionGroups body: the summary row for the created group carries no `storageConfiguration` member, where the recording carries an object with a `v2Enabled` boolean.
4. After the fix, re-replay opensearchserverless-collection-group-lifecycle#task#2: every summary row must carry storageConfiguration.v2Enabled derived from the stored group record (not a hard-coded constant), and the step must pass.
