Issue-Source: trace-sweep-divergence
Issue-Trace: opensearchserverless-collection-group-lifecycle
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearchserverless-collection-group-lifecycle
Issue-Shape-Id: com.amazonaws.opensearchserverless#OpenSearchServerless
Issue-Key: aoss|ListCollectionGroups|2xx->2xx|$.collectionGroupSummaries[arn="arn:aws:aoss:us-west-2:000000000000:collection-group/sgwhlbtfiqpwdhddxa8o"].storageConfiguration
Issue-Commit: 1f566d0168cede49c6c05a2d3bac6c1260f786ee

# aoss ListCollectionGroups summary rows drop storageConfiguration member entirely

> _Note: this issue was identified against the code base at commit `1f566d0168cede49c6c05a2d3bac6c1260f786ee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListCollectionGroups

## Description
1 cause: the AOSS ListCollectionGroups summary projection renders no `storageConfiguration` member on any row.

Cause 1 of 1: ListCollectionGroups.collectionGroupSummaries[].storageConfiguration is absent from every listed row.
  AWS: recorded behavior only. The service's on-disk Smithy model (services/service-com-amazonaws-opensearchserverless-opensearchserverless/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json) is stale here: smithy_query(query="shape", shape="CollectionGroupSummary,StorageConfiguration") reports CollectionGroupSummary with members id/arn/name/numberOfCollections/createdDate/capacityLimits/generation only, and "shape 'StorageConfiguration' not found". smithy_query(query="operation", operation="ListCollectionGroups") shows output {collectionGroupSummaries: CollectionGroupSummaries, nextToken}, errors InternalServerException(500)/ValidationException(400), readonly, paginated on nextToken/maxResults. The recording shows the real service answering HTTP 200 with each summary row carrying `storageConfiguration` as an object with a boolean member `v2Enabled`. The boolean is a per-group property derived from the stored group, not a constant: create recordings of a group carry v2Enabled=true while read/list recordings of other groups carry v2Enabled=false. Hypothesis: it tracks the group's `generation` (ServerlessGeneration CLASSIC|NEXTGEN), the only distinguishing create input; it must be derived from the stored group record and never hard-coded.
  Emulator: answers HTTP 200 with the row otherwise correct, but `$.collectionGroupSummaries[*].storageConfiguration` is missing (deserialises to None) on every row.
  Why: a client enumerating collection groups to find the ones on a given storage generation can never filter or branch, because the discriminating member is null on every row; SDK models deserialise the member as absent where AWS always populates it, and a list-then-read comparison appears self-consistent only because the member is dropped in both places.
  Fix: the ListCollectionGroups handler's summary projection and the shared collection-group summary renderer in the service's state module; because the member is not in the on-disk model, the fix must also add the StorageConfiguration shape and the `storageConfiguration` member to CollectionGroupSummary so the serializer can emit it.
  Traces: opensearchserverless-collection-group-lifecycle#task#2 (cluster of 1).

Related already-filed issue: 20261129T141750Z-aoss-collection-group-reads-and-creates-omit-storageconfiguration.md discusses the same shared fault for CreateCollectionGroup and BatchGetCollectionGroup and mentions this list path, but its recorded ListCollectionGroups replay key is pinned to a different generated collection-group ARN, so this replay step is NOT owned by it (the replay report returns owned_by=[] for this cluster) and the list projection is still diverging. 20261114T215048Z-aoss-listcollectiongroups-rows-omit-storageconfiguration-that-every-collection.md is already marked fixed and does not cover this step, so that earlier fix was incomplete or has regressed.

## Evidence
Replay of trace set simparity-wire-aws-v1 (service aoss), 164 steps, 11 mismatched.

ListCollectionGroups — expected HTTP 200, got HTTP 200, body diverges:
  $.collectionGroupSummaries[arn="arn:aws:aoss:<region>:<account>:collection-group/<group-id>"].storageConfiguration: missing (expected {'v2Enabled': False}, got None)

Divergence key reported by the replay: service=aoss|ListCollectionGroups|status=200->200|keys=$.collectionGroupSummaries[...].storageConfiguration
Fixture: opensearchserverless-collection-group-lifecycle, step task#2, owned_by: [] (not covered by any open issue's replay key), stub_path: none.

Expected (AWS, per recording): every summary row contains storageConfiguration = {"v2Enabled": <bool derived from the stored group>}.
Actual (emulator): the member is absent from the row.

Model evidence: smithy_query shape="CollectionGroupSummary" lists no storageConfiguration member; shape="StorageConfiguration" -> "shape 'StorageConfiguration' not found".

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Create a collection group (fixture opensearchserverless-collection-group-lifecycle setup), then issue ListCollectionGroups (fixture opensearchserverless-collection-group-lifecycle, step task#2).
3. Inspect the HTTP 200 body: the summary row for the created group has no storageConfiguration member, while the recorded AWS response carries storageConfiguration.v2Enabled.
4. After the fix, re-replay opensearchserverless-collection-group-lifecycle#task#2; every summary row must carry storageConfiguration.v2Enabled derived from the stored group's generation, not a hard-coded constant.
