Issue-Source: trace-sweep-divergence
Issue-Trace: elasticsearch-service-domain-validation-and-instance-type-limits-errors
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticsearch-service-domain-validation-and-instance-type-limits-errors
Issue-Shape-Id: com.amazonaws.elasticsearchservice#AmazonElasticsearchService2015
Issue-Key: es|DescribeElasticsearchInstanceTypeLimits|2xx->4xx|$.LimitsByRole
Issue-Key: es|DescribeElasticsearchInstanceTypeLimits|2xx->4xx|status
Issue-Key: es|DescribeElasticsearchInstanceTypeLimits|4xx->4xx|$.message
Issue-Key: es|CreateElasticsearchDomain|4xx->4xx|$.message
Issue-Commit: d0529f3f22c3aa34d32ed1775841aa36a54e6e64

# es request validation refuses the t3 instance-type family from a stale ESPartitionInstanceType enum

> _Note: this issue was identified against the code base at commit `d0529f3f22c3aa34d32ed1775841aa36a54e6e64`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeElasticsearchInstanceTypeLimits

## Description
The Amazon Elasticsearch Service emulator (crate services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015) answers, but every operation whose input carries an instance type refuses the burstable T3 family that AWS accepts. The single underlying fault — the checked-in Smithy enum ESPartitionInstanceType has no t3.* member, and the framework's model-driven pre-handler constraint validation enforces it as a closed set — surfaces three distinct, separately observable wire divergences: a success turned into a refusal, and two refusal MESSAGES that carry an extra, spurious validation error. 3 causes are filed here; all 3 must be closed.

NOTE ON RELATED WORK: the open behavioral issue 20261128T023458Z-es-createelasticsearchdomain-still-refuses-the-t3-instance-type.md describes the same stale enum for CreateElasticsearchDomain, but it is a BEHAVIORAL issue grounded in es.* check ids and carries NO wire replay key, so it does not cover any of the three fixture steps below (the replay reports owned_by=[] for all three). It also does not cover DescribeElasticsearchInstanceTypeLimits at all, nor the validation-aggregation effect on refusal messages. Those steps must be re-replayed against this issue.

Cause 1 of 3: DescribeElasticsearchInstanceTypeLimits refuses a valid T3 instance type instead of serving its limits (fixture elasticsearch-service-domain-validation-and-instance-type-limits-errors, step task#1).
AWS: DescribeElasticsearchInstanceTypeLimits is GET /2015-01-01/es/instanceTypeLimits/{ElasticsearchVersion}/{InstanceType} with http code 200 and output member LimitsByRole (a map keyed by node role). Smithy: DescribeElasticsearchInstanceTypeLimits.InstanceType targets the enum ESPartitionInstanceType (@httpLabel, required); ElasticsearchVersion targets ElasticsearchVersionString with @pattern ^[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$|^OS_[0-9]{1,2}\.[0-9]{1,2}$; modeled errors include ValidationException (400). The checked-in ESPartitionInstanceType carries 58 values (m3.medium.elasticsearch .. i3.16xlarge.elasticsearch) with t2.* and ultrawarm1.* present but NO t3.* member, so the slice is older than the API it emulates. Recorded behavior: AWS answered HTTP 200 for a T3 instance type, with LimitsByRole populated for the 'data' and 'master' roles — InstanceLimits.InstanceCountLimits (minimum/maximum instance count), AdditionalLimits (e.g. MaximumNumberOfDataNodesWithoutMasterNode / MaximumNumberOfDataNodesSupported) and, for the data role, StorageTypes with per-subtype StorageTypeLimits (minimum/maximum volume size, iops, throughput). The concrete numbers in that recording are per-run catalog data, not a requirement; the requirement is that a T3 type resolves to a populated LimitsByRole map and HTTP 200.
Emulator: HTTP 400 with error code ValidationException; LimitsByRole is absent from the body entirely (expected a map, got none). The request never reaches the handler because the generated enum check rejects the instance type in the URI label.
Why: a client sizing a T3 cluster — the cheapest class and the one every tutorial, CI harness and cost-capped fixture uses — gets an uncorrectable input-validation error for an instance type that is in fact valid, so it can neither read the instance limits nor proceed to create the domain. Because the call never reaches the handler, whether the emulator can produce a LimitsByRole map at all is still unverified and must be re-checked once the refusal is gone.
Fix: the service's checked-in Smithy model slice (enum ESPartitionInstanceType must carry the full current member set, including t3.*), which is what the framework generates this operation's input validation from. No handler-body change is implied; the handler never inspects the instance type.
Traces: elasticsearch-service-domain-validation-and-instance-type-limits-errors#task#1.

Cause 2 of 3: DescribeElasticsearchInstanceTypeLimits' refusal for an invalid ElasticsearchVersion reports an extra validation error, so both the count and the body of the message are wrong (fixture elasticsearch-service-domain-validation-and-instance-type-limits-errors, step task#2).
AWS: for a request whose ElasticsearchVersion does not match the modeled @pattern but whose InstanceType is a valid (T3) type, AWS answers HTTP 400 ValidationException reporting exactly ONE error — the version one: "1 validation error detected: Value '<version>' at 'elasticsearchVersion' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[0-9]{1}\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\.[0-9]{1,2}$|^OS_[0-9]{1,2}\.[0-9]{1,2}$". In that message the fixed text is "<N> validation error[s] detected: Value '<value>' at '<member path>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>"; N is the number of members that actually failed, the quoted value and member path come from the request, and the pattern comes from the model. The recorded version literal is just the value that filled the template.
Emulator: HTTP 400 ValidationException with "2 validation errors detected: Value '<instance type>' at 'instanceType' failed to satisfy constraint: Member must satisfy enum value set: [...58 values...]; Value '<version>' at 'elasticsearchVersion' failed to satisfy constraint: Member must satisfy regular expression pattern: ..." — it prepends a spurious enum failure for the valid T3 instance type and therefore also reports the wrong error count (2 instead of 1).
Why: the status and error code are right, but the message is the only machine- and human-readable statement of WHAT the client must fix. A client (or a test asserting on the refusal) is told the instance type is invalid when it is not, and is given a count that does not match the real number of faults, so it 'fixes' a valid field and still fails.
Fix: same stale-enum root cause in the model slice; the aggregated-validation message is produced by the generated validation layer, so removing the bogus member failure restores both the count and the single reported error.
Traces: elasticsearch-service-domain-validation-and-instance-type-limits-errors#task#2.

Cause 3 of 3: CreateElasticsearchDomain's refusal for an invalid DomainName reports an extra validation error for a valid nested instance type (fixture elasticsearch-service-domain-validation-and-instance-type-limits-errors, step task#3).
AWS: Smithy: CreateElasticsearchDomain is POST /2015-01-01/es/domain (code 200); DomainName is required, @length min 3 max 28, @pattern ^[a-z][a-z0-9\-]+$; ElasticsearchClusterConfig.InstanceType targets ESPartitionInstanceType; ValidationException is modeled at 400. For a request whose DomainName violates that pattern while the cluster config names a valid (T3) instance type, AWS answers HTTP 400 ValidationException with exactly one error: "1 validation error detected: Value '<domain name>' at 'domainName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z][a-z0-9\-]+". Fixed text is the "<N> validation error[s] detected: Value '<value>' at '<member path>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>" template; the offending name comes from the request and the pattern from the model.
Emulator: HTTP 400 ValidationException with "2 validation errors detected: Value '<domain name>' at 'domainName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z][a-z0-9\-]+; Value '<instance type>' at 'elasticsearchClusterConfig.instanceType' failed to satisfy constraint: Member must satisfy enum value set: [...58 values...]". The domainName half matches AWS; the appended enum failure for the valid nested T3 type does not, and it corrupts the error count.
Why: a client correcting a domain name is simultaneously told its cluster config is invalid, which pushes it to change a correct instance type; and once the name is fixed the create still fails outright on the same bogus gate, so no domain can be created on a T3 cluster at all.
Fix: same stale-enum root cause in the model slice, applied to the nested ElasticsearchClusterConfig.InstanceType / DedicatedMasterType members that target the same enum.
Traces: elasticsearch-service-domain-validation-and-instance-type-limits-errors#task#3.

File citations for all three causes: services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json (enum ESPartitionInstanceType), from which the generated input validation is derived via smithy_macros::smithy_model! in that crate's src/lib.rs; handler bodies services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/src/ops/create_elasticsearch_domain.rs and .../src/ops/describe_elasticsearch_instance_type_limits.rs are never reached on these requests.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout (emulator_up=true, bootstrap_signal=false).

Cause 1 — fixture elasticsearch-service-domain-validation-and-instance-type-limits-errors step task#1, operation DescribeElasticsearchInstanceTypeLimits, verdict mismatch:
  expected status 200, actual status 400.
  $.LimitsByRole: missing — expected a map with a 'data' role entry (InstanceLimits.InstanceCountLimits {MinimumInstanceCount, MaximumInstanceCount}, AdditionalLimits [MaximumNumberOfDataNodesWithoutMasterNode], StorageTypes for ebs gp2/gp3 with MinimumVolumeSize/MaximumVolumeSize and, for gp3, MinimumIops/MaximumIops/MinimumThroughput/MaximumThroughput) and a 'master' role entry (InstanceLimits.InstanceCountLimits, AdditionalLimits [MaximumNumberOfDataNodesSupported], StorageTypes null); got None.
  divergence_key: service=es|DescribeElasticsearchInstanceTypeLimits|status=200->400|keys=$.LimitsByRole,status

Cause 2 — same fixture, step task#2, operation DescribeElasticsearchInstanceTypeLimits, verdict mismatch (status 400 both sides, $.message value_mismatch):
  expected $.message = "1 validation error detected: Value '99.99' at 'elasticsearchVersion' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[0-9]{1}\\.[0-9]{1,2}$|^OpenSearch_[0-9]{1,2}\\.[0-9]{1,2}$|^OS_[0-9]{1,2}\\.[0-9]{1,2}$"
  actual   $.message = "2 validation errors detected: Value 't3.small.elasticsearch' at 'instanceType' failed to satisfy constraint: Member must satisfy enum value set: [i3.2xlarge.elasticsearch, m5.4xlarge.elasticsearch, ... t2.small.elasticsearch, ... ultrawarm1.medium.elasticsearch, t2.medium.elasticsearch, ... m4.4xlarge.elasticsearch]; Value '99.99' at 'elasticsearchVersion' failed to satisfy constraint: Member mus..." (the enumerated set contains t2.* and ultrawarm1.* and no t3.* member).
  divergence_key: service=es|DescribeElasticsearchInstanceTypeLimits|status=400->400|keys=$.message

Cause 3 — same fixture, step task#3, operation CreateElasticsearchDomain, verdict mismatch (status 400 both sides, $.message value_mismatch):
  expected $.message = "1 validation error detected: Value 'Bad_Name!' at 'domainName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z][a-z0-9\\-]+"
  actual   $.message = "2 validation errors detected: Value 'Bad_Name!' at 'domainName' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-z][a-z0-9\\-]+; Value 't3.small.elasticsearch' at 'elasticsearchClusterConfig.instanceType' failed to satisfy constraint: Member must satisfy enum value set: [i3.2xlarge.elasticsearch, ... m4.4xlarge.elasticsearch]"
  divergence_key: service=es|CreateElasticsearchDomain|status=400->400|keys=$.message

Model evidence at this checkout: smithy_query(query="shape", shape="ESPartitionInstanceType", model_path="services/service-com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015/smithy-model/com-amazonaws-elasticsearchservice-amazonelasticsearchservice2015.json") returns 58 enum values — m3.*, m4.*, m5.*, r5.*, c5.*, ultrawarm1.medium/large, t2.micro/small/medium, r3.*, i2.*, d2.*, c4.*, r4.*, i3.* — with no t3.* member. smithy_query(query="operation", operation="DescribeElasticsearchInstanceTypeLimits,CreateElasticsearchDomain") confirms InstanceType / ElasticsearchClusterConfig.InstanceType target that enum, the ElasticsearchVersionString and DomainName patterns quoted above, http 200 success codes, and ValidationException@400 among the modeled errors. The recorded AWS responses show AWS accepting t3.small.elasticsearch on both operations, so the closed-enum gate is the emulator's, not the API's.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from the checkout.
2. Replay fixture elasticsearch-service-domain-validation-and-instance-type-limits-errors from trace set simparity-wire-aws-v1 and watch steps task#1, task#2 and task#3.
3. Cause 1: GET /2015-01-01/es/instanceTypeLimits/<valid version>/t3.small.elasticsearch (botocore: es.describe_elasticsearch_instance_type_limits(ElasticsearchVersion="7.10", InstanceType="t3.small.elasticsearch")). Observe HTTP 400 ValidationException with no LimitsByRole, instead of HTTP 200 with LimitsByRole populated for the data and master roles.
4. Cause 2: repeat with an ElasticsearchVersion that violates the modeled pattern (e.g. "99.99") and InstanceType="t3.small.elasticsearch". Observe the message begins "2 validation errors detected" and leads with an enum failure for 'instanceType', instead of "1 validation error detected" naming only 'elasticsearchVersion'.
5. Cause 3: POST /2015-01-01/es/domain with a DomainName violating ^[a-z][a-z0-9\-]+$ (e.g. "Bad_Name!") and ElasticsearchClusterConfig={"InstanceType":"t3.small.elasticsearch","InstanceCount":1}. Observe "2 validation errors detected" with an appended enum failure for 'elasticsearchClusterConfig.instanceType', instead of "1 validation error detected" naming only 'domainName'.
6. Isolate the gate: re-issue steps 3-5 with InstanceType="m5.large.elasticsearch" — the enum failure disappears, which identifies ESPartitionInstanceType as the only cause.
7. After fixing, re-replay ALL THREE steps: elasticsearch-service-domain-validation-and-instance-type-limits-errors#task#1 (must be 200 with a populated LimitsByRole — never exercised so far, since the 400 masked the handler), #task#2 and #task#3 (each must report exactly one validation error with AWS's wording).

## Resolution

All three causes are FIXED, and they had the single root cause the report names.

The rule: an instance type is HARDWARE of one service, and the set a request may name on an
API surface of that service is the service's published instance-type catalog as that surface
spells it — so the 2015-01-01 surface's `ESPartitionInstanceType` (and `ESWarmPartitionInstanceType`)
carries every type the catalog publishes for the Elasticsearch engine line, under this surface's
`.elasticsearch` token, and the limits read answers from that same catalog. The checked-in slice
was an older snapshot of it: 37 types the service offers on Elasticsearch releases were missing —
the whole burstable current generation (`t3.*`), the Graviton families (`m6g`, `c6g`, `r6g`,
`r6gd`, `t4g`), the largest fifth-generation sizes and the third UltraWarm size — so the boundary
walk refused values the service accepts. They are now declared, which closes causes 2 and 3 as
well: an aggregated refusal states one clause per member that actually fails, and an admitted
instance type contributes none, so the version-label refusal and the domain-name refusal each
report exactly one error again.

Cause 1 also needed the operation itself: `DescribeElasticsearchInstanceTypeLimits` was a
scaffolded 501, which the refusal had been masking. It now answers 200 with a `LimitsByRole` map
read from the catalog BOTH surfaces of this service publish
(`service-com-amazonaws-opensearch-amazonopensearchservice`'s `state::instance_type_limits`,
reached through `crate::state::instance_type_limits`), so the two surfaces cannot report
different limits for one instance type: one block per node role the type takes, the role's
instance-count range, the storage the data role attaches, and the role's additional limit. A
release that does not offer the type is refused with the modelled `InvalidTypeException`, and a
`domainName` the account holds no domain under with the not-found refusal. The shared catalog's
data-node ceiling is now the documented per-domain quota — 80 data nodes, and 10 on a burstable
instance type — instead of one flat emulator figure.

Held by `tests/all/instance_type_limits.rs` and `tests/all/instance_type_validation_aggregation.rs`
in this crate, with `tests/all/cluster_instance_types.rs` extended to the families the surface now
admits.

One step of the fixture calls an operation of this crate that is still a scaffolded 501, so the
replay reports the subset as not fully graded; no step diverges.
