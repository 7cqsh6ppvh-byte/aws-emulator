Issue-Source: trace-sweep-divergence
Issue-Trace: schemas-catalog-list-schemas
Issue-Step: task#32
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: schemas-catalog-list-schemas
Issue-Shape-Id: com.amazonaws.schemas#schemas
Issue-Key: schemas|ListSchemas|2xx->2xx|$.Schemas[*]
Issue-Commit: af5ee8bc92a0b071f4111deee6d3e22a7b201b8d

# schemas ListSchemas serves a managed-schema catalogue whose entry set, ordering and published instants diverge from AWS (3 causes)

> _Note: this issue was identified against the code base at commit `af5ee8bc92a0b071f4111deee6d3e22a7b201b8d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSchemas

## Description
ListSchemas over the service-owned `aws.events` registry answers 200 with the modelled shape, but the catalogue it serves diverges from the published one. Replay of `schemas-catalog-list-schemas` mismatched on 52 unowned ListSchemas clusters. THREE causes are filed here; they are the name-set, the page order and the stable historic LastModified instants. NOT filed, and deliberately so: the bulk of the per-entry LastModified differences in that fixture are capture-clock values (every recorded instant is inside one 25-minute window, 2026-07-08T18:01Z-18:25Z, across hundreds of unrelated schemas), i.e. an environment/run value and not a requirement. The three causes below are reproducible facts about the catalogue, not clock readings.

Cause 1 of 3 - page membership: schema names are ordered by raw name bytes instead of source-then-event-name, so one source's entries are served where another's belong.
AWS: Smithy ListSchemas = GET /v1/registries/name/{RegistryName}/schemas, @paginated {inputToken NextToken, outputToken NextToken, items Schemas, pageSize Limit}; output Schemas is a list of SchemaSummary{SchemaName, LastModified, VersionCount, tags (jsonName `tags`)}. Recorded behavior only for the order: the page resumed at this point begins `aws.autoscaling@AWSAPICallViaCloudTrail`, `aws.autoscaling@AWSAPICallviaCloudTrail`, `aws.autoscaling@AWSConsoleActionviaCloudTrail`, `aws.autoscaling@AWSConsoleSignInviaCloudTrail`, `aws.autoscaling@AWSInsightviaCloudTrail`, `aws.autoscaling@AWSNetworkActivityEventviaCloudTrail`, `aws.autoscaling@AWSServiceEventviaCloudTrail` - every `aws.autoscaling@...` entry precedes the first `aws.autoscaling-plans@...` entry, i.e. the walk is ordered by event SOURCE first and only then by event name.
Emulator: the same resumed page answers `aws.autoscaling-plans@AWSAPICallviaCloudTrail`, `aws.autoscaling-plans@AWSConsoleActionviaCloudTrail`, `aws.autoscaling-plans@AWSConsoleSignInviaCloudTrail`, `aws.autoscaling-plans@AWSInsightviaCloudTrail`, `aws.autoscaling-plans@AWSNetworkActivityEventviaCloudTrail`, `aws.autoscaling-plans@AWSServiceEventviaCloudTrail` - not one `aws.autoscaling@...` entry. Hypothesis: the registry holds its schemas in a name-keyed BTreeMap, so the order is the byte order of the whole schema name and '-' (0x2D) sorts before '@' (0x40), which puts the whole of `aws.autoscaling-plans@...` ahead of `aws.autoscaling@...`.
Why: a client that pages the catalogue (or resumes with a NextToken) receives a different set of schemas on the page than AWS serves, so any inventory built by paging mis-attributes or loses entries at every source whose name is a prefix of a longer source name plus a separator (autoscaling/autoscaling-plans is one of several such pairs).
Fix: the ListSchemas handler's ordering/pagination over the registry's schema collection - the sort key must be (source, event name) rather than the raw concatenated `aws.<source>@<EventName>` string.
Traces: schemas-catalog-list-schemas#task#32 (cluster also covers task#154).

Cause 2 of 3 - a catalogue entry AWS publishes is not seeded: the legacy capital-V API-call spelling for `aws.autoscaling`.
AWS: publishes the legacy detail-type `AWS API Call Via CloudTrail` for this source, so the registry carries `aws.autoscaling@AWSAPICallViaCloudTrail` beside the current `aws.autoscaling@AWSAPICallviaCloudTrail`. Recorded behavior only (the Smithy model says nothing about catalogue contents): the recorded page carries it with VersionCount 1 and LastModified 2019-12-01T00:59:43Z - a stable historic instant, not a capture-clock one, and it sits between the two legacy instants the emulator itself already models (aws.ec2 at 2019-12-01T00:59:39Z, aws.ecs at 2019-12-01T00:59:47Z).
Emulator: the seeded inventory grants the legacy spelling to two sources only - `services/service-com-amazonaws-schemas-schemas/src/state/aws_managed_catalog.rs:1176` has LEGACY_API_CALL_SOURCES = ["aws.ec2", "aws.ecs"] - so no `aws.autoscaling@AWSAPICallViaCloudTrail` entry exists in the store at all; it is absent from every listing and from every read that resolves by that name.
Why: a client that resolves or describes that schema name gets a not-found where AWS serves a schema, and a paged inventory is one entry short for this source.
Fix: the seeded catalogue inventory for the schemas service (the legacy-API-call source list) and the matching publication-instant row for the new entry.
Traces: schemas-catalog-list-schemas#task#32 (the recorded page's element 0 is the missing entry).

Cause 3 of 3 - the historic publication instants are attached to the wrong source: the EC2 Spot Fleet event names are seeded under `aws.ec2fleet` instead of `aws.ec2spotfleet`.
AWS: reports the stable historic instant 2020-12-17T18:43:39Z for `aws.ec2spotfleet@EC2SpotFleetError` and `aws.ec2spotfleet@EC2SpotFleetInformation` (recorded behavior only; these are years-old publication instants reported identically on every request, unlike the capture-clock values elsewhere on the same page).
Emulator: serves its generic catalogue-pass instant 2019-12-01T01:00:31Z for those `aws.ec2spotfleet@...` entries, and serves 2020-12-17T18:43:40Z for `aws.ec2fleet@EC2SpotFleetError/Information/InstanceChange/SpotInstanceRequestChange/StateChange` instead. The seed table MANAGED_PUBLICATIONS (`services/service-com-amazonaws-schemas-schemas/src/state.rs:2345-2387`) lists the eight `EC2SpotFleet*` names under source `aws.ec2fleet`, but those event names are published by `aws.ec2spotfleet` (`src/state/aws_managed_catalog.rs:399-444`); the fleet-named events are what `aws.ec2fleet` publishes.
Why: a client that orders, filters or re-fetches by LastModified sees the historic publication on the wrong source's entries and sees the entries that actually carry it as if they had been written by the generic 2019 catalogue pass.
Fix: the MANAGED_PUBLICATIONS seed table in the schemas service state (move the `EC2SpotFleet*` rows onto the `aws.ec2spotfleet` source).
Traces: schemas-catalog-list-schemas#task#72 (expected 2020-12-17T18:43:39Z, got 2019-12-01T01:00:31Z) and schemas-catalog-list-schemas#task#71 (emulator reports 2020-12-17T18:43:40Z for `aws.ec2fleet@EC2SpotFleet*`, which AWS does not).

Not covered by an existing issue: the two open schemas issues named by this replay (20261118T060835Z-schemas-response-payload-framing-still-diverges-from-aws.md and 20261122T071708Z-schemas-aws-managed-cloudtrail-document-still-diverges-on.md) own the GetCodeBindingSource framing and the DescribeSchema/ExportSchema document-content clusters; neither carries a ListSchemas catalogue key.

## Evidence
Replay of trace set simparity-wire-aws-v1: 289 steps, 79 passed, 210 mismatched, 55 divergence clusters, all service=schemas; 52 of them are ListSchemas on fixture schemas-catalog-list-schemas with expected_status 200 / actual_status 200 and no stub_path or owned_by.

Cause 1 + 2 - fixture schemas-catalog-list-schemas, step task#32 (divergence_key service=schemas|ListSchemas|status=200->200|keys=$.Schemas[0]..$.Schemas[27]):
  $.Schemas[0] expected {'SchemaName': 'aws.autoscaling@AWSAPICallViaCloudTrail', 'LastModified': '2019-12-01T00:59:43Z', 'VersionCount': 1, 'tags': {}}
                 got {'SchemaName': 'aws.autoscaling-plans@AWSAPICallviaCloudTrail', 'LastModified': '2019-12-01T01:00:00Z', 'tags': {}, 'VersionCount': 1}
  $.Schemas[1] expected 'aws.autoscaling@AWSAPICallviaCloudTrail'        got 'aws.autoscaling-plans@AWSConsoleActionviaCloudTrail'
  $.Schemas[2] expected 'aws.autoscaling@AWSConsoleActionviaCloudTrail'  got 'aws.autoscaling-plans@AWSConsoleSignInviaCloudTrail'
  $.Schemas[3] expected 'aws.autoscaling@AWSConsoleSignInviaCloudTrail'  got 'aws.autoscaling-plans@AWSInsightviaCloudTrail'
  $.Schemas[4] expected 'aws.autoscaling@AWSInsightviaCloudTrail'        got 'aws.autoscaling-plans@AWSNetworkActivityEventviaCloudTrail'
  $.Schemas[5] expected 'aws.autoscaling@AWSNetworkActivityEventviaCloudTrail' got 'aws.autoscaling-plans@AWSServiceEventviaCloudTrail'
  (the whole page is shifted onto another source; the same cluster covers task#154)

Cause 3 - fixture schemas-catalog-list-schemas, step task#72 (keys $.Schemas[0]..$.Schemas[9]):
  $.Schemas[5] expected {'SchemaName': 'aws.ec2spotfleet@EC2SpotFleetError', 'LastModified': '2020-12-17T18:43:39Z', 'VersionCount': 1, 'tags': {}}
                 got LastModified '2019-12-01T01:00:31Z' for the same name
  $.Schemas[6] expected {'SchemaName': 'aws.ec2spotfleet@EC2SpotFleetInformation', 'LastModified': '2020-12-17T18:43:39Z', ...}
                 got LastModified '2019-12-01T01:00:31Z'
and step task#71 (keys $.Schemas[5]..$.Schemas[9]):
  $.Schemas[5]..[9] 'aws.ec2fleet@EC2SpotFleetError/Information/InstanceChange/SpotInstanceRequestChange/StateChange' got LastModified '2020-12-17T18:43:40Z' - the instant the emulator's MANAGED_PUBLICATIONS row assigns to this source.

Source of the emulator behavior: src/state/aws_managed_catalog.rs:1176 (LEGACY_API_CALL_SOURCES = ["aws.ec2", "aws.ecs"]), src/state/aws_managed_catalog.rs:399-444 (the ten aws.ec2spotfleet event types), src/state.rs:2345-2387 (MANAGED_PUBLICATIONS rows 2020-12-17T18:43:39Z / :40Z, all listed under aws.ec2fleet).

No status, error code or error message diverges in any of these clusters: all are 200 -> 200 body divergences.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire corpus simparity-wire-aws-v1 (fixture schemas-catalog-list-schemas).
3. Cause 1 + 2: compare step task#32 - GET /v1/registries/name/aws.events/schemas resumed with that step's recorded nextToken. AWS's page begins with the seven aws.autoscaling@* entries (the first being the legacy spelling aws.autoscaling@AWSAPICallViaCloudTrail); the emulator's page begins with aws.autoscaling-plans@* entries and never serves aws.autoscaling@AWSAPICallViaCloudTrail at all (GET /v1/registries/name/aws.events/schemas?schemaNamePrefix=aws.autoscaling@AWSAPICallViaCloudTrail returns no entry).
4. Cause 3: compare step task#72 - the aws.ec2spotfleet@EC2SpotFleetError and @EC2SpotFleetInformation entries must report LastModified 2020-12-17T18:43:39Z; the emulator reports 2019-12-01T01:00:31Z. Then compare step task#71 - the emulator reports 2020-12-17T18:43:40Z for aws.ec2fleet@EC2SpotFleet* entries, which AWS does not.
5. Ignore the LastModified values recorded as 2026-07-08T18:0xZ-18:2xZ elsewhere in the fixture: those are capture-clock values and are not part of this issue.
