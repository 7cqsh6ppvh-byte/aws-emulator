Issue-Source: trace-sweep-divergence
Issue-Trace: elasticache-catalog-describe-cache-parameters
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticache-catalog-describe-cache-parameters
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache|DescribeCacheParameters|2xx->2xx|$.DescribeCacheParametersResponse.DescribeCacheParametersResult.CacheNodeTypeSpecificParameters.CacheNodeTypeSpecificParameter[*]
Issue-Related: 20261121T135312Z-elasticache-describecacheparameters-on-a-custom-parameter-group-serves.md
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# ElastiCache DescribeCacheParameters built-in catalogs for legacy engine families omit CacheNodeTypeSpecificParameters and serve an emulator-authored Parameters list (6 causes)

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCacheParameters

## Description
Six distinct causes with one shared fault: when DescribeCacheParameters is read against the emulator's built-in default parameter groups, the response (HTTP 200, no error) carries NO CacheNodeTypeSpecificParameters list at all, and the Parameters list it does carry is emulator-authored rather than the family's real parameter set. One cause per engine family the fixture walks; each family is a separate catalog dataset in the emulator and must be corrected separately. THIS BUNDLE CARRIES 6 CAUSES (Cause 1 of 6 .. Cause 6 of 6); all six must be closed before submitting.

Shared AWS reference: Smithy com.amazonaws.elasticache#DescribeCacheParameters -> output CacheParameterGroupDetails{Marker: String, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}; com.amazonaws.elasticache#CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType} whose doc states 'A parameter that has a different value for each cache node type it is applied to. For example, in a Valkey or Redis OSS cluster, a cache.m1.large cache node type would have a larger maxmemory value than a cache.m1.small type'; com.amazonaws.elasticache#CacheNodeTypeSpecificValue{CacheNodeType, Value}; com.amazonaws.elasticache#Parameter{ParameterName, ParameterValue, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType}. The model does not enumerate catalog contents, so for the datasets themselves this is recorded behavior only. Both responses are status 200, so neither an HTTP status nor an error code nor an error message is involved — the divergence is wholly in the 200 body.

NOT covered by the open issues 20261121T135312Z-elasticache-describecacheparameters-on-a-custom-parameter-group-serves.md and 20261126T022331Z-elasticache-built-in-reference-catalogs-serve-emulator-authored.md: the replay reports these eleven clusters (six here, five in the companion bundle for the modern families) with NO owning issue, and neither of those issues carries their replay keys. Those two issues cover DescribeEngineDefaultParameters, a custom parameter group read, and other catalog operations; neither names the absent CacheNodeTypeSpecificParameters list.

Cause 1 of 6 - the memcached-generation family (its expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '1.4.5'), fixture elasticache-catalog-describe-cache-parameters#task#1 (cluster also covers #task#2 and #task#3).
AWS: recorded behavior only for the dataset. The recording returns 2 CacheNodeTypeSpecificParameter entries; entry[0] has AllowedValues '1-100000', MinimumEngineVersion '1.4.5' and a CacheNodeTypeSpecificValues list with one {CacheNodeType, Value} pair per supported cache node type (the per-node-type memory budget grows with node size — the fixed part is the parameter's name/AllowedValues/MinimumEngineVersion, the variable part is the one Value per node type). The Parameters list holds that family's own 30 settings in the service's order.
Emulator: CacheNodeTypeSpecificParameters is absent — the comparison reports CacheNodeTypeSpecificParameter[0] and [1] as 'missing (expected {...}, got None)', i.e. the emulator emits no entries at all — and every element of Parameters diverges as a whole element (divergent keys $.DescribeCacheParametersResponse.DescribeCacheParametersResult.Parameters.Parameter[0] through Parameter[29]), so the served list has different members, order and length.
Why: a client that sizes a cluster or validates a memcached parameter group reads the per-node-type memory budget out of CacheNodeTypeSpecificParameters; against the emulator that list is empty, so the client gets no value at all rather than a wrong one, and the Parameters it does read name settings AWS does not have for this family.
Fix: the static per-family default-parameter catalog behind DescribeCacheParameters, plus that handler's serializer/projection for the CacheNodeTypeSpecificParameters output member, which is never populated.
Traces: elasticache-catalog-describe-cache-parameters#task#1 (cluster also covers #task#2, #task#3).

Cause 2 of 6 - the family whose expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '2.6.13', fixture elasticache-catalog-describe-cache-parameters#task#4.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries; entry[0] has AllowedValues '0-', MinimumEngineVersion '2.6.13' and one CacheNodeTypeSpecificValues pair per node type carrying that node type's byte budget (the maxmemory-shaped parameter described by the CacheNodeTypeSpecificParameter doc).
Emulator: the whole CacheNodeTypeSpecificParameters list is absent (entry[0] reported 'missing ... got None'), and Parameters diverges element-by-element across keys Parameter[0] .. Parameter[27].
Why: same client impact as Cause 1 for this family — no per-node-type values are published, and the parameter inventory of the family is the emulator's own.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#4.

Cause 3 of 6 - the family whose expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '2.8.6', fixture elasticache-catalog-describe-cache-parameters#task#5.
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[34].
Why: as above.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#5.

Cause 4 of 6 - the family whose expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '3.2.4', fixture elasticache-catalog-describe-cache-parameters#task#6 (cluster also covers #task#7).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[37].
Why: as above.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#6 (cluster also covers #task#7).

Cause 5 of 6 - the family whose expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '4.0.9', fixture elasticache-catalog-describe-cache-parameters#task#8 (cluster also covers #task#9).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[51].
Why: as above.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#8 (cluster also covers #task#9).

Cause 6 of 6 - the family whose expected CacheNodeTypeSpecificParameters carry MinimumEngineVersion '5.0.0', fixture elasticache-catalog-describe-cache-parameters#task#10 (cluster also covers #task#11).
AWS: recorded behavior only. 3 CacheNodeTypeSpecificParameter entries, entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0', one value per node type.
Emulator: CacheNodeTypeSpecificParameters absent; Parameters diverges as whole elements up to Parameter[56].
Why: as above.
Fix: as Cause 1, for this family's dataset.
Traces: elasticache-catalog-describe-cache-parameters#task#10 (cluster also covers #task#11).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200): 24 divergence clusters, all service 'elasticache'. The six clusters bundled here are all operation DescribeCacheParameters, fixture elasticache-catalog-describe-cache-parameters, verdict mismatch, expected status 200 / actual status 200 (body-only), stub_path empty and owned_by empty (no open issue carries their replay key).

Cause 1 - #task#1 (affected also #task#2, #task#3), affected_count 3:
- $.DescribeCacheParametersResponse.DescribeCacheParametersResult.CacheNodeTypeSpecificParameters.CacheNodeTypeSpecificParameter[0]: missing (expected {'AllowedValues': '1-100000', 'MinimumEngineVersion': '1.4.5', 'CacheNodeTypeSpecificValues': {'CacheNodeTypeSpecificValue': [{'CacheNodeType': 'cache.m4.large', 'Value': '6573'}, {'CacheNodeType': 'cache.m5.xlarge', 'Value': '13248'}, ... one pair per node type]}}, got None)
- CacheNodeTypeSpecificParameter[1]: likewise missing
- whole-element divergence on $...Parameters.Parameter[0] .. Parameter[29]

Cause 2 - #task#4: CacheNodeTypeSpecificParameter[0] missing (expected {'AllowedValues': '0-', 'MinimumEngineVersion': '2.6.13', 'CacheNodeTypeSpecificValues': [... {'CacheNodeType': 'cache.m4.large', 'Value': '689259315'}, {'CacheNodeType': 'cache.r4.16xlarge', 'Value': '43702157312'} ...]}, got None); [1] and [2] likewise; Parameters.Parameter[0] .. Parameter[27] diverge as whole elements.

Cause 3 - #task#5: CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '2.8.6', per-node-type byte values); Parameters.Parameter[0] .. Parameter[34] diverge.

Cause 4 - #task#6 (affected also #task#7): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '3.2.4'); Parameters.Parameter[0] .. Parameter[37] diverge.

Cause 5 - #task#8 (affected also #task#9): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '4.0.9'); Parameters.Parameter[0] .. Parameter[51] diverge.

Cause 6 - #task#10 (affected also #task#11): CacheNodeTypeSpecificParameter[0]..[2] missing (expected entry[0] AllowedValues '0-', MinimumEngineVersion '5.0.0'); Parameters.Parameter[0] .. Parameter[56] diverge.

Model evidence: Smithy com.amazonaws.elasticache#CacheParameterGroupDetails declares CacheNodeTypeSpecificParameters alongside Parameters; CacheNodeTypeSpecificParameter{ParameterName, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, CacheNodeTypeSpecificValues, ChangeType} and CacheNodeTypeSpecificValue{CacheNodeType, Value}. The model does not enumerate the catalogs, hence 'recorded behavior only' for the datasets. Node types, values and versions quoted above are the recording's fill of that template, not requirements in themselves — the requirement is that the list be served for the requested family with one CacheNodeTypeSpecificValue per node type that family supports.

## Steps to Reproduce
1. git clone the project repo and build/boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay elasticache-catalog-describe-cache-parameters step task#1 (DescribeCacheParameters against the built-in default parameter group of the memcached-generation family) and inspect the 200 body: CacheNodeTypeSpecificParameters is absent where the recording has 2 entries, and every Parameters element differs. Steps task#2 and task#3 are in the same cluster.
4. Cause 2: replay the same fixture's task#4 (family whose catalog carries MinimumEngineVersion '2.6.13') and compare CacheNodeTypeSpecificParameters and Parameters[0..27].
5. Cause 3: replay task#5 ('2.8.6'); compare CacheNodeTypeSpecificParameters and Parameters[0..34].
6. Cause 4: replay task#6 ('3.2.4'); compare CacheNodeTypeSpecificParameters and Parameters[0..37]. task#7 is in the same cluster.
7. Cause 5: replay task#8 ('4.0.9'); compare CacheNodeTypeSpecificParameters and Parameters[0..51]. task#9 is in the same cluster.
8. Cause 6: replay task#10 ('5.0.0'); compare CacheNodeTypeSpecificParameters and Parameters[0..56]. task#11 is in the same cluster.
9. All six steps answer 200 in both the recording and the emulator; the divergence is entirely in the body.
