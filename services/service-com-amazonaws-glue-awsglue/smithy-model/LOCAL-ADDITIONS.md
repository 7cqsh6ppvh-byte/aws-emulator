# Local additions to the Smithy model snapshot

`com-amazonaws-glue-awsglue.json` in this directory is a snapshot of the published AWS Glue
model and is kept EXACTLY as shipped: it is a third-party artefact consumed at build time by
`#[smithy_macros::smithy]`, so an edit there would be invisible to a reader of the crate's
source and lost on the next refresh.

A few members this service puts ON THE WIRE are absent from that snapshot. Where the member
belongs to a shape only an ANSWER carries, the crate writes it through the hand-declared
schema and serializer in `src/ops/types/recorded_catalog_members.rs` (the `AssetsCreated` /
`AssetsUpdated` / `AssetsDeleted` counters of `CrawlerMetrics`, and the `RunId` / `Status`
of the `CancelDataQualityRuleRecommendationRun` answer). That route is not open to a shape
whose Rust type the derive also has to DESERIALIZE, or whose member set several operations
share: for those the declaration comes from the small overlay model beside the snapshot
(`local-additions.json`), so it is generated the same way every modelled shape is — one
member list, one set of constraint traits, no hand-written schema or codec.

The overlay restates each shape against the snapshot's own members, targets and constraint
traits, and only ADDS to them. Only the shapes those members target are restated beside
them, and only as much of each as codegen reads: a structure nobody declares a member of
here is a stub, because the value is written by its own generated type.

## The awsJson1.1 type discriminator on a nested structure

`GlueTable$__type`, `DataQualityGlueTable$__type`, `Property$__type`,
`AuthConfiguration$__type`, `Capabilities$__type`

- **What AWS does**: the Data Catalog's awsJson1.1 serializer tags the nested structures it
  answers with a `__type` member whose value is that structure's own Smithy shape name,
  unqualified, so a client that dispatches on the tag can identify the entry. The snapshot
  declares the member on `PrincipalPermissions` and `ErrorDetail` and not on these five.
- **Where it is stamped**: `crate::state::reported_data_source` for the two table shapes
  inside a `DataSource`, and the connection-type catalog's own builders
  (`crate::state::connection_type_catalog`) for the three shapes of the connection-type
  document. The tag belongs to the projection, not to the stored record: a request may send
  a structure with or without a tag of its own, and every read answers with this service's
  own either way.

## The property members the connection-type document carries beside the modelled ones

`Property$PropertyType`, `Property$Validations`

- **What AWS does**: `DescribeConnectionType` answers each property descriptor with the
  PRIMARY property type beside the `PropertyTypes` list, and with the validations the
  catalog declares for the value beside the constraints its type and its allowed values
  already state.
- **Where they are filled**: the catalog's property builders, from what the descriptor
  already states — `PropertyType` is the first entry of the modelled `PropertyTypes`, so the
  two can never disagree, and `Validations` is the empty list, which is what this catalog
  declares for every property it publishes.

`tests/all/data_quality_run_reported_members.rs` pins the data-source tag (and the resolved
`CatalogId` beside it) on the wire, and `tests/all/connection_type_registration.rs` the
connection-type document. If the snapshot is ever refreshed with these members, the overlay
declaration should give way to the modelled shape and each derive should go back to naming
the snapshot alone.
