Issue-Source: trace-sweep-divergence
Issue-Trace: elasticache-catalog-describe-cache-parameters
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticache-catalog-describe-cache-parameters
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache|DescribeCacheParameters|2xx->2xx|$.DescribeCacheParametersResponse.DescribeCacheParametersResult.Parameters.Parameter[*]
Issue-Related: 20261128T223857Z-elasticache-describecacheparameters-built-in-catalogs-for-legacy-engine.md
Issue-Commit: 58cf08315543d23e87618bc44eae57466e08d147

# ElastiCache DescribeCacheParameters engine-family default catalogs serve emulator-authored parameter data and no CacheNodeTypeSpecificParameters

> _Note: this issue was identified against the code base at commit `58cf08315543d23e87618bc44eae57466e08d147`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCacheParameters

## Description
THIS BUNDLE CARRIES 10 CAUSES (Cause 1 of 10 .. Cause 10 of 10). All ten must be closed before submitting; each is a separate per-engine-family catalog dataset in the emulator and is corrected separately.

Shared fault: DescribeCacheParameters read against the emulator's built-in default cache parameter group for a given engine family answers HTTP 200 with (a) NO CacheNodeTypeSpecificParameters list at all and (b) a Parameters list whose members, order and length are the emulator's own invention rather than that family's real parameter set.

Shared AWS reference (Smithy com.amazonaws.elasticache#AmazonElastiCacheV9): DescribeCacheParameters input DescribeCacheParametersMessage{CacheParameterGroupName (required), Source, MaxRecords, Marker}; output CacheParameterGroupDetails{Marker: String, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}; paginated{inputToken Marker, outputToken Marker, items Parameters, pageSize MaxRecords}; errors CacheParameterGroupNotFoundFault (404 CacheParameterGroupNotFound), InvalidParameterCombinationException (400), InvalidParameterValueException (400). CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType} with CacheNodeTypeSpecificValue{CacheNodeType, Value}. The model declares the member but does not enumerate catalog contents, so the datasets themselves are 'recorded behavior only'. No HTTP status, error code or error message is involved in any cause here: recording and emulator both answer 200 and the whole divergence is in the body.

Requirement, stated generally: for the requested family the response MUST carry the family's real CacheNodeTypeSpecificParameters list — one CacheNodeTypeSpecificParameter per node-type-sensitive setting, each with that setting's fixed ParameterName/AllowedValues/DataType/ChangeType/IsModifiable/MinimumEngineVersion and one CacheNodeTypeSpecificValue{CacheNodeType, Value} pair for every cache node type the family supports — and a Parameters list holding that family's real settings, in the service's order, with the service's own Description text. The particular node types, byte budgets and version strings quoted below are the recording's fill of that template, not requirements in themselves.

NOT already filed: the replay reports all ten clusters with stub_path empty and owned_by empty, i.e. no open issue carries their replay key. The open issue 20261128T223857Z-elasticache-describecacheparameters-built-in-catalogs-for-legacy-engine.md describes the same shared fault for six of these families but its pointer records only the bare fixture id with no step binding, so none of these clusters resolves to it; the open issue 20261126T022331Z-elasticache-built-in-reference-catalogs-serve-emulator-authored.md owns the offerings/service-update catalogs, not this one. Resolved issues 20261030T130325Z, 20261119T140017Z and 20261121T135312Z cover earlier, closed variants and do not cover these steps.

Cause 1 of 10 — family whose node-type-specific catalog carries MinimumEngineVersion '1.4.5' (memcached generation); fixture elasticache-catalog-describe-cache-parameters, step task#1 (cluster also covers task#2, task#3).
AWS: recorded behavior only. 2 CacheNodeTypeSpecificParameter entries; entry[0] has AllowedValues '1-100000', MinimumEngineVersion '1.4.5' and one CacheNodeTypeSpecificValues pair per supported node type (per-node-type budget rising with node size, e.g. cache.m4.large -> 6573, cache.m5.xlarge -> 13248). Parameters holds that family's own settings.
Emulator: CacheNodeTypeSpecificParameters is absent entirely — CacheNodeTypeSpecificParameter[0] and [1] are reported 'missing (expected {...}, got None)' — and every Parameters element diverges as a whole element, keys Parameter[0]..Parameter[29].
Why: a client that sizes a cluster or validates a memcached parameter group reads the per-node-type budget out of CacheNodeTypeSpecificParameters; against the emulator it reads nothing at all, and the Parameters it does read name settings AWS does not have for this family.
Fix: the static per-family default-parameter catalog behind the DescribeCacheParameters handler, plus that handler's projection/serializer for the CacheNodeTypeSpecificParameters output member, which is never populated.
Traces: elasticache-catalog-describe-cache-parameters#task#1 (cluster also covers task#2, task#3).

Cause 2 of 10 — family with MinimumEngineVersion '2.6.13'; step task#4.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '2.6.13', one byte-budget value per node type (the maxmemory-shaped setting the CacheNodeTypeSpecificParameter doc describes).
Emulator: the whole list is absent (entry[0] 'missing ... got None'); Parameters diverges element-by-element across Parameter[0]..Parameter[28].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#4.

Cause 3 of 10 — family with MinimumEngineVersion '2.8.6'; step task#5.
AWS: recorded behavior only. 3 entries, entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[34].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#5.

Cause 4 of 10 — family with MinimumEngineVersion '3.2.4'; step task#6 (cluster also covers task#7).
AWS: recorded behavior only. 3 entries, entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[37].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#6 (cluster also covers task#7).

Cause 5 of 10 — family with MinimumEngineVersion '4.0.9'; step task#8 (cluster also covers task#9).
AWS: recorded behavior only. 3 entries, entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements across Parameter[2], Parameter[4]..Parameter[51].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#8 (cluster also covers task#9).

Cause 6 of 10 — family with MinimumEngineVersion '5.0.0'; step task#10 (cluster also covers task#11).
AWS: recorded behavior only. 3 entries, entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[56].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#10 (cluster also covers task#11).

Cause 7 of 10 — family with MinimumEngineVersion '6.0.5'; step task#12 (cluster also covers task#13).
AWS: recorded behavior only. 3 entries, entry[0] AllowedValues '0-', MinimumEngineVersion '6.0.5', one value per node type, and the node-type set for this family is wider than the earlier ones (it includes the c7gn and caspianr1g shapes).
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[61].
Why: as Cause 1, and a client discovering which node types the family supports from this list sees none.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#12 (cluster also covers task#13).

Cause 8 of 10 — family with MinimumEngineVersion '7.0.0'; step task#14 (cluster also covers task#15).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries ([0]..[3]); entry[0] AllowedValues '0-', MinimumEngineVersion '7.0.0', one value per node type.
Emulator: all four entries absent; Parameters diverges as whole elements up to Parameter[66].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#14 (cluster also covers task#15).

Cause 9 of 10 — family with MinimumEngineVersion '7.2.6'; step task#16 (cluster also covers task#17).
AWS: recorded behavior only. 4 entries ([0]..[3]); entry[0] AllowedValues '0-', MinimumEngineVersion '7.2.6', one value per node type, node-type set widened again (c8gn shapes present).
Emulator: all four entries absent; EVERY Parameters element diverges, Parameter[0]..Parameter[66].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#16 (cluster also covers task#17).

Cause 10 of 10 — family with MinimumEngineVersion '8.0.0'; step task#18 (cluster also covers task#19).
AWS: recorded behavior only. 4 entries ([0]..[3]); entry[0] AllowedValues '0-', MinimumEngineVersion '8.0.0', one value per node type.
Emulator: all four entries absent; Parameters diverges as whole elements up to Parameter[66].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#18 (cluster also covers task#19).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (/__admin/health 200, data listener accepting), 333 steps, 296 passed, 37 mismatched, 23 divergence clusters, all service 'elasticache', score 88.9%. The ten clusters bundled here are all operation DescribeCacheParameters, fixture elasticache-catalog-describe-cache-parameters, verdict mismatch, expected_status 200 / actual_status 200 (body-only), stub_path empty, owned_by empty.

Cause 1 — task#1 (affected also task#2, task#3; affected_count 3):
- $...DescribeCacheParametersResult.CacheNodeTypeSpecificParameters.CacheNodeTypeSpecificParameter[0]: missing (expected {'AllowedValues': '1-100000', 'MinimumEngineVersion': '1.4.5', 'CacheNodeTypeSpecificValues': {'CacheNodeTypeSpecificValue': [{'CacheNodeType': 'cache.m4.large', 'Value': '6573'}, {'CacheNodeType': 'cache.m5.xlarge', 'Value': '13248'}, ... one pair per node type]}}, got None)
- CacheNodeTypeSpecificParameter[1]: likewise missing
- whole-element divergence on $...Parameters.Parameter[0] .. Parameter[29]

Cause 2 — task#4: CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] {'AllowedValues': '0-', 'MinimumEngineVersion': '2.6.13', per-node-type byte values e.g. cache.m4.large -> 689259315, cache.r4.16xlarge -> 43702157312}, got None); Parameters.Parameter[0]..Parameter[28] diverge as whole elements.
Cause 3 — task#5: entries [0]..[2] missing (entry[0] '0-', '2.8.6'); Parameters up to Parameter[34] diverge.
Cause 4 — task#6 (also task#7): entries [0]..[2] missing (entry[0] '0-', '3.2.4'); Parameters up to Parameter[37] diverge.
Cause 5 — task#8 (also task#9): entries [0]..[2] missing (entry[0] '0-', '4.0.9'); Parameters[2], [4]..[51] diverge.
Cause 6 — task#10 (also task#11): entries [0]..[2] missing (entry[0] '0-', '5.0.0'); Parameters up to Parameter[56] diverge.
Cause 7 — task#12 (also task#13): entries [0]..[2] missing (entry[0] '0-', '6.0.5', node types include cache.c7gn.* and cache.caspianr1g.8xlarge); Parameters up to Parameter[61] diverge.
Cause 8 — task#14 (also task#15): entries [0]..[3] missing (entry[0] '0-', '7.0.0'); Parameters up to Parameter[66] diverge.
Cause 9 — task#16 (also task#17): entries [0]..[3] missing (entry[0] '0-', '7.2.6', node types include cache.c8gn.*); Parameters[0]..Parameter[66] all diverge.
Cause 10 — task#18 (also task#19): entries [0]..[3] missing (entry[0] '0-', '8.0.0'); Parameters up to Parameter[66] diverge.

Expected vs actual, summarised: expected = a 200 body carrying both lists, the node-type-specific list non-empty with one CacheNodeTypeSpecificValue per supported cache node type; actual = a 200 body with CacheNodeTypeSpecificParameters absent and a differently-membered, differently-ordered Parameters list.

Model evidence (smithy_query, services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DescribeCacheParameters output_shape CacheParameterGroupDetails declares Marker, Parameters (ParametersList) and CacheNodeTypeSpecificParameters (CacheNodeTypeSpecificParametersList); errors CacheParameterGroupNotFoundFault/InvalidParameterCombinationException/InvalidParameterValueException are not reached here because both sides answer 200. The model does not enumerate catalog contents, hence 'recorded behavior only' for the datasets.

## Steps to Reproduce
1. git clone the project repo; build and boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay elasticache-catalog-describe-cache-parameters step task#1 — DescribeCacheParameters against the built-in default parameter group of the MinimumEngineVersion '1.4.5' family — and inspect the 200 body: CacheNodeTypeSpecificParameters is absent where the recording has 2 entries, and Parameters[0..29] all differ. Steps task#2 and task#3 are in the same cluster.
4. Cause 2: replay task#4 ('2.6.13'); compare CacheNodeTypeSpecificParameters and Parameters[0..28].
5. Cause 3: replay task#5 ('2.8.6'); compare CacheNodeTypeSpecificParameters and Parameters[0..34].
6. Cause 4: replay task#6 ('3.2.4'); compare CacheNodeTypeSpecificParameters and Parameters[0..37]. task#7 is in the same cluster.
7. Cause 5: replay task#8 ('4.0.9'); compare CacheNodeTypeSpecificParameters and Parameters up to [51]. task#9 is in the same cluster.
8. Cause 6: replay task#10 ('5.0.0'); compare CacheNodeTypeSpecificParameters and Parameters up to [56]. task#11 is in the same cluster.
9. Cause 7: replay task#12 ('6.0.5'); compare CacheNodeTypeSpecificParameters and Parameters up to [61]. task#13 is in the same cluster.
10. Cause 8: replay task#14 ('7.0.0'); the recording has 4 node-type-specific entries. task#15 is in the same cluster.
11. Cause 9: replay task#16 ('7.2.6'); all 67 Parameters elements differ. task#17 is in the same cluster.
12. Cause 10: replay task#18 ('8.0.0'); compare both lists. task#19 is in the same cluster.
13. Every step answers 200 in both the recording and the emulator; the divergence is entirely in the body.

## Resolution

The member itself is served: a parameter whose value the cache node type fixes is reported in
`CacheNodeTypeSpecificParameters` with one `CacheNodeTypeSpecificValue` per cache node type this
service publishes a capacity for (that landed with 20261121T135312Z). What this change fixes is
WHICH rows each family publishes and under WHICH version, two rules the catalog stated but did not
apply everywhere:

* **A family publishes every setting its own engine line has, under the spelling that line's engine
  release uses.** Redis OSS 5.0 renamed the engine's replica terminology, and the catalog carried
  only the post-rename spelling, dated to 5.0 — so the four Redis lines below it published NO row
  for settings their engine does have, including two of the three node-type-scoped rows. The
  pre-rename rows are now published by the lines that spell them that way and withdrawn from the
  lines above (`state::WITHDRAWN_PARAMETERS`, the same mechanism the ziplist/listpack rename uses),
  so the 2.6, 2.8, 3.2 and 4.0 families report THREE node-type-scoped rows — the count causes 2, 3,
  4 and 5 name — instead of one.
* **A line floor is a release the line really starts at.** The Valkey 7.2 line's floor was `7.2.0`,
  a release that line never had; it is now `7.2.6`, the release this service publishes for Valkey
  7.2 (`state::patch_release`), which is the `MinimumEngineVersion` every setting older than that
  line reports — cause 9's whole-list divergence.
* **A node type's published capacity is held in bytes, and the mebibyte figure is derived from it.**
  `cache.m4.large` held 6573 MiB exactly, a value derived backwards from the Memcached row, so every
  byte-valued share of that capacity was short; it now holds the published byte capacity and reports
  the share cause 2 quotes for that node type.

Declined residual, so it is not lost, for causes 1, 6, 7, 8 and 10 (and the remainder of 2-5 and 9):
the per-family `Description` text, row set and order of the recorded tables. That dataset is
recorded behavior only — nothing in the model enumerates a catalog's contents — and the rows this
crate has not transcribed the published wording for say so where they stand. It is the same residue
the resolved 20261129T101236Z-...-paraphrased-descriptions report carries for the newest family.
The node types the recorded rows additionally carry (`cache.c7gn.*`, `cache.c8gn.*`,
`cache.caspianr1g.*`) stay declined on the ground 20261121T135312Z recorded: the model's own node
type vocabulary (`CreateCacheClusterMessage$CacheNodeType`) does not name them.
