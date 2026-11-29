Issue-Source: trace-sweep-divergence
Issue-Trace: iotsitewise-asset-lifecycle-create-active-delete
Issue-Step: setup#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iotsitewise-asset-lifecycle-create-active-delete iotsitewise-create-asset-model-composite-model-lifecycle iotsitewise-batch-get-history-sixteen-entries-answered-seventeen-refused iotsitewise-list-asset-properties-base-filter-and-deleted-asset iotsitewise-update-asset-property-alias-listed-on-that-property iotsitewise-list-assets-all-filter-requires-asset-model-id
Issue-Shape-Id: com.amazonaws.iotsitewise#AWSIoTSiteWise
Issue-Key: iotsitewise|DescribeAssetModel|2xx->2xx|$.assetModelCreationDate
Issue-Key: iotsitewise|DescribeAssetModel|2xx->2xx|$.assetModelLastUpdateDate
Issue-Key: iotsitewise|DescribeAsset|2xx->2xx|$.assetCreationDate
Issue-Key: iotsitewise|DescribeAsset|2xx->2xx|$.assetLastUpdateDate
Issue-Key: iotsitewise|ListAssets|2xx->2xx|$.assetSummaries[*].creationDate
Issue-Key: iotsitewise|ListAssets|2xx->2xx|$.assetSummaries[*].lastUpdateDate
Issue-Commit: cf822c779cbc68a1097c912336fa29a1d47743fc

# Asset and asset-model timestamps are serialized with sub-second float precision instead of AWS's epoch-second Unix times

> _Note: this issue was identified against the code base at commit `cf822c779cbc68a1097c912336fa29a1d47743fc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAsset

## Description
This issue bundles 3 distinct root causes, one per response shape that carries IoT SiteWise resource timestamps. A fixer must close ALL THREE before submitting; each cause names its own failing fixture step. The shared fault is the same: the emulator renders a resource creation/update date as a floating-point epoch value carrying a sub-second fraction, where AWS renders it as a Unix epoch-second timestamp, so the replayed response fails the shape the recording asserts for these members.

Cause 1 of 3: DescribeAssetModel's assetModelCreationDate / assetModelLastUpdateDate.
AWS: both members target com.amazonaws.iotsitewise#Timestamp, a plain Smithy timestamp with NO @timestampFormat trait, on a restJson1 service, so the wire form is the protocol default epoch-seconds (Smithy: DescribeAssetModel output assetModelCreationDate/assetModelLastUpdateDate -> Timestamp, both @required; shape com.amazonaws.iotsitewise#Timestamp declares no timestampFormat). The model documents the sibling members on AssetSummary as "in Unix epoch time". The recorded 200 response carries these members as epoch-second values that satisfy the recording's shape assertion for a SiteWise resource date. Hypothesis: AWS stamps asset-model creation/update at whole-second granularity, so no sub-second fraction appears on the wire.
Emulator: answers 200 with the right members present but valued 1795932013.4638624 for BOTH members - a float with seven fractional digits, i.e. the emulator's raw monotonic/system clock reading passed straight through the serializer, which does not match the shaped epoch-second timestamp the recording asserts.
Why: a client that parses these dates as epoch seconds with second (or millisecond) granularity, or that round-trips them through a fixed-precision timestamp type, reads a value AWS never emits; comparisons and equality checks against other SiteWise dates (and against the same date re-read later) behave differently than against AWS, and strict SDK/schema validation of the timestamp form rejects the response.
Fix: the DescribeAssetModel response serializer (the timestamp rendering shared by the asset-model describe path) must emit the stored creation/update date as an epoch-second timestamp rather than a fractional float.
Traces: iotsitewise-asset-lifecycle-create-active-delete#setup#2 (representative), also iotsitewise-create-asset-model-composite-model-lifecycle#task#4 and #task#7.

Cause 2 of 3: DescribeAsset's assetCreationDate / assetLastUpdateDate.
AWS: same modeling - DescribeAsset output assetCreationDate and assetLastUpdateDate target Timestamp, both @required, no @timestampFormat, restJson1 default epoch-seconds; the recording asserts the epoch-second shape for both.
Emulator: answers 200 with both members valued 1795932016.49489 - again one fractional float for both.
Why: same as Cause 1, on the single most-called describe of the service; every asset-lifecycle client that stores or compares these dates is affected.
Fix: the DescribeAsset response serializer's timestamp rendering (same helper as Cause 1 if shared).
Traces: iotsitewise-asset-lifecycle-create-active-delete#task#4 (representative), also iotsitewise-batch-get-history-sixteen-entries-answered-seventeen-refused#setup#4, iotsitewise-list-asset-properties-base-filter-and-deleted-asset#setup#4, iotsitewise-update-asset-property-alias-listed-on-that-property#setup#4 and #task#6.

Cause 3 of 3: ListAssets' assetSummaries[].creationDate / lastUpdateDate.
AWS: AssetSummary.creationDate and .lastUpdateDate target Timestamp, both @required, and the model documents each as "The date the asset was created, in Unix epoch time." / "...last updated, in Unix epoch time." - epoch-seconds on the wire under restJson1.
Emulator: answers 200 with assetSummaries[0].creationDate and .lastUpdateDate valued 1795932031.2381628, the same fractional-float rendering, inside the list element.
Why: the paginated listing is how clients build asset inventories, so every summary row carries a timestamp form AWS does not produce; sorting or diffing inventory snapshots against AWS-shaped data diverges.
Fix: the ListAssets serializer's AssetSummary timestamp rendering (shared with Causes 1-2).
Traces: iotsitewise-list-assets-all-filter-requires-asset-model-id#task#5.

Related open issues: none of the filed iotsitewise issues covers response timestamp rendering - 20261128T073738Z-iotsitewise-batch-entry-handling-diverges-alias-not-found-text.md concerns batch entry errors and the ingest-window timestamp VALIDATION message, not the serialization of resource dates, and 20261128T073738Z-iotsitewise-single-read-validation-and-control-plane-refusals-diverge.md concerns read validation and control-plane refusals.

The specific numeric values above are that run's clock readings and are not themselves requirements; the requirement is the epoch-second form AWS emits for these members.

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 91.7%, 19 mismatched steps of 228):

Cause 1 - fixture iotsitewise-asset-lifecycle-create-active-delete step setup#2, DescribeAssetModel, expected status 200 / actual status 200; $.assetModelCreationDate: value_mismatch (expected '<shaped-not-asserted>', got 1795932013.4638624); $.assetModelLastUpdateDate: value_mismatch (expected '<shaped-not-asserted>', got 1795932013.4638624). Cluster also covers iotsitewise-create-asset-model-composite-model-lifecycle#task#4 and #task#7 (divergence_key service=iotsitewise|DescribeAssetModel|status=200->200|keys=$.assetModelCreationDate,$.assetModelLastUpdateDate).

Cause 2 - fixture iotsitewise-asset-lifecycle-create-active-delete step task#4, DescribeAsset, 200 -> 200; $.assetCreationDate and $.assetLastUpdateDate: value_mismatch (expected '<shaped-not-asserted>', got 1795932016.49489). Cluster covers 5 steps in total (divergence_key service=iotsitewise|DescribeAsset|status=200->200|keys=$.assetCreationDate,$.assetLastUpdateDate).

Cause 3 - fixture iotsitewise-list-assets-all-filter-requires-asset-model-id step task#5, ListAssets, 200 -> 200; $.assetSummaries[0].creationDate and $.assetSummaries[0].lastUpdateDate: value_mismatch (expected '<shaped-not-asserted>', got 1795932031.2381628) (divergence_key service=iotsitewise|ListAssets|status=200->200|keys=$.assetSummaries[0].creationDate,$.assetSummaries[0].lastUpdateDate).

In every case the HTTP status, the member names and the rest of the payload matched; only the timestamp rendering diverged, and the two dates of a freshly created resource were identical floats.

## Steps to Reproduce
1. CreateAssetModel with a measurement property and wait for the model to become ACTIVE.
2. Cause 1: call DescribeAssetModel on it and inspect assetModelCreationDate / assetModelLastUpdateDate on the wire (raw JSON, not through an SDK that re-formats). They are emitted as a float with a sub-second fraction instead of an epoch-second timestamp.
3. CreateAsset against that model and wait for ACTIVE.
4. Cause 2: call DescribeAsset and inspect assetCreationDate / assetLastUpdateDate in the raw JSON body.
5. Cause 3: call ListAssets(filter='ALL', assetModelId=<the model>) and inspect assetSummaries[].creationDate / lastUpdateDate in the raw JSON body.
6. Compare each with the epoch-second form the recorded AWS responses carry for these members.
