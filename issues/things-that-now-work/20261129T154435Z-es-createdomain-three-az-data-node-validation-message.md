Issue-Source: trace-sweep-divergence
Issue-Trace: esval-topology-three-az-two-data-nodes
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: esval-topology-three-az-two-data-nodes
Issue-Shape-Id: com.amazonaws.opensearch#AmazonOpenSearchService
Issue-Key: es|CreateDomain|4xx->4xx|$.message
Issue-Commit: 1ea36e61deaf4d0e083334cf72bc7ca56bcbe084

# es CreateDomain three-AZ data-node validation message states a multiple-of rule instead of AWS's minimum rule

> _Note: this issue was identified against the code base at commit `1ea36e61deaf4d0e083334cf72bc7ca56bcbe084`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDomain

## Description
Single cause (Cause 1 of 1): the zone-awareness topology validation on CreateDomain rejects an under-provisioned three-Availability-Zone cluster with the wrong rule in its ValidationException message.

AWS: CreateDomain validates the requested topology before creating the domain. When ClusterConfig.ZoneAwarenessEnabled is true with ZoneAwarenessConfig.AvailabilityZoneCount = 3 and an InstanceCount smaller than the AZ count, the request is rejected with HTTP 400 and the ValidationException error class (Smithy, services/service-com-amazonaws-opensearch-amazonopensearchservice: CreateDomain errors include ValidationException with httpError 400; ClusterConfig.InstanceCount carries no modeled multiple-of or range constraint, so the topology rule itself is recorded behavior only). The recorded response's message is:

  "You must choose a minimum of three data nodes for a three Availability Zone deployment"

Message anatomy: the whole sentence is fixed text for the three-AZ topology class. The two occurrences of "three" are the AZ count taken from the request's ClusterConfig.ZoneAwarenessConfig.AvailabilityZoneCount, rendered as an English word; nothing else in the message is a per-request or per-state value. The rule the message states is a MINIMUM (data nodes >= AZ count), not a divisibility rule.

Emulator: the emulator also answers HTTP 400, but serves

  "You must choose a multiple of three data nodes for a three Availability Zone deployment"

(replay: $.message value_mismatch, expected 'You must choose a minimum of three data nodes for a three Availability Zone deployment', got 'You must choose a multiple of three data nodes for a three Availability Zone deployment'). Status and error class match; only the stated rule differs.

Hypothesis: the emulator's topology check implements InstanceCount % AvailabilityZoneCount == 0 rather than InstanceCount >= AvailabilityZoneCount, and the message is simply rendering the predicate it actually enforces. If so, the emulator additionally rejects three-AZ data-node counts that AWS accepts (for example 4 or 5), which the corpus does not exercise but which the wording points at.

Why this matters: the ValidationException message is the only machine- and human-readable statement of the rule a client gets back. A client (or a human operator, or a retry/auto-correct layer in an IaC tool) that reads "multiple of three" will round an invalid count up to 6 instead of 3, and will refuse valid counts such as 4 and 5 that AWS allows. Code or tests asserting on AWS's documented wording also fail against the emulator.

Fix: belongs in CreateDomain's input validation — the zone-awareness / data-node topology check in the es (OpenSearch) CreateDomain handler's validator, which must compare InstanceCount against ZoneAwarenessConfig.AvailabilityZoneCount as a minimum and emit AWS's "minimum of <n>" wording with the AZ count spelled out as an English word.

## Evidence
Fixture esval-topology-three-az-two-data-nodes, step task#1, operation CreateDomain (service es).

Expected (recorded AWS): HTTP 400, ValidationException, $.message = "You must choose a minimum of three data nodes for a three Availability Zone deployment".
Actual (emulator):      HTTP 400, $.message = "You must choose a multiple of three data nodes for a three Availability Zone deployment".

Replay verdict: mismatch; divergence_key service=es|CreateDomain|status=400->400|keys=$.message. Status and error class agree; the message states a divisibility rule where AWS states a minimum.

Not covered by the one other open es CreateDomain issue, 20261128T130027Z-es-createdomain-reports-changeprogressdetails-configchangestatus-pending-where-aws.md, which is about ChangeProgressDetails.ConfigChangeStatus on a successful create and carries no replay key for this step.

## Steps to Reproduce
1. Boot the emulator and replay fixture esval-topology-three-az-two-data-nodes, step task#1 (or issue the equivalent request directly).
2. POST /2021-01-01/opensearch/domain (service es) with a CreateDomain body whose ClusterConfig sets ZoneAwarenessEnabled=true, ZoneAwarenessConfig.AvailabilityZoneCount=3 and InstanceCount=2 (fewer data nodes than Availability Zones).
3. Observe the 400 response body's message: the emulator says "You must choose a multiple of three data nodes for a three Availability Zone deployment" where AWS says "You must choose a minimum of three data nodes for a three Availability Zone deployment".
4. Secondary check for the hypothesis above: repeat with InstanceCount=4 and AvailabilityZoneCount=3. AWS accepts this (4 >= 3); a multiple-of implementation rejects it.
