# Local additions to the Smithy model snapshot

`com-amazonaws-bedrockdataautomation-amazonbedrockkeystonebuildtimeservice.json` in this
directory is a snapshot of the published Amazon Bedrock Data Automation build-time model and
is kept EXACTLY as shipped: it is a third-party artefact consumed at build time by
`#[smithy_macros::smithy]`, so an edit there would be invisible to a reader of the crate's
source and lost on the next refresh of the snapshot.

One ENUMERATED TYPE of this service admits a value the snapshot does not declare. The shapes
that carry it are declared in this crate's own source from a small overlay model beside the
snapshot (`local-additions.json`), so the declaration is generated the same way every
modelled shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-iot-awsiotservice`
(`smithy-model/local-additions.json` + `src/ops/types/set_v2_logging_level_types.rs`) and by
`services/service-com-amazonaws-ecrpublic-spencerfrontendservice`.

## `EntityType` admits one more entity type

- **What AWS does**: the DataAutomationLibrary operations take an entity type of `VOCABULARY`
  or `RECOGNIZED_PERSON`, and a value outside that set is refused `400 ValidationException`
  with the whole set listed in the clause — which is how a caller discovers it. The recorded
  refusal of an out-of-set `entityType` enumerates both, in that order.
- **What the snapshot declares**: `EntityType` with `VOCABULARY` only, so an ingestion job,
  an entity read or an entity listing naming the second type would be refused for a value the
  service accepts, and every refusal would advertise a set narrower than the one the service
  holds values to.
- **Where it is declared**: the three inputs that carry an entity type —
  `src/ops/types/invoke_data_automation_library_ingestion_job_types.rs`,
  `src/ops/types/get_data_automation_library_entity_types.rs`,
  `src/ops/types/list_data_automation_library_entities_types.rs` — and `EntityTypeInfo`, the
  type a library reports holding (`src/ops/types/get_data_automation_library_types.rs`), each
  naming `local-additions.json`, which restates those shapes against the snapshot's own
  members, `@required` markings and `@httpLabel` bindings so each request is read exactly as
  the snapshot binds it, with the wider value set on the one enum. The value set a caller
  reads off a refusal is stated in the order the declaration lists it, so the added value
  needs nothing beyond this declaration.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen reads: the
strings (`DataAutomationLibraryArn`, `ClientToken`, `EntityId`, `NextToken`, `EntityMetadata`)
with the `@length` and `@pattern` the snapshot spells for them, `MaxResults` with its
`@range`, `LibraryIngestionJobOperationType` with the two values the snapshot declares,
`TagList` with its element target and `@length`, and the structures a member targets
(`InputConfiguration`, `OutputConfiguration`, `NotificationConfiguration`, `Tag`) with their
type alone — their own members are read from the snapshot through their own declarations,
which this overlay does not replace.

The three operations whose inputs are declared here are restated too, with their input, their
output and their `@http` trait and nothing else: codegen bakes the operation's method and URI
onto the INPUT shape's schema, which is what the protocol fills an `@httpLabel` placeholder
from, so an input declared from a model carrying no operation would read every label as
absent. Everything else about those operations — their errors, their other traits, their
place in the routing table — the generated service definition keeps reading from the snapshot.

`tests/all/entity_type_value_set.rs` pins the wider set on the wire — every entity type
accepted by the operations that take one, round-tripped through the job read, the library's
`entityTypes` and the entity read and listing, and a value outside the set refused with the
whole set listed — and pins this overlay against the snapshot: every shape it restates,
compared declaration for declaration with the snapshot's, and the value catalogue
(`ENTITY_TYPE_VALUES`) against the overlay's own enum. If the snapshot is ever refreshed with
the second entity type, that suite fails there rather than leaving a stale local declaration:
drop the `model = …` argument from the four declarations and delete the overlay.
