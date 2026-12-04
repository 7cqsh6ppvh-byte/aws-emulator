Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: 312e9ee6321d4f008b7555174cae40350fa5e21b

# SendDataIntegrationEvent keys the dataset-target branch on datasetTarget's presence instead of eventType, so a scn.data.dataset send with no target is accepted as an entity load

_Filed: 2026-12-04T20:33:23Z_
_Operation: SendDataIntegrationEvent | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `312e9ee6321d4f008b7555174cae40350fa5e21b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The handler decides how an event is recorded purely from whether the request carried `datasetTarget`, never from `eventType`. Two consequences:

(a) A send whose `eventType` is `scn.data.dataset` but which carries NO `datasetTarget` is accepted (200, a fresh eventId) and recorded with `crate::state::entity_event_dataset_load()` — i.e. the event read afterwards reports a load with `operationType: APPEND` and `datasetLoadExecution.status: SUCCEEDED` into "the dataset the service keeps for that type". The crate's own state module says that projection belongs to EVERY TYPE BESIDE `scn.data.dataset`, so for this type the response claims a successful load into a dataset that, by the crate's own rule, does not exist. Nothing is stored that names a target, so this is a hollow 200 for a request that named no destination.

(b) A send whose `eventType` is one of the entity types (e.g. `scn.data.forecast`) but which DOES carry a `datasetTarget` is honoured as a dataset-targeted event and recorded against that dataset, although the member is documented for the `scn.data.dataset` type only.

The crate already holds the constant that draws this distinction — `crate::state::DATA_INTEGRATION_EVENT_TYPE_DATASET` — introduced with exactly this rule in its doc comment, but no handler ever reads it (grep shows the only occurrences are its own definition and two doc references in state.rs).

## Evidence

Smithy, `SendDataIntegrationEventRequest$datasetTarget` (smithy_query doc): "The target dataset configuration for <b>scn.data.dataset</b> event type."

services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:770-777 — "/// The one `DataIntegrationEventType` whose event names its target dataset itself. /// SOURCE: the `eventType` member's own documentation — \"scn.data.dataset - Send data directly to any specified dataset\" — which is also the one type the `datasetTarget` member is documented for (\"The target dataset configuration for scn.data.dataset event type\"). Every other type names a dataset of the `asc` namespace the service keeps for it." / `pub const DATA_INTEGRATION_EVENT_TYPE_DATASET: &str = "scn.data.dataset";`

services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/state.rs:793-808 (`entity_event_dataset_load`) — "/// The load an accepted event of an ENTITY type drives... Every event type beside [`DATA_INTEGRATION_EVENT_TYPE_DATASET`] is loaded into the data-lake dataset the service keeps for that type".

The handler, services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/send_data_integration_event.rs:260-293:
```
let dataset_target_details = match input.dataset_target {
    Some(target) => { ... }
    // Every other type is loaded into the dataset the service keeps for it, which no
    // client addresses, so the load is reported without naming one.
    None => Some(crate::state::entity_event_dataset_load()),
};
```
`input.event_type` is only ever stored (line 330); it is never consulted, and `DATA_INTEGRATION_EVENT_TYPE_DATASET` is referenced by no handler.

Test coverage: tests/all/data_integration_event_send.rs:570-650 covers only entity types WITHOUT a target, and tests/all/data_integration_event_sends.rs:470-553 covers only `scn.data.dataset` WITH a target. Neither of the two mismatched combinations is pinned by any test.

## Steps to Reproduce

1. CreateInstance and wait until it reports `Active`.
2. POST /api-data/data-integration/instance/{instanceId}/data-integration-events with body {"eventType":"scn.data.dataset","eventGroupId":"g1","data":"{\"id\":\"1\"}"} — no `datasetTarget`.
3. Observe HTTP 200 and an `eventId`.
4. GET /api-data/data-integration/instance/{instanceId}/data-integration-events/{eventId}: `datasetTargetDetails` reports `operationType: APPEND` and `datasetLoadExecution.status: SUCCEEDED` with no `datasetIdentifier` — the entity-type load projection, for the one type the crate documents as naming its target itself.
5. Create a dataset, then POST the same route with {"eventType":"scn.data.forecast","eventGroupId":"g2","data":"{}","datasetTarget":{"datasetIdentifier":"<that dataset's ARN>","operationType":"APPEND"}} — observe 200 and an event recorded against that dataset, although `datasetTarget` is documented for `scn.data.dataset` only.
