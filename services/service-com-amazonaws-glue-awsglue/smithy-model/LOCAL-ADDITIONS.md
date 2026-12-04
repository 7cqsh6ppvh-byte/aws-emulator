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
`AuthConfiguration$__type`, `Capabilities$__type`, `RestConfiguration$__type`

- **What AWS does**: the Data Catalog's awsJson1.1 serializer tags the nested structures it
  answers with a `__type` member whose value is that structure's own Smithy shape name,
  unqualified, so a client that dispatches on the tag can identify the entry. The snapshot
  declares the member on `PrincipalPermissions` and `ErrorDetail` and not on these six.
- **Where it is stamped**: `crate::state::reported_data_source` for the two table shapes
  inside a `DataSource`, and the connection-type catalog's own builders
  (`crate::state::connection_type_catalog`) for the shapes of the connection-type
  document. The tag belongs to the projection, not to the stored record: a request may send
  a structure with or without a tag of its own, and every read answers with this service's
  own either way.

## The property members the connection-type document carries beside the modelled ones

`Property$PropertyType`, `Property$DisplayName`, `Property$DataType`, `Property$Phase`,
`Property$Validations` (and the `Validation` shape it targets), `AllowedValue$DisplayName`

- **What AWS does**: `DescribeConnectionType` answers each property descriptor with the
  PRIMARY property type beside the `PropertyTypes` list, with the human-readable label a
  console renders in place of the key a request sends the value under, with the type of the
  VALUE the property takes, with the phase of the connection's life the value is supplied
  at, and with the validations the catalog declares for the value beside the constraints its
  type and its allowed values already state. Each value a property admits carries the same
  kind of label.
- **Where they are filled**: the catalog's property builders, from what the descriptor
  already states — `PropertyType` is the first entry of the modelled `PropertyTypes`, so the
  two can never disagree; `DisplayName` is composed from the property's own name, and an
  allowed value's from the value itself; `DataType` follows from the values the property
  admits; `Phase` is reported for the properties of the connection's own configuration; and
  `Validations` is the empty list for a property whose value has no form of its own, the
  Secrets Manager secret being the one that has.

## The capability flags of a connection type

`Capabilities$SupportsCatalogFederation`, `Capabilities$SupportsCustomHttpProxy`,
`Capabilities$SupportsResourceRetrieval`,
`Capabilities$SupportsServiceManagedAuthorization`

- **What AWS does**: both connection-type reads answer the supported authentication types,
  data operations and compute environments beside four flags, which a client reads to learn
  whether a connection of the type can be queried through a federated catalog, routed
  through a proxy of the caller's, asked for the entities of its source, or authorized by
  the service itself.
- **Where they are filled**: `crate::state::reported_capabilities`, from the three lists and
  from what this service can do with such a connection — see its own documentation.

## The publication of a connection type on a read of ONE type

`DescribeConnectionTypeResponse$DisplayName`, `$Vendor`, `$Categories`, `$LogoUrl`,
`$ConnectorAuthenticationConfiguration`

- **What AWS does**: the four members the modelled `ConnectionTypeBrief` binds for a LISTING
  of the connection types are answered for a read of ONE type as well, and a read of a type
  an account registered additionally answers the authentication the connector declared,
  which is the declaration the credential descriptors are composed from.
- **Where they are filled**: the connection-type catalog's publication table
  (`crate::state::connection_type_publication`) and the family's own categories for the
  first three, `crate::state::connection_type_logo_url` for the logo, and the stored
  registration for the declaration.

`tests/all/data_quality_run_reported_members.rs` pins the data-source tag (and the resolved
`CatalogId` beside it) on the wire, `tests/all/connection_type_registration.rs` the
connection-type document of a registered type, and
`tests/all/connection_type_descriptor_document.rs` the descriptor envelope, the capability
flags and the publication of both kinds of type. If the snapshot is ever refreshed with
these members, the overlay declaration should give way to the modelled shape and each derive
should go back to naming the snapshot alone.
