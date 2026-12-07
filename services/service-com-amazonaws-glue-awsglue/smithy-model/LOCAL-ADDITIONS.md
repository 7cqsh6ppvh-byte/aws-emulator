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
`AuthConfiguration$__type`, `Capabilities$__type`, `RestConfiguration$__type`,
`ConnectorAuthenticationConfiguration$__type`, `PrincipalPermissions$__type`,
`ErrorDetail$__type`

- **What AWS does**: the Data Catalog's awsJson1.1 serializer tags the nested structures it
  answers with a `__type` member whose value is that structure's own Smithy shape name,
  unqualified, so a client that dispatches on the tag can identify the entry. The snapshot
  declares the member on none of them.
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
`Capabilities$SupportsServiceManagedAuthorization`, `Capabilities$SupportsResourceRetrieval`

- **What AWS does**: both connection-type reads answer the supported authentication types,
  data operations and compute environments beside the first three flags, which a client reads
  to learn whether a connection of the type can be queried through a federated catalog,
  routed through a proxy of the caller's, or authorized by the service itself. A read of a
  type an account REGISTERED answers a fourth beside them — whether the connector retrieves
  the resources of its source — which a registration's own REST configuration is what states;
  the catalog of connectors the service ships publishes no such flag, so neither read of one
  carries it. The recorded catalog carries exactly these four and no other flag, so nothing
  else is declared here.
- **Where they are filled**: `crate::state::reported_capabilities` for the three the catalog
  publishes for every type, from the three lists and from what this service can do with such a
  connection, and `crate::state::registered_connector_capabilities` for the fourth, which only
  a read of a registered type goes through — see their own documentation.

## The publication of a connection type on a read of ONE type

`DescribeConnectionTypeResponse$DisplayName`, `$Vendor`, `$Categories`, `$LogoUrl`,
`$ConnectorAuthenticationConfiguration`

- **What AWS does**: the four members the modelled `ConnectionTypeBrief` binds for a LISTING
  of the connection types are answered for a read of ONE type as well, and a read of a type
  an account registered additionally answers the authentication the connector declared,
  which is the declaration the credential descriptors are composed from.
- **Where they are filled**: the catalog's display-name table
  (`crate::state::connection_type_display_name`) for the name, the connection type's own name
  for the vendor id, the family's own category tokens for the categories,
  `crate::state::connection_type_logo_url` for the logo, and the stored registration for the
  declaration.

## The catalog, database and resource identity the catalog answers with

`Table$CatalogIdentifier`, `Table$DatabaseId`, `Table$IsRowFilteringEnabled`,
`Database$CatalogIdentifier`, `Database$DatabaseId`, `Catalog$CatalogIdentifier`,
`Catalog$CatalogType`, `Blueprint$Version`, `JobRun$ExecutionArguments`, `Session$Timeout`

- **What AWS does**: every read of a Data Catalog table or database attributes it to the
  catalog that owns it and to the id the catalog assigned the database, and a table reports
  whether a row-level filter is in force on it; a read of a catalog reports the identifier a
  client keys on beside the id, and the KIND of catalog it is; a blueprint registration
  reports the version of the definition it holds; every read of a job run reports the
  arguments its START supplied beside the job's own defaults; and a read of a session reports
  the timeout the create named beside the idle one. The snapshot binds none of these ten
  members.
- **Where they are declared**: `src/ops/types/recorded_catalog_shapes.rs`, which holds the ONE
  `Table`, `Database`, `Catalog`, `Blueprint`, `JobRun`, `Session`, `PrincipalPermissions` and
  `ErrorDetail` type of this crate. The module is DECLARED from `src/ops/types_local/mod.rs`
  (reached as `crate::service::types_local`), not from the `@generated` `types/mod.rs`, which
  a model update rewrites with only the modules the generator rendered; the generated
  `shared_types.rs` re-exports each type, so every module rendered against the snapshot
  resolves it through `types/mod.rs` as before.
- **Where they are filled**: `crate::state::catalog`'s projections — `TableEntry::to_table`
  and `DatabaseEntry::to_database` for the table and database identity (the `DatabaseId` is
  read off the database the table belongs to, so the two reads cannot disagree) and
  `CatalogEntry::to_catalog` for the catalog's — plus `BlueprintEntry::to_blueprint`,
  `JobRunEntry::to_job_run` and `SessionEntry::to_session`.

`tests/all/catalog_identity.rs` and `tests/all/catalog_projections.rs` pin the table and
database identity on the wire, `tests/all/started_run_and_session_configuration.rs` the run's
arguments and the session's timeout, and `tests/all/data_catalog.rs` the catalog's own
members.

## After a model refresh

The hand-authored module's `mod` line is out of the generator's reach, so the crate keeps
building through it. What the op-stub generator does rewrite is
`src/ops/types/shared_types.rs`, into which it renders a `Table`, `Database`, `Catalog`,
`Blueprint`, `JobRun`, `Session`, `PrincipalPermissions` and `ErrorDetail` of its own — so a
refresh of the snapshot leaves that one file to redo, which the compiler points at: drop those
rendered declarations and leave the re-exports of the local ones in their place (that module
loads the snapshot alone, so a declaration carrying an unmodelled member does not resolve
there). Then restate in `local-additions.json` whatever members the refreshed snapshot added
to those shapes.

`tests/all/data_quality_run_reported_members.rs` pins the data-source tag (and the resolved
`CatalogId` beside it) on the wire, `tests/all/connection_type_registration.rs` the
connection-type document of a registered type,
`tests/all/connection_type_descriptor_document.rs` the descriptor envelope, the capability
flags and the publication of both kinds of type, and
`tests/all/connection_type_published_descriptors.rs` the published prose, labels, value forms
and shape tags of that document. If the snapshot is ever refreshed with
these members, the overlay declaration should give way to the modelled shape and each derive
should go back to naming the snapshot alone.
