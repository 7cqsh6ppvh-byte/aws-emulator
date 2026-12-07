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
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# DescribeCacheParameters per-engine-family default catalogs omit CacheNodeTypeSpecificParameters and serve an invented Parameters list (10 causes)

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCacheParameters

## Description
THIS BUNDLE CARRIES 10 CAUSES (Cause 1 of 10 .. Cause 10 of 10). All ten must be closed before submitting: each is a separate per-engine-family default-parameter dataset behind the same read handler, and each is corrected on its own. Every cause answers HTTP 200 on both sides, so no HTTP status, no error code and no error message is involved - the whole divergence is in the 200 body.

Shared fault: when DescribeCacheParameters is read against the emulator's built-in default cache parameter group for an engine family, the response carries NO CacheNodeTypeSpecificParameters list at all (every expected entry is reported 'missing ... got None'), and the Parameters list it does carry is the emulator's own invention rather than that family's published parameter set - the served entries differ from the service's in membership, ordering and length.

Shared AWS reference: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json) com.amazonaws.elasticache#DescribeCacheParameters -> input DescribeCacheParametersMessage{CacheParameterGroupName (required), Source, MaxRecords, Marker}, output CacheParameterGroupDetails{Marker, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}, paginated{Marker/Marker/Parameters/MaxRecords}; errors CacheParameterGroupNotFoundFault (404, awsQueryError CacheParameterGroupNotFound), InvalidParameterCombinationException (400, InvalidParameterCombination), InvalidParameterValueException (400, InvalidParameterValue) - none of them is reached, both sides answer 200. CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType}, whose doc states 'A parameter that has a different value for each cache node type it is applied to'; CacheNodeTypeSpecificValue{CacheNodeType, Value}; Parameter{ParameterName, ParameterValue, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType}. The model declares the members but does not enumerate catalog CONTENTS, so for the datasets this is 'recorded behavior only' and the recording is the reference. Stated as a general requirement: for the requested family's default group the response must carry (a) the family's CacheNodeTypeSpecificParameters list, each entry with that parameter's name/Description/AllowedValues/DataType/IsModifiable/MinimumEngineVersion and one CacheNodeTypeSpecificValue{CacheNodeType, Value} pair per cache node type the family supports, and (b) the family's own Parameters entries in the service's order and of the service's length. The particular node types, byte values and version strings quoted below are that catalog filling the template, not requirements in themselves.

NOT already filed. The replay reports all ten clusters with stub_path '' and owned_by [], so no open issue carries their replay keys and a fix gated on an existing issue would never re-run them. Named for context, neither of which the replay reports as owning these clusters: open issue 20261128T223857Z-elasticache-describecacheparameters-built-in-catalogs-for-legacy-engine.md narrates the same shared fault for the legacy families, and open issue 20261206T153042Z-elasticache-reference-catalog-reads-serve-emulator-authored-rows.md covers the custom-group workflow read and the offering/service-update catalogs. Neither owns the replay keys below.

Cause 1 of 10 - the memcached-generation family (expected CacheNodeTypeSpecificParameters entry[0] AllowedValues '1-100000', MinimumEngineVersion '1.4.5'), fixture elasticache-catalog-describe-cache-parameters, step task#1 (cluster also covers task#2, task#3).
AWS: recorded behavior only for the dataset. 2 CacheNodeTypeSpecificParameter entries; entry[0] carries AllowedValues '1-100000', MinimumEngineVersion '1.4.5' and one CacheNodeTypeSpecificValues pair per supported node type (the per-node-type budget grows with node size). Parameters holds that family's own settings in the service's order.
Emulator: CacheNodeTypeSpecificParameters is absent - CacheNodeTypeSpecificParameter[0] and [1] are reported 'missing (expected {...}, got None)' - and Parameters diverges as whole elements across Parameter[0] .. Parameter[29].
Why: a client that sizes a cluster or validates a parameter group reads the per-node-type value out of CacheNodeTypeSpecificParameters; against the emulator that list is empty, so the client reads nothing at all, and the Parameters it does read name settings AWS does not publish for the family.
Fix: the seeded per-engine-family default-parameter dataset behind the DescribeCacheParameters handler, plus that handler's projection/serializer for the CacheNodeTypeSpecificParameters output member, which is never populated.
Traces: elasticache-catalog-describe-cache-parameters#task#1 (cluster also covers task#2, task#3).

Cause 2 of 10 - the family whose expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '2.6.13', fixture elasticache-catalog-describe-cache-parameters, step task#4.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] AllowedValues '0-', MinimumEngineVersion '2.6.13', one CacheNodeTypeSpecificValues pair per node type carrying that node type's byte budget.
Emulator: the whole CacheNodeTypeSpecificParameters list is absent (entry[0]..[2] 'missing ... got None'); Parameters diverges as whole elements over Parameter[0] .. Parameter[29].
Why: as Cause 1, for this family.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#4.

Cause 3 of 10 - the family whose expected entries carry MinimumEngineVersion '2.8.6', fixture elasticache-catalog-describe-cache-parameters, step task#5.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[34].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#5.

Cause 4 of 10 - the family whose expected entries carry MinimumEngineVersion '3.2.4', fixture elasticache-catalog-describe-cache-parameters, step task#6 (cluster also covers task#7).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4'.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[37].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#6 (cluster also covers task#7).

Cause 5 of 10 - the family whose expected entries carry MinimumEngineVersion '4.0.9', fixture elasticache-catalog-describe-cache-parameters, step task#8 (cluster also covers task#9).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9'.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements over Parameter[2], [4]-[7] and [20] .. [51].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#8 (cluster also covers task#9).

Cause 6 of 10 - the family whose expected entries carry MinimumEngineVersion '5.0.0', fixture elasticache-catalog-describe-cache-parameters, step task#10 (cluster also covers task#11).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0'.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[56].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#10 (cluster also covers task#11).

Cause 7 of 10 - the family whose expected entries carry MinimumEngineVersion '6.0.5', fixture elasticache-catalog-describe-cache-parameters, step task#12 (cluster also covers task#13).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '6.0.5'; the node-type coverage of this family's values is wider than the legacy ones (the recording's list reaches the c7gn and caspianr1g node types).
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[61].
Why: as Cause 1, and additionally a client enumerating supported node types for a modern family reads nothing.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#12 (cluster also covers task#13).

Cause 8 of 10 - the family whose expected entries carry MinimumEngineVersion '7.0.0', fixture elasticache-catalog-describe-cache-parameters, step task#14 (cluster also covers task#15, task#16, task#17).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '7.0.0', one value per supported node type.
Emulator: CacheNodeTypeSpecificParameters absent (entry[0]..[3] 'missing'); Parameters diverges as whole elements up to Parameter[62].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#14 (cluster also covers task#15, task#16, task#17).

Cause 9 of 10 - the family whose expected entries carry MinimumEngineVersion '8.0.0', fixture elasticache-catalog-describe-cache-parameters, step task#18 (cluster also covers task#19).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '8.0.0'; the recording's node-type coverage includes the c8gn generation.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[64].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#18 (cluster also covers task#19).

Cause 10 of 10 - the family whose expected entries carry MinimumEngineVersion '9.0.0', fixture elasticache-catalog-describe-cache-parameters, step task#20 (cluster also covers task#21).
AWS: recorded behavior only. 4 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '9.0.0'.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[65].
Why: as Cause 1.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#20 (cluster also covers task#21).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (detail '/__admin/health answered 200 and the :41589 data listener accepts'), bootstrap_signal false, 35 fixtures replayed, 333 steps total, 301 passed, 32 mismatched, 0 errored, 0 blocked, 17 divergence clusters, score_pct 90.4. Every cluster carries service 'elasticache'. The ten clusters bundled here are all operation DescribeCacheParameters on fixture elasticache-catalog-describe-cache-parameters, verdict 'mismatch', expected_status 200 / actual_status 200 (body-only), stub_path '' and owned_by [].

Cause 1 - step task#1, affected_count 3 (also task#2, task#3): '$.DescribeCacheParametersResponse.DescribeCacheParametersResult.CacheNodeTypeSpecificParameters.CacheNodeTypeSpecificParameter[0]: missing (expected {"AllowedValues": "1-100000", "MinimumEngineVersion": "1.4.5", "CacheNodeTypeSpecificValues": {"CacheNodeTypeSpecificValue": [{"CacheNodeType": "cache.m4.large", "Value": "6573"}, {"CacheNodeType": "cache.m4.10xlarge", "Value": "158355"}, ... one pair per node type]}})'; CacheNodeTypeSpecificParameter[1] likewise missing; whole-element divergence on Parameters.Parameter[0] .. Parameter[29].

Cause 2 - step task#4: CacheNodeTypeSpecificParameter[0] missing (expected {"AllowedValues": "0-", "MinimumEngineVersion": "2.6.13", per-node-type byte values e.g. cache.m4.large '689259315', cache.r4.16xlarge '43702157312'}); [1] and [2] likewise; Parameters.Parameter[0] .. Parameter[29] diverge as whole elements.

Cause 3 - step task#5: CacheNodeTypeSpecificParameter[0]..[2] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6'); Parameters.Parameter[0] .. Parameter[34] diverge.

Cause 4 - step task#6 (also task#7): CacheNodeTypeSpecificParameter[0]..[2] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4'); Parameters diverge over Parameter[0], [10], [13] .. [37].

Cause 5 - step task#8 (also task#9): CacheNodeTypeSpecificParameter[0]..[2] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9'); Parameters diverge over Parameter[2], [4]-[7], [20]-[23], [27]-[51].

Cause 6 - step task#10 (also task#11): CacheNodeTypeSpecificParameter[0]..[2] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0'); Parameters diverge up to Parameter[56].

Cause 7 - step task#12 (also task#13): CacheNodeTypeSpecificParameter[0]..[2] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '6.0.5', values spanning cache.c7gn.* and cache.caspianr1g.8xlarge); Parameters diverge up to Parameter[61].

Cause 8 - step task#14 (also task#15, task#16, task#17), affected_count 4: CacheNodeTypeSpecificParameter[0]..[3] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '7.0.0'); Parameters diverge up to Parameter[62].

Cause 9 - step task#18 (also task#19): CacheNodeTypeSpecificParameter[0]..[3] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '8.0.0', values spanning cache.c8gn.*); Parameters diverge up to Parameter[64].

Cause 10 - step task#20 (also task#21): CacheNodeTypeSpecificParameter[0]..[3] missing (entry[0] AllowedValues '0-', MinimumEngineVersion '9.0.0'); Parameters diverge up to Parameter[65].

Model evidence (smithy_query, model_path services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DescribeCacheParameters -> CacheParameterGroupDetails{Marker, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}; errors CacheParameterGroupNotFoundFault (404 / CacheParameterGroupNotFound), InvalidParameterCombinationException (400 / InvalidParameterCombination), InvalidParameterValueException (400 / InvalidParameterValue) - none reached, every affected step answers 200 on both sides, so the defect is wholly the served data and the unpopulated CacheNodeTypeSpecificParameters member. CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType}; CacheNodeTypeSpecificValue{CacheNodeType, Value}. The model does not enumerate catalog contents, hence 'recorded behavior only' for the datasets; the node types, values and version strings above are the recording's fill of that template.

## Steps to Reproduce
1. git clone the project repository and build/boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1) against it.
3. Cause 1: replay fixture elasticache-catalog-describe-cache-parameters step task#1 (DescribeCacheParameters against the built-in default parameter group of the memcached-generation family) and inspect the 200 body: CacheNodeTypeSpecificParameters is absent where the recording carries 2 entries, and every Parameters element differs. Steps task#2 and task#3 are in the same cluster.
4. Cause 2: replay step task#4 (family whose catalog carries MinimumEngineVersion '2.6.13') and compare CacheNodeTypeSpecificParameters and Parameters[0..29].
5. Cause 3: replay step task#5 ('2.8.6'); compare CacheNodeTypeSpecificParameters and Parameters[0..34].
6. Cause 4: replay step task#6 ('3.2.4'); compare CacheNodeTypeSpecificParameters and Parameters[0..37]. task#7 is in the same cluster.
7. Cause 5: replay step task#8 ('4.0.9'); compare CacheNodeTypeSpecificParameters and Parameters[2..51]. task#9 is in the same cluster.
8. Cause 6: replay step task#10 ('5.0.0'); compare CacheNodeTypeSpecificParameters and Parameters[0..56]. task#11 is in the same cluster.
9. Cause 7: replay step task#12 ('6.0.5'); compare CacheNodeTypeSpecificParameters and Parameters[1..61]. task#13 is in the same cluster.
10. Cause 8: replay step task#14 ('7.0.0'); compare CacheNodeTypeSpecificParameters (4 entries expected) and Parameters[30..62]. task#15, task#16 and task#17 are in the same cluster.
11. Cause 9: replay step task#18 ('8.0.0'); compare CacheNodeTypeSpecificParameters (4 entries) and Parameters[26..64]. task#19 is in the same cluster.
12. Cause 10: replay step task#20 ('9.0.0'); compare CacheNodeTypeSpecificParameters (4 entries) and Parameters[23..65]. task#21 is in the same cluster.
13. Every step above answers HTTP 200 in both the recording and the emulator; the divergence is entirely in the body.

## Resolution

The `CacheNodeTypeSpecificParameters` member itself is served, and has been since
20261121T135312Z, so "the response carries NO CacheNodeTypeSpecificParameters list at all" no
longer reproduces: every family reports the parameters its cache node type fixes, with the entry
counts each cause states (2 for the Memcached catalog, 3 up to the 6.0.5 line, 4 from the 7.0.0
line), the `AllowedValues` each cause pins (`1-100000` for the Memcached row, `0-` for the Redis
OSS-compatible ones), the `MinimumEngineVersion` each family's line floor gives an older setting,
and the per-node-type values the bundle quotes (6573, 158355, 13248 and 12590 mebibytes for the
Memcached row; 689259315, 43702157312 and 685454275 bytes for the replica output-buffer row).

What this change fixes, for all ten causes, is WHICH cache node types those entries carry a value
for. The rule: **a parameter whose value the cache node type fixes reports one
`CacheNodeType`/`Value` pair per cache node type the family's own engine LINE can run**, so a node
type family the service publishes only from a given engine release onward is reported by the lines
that reach that release and by no line below it — which is why a current line's coverage is wider
than a legacy line's, as cause 7 records, rather than every family answering with one list. The
releases are the model's own, through the one reading this crate holds of them: the node-type
catalogue (`ops::list_allowed_node_type_modifications::NODE_TYPE_FAMILIES`) flags the families
`CreateCacheClusterMessage$CacheNodeType` gates — M6g, R6g and T4g, "available only for Redis OSS
engine version 5.0.6 onward and for Memcached engine version 1.5.16 onward" — and gates no other
family, so every line reports the rest. The projection behind both reads that carry the list
(`DescribeCacheParameters` and `DescribeEngineDefaultParameters`) now filters the published
capacity table through that same gate, so the Memcached 1.4 line and the Redis OSS lines up to 4
report 61 node types where the current lines report 78.

Declined residual, so it is not lost, for all ten causes, on the ground the resolved
20261203T040249Z and 20261129T101236Z record:

* the per-family plain `Parameters` INVENTORY — its row set, its length and its per-row
  `Description` text. That dataset is recorded behaviour only (nothing in the model enumerates a
  catalog's contents), the recording is not readable from here, and `state::ParameterRow` records
  that a row is finished by transcribing the published wording and never by composing a sentence
  about the parameter — so closing the gap by authoring prose would add more emulator-authored
  text, which is the defect itself. The trace sweep re-files this residue under its own replay key
  (`$...Parameters.Parameter[*]`) for as long as it stands.
* the `cache.c7gn.*`, `cache.c8gn.*` and `cache.caspianr1g.*` generations the recorded value lists
  additionally carry: the model's own node-type vocabulary
  (`CreateCacheClusterMessage$CacheNodeType`) does not name them, and this crate publishes no
  capacity for them.
