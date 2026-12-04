# Local additions to the Smithy model snapshot

`com-amazonaws-invoicing-invoicing.json` in this directory is a snapshot of the published
AWS Invoicing model and is kept EXACTLY as shipped: it is a third-party artefact consumed
at build time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a
reader of the crate's source and lost on the next refresh of the snapshot.

One ENUMERATED TYPE of this service admits values the snapshot does not declare. The shape
that carries it is declared in this crate's own source from a small overlay model beside
the snapshot (`local-additions.json`), so the declaration is generated the same way every
modelled shape is — one member list, one set of constraint traits, no hand-written schema,
serializer or validator. The same mechanism is used by
`services/service-com-amazonaws-iot-awsiotservice`
(`smithy-model/local-additions.json` + `src/ops/types/delete_v2_logging_level_types.rs`)
and by `services/service-com-amazonaws-ssm-amazonssm`.

## `ProcurementPortalName` admits a portal the snapshot does not declare

- **What AWS does**: a procurement portal preference names its portal `ZIP`,
  `SAP_BUSINESS_NETWORK`, `JAGGAER` or `COUPA`, and a value outside that set is refused
  `ValidationException` with the whole set listed in the clause — which is how a caller
  discovers it. The recorded refusal of `CreateProcurementPortalPreference` lists the four
  in that order, and the recorded create accepts each of them.
- **What the snapshot declares**: `ProcurementPortalName` without `JAGGAER` (an earlier
  snapshot declared neither it nor `ZIP`), so a request naming that portal would be
  refused for a portal the service onboards, and a refusal would advertise a set narrower
  than the one the service holds values to.
- **Where it is declared**: `src/ops/types/procurement_portal_value_set.rs` — a
  HAND-WRITTEN module, declared from `src/ops/types_local/mod.rs`, because every file under
  `src/ops/types/` that carries `@generated` is rewritten from the snapshot by a model
  update, which takes the overlay declaration back off. It declares the one input that
  carries the portal name from `local-additions.json`, which restates that request against
  the snapshot's own members, `@required` markings, string bounds and patterns, list
  lengths and `@idempotencyToken` so the request is read exactly as the snapshot binds it,
  with the wider value set on the one enum, and converts into the modelled input every
  other layer of the crate speaks. The value set a caller reads off a refusal is stated in
  the order the overlay declares it, so the added portal needs nothing beyond this
  declaration. The crate's `PROCUREMENT_PORTAL_NAME_VALUES`
  (`src/ops/types/shared_types.rs`) carries the same set, which is what the portal catalog
  and the `PortalIdentifier` resolution in `src/state.rs` are derived from.

## What else is in the overlay

Only the shapes that request's member list targets, and only as much of each as codegen
reads: the two domain enums, the string shapes with their `@length` and `@pattern`, the
selector, the test-environment and e-invoice delivery structures with their own enums and
lists, the Marketplace PunchOut preference, the contact list and the resource-tag list —
each restated as the snapshot spells it.

`tests/all/aws_supported_procurement_portals.rs` pins the wider set on the wire — every
portal the create accepts and reads back, a value outside the set refused with the whole
set listed in order, and the catalog reporting one portal per value — beside
`tests/all/portal_value_set_advertised.rs`, which drives the correspondence between the
set a refusal advertises and the set a create accepts. If the snapshot is ever refreshed
with the four values, the local declaration should give way to it: take the create
operation's `Input` and `INPUT_SCHEMA` back to the rendered shape, and delete the overlay
along with `src/ops/types/procurement_portal_value_set.rs` and
`src/ops/types_local/mod.rs`.
