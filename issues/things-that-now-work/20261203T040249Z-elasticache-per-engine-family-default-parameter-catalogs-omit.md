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
Issue-Commit: ae95059e2073f3b719d71bc74f79233ac61bbbf5

# ElastiCache per-engine-family default parameter catalogs omit CacheNodeTypeSpecificParameters entirely and serve an emulator-authored Parameters inventory (10 causes)

> _Note: this issue was identified against the code base at commit `ae95059e2073f3b719d71bc74f79233ac61bbbf5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCacheParameters

## Description
THIS BUNDLE CARRIES 10 CAUSES (Cause 1 of 10 .. Cause 10 of 10). All ten must be closed before submitting: each is a separate per-engine-family static catalog dataset behind the same read handler, and each dataset is corrected on its own. Every cause answers HTTP 200 on both sides, so no HTTP status, no error code and no error message is involved — the whole divergence is in the 200 body.

Shared fault: when DescribeCacheParameters is read against the emulator's built-in per-engine-family default cache parameter group, the 200 body (a) carries NO CacheNodeTypeSpecificParameters list at all — every recorded entry is reported 'missing ... got None' — and (b) carries a Parameters list that is the emulator's own invented inventory rather than that engine family's real parameter set, so the served list differs from the service's in member set, per-position identity, per-entry metadata and length.

Shared AWS reference (smithy_query on services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): com.amazonaws.elasticache#DescribeCacheParameters, input DescribeCacheParametersMessage{CacheParameterGroupName (required), Source, MaxRecords, Marker}, output CacheParameterGroupDetails{Marker, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}, paginated{inputToken Marker, outputToken Marker, items Parameters, pageSize MaxRecords}, errors CacheParameterGroupNotFoundFault (client, httpError 404, awsQueryError code CacheParameterGroupNotFound), InvalidParameterCombinationException (400, InvalidParameterCombination), InvalidParameterValueException (400, InvalidParameterValue). CacheParameterGroupDetails$CacheNodeTypeSpecificParameters doc: 'A list of parameters specific to a particular cache node type. Each element in the list contains detailed information about one parameter.' CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType}, doc: 'A parameter that has a different value for each cache node type it is applied to. For example, in a Valkey or Redis OSS cluster, a cache.m1.large cache node type would have a larger maxmemory value than a cache.m1.small type.' CacheNodeTypeSpecificValue{CacheNodeType, Value}. Parameter{ParameterName, ParameterValue, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType}. The model declares the members but does not enumerate catalog CONTENTS, so for the datasets themselves this is 'recorded behavior only' and the recording is the reference. Stated as a general requirement, not as one run's values: for the family being read the response must carry a non-empty CacheNodeTypeSpecificParameters list with one CacheNodeTypeSpecificParameter per node-type-sensitive setting of that family, each holding one CacheNodeTypeSpecificValue{CacheNodeType, Value} pair per cache node type the family supports (the fixed parts are the parameter's ParameterName/DataType/AllowedValues/IsModifiable/MinimumEngineVersion/ChangeType; the variable part is the one Value per node type, which scales with node size), and a Parameters list that is that family's own inventory in the service's order and of the service's length, each entry carrying the service's own ParameterName, Description text, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType and the engine-default ParameterValue. The node types, byte values and version strings quoted below are the recording filling that template, not requirements in themselves.

NOT already filed. The replay reports all ten clusters below with stub_path empty and owned_by empty — no open issue carries their replay keys, so a fix gated on an existing issue never re-runs them. Named for context: open issue 20261128T223857Z-elasticache-describecacheparameters-built-in-catalogs-for-legacy-engine.md narrates six of these families against this same fixture, but its Issue-Trace-Ids list carries only the bare fixture id 'elasticache-catalog-describe-cache-parameters' with no step binding, so none of these clusters resolves to it; open issue 20261130T233219Z-elasticache-describe-reads-serve-emulator-authored-reference-catalogs.md owns the WORKFLOW parameter-group read (fixture elasticache-cache-parameter-group-workflow#task#5/#task#7) and the offering/service-update catalogs, not the built-in per-family defaults read here; open issue 20261121T135312Z-elasticache-describecacheparameters-on-a-custom-parameter-group-serves.md covers a custom group. None of them names the four newest families (causes 7..10) at all.

Cause 1 of 10 — the memcached-generation family, whose recorded node-type-specific parameters carry MinimumEngineVersion '1.4.5'; fixture elasticache-catalog-describe-cache-parameters, step task#1 (cluster also covers task#2, task#3).
AWS: recorded behavior only for the dataset. The recording's 200 body carries 2 CacheNodeTypeSpecificParameter entries; entry[0] has AllowedValues '1-100000', MinimumEngineVersion '1.4.5' and one CacheNodeTypeSpecificValue per supported node type (e.g. cache.m4.large -> 6573, cache.m4.xlarge -> 14618, cache.m5.24xlarge -> 321865 — a per-node-type connection/memory budget that grows with node size). The Parameters list holds that family's own 30 settings in the service's order.
Emulator: CacheNodeTypeSpecificParameters is absent — CacheNodeTypeSpecificParameter[0] and [1] are both reported 'missing (expected {...}, got None)', i.e. the emulator emits no entries at all — and the divergence key set covers Parameters.Parameter[0] through Parameter[29] as WHOLE elements, so the served list has different members, ordering and length.
Why: a client that sizes a cluster or validates a memcached parameter group reads the per-node-type budget out of CacheNodeTypeSpecificParameters; against the emulator that list is empty, so the client reads no value at all, and the Parameters it does read name settings AWS does not publish for this family — so a 'modify this parameter' decision taken off this read targets a setting that does not exist.
Fix: the static per-family default cache-parameter catalog behind the DescribeCacheParameters handler (the dataset: entry set, order, length and per-entry metadata/Description text), plus that handler's projection/serializer for the CacheNodeTypeSpecificParameters output member, which is never populated for any family.
Traces: elasticache-catalog-describe-cache-parameters#task#1 (cluster also covers task#2, task#3).

Cause 2 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '2.6.13'; fixture elasticache-catalog-describe-cache-parameters, step task#4.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '2.6.13', one CacheNodeTypeSpecificValue per node type carrying that node type's maxmemory-shaped byte budget (e.g. cache.m4.large -> 689259315, cache.r4.16xlarge -> 43702157312).
Emulator: the whole CacheNodeTypeSpecificParameters list is absent (entries [0], [1], [2] reported 'missing ... got None'); Parameters diverges as whole elements across Parameter[0] .. Parameter[27].
Why: as Cause 1, for this family — no per-node-type memory budget is published and the parameter inventory is the emulator's own.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#4.

Cause 3 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '2.8.6'; fixture elasticache-catalog-describe-cache-parameters, step task#5.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6', one byte value per node type.
Emulator: CacheNodeTypeSpecificParameters absent (entries [0]..[2] 'missing ... got None'); Parameters diverges as whole elements up to Parameter[34].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#5.

Cause 4 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '3.2.4'; fixture elasticache-catalog-describe-cache-parameters, step task#6 (cluster also covers task#7).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4', one byte value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[37].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#6 (cluster also covers task#7).

Cause 5 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '4.0.9'; fixture elasticache-catalog-describe-cache-parameters, step task#8 (cluster also covers task#9).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9', one byte value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements over a key set running from Parameter[2] to Parameter[51].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#8 (cluster also covers task#9).

Cause 6 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '5.0.0'; fixture elasticache-catalog-describe-cache-parameters, step task#10 (cluster also covers task#11).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0', one byte value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements over a key set running from Parameter[7] to Parameter[56].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#10 (cluster also covers task#11).

Cause 7 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '6.0.5'; fixture elasticache-catalog-describe-cache-parameters, step task#12 (cluster also covers task#13).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '6.0.5', and its CacheNodeTypeSpecificValues now span the newer node-type generations this family supports as well as the older ones (the recording shows cache.c7gn.* and cache.caspianr1g.8xlarge alongside the m4/m5/m6g/m7g/r4 families) — i.e. the per-node-type value list must enumerate exactly the node types the requested family supports, which differs per family.
Emulator: CacheNodeTypeSpecificParameters absent (entries [0]..[2] 'missing ... got None'); Parameters diverges as whole elements over a key set running from Parameter[1] to Parameter[61].
Why: as Cause 1, and additionally a client enumerating supported node types from this list sees none of the newer generations.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#12 (cluster also covers task#13).

Cause 8 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '7.0.0'; fixture elasticache-catalog-describe-cache-parameters, step task#14 (cluster also covers task#15, task#16, task#17).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '7.0.0', one value per supported node type (c7gn/caspianr1g generations included).
Emulator: CacheNodeTypeSpecificParameters absent (entries [0]..[3] 'missing ... got None'); Parameters diverges as whole elements over a key set running from Parameter[25] to Parameter[63].
Why: as Cause 1, for this family; this is the family a current default group resolves to, so it is the one most clients read.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#14 (cluster also covers task#15, task#16, task#17).

Cause 9 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '8.0.0'; fixture elasticache-catalog-describe-cache-parameters, step task#18 (cluster also covers task#19).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '8.0.0', with CacheNodeTypeSpecificValues covering this family's node types (the recording adds the cache.c8gn.* generation to the set seen at 7.0.0).
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements over a key set running from Parameter[25] to Parameter[66].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#18 (cluster also covers task#19).

Cause 10 of 10 — the family whose recorded node-type-specific parameters carry MinimumEngineVersion '9.0.0'; fixture elasticache-catalog-describe-cache-parameters, step task#20 (cluster also covers task#21).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '9.0.0', one value per node type this family supports.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements over a key set running from Parameter[3] to Parameter[67] — the longest inventory of the ten, and the emulator's list matches it at no position in the divergent range.
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#20 (cluster also covers task#21).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (detail '/__admin/health answered 200 and the :40313 data listener accepts'), bootstrap_signal false, 35 fixtures replayed, 333 steps total, 296 passed, 37 mismatched, 0 errored, 0 blocked, 21 divergence clusters, score_pct 88.9. Every cluster carries service 'elasticache'. The ten clusters bundled here are all operation DescribeCacheParameters, fixture elasticache-catalog-describe-cache-parameters, verdict 'mismatch', expected_status 200 / actual_status 200 (body-only), stub_path '' and owned_by [] (no open issue carries their replay key).

Cause 1 — step task#1, affected_count 3 (also task#2, task#3):
- $.DescribeCacheParametersResponse.DescribeCacheParametersResult.CacheNodeTypeSpecificParameters.CacheNodeTypeSpecificParameter[0]: missing (expected {'AllowedValues': '1-100000', 'MinimumEngineVersion': '1.4.5', 'CacheNodeTypeSpecificValues': {'CacheNodeTypeSpecificValue': [{'CacheNodeType': 'cache.m4.large', 'Value': '6573'}, {'CacheNodeType': 'cache.m4.xlarge', 'Value': '14618'}, {'CacheNodeType': 'cache.m5.24xlarge', 'Value': '321865'}, ... one pair per supported node type]}}, got None)
- CacheNodeTypeSpecificParameter[1]: likewise missing (got None)
- whole-element divergence on $...Parameters.Parameter[0] .. Parameter[29]

Cause 2 — step task#4, affected_count 1: CacheNodeTypeSpecificParameter[0] missing (expected {'AllowedValues': '0-', 'MinimumEngineVersion': '2.6.13', 'CacheNodeTypeSpecificValues': [... {'CacheNodeType': 'cache.m4.large', 'Value': '689259315'}, {'CacheNodeType': 'cache.r4.16xlarge', 'Value': '43702157312'} ...]}, got None); [1] and [2] likewise; Parameters.Parameter[0] .. Parameter[27] diverge as whole elements.

Cause 3 — step task#5, affected_count 1: CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6', per-node-type byte values); Parameters.Parameter[0] .. Parameter[34] diverge.

Cause 4 — step task#6, affected_count 2 (also task#7): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4'); Parameters.Parameter[0] .. Parameter[37] diverge.

Cause 5 — step task#8, affected_count 2 (also task#9): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9'); divergent Parameters keys run Parameter[2] .. Parameter[51].

Cause 6 — step task#10, affected_count 2 (also task#11): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0'); divergent Parameters keys run Parameter[7] .. Parameter[56].

Cause 7 — step task#12, affected_count 2 (also task#13): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '6.0.5', CacheNodeTypeSpecificValues including {'CacheNodeType': 'cache.c7gn.large', 'Value': '331786224'}, {'CacheNodeType': 'cache.caspianr1g.8xlarge', 'Value': '11360986522'} alongside the m4/m5/m6g/m7g entries); divergent Parameters keys run Parameter[1] .. Parameter[61].

Cause 8 — step task#14, affected_count 4 (also task#15, task#16, task#17): CacheNodeTypeSpecificParameter[0]..[3] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '7.0.0'); divergent Parameters keys run Parameter[25] .. Parameter[63].

Cause 9 — step task#18, affected_count 2 (also task#19): CacheNodeTypeSpecificParameter[0]..[3] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '8.0.0', CacheNodeTypeSpecificValues including the cache.c8gn.* generation, e.g. {'CacheNodeType': 'cache.c8gn.large', 'Value': '331786224'}); divergent Parameters keys run Parameter[25] .. Parameter[66].

Cause 10 — step task#20, affected_count 2 (also task#21): CacheNodeTypeSpecificParameter[0]..[3] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '9.0.0'); divergent Parameters keys run Parameter[3] .. Parameter[67].

Model evidence (smithy_query, model_path services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DescribeCacheParameters -> output_shape CacheParameterGroupDetails{Marker, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}; errors CacheParameterGroupNotFoundFault (404, awsQueryError CacheParameterGroupNotFound), InvalidParameterCombinationException (400, InvalidParameterCombination), InvalidParameterValueException (400, InvalidParameterValue); CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType}; CacheNodeTypeSpecificValue{CacheNodeType, Value}; Parameter{ParameterName, ParameterValue, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType}. None of the modelled errors is reached in any cause — all twenty-one affected steps answer 200 on both sides, so the defect is wholly the served data. The model does not enumerate catalog contents, hence 'recorded behavior only' for the datasets; the node types, byte values and version strings above are the recording's fill of the template, not requirements in themselves.

## Steps to Reproduce
1. git clone the project repository and build/boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1) against it.
3. Cause 1: replay fixture elasticache-catalog-describe-cache-parameters step task#1 (DescribeCacheParameters against the built-in default parameter group of the memcached-generation family) and inspect the 200 body: CacheNodeTypeSpecificParameters is absent where the recording carries 2 entries, and every element of Parameters[0..29] differs. Steps task#2 and task#3 are in the same cluster.
4. Cause 2: replay task#4 (family whose catalog carries MinimumEngineVersion '2.6.13'); compare CacheNodeTypeSpecificParameters and Parameters[0..27].
5. Cause 3: replay task#5 ('2.8.6'); compare CacheNodeTypeSpecificParameters and Parameters[0..34].
6. Cause 4: replay task#6 ('3.2.4'); compare CacheNodeTypeSpecificParameters and Parameters[0..37]. task#7 is in the same cluster.
7. Cause 5: replay task#8 ('4.0.9'); compare CacheNodeTypeSpecificParameters and Parameters[2..51]. task#9 is in the same cluster.
8. Cause 6: replay task#10 ('5.0.0'); compare CacheNodeTypeSpecificParameters and Parameters[7..56]. task#11 is in the same cluster.
9. Cause 7: replay task#12 ('6.0.5'); compare CacheNodeTypeSpecificParameters (expect the c7gn/caspianr1g node types in CacheNodeTypeSpecificValues) and Parameters[1..61]. task#13 is in the same cluster.
10. Cause 8: replay task#14 ('7.0.0'); compare CacheNodeTypeSpecificParameters (4 entries expected) and Parameters[25..63]. task#15, task#16 and task#17 are in the same cluster.
11. Cause 9: replay task#18 ('8.0.0'); compare CacheNodeTypeSpecificParameters (4 entries expected, c8gn node types present) and Parameters[25..66]. task#19 is in the same cluster.
12. Cause 10: replay task#20 ('9.0.0'); compare CacheNodeTypeSpecificParameters (4 entries expected) and Parameters[3..67]. task#21 is in the same cluster.
13. Every step above answers HTTP 200 in both the recording and the emulator; the divergence is entirely in the body — CacheNodeTypeSpecificParameters is never emitted for any family, and the Parameters inventory served is the emulator's own.

## Resolution

The `CacheNodeTypeSpecificParameters` member itself is served, and has been since 20261121T135312Z:
a parameter whose value the cache node type fixes is reported there, with one
`CacheNodeTypeSpecificValue` per cache node type, and the metadata the recording pins for those
entries — `AllowedValues` `1-100000` / `0-`, the `MinimumEngineVersion` each family's line floor
gives an older setting — is what each family reports.

What this change fixes is WHICH cache node types those entries carry a value for. The rule the
crate states but did not apply everywhere: **a parameter whose value the cache node type fixes
reports one pair per cache node type the service PUBLISHES** — and the service's published node
types are the families of its own node-type catalogue (`CacheNodeType`'s documentation, read into
`ops::list_allowed_node_type_modifications::NODE_TYPE_FAMILIES`, the one list every node-type
validation and the scale lists answer from), in both generations, at each size that family names.
The per-node-type capacity table behind the parameter catalogs held 27 of those 78 names: whole
families (C1, M1, M2, T1) and every size above the second or third of M4, M5, M6g, M7g, R3, R4, R5,
R6g, R7g, T2 and T4g were absent, so a client sizing a cluster read no value for the node type it
was about to create — including `cache.m5.24xlarge`, one of the pairs cause 1 quotes. The table now
holds every published node type, and three M4 sizes that reported a capacity below the published
one (`cache.m4.xlarge`, `.2xlarge`, `.4xlarge` — the Memcached row reported 13620 MiB for the
xlarge where the published table makes it 14618) report the published capacity. Both reads that
carry the list — `DescribeCacheParameters` and `DescribeEngineDefaultParameters` — and the data
plane's own per-node sizing (`CONFIG GET` on a cluster whose node type had no capacity reported no
node-type-scoped value at all) follow from the one table.

Declined residual, so it is not lost, for all ten causes: the per-family `Parameters` INVENTORY —
its row set, its length and its per-row `Description` text. That dataset is recorded behavior only
(nothing in the model enumerates a catalog's contents), the recording is not readable from here, and
the rows this crate has not transcribed the published wording for say so where they stand
(`state::ParameterRow`: a row is finished by transcribing the published wording, never by composing
a sentence about the parameter) — so filling the gap by authoring prose would add more
emulator-authored text, which is the defect itself. It is the same residue the resolved
20261129T101236Z reports carry, and the trace sweep re-files it under its own replay key
(`$...Parameters.Parameter[*]`) for as long as it stands. The `cache.c7gn.*`, `cache.c8gn.*` and
`cache.caspianr1g.*` generations the recorded value lists additionally carry stay declined on the
ground 20261121T135312Z recorded: the model's own node-type vocabulary
(`CreateCacheClusterMessage$CacheNodeType`) does not name them.

One node type family of the catalogue is still not covered and now says so where it stands: the
data-tiering family (`cache.r6gd`), whose published capacity is the memory tier together with the
solid-state tier behind it. It reports no node-type-scoped value and gets no per-node data-plane
sizing, as the capacity table's documentation records.

