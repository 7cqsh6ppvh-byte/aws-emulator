Issue-Source: trace-sweep-divergence
Issue-Trace: opensearchserverless-cancel-ingestion-job-not-found
Issue-Step: setup#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: opensearchserverless-cancel-ingestion-job-not-found opensearchserverless-collection-group-error-paths opensearchserverless-collection-in-group opensearchserverless-tag-resource-lifecycle opensearchserverless-collection-group-lifecycle
Issue-Shape-Id: com.amazonaws.opensearchserverless#OpenSearchServerless
Issue-Key: aoss|CreateCollectionGroup|2xx->2xx|$.createCollectionGroupDetail.storageConfiguration
Issue-Key: aoss|BatchGetCollectionGroup|2xx->2xx|$.collectionGroupDetails[*].storageConfiguration
Issue-Key: aoss|ListCollectionGroups|2xx->2xx|$.collectionGroupSummaries[arn="arn:aws:aoss:us-west-2:000000000000:collection-group/wjy4f0ehfbg03vvu992c"].storageConfiguration
Issue-Commit: 5b26baa1cd447c6bc267521e934e33d40b656505

# aoss collection-group reads and creates omit storageConfiguration from every representation

> _Note: this issue was identified against the code base at commit `5b26baa1cd447c6bc267521e934e33d40b656505`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCollectionGroup

## Description
3 causes, one shared fault: the collection-group plane renders no `storageConfiguration` member at all. Every AOSS wire response that carries a collection-group representation — the create detail, the batch-read detail and the list summary — reports the group's storage configuration, and the emulator omits it from all three. Each representation is rendered by its own code path, so each is listed as its own cause; a fixer must close all three.

Cause 1 of 3: CreateCollectionGroup.createCollectionGroupDetail.storageConfiguration is absent.
  AWS: recorded behavior only. This service's on-disk Smithy model (services/service-com-amazonaws-opensearchserverless-opensearchserverless/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json) declares NO `storageConfiguration` member on CreateCollectionGroupDetail and no `StorageConfiguration` shape at all (smithy_query query="shape" shape="CreateCollectionGroupDetail" lists id/arn/name/standbyReplicas/description/tags/createdDate/capacityLimits/generation only; shape="StorageConfiguration" -> not found), so the model is stale with respect to the recorded wire. The recording shows a 200 CreateCollectionGroup answering `createCollectionGroupDetail.storageConfiguration` as an object with a boolean member `v2Enabled`. The boolean is a property of the group being created, not a constant: the create recording in this fixture carries v2Enabled=true while the read recordings of other groups carry v2Enabled=false. Hypothesis: it tracks the group's `generation` (ServerlessGeneration CLASSIC|NEXTGEN), which is the only create input that distinguishes the two recordings; it must be derived from the stored group, never hard-coded.
  Emulator: answers 200 with the rest of the detail correct but `$.createCollectionGroupDetail.storageConfiguration` missing (null).
  Why: a client that reads storageConfiguration.v2Enabled to decide whether a group is on the v2 storage stack gets null and cannot tell the two generations apart; SDK deserialization of the member yields None where AWS always populates it, and CloudFormation/IaC drift detection over a collection group sees a property that never materialises.
  Fix: the CreateCollectionGroup handler's output rendering (services/service-com-amazonaws-opensearchserverless-opensearchserverless/src/ops/create_collection_group.rs) plus the group record's detail renderer in src/state.rs; because the member is not in the on-disk model, the fix also has to add the StorageConfiguration shape and the member to the Smithy model so the serializer can emit it.
  Traces: opensearchserverless-cancel-ingestion-job-not-found#setup#2 (also opensearchserverless-collection-group-error-paths#setup#1, opensearchserverless-collection-in-group#setup#2, opensearchserverless-tag-resource-lifecycle#setup#1 — 4 steps in the cluster).

Cause 2 of 3: BatchGetCollectionGroup.collectionGroupDetails[].storageConfiguration is absent.
  AWS: recorded behavior only — CollectionGroupDetail in the on-disk model likewise has no storageConfiguration member, while the recorded 200 response carries `collectionGroupDetails[0].storageConfiguration = {"v2Enabled": false}` for the group under test.
  Emulator: answers 200 and the detail element omits storageConfiguration entirely.
  Why: the batch read is the canonical way a client inspects an existing group, so the same null as cause 1 reaches every reader of an existing group, and a read-after-create comparison against the create response is self-consistent only because both drop the member.
  Fix: the BatchGetCollectionGroup handler and the shared collection-group detail renderer in src/state.rs (same renderer the create should use), plus the model member above.
  Traces: opensearchserverless-collection-group-error-paths#task#4 (also opensearchserverless-collection-group-lifecycle#task#4).

Cause 3 of 3: ListCollectionGroups.collectionGroupSummaries[].storageConfiguration is absent.
  AWS: recorded behavior only — CollectionGroupSummary in the on-disk model has no storageConfiguration member, while the recorded 200 listing carries `storageConfiguration = {"v2Enabled": false}` on the summary row for the listed group.
  Emulator: answers 200 and every summary row omits storageConfiguration.
  Why: a client enumerating groups to find the ones on a given storage generation can never filter, because the discriminating member is null on every row.
  Fix: the ListCollectionGroups handler's summary projection and the shared summary renderer in src/state.rs, plus the model member above.
  Traces: opensearchserverless-collection-group-lifecycle#task#2.

Related already-filed issues (neither covers these steps; both are marked fixed and the divergence recurs across all three representations, so the earlier fixes were incomplete or regressed): 20261023T031626Z-aoss-collection-group-details-omit-capacitylimits-and-storageconfiguration.md and 20261114T215048Z-aoss-listcollectiongroups-rows-omit-storageconfiguration-that-every-collection.md.

## Evidence
Replay of trace set simparity-wire-aws-v1 (aoss):

1) CreateCollectionGroup — expected HTTP 200, got HTTP 200, body diverges:
   $.createCollectionGroupDetail.storageConfiguration: missing (expected {'v2Enabled': True}, got None)
   fixture opensearchserverless-cancel-ingestion-job-not-found step setup#2; cluster also covers opensearchserverless-collection-group-error-paths#setup#1, opensearchserverless-collection-in-group#setup#2, opensearchserverless-tag-resource-lifecycle#setup#1.

2) BatchGetCollectionGroup — expected HTTP 200, got HTTP 200, body diverges:
   $.collectionGroupDetails[0].storageConfiguration: missing (expected {'v2Enabled': False}, got None)
   fixture opensearchserverless-collection-group-error-paths step task#4; cluster also covers opensearchserverless-collection-group-lifecycle#task#4.

3) ListCollectionGroups — expected HTTP 200, got HTTP 200, body diverges:
   $.collectionGroupSummaries[arn="arn:aws:aoss:<region>:<account>:collection-group/<id>"].storageConfiguration: missing (expected {'v2Enabled': False}, got None)
   fixture opensearchserverless-collection-group-lifecycle step task#2.

Model evidence: smithy_query(query="shape", shape="CreateCollectionGroupDetail,CollectionGroupDetail,CollectionGroupSummary,StorageConfiguration") on the service's on-disk model returns no storageConfiguration member on any of the three structures and "shape 'StorageConfiguration' not found".

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: CreateCollectionGroup with a valid name + standbyReplicas (fixture opensearchserverless-cancel-ingestion-job-not-found, step setup#2) and inspect the 200 body — createCollectionGroupDetail has no storageConfiguration.
3. Cause 2: BatchGetCollectionGroup for that group's id/name (fixture opensearchserverless-collection-group-error-paths, step task#4) — collectionGroupDetails[0] has no storageConfiguration.
4. Cause 3: ListCollectionGroups (fixture opensearchserverless-collection-group-lifecycle, step task#2) — the summary row for the group has no storageConfiguration.
5. Re-replay all three fixtures/steps after the fix; each must report storageConfiguration.v2Enabled derived from the stored group.
