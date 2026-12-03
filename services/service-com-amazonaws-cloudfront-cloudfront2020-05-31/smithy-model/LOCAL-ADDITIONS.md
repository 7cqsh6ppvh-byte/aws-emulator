# Local additions to the Smithy model snapshot

`com-amazonaws-cloudfront-cloudfront2020-05-31.json` in this directory is a
snapshot of the published CloudFront model and is kept EXACTLY as shipped: it is
a third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so
an edit there would be invisible to a reader of the crate's source and lost on
the next refresh.

The service admits one origin type the snapshot does not declare. It is declared
in this crate's own source instead, from the small overlay model
`local-additions.json` beside the snapshot, so the declaration is generated the
same way every modelled shape is — one member list, one set of constraint
traits, no hand-written schema or serializer. The same mechanism is used by
`services/service-com-amazonaws-xray-awsxray`
(`smithy-model/local-additions.json` +
`src/ops/types/update_trace_segment_destination_types.rs`), by
`services/service-com-amazonaws-ecrpublic-spencerfrontendservice` and by
`services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice`.

## `OriginAccessControlOriginTypes$execute-api`

- **What AWS does**: an origin access control is for one kind of origin
  (`OriginAccessControlConfig$OriginAccessControlOriginType`, "the type of
  origin that this origin access control is for"), and every value of that type
  is the signing name of the service the origin belongs to. The service admits
  an API Gateway origin beside the object store, the compute and the two media
  origins, so a create or an update naming `execute-api` is stored, and a value
  outside the type is refused with the constraint clause
  `Member must satisfy enum value set: [s3, execute-api, lambda, mediastore, mediapackagev2]`
  — the service's own statement of the values it admits. Every read of a control
  reports the stored type back like any other.
- **What the snapshot declares**:
  `com.amazonaws.cloudfront#OriginAccessControlOriginTypes` with `s3`,
  `mediastore`, `mediapackagev2` and `lambda` only, so a request naming the API
  Gateway origin type would be refused as a value outside the type and the
  refusal of any other value would state a set short of what the service admits.
- **Where it is declared**: `src/ops/types/origin_access_control_wire.rs` — the
  configuration a create or an update submits and a read reports
  (`OriginAccessControlConfig`) and the summary a listing reports
  (`OriginAccessControlSummary`), the two shapes carrying a member of that type,
  so the set a request may carry and the set an answer reports are one set. The
  value catalogue beside them is `ADMITTED_ORIGIN_ACCESS_CONTROL_ORIGIN_TYPES`.
  The ORDER a refusal states the set in is not a property of the model and lives
  where every other value-set order of this service does, in
  `src/service/envelope.rs`; the signing name each type names lives in
  `src/service/origin_access.rs`.
- **What else is in the overlay**: only the shapes those two structures' members
  target — the other two enums with their values, and the string the text
  members target — all restated exactly as the snapshot spells them.

`tests/all/origin_access_control_origin_type_set.rs` pins both halves: the
overlay against the snapshot, declaration for declaration, so a restatement that
drops a member, a target or a value fails; and the wire, where every admitted
origin type is configured and reported back and a value outside the set is
refused stating the whole set. If the snapshot is ever refreshed with the API
Gateway origin type, that suite fails — and the local declaration should then
give way to the modelled shape.
