Issue-Source: trace-sweep-divergence
Issue-Trace: elasticache-catalog-describe-cache-parameters
Issue-Step: task#20
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticache-catalog-describe-cache-parameters elasticache-cache-parameter-group-workflow
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache|DescribeCacheParameters|2xx->2xx|$.DescribeCacheParametersResponse.DescribeCacheParametersResult.Parameters.Parameter[*].Source
Issue-Related: 20261126T022331Z-elasticache-built-in-reference-catalogs-serve-emulator-authored.md
Issue-Related: 20261128T223857Z-elasticache-describecacheparameters-built-in-catalogs-for-legacy-engine.md
Issue-Related: 20261129T101236Z-elasticache-describecacheparameters-engine-family-default-catalogs-serve-emulator.md
Issue-Commit: 58cf08315543d23e87618bc44eae57466e08d147

# ElastiCache DescribeCacheParameters parameter-group reads serve paraphrased descriptions, shifted parameter names and no node-type list

> _Note: this issue was identified against the code base at commit `58cf08315543d23e87618bc44eae57466e08d147`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeCacheParameters

## Description
THIS BUNDLE CARRIES 3 CAUSES (Cause 1 of 3 .. Cause 3 of 3). All three must be closed before submitting. They are the residue of the DescribeCacheParameters catalog fault that does not fit the ten-cause companion bundle filed in the same sweep (the newest engine family, plus the two reads taken inside the cache-parameter-group workflow).

Shared fault: the parameter catalog DescribeCacheParameters serves is emulator-authored. Descriptions are the emulator's own paraphrases of AWS's text, the list's membership and order do not match the service's, entries AWS publishes are absent, and the CacheNodeTypeSpecificParameters list is not populated at all. Every affected step answers HTTP 200 on both sides, so no status, error code or error message is involved — the divergence is wholly in the 200 body.

Shared AWS reference (Smithy com.amazonaws.elasticache#AmazonElastiCacheV9): DescribeCacheParameters input DescribeCacheParametersMessage{CacheParameterGroupName (required), Source, MaxRecords, Marker}; output CacheParameterGroupDetails{Marker, Parameters: ParametersList, CacheNodeTypeSpecificParameters: CacheNodeTypeSpecificParametersList}; Parameter{ParameterName, ParameterValue, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType}; CacheNodeTypeSpecificParameter{..., CacheNodeTypeSpecificValues}; CacheNodeTypeSpecificValue{CacheNodeType, Value}; errors CacheParameterGroupNotFoundFault (404 CacheParameterGroupNotFound), InvalidParameterCombinationException (400), InvalidParameterValueException (400). The model declares the members but does not enumerate catalog contents, so the catalog contents are 'recorded behavior only' and the recorded response is the reference. The requirement is general: for the group and Source being read, the served Parameters list must carry the service's own parameter inventory, in the service's order, each entry with the service's ParameterName/DataType/AllowedValues/ChangeType/IsModifiable/MinimumEngineVersion and the service's Description text verbatim, with Source reflecting whether that value is the engine default or a user-set value; and the node-type-sensitive settings must appear in CacheNodeTypeSpecificParameters with one CacheNodeTypeSpecificValue per supported cache node type. Individual node types, byte budgets and version strings in the recording are the template's fill, not requirements.

NOT already filed: the replay reports all three clusters with stub_path empty and owned_by empty — no open issue carries their replay key. The open issue 20261128T223857Z-elasticache-describecacheparameters-built-in-catalogs-for-legacy-engine.md describes the same shared fault for six older families, but its recorded pointer is the bare fixture id with no step binding, so none of these clusters resolves to it, and it does not mention the cache-parameter-group-workflow reads at all. 20261126T022331Z-elasticache-built-in-reference-catalogs-serve-emulator-authored.md owns the reserved-node-offering and service-update catalogs, not this one.

Cause 1 of 3 — the newest engine family's built-in default parameter group (its node-type-specific catalog carries MinimumEngineVersion '9.0.0'); fixture elasticache-catalog-describe-cache-parameters, step task#20 (cluster also covers task#21).
AWS: recorded behavior only. The 200 body carries 4 CacheNodeTypeSpecificParameter entries ([0]..[3]); entry[0] has AllowedValues '0-', MinimumEngineVersion '9.0.0' and one CacheNodeTypeSpecificValues pair per supported node type (the recording's node-type set includes the c7gn, c8gn and caspianr1g shapes), and a Parameters list of this family's own settings.
Emulator: CacheNodeTypeSpecificParameters is absent — entries [0]..[3] are reported 'missing (expected {...}, got None)' — and Parameters diverges as whole elements across Parameter[19], Parameter[21]..Parameter[23] and on through Parameter[67], i.e. different members, order and length.
Why: a client that discovers a family's node-type-sensitive settings (or the node types it supports) from this read gets an empty list, and the Parameters it reads name settings AWS does not publish for the family.
Fix: the static per-family default-parameter catalog behind the DescribeCacheParameters handler, plus that handler's projection/serializer for the CacheNodeTypeSpecificParameters output member, which is never populated.
Traces: elasticache-catalog-describe-cache-parameters#task#20 (cluster also covers task#21).

Cause 2 of 3 — the parameter-group read inside the cache-parameter-group workflow; fixture elasticache-cache-parameter-group-workflow, step task#5.
AWS: recorded behavior only; the recorded 200 body is the reference. Parameter Descriptions are the service's own sentences, e.g. Parameter[19].Description 'Max size of a single client query buffer', Parameter[21].Description 'When set to yes, allows nodes to serve sharded pubsub commands while the cluster is in a down state as long as it believes it owns the slots.', Parameter[22].Description 'Whether to allow nodes containing slots to serve read traffic when Redis cluster is in a down state'. The list also contains entries the emulator does not have, e.g. at index 24 ParameterName 'cluster-preferred-endpoint-type', DataType 'string', AllowedValues 'tls-dynamic,ip', ChangeType 'immediate', IsModifiable 'true', Description 'This value controls what endpoint is returned for MOVED/ASKING requests as well as the endpoint field for CLUSTER SLOTS and CLUSTER SHARDS.', and the list runs at least to index 66.
Emulator: the same positions carry the emulator's paraphrases and a different inventory — Parameter[19].Description is 'Client query buffer limit in bytes.', Parameter[21].Description 'Permits Pub/Sub shard operations when cluster is down.', Parameter[22].Description 'Whether reads are served while the cluster is down.'; at index 24 the emulator serves an unrelated entry (ParameterName 'databases', DataType 'integer', AllowedValues '1-', ChangeType 'requires-reboot', IsModifiable 'false', Description 'Set the number of databases.'), and because the inventory is shifted the mismatch continues through Parameter[63] while Parameter[64], Parameter[65] and Parameter[66] are missing outright (the emulator's list is shorter).
Why: a client that renders or validates a parameter group against this read sees wrong help text, cannot find parameters AWS publishes (a lookup of 'cluster-preferred-endpoint-type' fails), and a client that indexes the list by position reads the wrong parameter entirely.
Fix: the static parameter catalog behind the DescribeCacheParameters handler — the Description strings must be the service's text, not a paraphrase, and the entry set and order must be the service's.
Traces: elasticache-cache-parameter-group-workflow#task#5.

Cause 3 of 3 — the re-read of the same parameter group later in that workflow, after it has been modified; fixture elasticache-cache-parameter-group-workflow, step task#7.
AWS: recorded behavior only. The recorded 200 body shows the same catalog as Cause 2 and, in addition, the Source member of the entries the workflow touched reflects that those values are user-set rather than engine defaults (the divergence set for this step adds Parameter[41].Source and Parameter[42].Source on top of the Cause 2 keys).
Emulator: the same paraphrased/shifted catalog as Cause 2, and additionally the Source of the modified entries does not match — so the response does not distinguish a user-set value from an engine default at the positions the workflow modified.
Why: a client that filters by Source (the operation's own Source input selects 'user'/'system'/'engine-default') or that shows which parameters an operator changed is told the wrong provenance after a modification.
Fix: the same catalog as Cause 2, plus the DescribeCacheParameters handler's derivation of each Parameter's Source from the group's stored user-set overrides.
Traces: elasticache-cache-parameter-group-workflow#task#7.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (/__admin/health 200), 333 steps, 296 passed, 37 mismatched, 23 divergence clusters, all service 'elasticache', score 88.9%. All three clusters bundled here are operation DescribeCacheParameters, verdict mismatch, expected_status 200 / actual_status 200 (body-only), stub_path empty, owned_by empty.

Cause 1 — elasticache-catalog-describe-cache-parameters#task#20 (affected also task#21):
- $...DescribeCacheParametersResult.CacheNodeTypeSpecificParameters.CacheNodeTypeSpecificParameter[0]: missing (expected {'AllowedValues': '0-', 'MinimumEngineVersion': '9.0.0', 'CacheNodeTypeSpecificValues': {'CacheNodeTypeSpecificValue': [{'CacheNodeType': 'cache.c7gn.large', 'Value': '331786224'}, {'CacheNodeType': 'cache.c8gn.xlarge', 'Value': '685454275'}, ... one pair per node type]}}, got None); entries [1], [2], [3] likewise missing.
- whole-element divergence on $...Parameters.Parameter[19], [21], [23]..[63] and up to Parameter[67].

Cause 2 — elasticache-cache-parameter-group-workflow#task#5:
- Parameter[19].Description: value_mismatch (expected 'Max size of a single client query buffer', got 'Client query buffer limit in bytes.')
- Parameter[21].Description: value_mismatch (expected 'When set to yes, allows nodes to serve sharded pubsub commands while the cluster is in a down state as long as it believes it owns the slots.', got 'Permits Pub/Sub shard operations when cluster is down.')
- Parameter[22].Description: value_mismatch (expected 'Whether to allow nodes containing slots to serve read traffic when Redis cluster is in a down state', got 'Whether reads are served while the cluster is down.')
- Parameter[24]: ParameterName value_mismatch (expected 'cluster-preferred-endpoint-type', got 'databases'); DataType (expected 'string', got 'integer'); AllowedValues (expected 'tls-dynamic,ip', got '1-'); ChangeType (expected 'immediate', got 'requires-reboot'); IsModifiable (expected 'true', got 'false'); Description (expected 'This value controls what endpoint is returned for MOVED/ASKING requests as well as the endpoint field for CLUSTER SLOTS and CLUSTER SHARDS.', got 'Set the number of databases.'); ParameterValue also diverges.
- the shift continues through Parameter[25]..Parameter[63], and Parameter[64], Parameter[65], Parameter[66] are reported missing (the emulator's list ends early).

Cause 3 — elasticache-cache-parameter-group-workflow#task#7: the same divergent key set as Cause 2 plus $...Parameters.Parameter[41].Source and $...Parameters.Parameter[42].Source, i.e. after the group is modified the Source of the touched entries also disagrees with the recording.

Model evidence (smithy_query, services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DescribeCacheParameters input carries a Source selector; output CacheParameterGroupDetails declares Marker, Parameters and CacheNodeTypeSpecificParameters; Parameter carries ParameterName, ParameterValue, Description, Source, DataType, AllowedValues, IsModifiable, MinimumEngineVersion, ChangeType. The modelled errors (CacheParameterGroupNotFoundFault 404, InvalidParameterCombinationException 400, InvalidParameterValueException 400) are not reached: both sides answer 200.

## Steps to Reproduce
1. git clone the project repo; build and boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay elasticache-catalog-describe-cache-parameters step task#20 — DescribeCacheParameters against the built-in default parameter group of the newest engine family (node-type catalog MinimumEngineVersion '9.0.0') — and inspect the 200 body: CacheNodeTypeSpecificParameters is absent where the recording has 4 entries, and the Parameters list differs as whole elements up to index 67. Step task#21 is in the same cluster.
4. Cause 2: replay elasticache-cache-parameter-group-workflow step task#5 (DescribeCacheParameters on the workflow's parameter group) and diff the Parameters list against the recording: Descriptions at indexes 19, 21 and 22 are the emulator's paraphrases, index 24 is 'databases' instead of 'cluster-preferred-endpoint-type', the inventory is shifted through index 63, and indexes 64-66 are absent.
5. Cause 3: continue the same fixture to task#7 (the read after the group has been modified) and diff again: the Cause 2 divergences recur and in addition Parameter[41].Source and Parameter[42].Source do not match the recording's provenance for the modified entries.
6. All three steps answer 200 in both the recording and the emulator; the divergence is entirely in the body.
