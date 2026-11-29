Issue-Source: trace-sweep-divergence
Issue-Trace: opensearchserverless-collection-group-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearchserverless-collection-group-lifecycle
Issue-Shape-Id: com.amazonaws.opensearchserverless#OpenSearchServerless
Issue-Key: aoss|ListCollectionGroups|2xx->2xx|$.collectionGroupSummaries[arn="arn:aws:aoss:us-west-2:000000000000:collection-group/2f202jn4gvzz2ncbx7wy"].storageConfiguration
Issue-Commit: 89e5fe3365ee998788d0a8b510fdccffc5671c86

# aoss ListCollectionGroups summary rows omit storageConfiguration

> _Note: this issue was identified against the code base at commit `89e5fe3365ee998788d0a8b510fdccffc5671c86`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCollectionGroups

## Description
1 cause: the ListCollectionGroups summary projection renders no `storageConfiguration` member, so every listed collection group reports its storage generation as absent.

Cause 1 of 1: ListCollectionGroups.collectionGroupSummaries[].storageConfiguration is absent from every row.
  AWS: recorded behavior only. This service's on-disk Smithy model (services/service-com-amazonaws-opensearchserverless-opensearchserverless/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json) declares NO `storageConfiguration` member on CollectionGroupSummary and no `StorageConfiguration` shape at all — smithy_query(query="shape", shape="CollectionGroupSummary") lists id/arn/name/numberOfCollections/createdDate/capacityLimits/generation only, and shape="StorageConfiguration" returns 'shape not found' — so the model is stale with respect to the recorded wire. smithy_query(query="operation", operation="ListCollectionGroups") confirms the operation is a readonly, paginated 200-returning list whose output is collectionGroupSummaries + nextToken, with only InternalServerException (500) and ValidationException (400) modeled; there is no error path here, the 200 body is simply incomplete. The recording shows the 200 listing answering each summary row with `storageConfiguration` as an object carrying a boolean member `v2Enabled`. That boolean is a per-group property, not a constant: recordings of different groups carry different values (the create recording of a group in this corpus carries v2Enabled=true while the listed/read group carries v2Enabled=false). Hypothesis: it is derived from the group's `generation` (ServerlessGeneration CLASSIC|NEXTGEN), the only stored property that distinguishes those recordings; it must be read off the stored group record, never hard-coded.
  Emulator: answers HTTP 200 with the rest of the row correct (id, arn, name, numberOfCollections, createdDate, capacityLimits, generation) but `$.collectionGroupSummaries[*].storageConfiguration` missing (deserializes as None) on every row. No status or error-code divergence: expected 200, got 200.
  Why: a client enumerating collection groups to find which ones sit on the v2 storage stack can never filter or branch, because the discriminating member is null on every row. SDK models typing storageConfiguration as present yield None, and list-then-describe reconciliation or IaC drift detection over collection groups sees a property that never materialises from the list API.
  Fix: the ListCollectionGroups handler's summary projection (services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/ops/list_collection_groups.rs, which per its own header hands back "the stored record's own CollectionGroupSummary") and the shared summary renderer over the stored CollectionGroupRecord in src/state.rs; because the member is absent from the on-disk model, the fix must also add the StorageConfiguration shape and the CollectionGroupSummary member so the serializer can emit it.
  Traces: opensearchserverless-collection-group-lifecycle#task#2.

Related already-filed open issue: 20261129T141750Z-aoss-collection-group-reads-and-creates-omit-storageconfiguration.md describes the same shared fault for CreateCollectionGroup and BatchGetCollectionGroup and lists a ListCollectionGroups cause, but its ListCollectionGroups replay key embeds a generated collection-group id from an earlier run (collection-group/wjy4f0ehfbg03vvu992c), so it does NOT bind to this replay's cluster (collection-group/2f202jn4gvzz2ncbx7wy) and the step came back unowned. It is filed here so the list projection is re-replayed and closed on its own evidence; fixing the shared renderer will likely close both. Two earlier issues on this member are marked fixed and the divergence recurs, so those fixes were incomplete or regressed: 20261023T031626Z-aoss-collection-group-details-omit-capacitylimits-and-storageconfiguration.md and 20261114T215048Z-aoss-listcollectiongroups-rows-omit-storageconfiguration-that-every-collection.md.

## Evidence
Replay of trace set simparity-wire-aws-v1 (service aoss), divergence cluster service=aoss|ListCollectionGroups|status=200->200|keys=$.collectionGroupSummaries[...].storageConfiguration, verdict=mismatch, owned_by=[] (net-new), stub_path empty:

ListCollectionGroups — expected HTTP 200, got HTTP 200; body diverges:
  $.collectionGroupSummaries[arn="arn:aws:aoss:<region>:<account>:collection-group/<group-id>"].storageConfiguration: missing (expected {'v2Enabled': False}, got None)

Raw replay detail: `$.collectionGroupSummaries[arn="arn:aws:aoss:us-west-2:000000000000:collection-group/2f202jn4gvzz2ncbx7wy"].storageConfiguration: missing (expected {'v2Enabled': False}, got None)` — the region, account and collection-group id in that selector are per-environment/per-run values that fill the ARN template and are NOT part of the requirement; the requirement is that EVERY summary row carries a storageConfiguration object with a v2Enabled boolean derived from the stored group.

Fixture/step: opensearchserverless-collection-group-lifecycle step task#2 (affected_count 1).

Model evidence: smithy_query(query="shape", shape="CollectionGroupSummary,StorageConfiguration", model_path="services/service-com-amazonaws-opensearchserverless-opensearchserverless/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json") -> CollectionGroupSummary has members id, arn, name, numberOfCollections, createdDate, capacityLimits, generation (no storageConfiguration); StorageConfiguration -> "shape 'StorageConfiguration' not found".

## Steps to Reproduce
1. Clone this checkout, boot the emulator from it, and replay trace set simparity-wire-aws-v1.
2. Replay fixture opensearchserverless-collection-group-lifecycle: its setup creates a collection group, then step task#2 issues ListCollectionGroups.
3. Inspect the 200 ListCollectionGroups body: the summary row for the created group has no `storageConfiguration` member (expected an object with `v2Enabled`).
4. After the fix, re-replay opensearchserverless-collection-group-lifecycle#task#2: every summary row must carry storageConfiguration.v2Enabled derived from the stored group record (not a hard-coded constant), and the step must pass.
