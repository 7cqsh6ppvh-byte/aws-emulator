Issue-Severity: HIGH
Issue-Gap-Class: validation
Issue-Commit: 67fea2859e658676740c3f0218d62f66699a85d0

# SendDataIntegrationEvent accepts a datasetTarget naming another instance's dataset, recording a load into a dataset the addressed instance does not hold

_Filed: 2026-12-05T02:29:24Z_
_Operation: SendDataIntegrationEvent | Class: validation_

> _Note: this issue was identified against the code base at commit `67fea2859e658676740c3f0218d62f66699a85d0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler resolves `datasetTarget.datasetIdentifier` into a `DatasetKey` by parsing the ARN and then asks only whether the WHOLE store holds a dataset under that key. The key's first field is the `instanceId` carried inside the ARN, not the `instanceId` the request addressed, so a send to instance A carrying the dataset ARN of instance B's dataset passes the check: the event is recorded in instance A's event store with `datasetTargetDetails.datasetIdentifier` naming instance B's dataset and `datasetLoadExecution.status = SUCCEEDED`, and `GetDataIntegrationEvent`/`ListDataIntegrationEvents` on instance A report that foreign load.

The handler's own comment above the check, and the single refusal sentence the crate states for this case, both scope the target to the ADDRESSED instance's data lake, so a target ARN whose instance segment is not the request's `instanceId` must be refused with the modelled `ResourceNotFoundException` exactly like a dataset the lake does not hold. Every other instance-scoped lookup in this crate builds its key from `input.instance_id` (`GetDataIntegrationEvent`, `CreateDataLakeDataset`, `GetDataLakeDataset`); this is the one place a stored resource is resolved across the instance boundary, and it is a cross-tenant leak: it makes one instance's event claim a load into another instance's dataset.

## Evidence

The check, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/send_data_integration_event.rs:256-267 — the comment states the instance scoping the code never applies:
```
// An event of the type that names its own target dataset is recorded against THAT
// dataset, so a target the instance's data lake does not hold names nothing to load
// into and the event is not recorded at all. Every other event type is loaded into
// the dataset the service keeps for it, which no request addresses.
let dataset_target_details = match input.dataset_target {
    Some(target) => {
        let resolved = crate::state::tagged_resource(&target.dataset_identifier)
            .and_then(|named| match named {
                crate::state::TaggedResource::Dataset(key) => Some(key),
                _ => None,
            })
            .filter(|key| store.datasets.contains_key(key));
```
`input.instance_id` appears nowhere in that resolution, and the key it filters on carries the ARN's own instance id: services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1354-1356
```
[instance_id, "namespaces", namespace, "datasets", name] => Some(TaggedResource::Dataset(
    dataset_key(instance_id, namespace, name),
)),
```
The refusal sentence this path is supposed to reach, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:843-844:
```
/// How a send refuses a `datasetTarget` whose `datasetIdentifier` names no dataset this
/// instance's data lake holds (`ResourceNotFoundException`, HTTP 404).
```
And the ARN reader explicitly matches the account but says nothing about the instance, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:1330-1333:
```
/// REGION is not matched: this service's stores are keyed by the resource's own
/// identifiers rather than partitioned by region ... The ACCOUNT is matched, because an ARN naming another account
/// names no resource this emulator holds.
```
Sibling path that DOES scope by the addressed instance, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/get_data_integration_event.rs:186:
```
let key = crate::state::data_integration_event_key(&input.instance_id, &input.event_id);
```
Test coverage: tests/all/data_integration_event_sends.rs:467-519 states the rule ("an event whose `datasetTarget` names a dataset the instance's data lake does not hold ... is refused 404") and has a row labelled "a dataset of another instance" (line 488-491), but its `other_instance = "00000000-0000-4000-8000-000000000000"` (line 478) is an instance that was never created and holds no dataset, so the row is satisfied by plain non-existence and never exercises a LIVE foreign instance.

## Steps to Reproduce

1. CreateInstance twice, giving instance A and instance B.
2. CreateDataLakeDataset on instance B: PUT /api/datalake/instance/{B}/namespaces/default/datasets/shipments with a minimal schema; note the returned dataset `arn`.
3. POST /api-data/data-integration/instance/{A}/data-integration-events with eventType scn.data.dataset, a JSON-object `data`, an `eventGroupId`, and datasetTarget.datasetIdentifier set to instance B's dataset ARN.
4. Expected (handler comment at send_data_integration_event.rs:256-258 and state.rs:843-844): 404 ResourceNotFoundException "Target dataset resource arn: <arn> is not valid", nothing recorded.
5. Actual: 200 with an eventId; GET /api-data/data-integration/instance/{A}/data-integration-events/{eventId} reports datasetTargetDetails.datasetIdentifier = instance B's dataset ARN with datasetLoadExecution.status SUCCEEDED.
